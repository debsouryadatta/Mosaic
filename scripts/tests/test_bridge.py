#!/usr/bin/env python3
"""End-to-end tests for iphone_afc_helper.py and media-bridge. Run: python3 scripts/tests/test_bridge.py

Needs macOS, ffmpeg and the pymobiledevice3 tool environment; no phone. See fake_iphone.py.
"""

import ast
import hashlib
import http.client
import json
import os
import re
import stat
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from concurrent.futures import ThreadPoolExecutor
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import quote, unquote, urlsplit

SCRIPTS = Path(__file__).resolve().parent.parent
HELPER = SCRIPTS / "iphone_afc_helper.py"
FAKE = SCRIPTS / "tests" / "fake_iphone.py"
BRIDGE = SCRIPTS / "media-bridge"
PYTHON = os.path.expanduser("~/.local/share/uv/tools/pymobiledevice3/bin/python")
MOV, HEIC = "DCIM/100APPLE/IMG_0001.MOV", "DCIM/100APPLE/IMG_0001.HEIC"
PORTRAIT, SHORT = "DCIM/101APPLE/IMG_0001.MOV", "DCIM/101APPLE/IMG_0003.MP4"
AAE, SONG, MEMO = "DCIM/100APPLE/IMG_0001.AAE", "DCIM/102MIXED/song.mp3", "DCIM/102MIXED/Memos/memo.wav"
PDF, README = "DCIM/102MIXED/notes.pdf", "DCIM/102MIXED/README"
FILE_COUNT = 10
READ_OPCODES = {"0x3", "0xa", "0xd", "0x14", "0x27"}  # READ_DIR, GET_FILE_INFO, FILE_OPEN, FILE_CLOSE, pread


def ffmpeg(*args):
    subprocess.run(["ffmpeg", "-v", "error", "-y", *map(str, args)], check=True)


def tree_state(root):
    return {str(p): (p.stat().st_size, p.stat().st_mtime_ns) for p in sorted(Path(root).rglob("*"))}


def folder_bytes(root, folder, junk=(".hidden.JPG", "IMG_0001.THM", ".DS_Store", "Thumbs.db")):
    return sum(p.stat().st_size for p in (Path(root) / folder).rglob("*") if p.is_file() and p.name not in junk)


def make_phone(root):
    a, b = root / "DCIM/100APPLE", root / "DCIM/101APPLE"
    a.mkdir(parents=True)
    b.mkdir()
    # Brightness encodes time (10 levels per second), so frame timestamps can be checked exactly.
    ffmpeg("-f", "lavfi", "-i", "color=black:s=320x180:r=30:d=20,format=yuv420p,geq=lum='16+10*T':cb=128:cr=128",
           "-f", "lavfi", "-i", "sine=d=20", "-c:v", "libx264", "-qp", "1", "-c:a", "aac", a / "IMG_0001.MOV")
    ffmpeg("-f", "lavfi", "-i", "testsrc2=s=4032x3024", "-frames:v", "1", root / "x.jpg")
    subprocess.run(["sips", "-s", "format", "heic", root / "x.jpg", "--out", a / "IMG_0001.HEIC"], check=True, capture_output=True)
    (root / "x.jpg").unlink()
    ffmpeg("-f", "lavfi", "-i", "testsrc2=s=300x200", "-frames:v", "1", a / "small.png")
    for sidecar in ("IMG_0001.AAE", "IMG_0001.THM", ".hidden.JPG"):
        (a / sidecar).write_bytes(b"x")
    ffmpeg("-f", "lavfi", "-i", "testsrc2=s=3840x2160:r=60:d=3", "-c:v", "hevc_videotoolbox", "-b:v", "60M", "-tag:v", "hvc1", root / "t.mov")
    ffmpeg("-display_rotation", "90", "-i", root / "t.mov", "-c", "copy", b / "IMG_0001.MOV")
    (root / "t.mov").unlink()
    ffmpeg("-f", "lavfi", "-i", "testsrc2=s=640x360:r=30:d=0.5", b / "IMG_0003.MP4")
    mixed = root / "DCIM/102MIXED"
    (mixed / "Memos").mkdir(parents=True)
    ffmpeg("-f", "lavfi", "-i", "sine=d=4", "-i", a / "small.png", "-map", "0", "-map", "1", "-c:v", "mjpeg", "-disposition:v", "attached_pic", mixed / "song.mp3")
    ffmpeg("-f", "lavfi", "-i", "sine=d=2", mixed / "Memos/memo.wav")
    (mixed / "notes.pdf").write_bytes(b"%PDF-1.7 test")
    (mixed / "README").write_bytes(b"no extension")
    for junk in (".DS_Store", "Thumbs.db"):
        (mixed / junk).write_bytes(b"junk")


class Server:
    """A running helper daemon backed by the fake phone."""

    def __init__(self, root, **env):
        self.log = Path(tempfile.mkstemp(prefix="mosaic-oplog-")[1])
        self.process = subprocess.Popen(
            [PYTHON, str(FAKE), "--serve", "--port", "0", "--token", "s3cret"], stdout=subprocess.PIPE,
            env={**os.environ, "FAKE_ROOT": str(root), "FAKE_OPLOG": str(self.log), "http_proxy": "http://127.0.0.1:9", **env},
        )
        self.port = json.loads(self.process.stdout.readline())["port"]

    def request(self, method, path, headers=None, body=None, token="s3cret"):
        connection = http.client.HTTPConnection("127.0.0.1", self.port, timeout=60)
        connection.request(method, path, body, {"Authorization": f"Bearer {token}", **(headers or {})})
        response = connection.getresponse()
        body = response.read()
        connection.close()
        return response, body

    def json(self, path):
        return json.loads(self.request("GET", path)[1])

    def opcodes(self):
        return [line.split() for line in self.log.read_text().splitlines()]

    def stop(self):
        self.process.terminate()
        self.process.wait(10)
        self.process.stdout.close()
        self.log.unlink()


def stream_path(path, serial="GOOD"):
    return f"/devices/{serial}/stream?path={quote(path, safe='')}"


class PhoneCase(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.scratch = tempfile.TemporaryDirectory()
        cls.base = Path(cls.scratch.name).resolve()
        cls.phone = cls.base / "phone"
        make_phone(cls.phone)
        cls.before = tree_state(cls.phone)

    @classmethod
    def tearDownClass(cls):
        after = tree_state(cls.phone)
        cls.scratch.cleanup()
        assert after == cls.before, "the phone's files changed"


class ReadOnlyAudit(unittest.TestCase):
    FORBIDDEN = {
        "rm", "rm_single", "makedirs", "push", "link", "truncate", "ftruncate", "set_file_time", "set_file_contents",
        "rename", "fwrite", "pwrite", "lock", "_do_operation", "_send_and_wait", "_dispatch_packet", "remove", "rmdir",
        "pair", "unpair", "set_value", "remove_value", "enter_recovery",
    }  # fmt: skip

    def test_helper_only_reads_the_phone(self):
        tree = ast.parse(HELPER.read_text())
        attributes = [node for node in ast.walk(tree) if isinstance(node, ast.Attribute)]
        self.assertEqual(self.FORBIDDEN & {node.attr for node in attributes}, set())
        raw = {n.attr for n in attributes if isinstance(n.value, ast.Attribute) and n.value.attr == "__afc"}
        self.assertEqual(raw, {"listdir", "stat", "fopen", "pread", "fclose", "aclose"})
        calls = [n for n in ast.walk(tree) if isinstance(n, ast.Call)]
        opens = [c for c in calls if isinstance(c.func, ast.Attribute) and c.func.attr == "fopen"]
        self.assertEqual([c.args[1].value for c in opens], ["r"])
        # Local mutations exist only in LocalCopy, the .mosaic/selected_media/ writer.
        local = next(n for n in tree.body if isinstance(n, ast.ClassDef) and n.name == "LocalCopy")
        inside = {id(n) for n in ast.walk(local)}
        for node in attributes:
            if node.attr in ("mkdir", "unlink", "replace") and not (node.attr == "replace" and isinstance(node.value, ast.Name) and node.value.id == "path"):
                self.assertIn(id(node), inside, f"{node.attr} at line {node.lineno}")

    def test_swift_helper_never_opens_a_session(self):
        source = (SCRIPTS.parent / "helpers/iccore/Sources/main.swift").read_text()
        self.assertNotRegex(source, r"requestOpenSession|requestDelete|requestDownload|requestUpload|requestEject|requestSync|requestSendPTP")


class FileTypes(unittest.TestCase):
    def test_all_three_type_tables_agree(self):
        def table(path):
            names = {"VIDEO_MIME": "video", "PHOTO_MIME": "photo", "AUDIO_MIME": "audio", "OTHER_MIME": "other"}
            found = {}
            for node in ast.parse(path.read_text()).body:
                if isinstance(node, ast.Assign) and node.targets[0].id in names:
                    kind = names[node.targets[0].id]
                    found.update({ext: (kind, mime) for ext, mime in ast.literal_eval(node.value).items()})
            return found

        source = (SCRIPTS.parent / "src-tauri/src/devices/mod.rs").read_text().replace("SVG_MIME)", '"image/svg+xml")')
        rust = {}
        for extensions, kind, mime in re.findall(r'^ +("[a-z0-9" |]+") => \("(\w+)", "([^"]+)"\),$', source, re.M):
            rust.update({ext: (kind, mime) for ext in re.findall(r"\w+", extensions)})
        self.assertEqual(table(HELPER), rust)
        self.assertEqual(table(BRIDGE), rust)
        self.assertEqual({kind: sum(k == kind for k, _ in rust.values()) for kind in ("photo", "video", "audio")}, {"photo": 20, "video": 12, "audio": 15})


class HelperServer(PhoneCase):
    @classmethod
    def setUpClass(cls):
        super().setUpClass()
        cls.server = Server(cls.phone, FAKE_DEVICES="GOOD=ready,LOCK=passcode,TRUST=untrusted,GOOD=ready@Network,WIFI=ready@Network")

    @classmethod
    def tearDownClass(cls):
        ops = cls.server.opcodes()
        cls.server.stop()
        super().tearDownClass()
        assert {op[0] for op in ops} <= READ_OPCODES, "a non-read opcode reached the phone"
        opens = [op for op in ops if op[0] == "0xd"]
        assert opens and all(op[1] == "1" for op in opens), "a file was not opened O_RDONLY"
        assert len(opens) == sum(op[0] == "0x14" for op in ops), "a file handle leaked on the phone"

    def test_token_is_required_everywhere(self):
        for path in ("/health", "/devices", stream_path(MOV)):
            self.assertEqual(self.server.request("GET", path, token="nope")[0].status, 401)
        self.assertEqual(self.server.request("GET", "/health?token=s3cret", token="nope")[0].status, 200)

    def test_devices_and_locked_states(self):
        devices = {d["id"]: d for d in self.server.json("/devices")}
        self.assertEqual({k: v["status"] for k, v in devices.items()}, {"iphone:GOOD": "ready", "iphone:LOCK": "locked", "iphone:TRUST": "locked"})
        self.assertIn("Trust This Computer", devices["iphone:TRUST"]["statusMessage"])
        self.assertEqual(devices["iphone:GOOD"]["itemCount"], FILE_COUNT)
        self.assertEqual(devices["iphone:GOOD"]["totalBytes"], folder_bytes(self.phone, "DCIM"))
        self.assertEqual(self.server.request("GET", "/devices/LOCK/folders")[0].status, 423)
        self.assertEqual(self.server.request("GET", "/devices/GONE/folders")[0].status, 404)

    def test_catalog(self):
        tree = self.server.json("/devices/iphone:GOOD/folders")
        self.assertEqual([(c["path"], c["itemCount"]) for c in tree[0]["children"]], [("DCIM/100APPLE", 4), ("DCIM/101APPLE", 2), ("DCIM/102MIXED", 4)])
        self.assertEqual((tree[0]["itemCount"], tree[0]["totalBytes"]), (FILE_COUNT, folder_bytes(self.phone, "DCIM")))
        for node in tree[0]["children"]:
            self.assertEqual(node["totalBytes"], folder_bytes(self.phone, node["path"]), node["path"])
        memos = tree[0]["children"][2]["children"][0]
        self.assertEqual((memos["path"], memos["itemCount"], memos["totalBytes"]), ("DCIM/102MIXED/Memos", 1, (self.phone / MEMO).stat().st_size))
        items = self.server.json("/devices/GOOD/media?folder=DCIM/100APPLE")
        self.assertEqual({i["filename"] for i in items}, {"IMG_0001.MOV", "IMG_0001.HEIC", "IMG_0001.AAE", "small.png"})
        item = next(i for i in items if i["relativePath"] == MOV)
        self.assertEqual(item["sizeBytes"], (self.phone / MOV).stat().st_size)
        written = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime((self.phone / MOV).stat().st_mtime))
        self.assertEqual(item["modifiedAt"], written)
        url = urlsplit(item["streamUrl"])
        response, body = self.server.request("GET", f"{url.path}?{url.query}", token="unused")
        self.assertEqual((response.status, body), (200, (self.phone / MOV).read_bytes()))

    def test_audio_and_other_files(self):
        items = {i["relativePath"]: i for i in self.server.json("/devices/GOOD/media?folder=DCIM/102MIXED")}
        expected = {
            SONG: ("audio", "audio/mpeg"), MEMO: ("audio", "audio/wav"), PDF: ("other", "application/pdf"),
            README: ("other", "application/octet-stream"),
        }  # fmt: skip
        self.assertEqual({path: (i["kind"], i["mimeType"]) for path, i in items.items()}, expected)
        for path, (_, mime) in expected.items():
            self.assertEqual(items[path]["thumbUrl"], "")
            data = (self.phone / path).read_bytes()
            response, body = self.server.request("GET", stream_path(path), {"Range": "bytes=2-7"})
            self.assertEqual((response.status, body), (206, data[2:8]), path)
            self.assertEqual((response.headers["Content-Type"], response.headers["Accept-Ranges"]), (mime, "bytes"))
            self.assertEqual(response.headers["Content-Range"], f"bytes 2-7/{len(data)}")
            # Closing the stream above may still be logged, so only count stats, opens and reads.
            touched = lambda: sum(op[0] in ("0xa", "0xd", "0x27") for op in self.server.opcodes())
            before = touched()
            self.assertEqual(self.server.request("GET", f"/devices/GOOD/thumb?path={path}")[0].status, 404)
            self.assertEqual(touched(), before, "a refused thumbnail never reaches the phone")
        for path, seconds, codec in ((SONG, 4, "mp3"), (MEMO, 2, "pcm_s16le")):
            info = self.server.json(f"/devices/GOOD/probe?path={path}")
            self.assertAlmostEqual(info["durationSec"], seconds, delta=0.1)
            self.assertEqual((info["codec"], "width" in info), (codec, False))
        self.assertEqual(self.server.request("GET", f"/devices/GOOD/probe?path={PDF}")[0].status, 415)

    def test_ranges(self):
        data = (self.phone / PORTRAIT).read_bytes()
        size = len(data)
        self.assertGreater(size, 2_000_000)
        for header, start, end in (
            ("bytes=0-1", 0, 1), ("bytes=0-", 0, size - 1), ("bytes=1000000-1999999", 1_000_000, 1_999_999),
            ("bytes=-500", size - 500, size - 1), (f"bytes={size - 1}-", size - 1, size - 1), (f"bytes=5-{size * 2}", 5, size - 1),
        ):  # fmt: skip
            response, body = self.server.request("GET", stream_path(PORTRAIT), {"Range": header})
            self.assertEqual(response.status, 206, header)
            self.assertEqual(response.headers["Content-Range"], f"bytes {start}-{end}/{size}")
            self.assertEqual(response.headers["Content-Length"], str(end - start + 1))
            self.assertEqual(response.headers["Accept-Ranges"], "bytes")
            self.assertEqual(response.headers["Content-Type"], "video/quicktime")
            self.assertTrue(body == data[start : end + 1], header)
        response, _ = self.server.request("GET", stream_path(PORTRAIT), {"Range": f"bytes={size}-"})
        self.assertEqual((response.status, response.headers["Content-Range"]), (416, f"bytes */{size}"))
        for header in ("bytes=9-2", "items=0-1", "bytes=0-1,5-6"):
            self.assertEqual(self.server.request("GET", stream_path(PORTRAIT), {"Range": header})[0].status, 200)

    def test_head(self):
        size = (self.phone / MOV).stat().st_size
        response, body = self.server.request("HEAD", stream_path(MOV))
        self.assertEqual((response.status, response.headers["Content-Length"], body), (200, str(size), b""))
        response, body = self.server.request("HEAD", stream_path(MOV), {"Range": "bytes=0-1"})
        self.assertEqual((response.status, response.headers["Content-Range"], body), (206, f"bytes 0-1/{size}", b""))

    def test_paths_outside_dcim_are_refused(self):
        for path in ("DCIM/../Photos/x.jpg", "/etc/passwd", "Photos/x.jpg", "DCIM/100APPLE/IMG_0001.THM", "DCIM/100APPLE/.hidden.JPG", "DCIM/102MIXED/Thumbs.db", ""):
            self.assertEqual(self.server.request("GET", stream_path(path))[0].status, 400, path)
        self.assertEqual(self.server.request("GET", stream_path("DCIM/none.mov"))[0].status, 404)

    def test_abandoned_streams_stop_reading(self):
        def reads():
            return sum(op[0] == "0x27" for op in self.server.opcodes())

        before = reads()
        for _ in range(5):
            connection = http.client.HTTPConnection("127.0.0.1", self.server.port)
            connection.request("GET", stream_path(PORTRAIT), headers={"Authorization": "Bearer s3cret"})
            connection.getresponse().read(1000)
            connection.sock.close() if connection.sock else None
            connection.close()
        time.sleep(1)
        settled = reads()
        time.sleep(0.5)
        self.assertEqual(reads(), settled)
        self.assertGreater(settled, before)

    def jpeg_size(self, data):
        with tempfile.NamedTemporaryFile(suffix=".jpg") as file:
            file.write(data)
            file.flush()
            out = subprocess.run(["sips", "-g", "pixelWidth", "-g", "pixelHeight", file.name], capture_output=True, text=True).stdout
        return tuple(map(int, re.findall(r"pixel\w+: (\d+)", out)))

    def test_thumbnails(self):
        leftovers = set(Path(tempfile.gettempdir()).glob("mosaic-*-*/in.*"))
        for path, expected in ((HEIC, (480, 360)), ("DCIM/100APPLE/small.png", (300, 200)), (MOV, (480, 270)), (PORTRAIT, (480, 854)), (SHORT, (480, 270))):
            started = time.monotonic()
            response, body = self.server.request("GET", f"/devices/GOOD/thumb?path={path}")
            self.assertEqual((response.status, response.headers["Content-Type"]), (200, "image/jpeg"), body[:200])
            self.assertEqual(self.jpeg_size(body), expected, path)
            print(f"  thumb {path}: {(time.monotonic() - started) * 1000:.0f} ms", file=sys.stderr)
        self.assertEqual(set(Path(tempfile.gettempdir()).glob("mosaic-*-*/in.*")), leftovers)

    def test_probe(self):
        info = self.server.json(f"/devices/GOOD/probe?path={PORTRAIT}")
        self.assertEqual((info["width"], info["height"], info["fps"], info["codec"]), (2160, 3840, 60.0, "hevc"))
        self.assertEqual((info["orientation"], info["is4k"], round(info["durationSec"])), ("vertical", True, 3))
        photo = self.server.json(f"/devices/GOOD/probe?path={HEIC}")
        self.assertEqual((photo["width"], photo["height"]), (4032, 3024))
        listed = self.server.json("/devices/GOOD/media?folder=DCIM/101APPLE")
        self.assertEqual(next(i for i in listed if i["relativePath"] == PORTRAIT)["height"], 3840)

    def pull(self, path, dest):
        response, body = self.server.request("POST", "/devices/GOOD/pull", body=json.dumps({"path": path, "dest": str(dest)}))
        return response.status, json.loads(body)

    def test_pull(self):
        folder = self.base / "ws/.mosaic/selected_media"
        code, result = self.pull(PORTRAIT, folder / "a.MOV")
        data = (self.phone / PORTRAIT).read_bytes()
        self.assertEqual((code, result["sha256"], result["sizeBytes"]), (200, hashlib.sha256(data).hexdigest(), len(data)))
        self.assertEqual((folder / "a.MOV").read_bytes(), data)
        (folder / "escape").symlink_to(self.base)
        for dest in (self.base / "elsewhere/a.MOV", self.base / "ws/selected_media/a.MOV", ".mosaic/selected_media/a.MOV", folder / "../a.MOV", folder / "escape/a.MOV"):
            self.assertEqual(self.pull(MOV, dest)[0], 400, dest)
        self.assertEqual(self.pull("DCIM/none.mov", folder / "b.mov")[0], 404)
        self.assertEqual(sorted(p.name for p in folder.iterdir()), ["a.MOV", "escape"])
        self.assertFalse((self.base / "a.MOV").exists())

    def test_parallel_requests(self):
        data = (self.phone / PORTRAIT).read_bytes()
        with ThreadPoolExecutor(12) as pool:
            bodies = list(pool.map(lambda _: self.server.request("GET", stream_path(PORTRAIT))[1], range(24)))
        self.assertTrue(all(body == data for body in bodies))


class ParentExit(unittest.TestCase):
    def test_helper_stops_when_its_parent_is_killed(self):
        # The parent starts the helper, reports its pid and hangs, like an app that is force quit.
        script = (
            "import subprocess, sys, time\n"
            "child = subprocess.Popen(sys.argv[1:], stdout=subprocess.PIPE)\n"
            "child.stdout.readline()\n"
            "print(child.pid, flush=True)\n"
            "time.sleep(60)\n"
        )
        with tempfile.TemporaryDirectory() as phone:
            parent = subprocess.Popen(
                [sys.executable, "-c", script, PYTHON, str(FAKE), "--serve", "--port", "0", "--token", "t"],
                stdout=subprocess.PIPE, env={**os.environ, "FAKE_ROOT": phone},
            )  # fmt: skip
            helper = int(parent.stdout.readline())
            os.kill(helper, 0)
            parent.kill()
            parent.wait()
            parent.stdout.close()
            deadline = time.monotonic() + 10
            while time.monotonic() < deadline:
                try:
                    os.kill(helper, 0)
                except ProcessLookupError:
                    return
                time.sleep(0.1)
            os.kill(helper, 9)
            self.fail("the helper outlived its parent")


class Reconnect(PhoneCase):
    def test_stream_survives_a_dropped_cable(self):
        server = Server(self.phone, FAKE_DROP_AT="3")
        try:
            response, body = server.request("GET", stream_path(PORTRAIT))
            self.assertEqual(response.status, 200)
            self.assertTrue(body == (self.phone / PORTRAIT).read_bytes())
            self.assertEqual(sum(op[0] == "0xd" for op in server.opcodes()), 2)
        finally:
            server.stop()


class BridgeCli(PhoneCase):
    device = "iphone:GOOD"

    def setUp(self):
        self.ws = Path(tempfile.mkdtemp(dir=self.base))
        self.data = self.ws / ".mosaic"

    def run_cli(self, *args, stdin=None, code=0, cwd=None, **env):
        result = subprocess.run(
            [sys.executable, str(BRIDGE), *map(str, args)], input=stdin, capture_output=True, text=True, cwd=cwd or self.ws,
            env={**os.environ, "MOSAIC_AFC_HELPER": str(FAKE), "FAKE_ROOT": str(self.phone), **env},
        )
        self.assertEqual(result.returncode, code, result.stdout + result.stderr)
        self.assertNotIn("Traceback", result.stderr)
        return json.loads(result.stdout)

    def clip(self, command, path, *rest, **kwargs):
        return self.run_cli(command, "--workspace", self.ws, "--device", self.device, "--path", path, *rest, **kwargs)

    def status(self):
        return json.loads((self.data / "status.json").read_text())

    def select(self, *paths, code=0, **extra):
        items = {i["relativePath"]: i for i in self.run_cli("list", "--device", self.device)}
        picks = [{**items[p], "durationSec": 3, "role": "Hook", "reason": "Good light", **extra} for p in paths]
        return self.run_cli("write-selection", "--workspace", self.ws, stdin=json.dumps({"items": picks}), code=code)

    def decide(self, **statuses):
        selection = json.loads((self.data / "selection.json").read_text())
        for item in selection["items"]:
            item["status"] = statuses.get(item["relativePath"].replace("/", "_").replace(".", "_"), item["status"])
        (self.data / "selection.json").write_text(json.dumps(selection))

    def test_browse(self):
        self.assertIn(self.device, [d["id"] for d in self.run_cli("devices")])
        root = self.run_cli("folders", "--device", self.device)[0]
        self.assertEqual((root["name"], root["itemCount"], root["totalBytes"]), ("DCIM", FILE_COUNT, folder_bytes(self.phone, "DCIM")))
        for kind, paths in {"audio": {SONG, MEMO}, "other": {PDF, README, AAE}}.items():
            self.assertEqual({i["relativePath"] for i in self.run_cli("list", "--device", self.device, "--kind", kind)}, paths)
        videos = self.run_cli("list", "--device", self.device, "--folder", "DCIM/101APPLE", "--kind", "video")
        self.assertEqual(len(videos), 2)
        info = self.run_cli("metadata", "--device", self.device, "--path", PORTRAIT)
        self.assertEqual((info["height"], info["orientation"]), (3840, "vertical"))
        self.assertEqual(self.run_cli("metadata", "--device", self.device, "--path", HEIC)["width"], 4032)
        song = self.run_cli("metadata", "--device", self.device, "--path", SONG)
        self.assertEqual((song["kind"], song["codec"], round(song["durationSec"]), "width" in song), ("audio", "mp3", 4, False))
        document = self.run_cli("metadata", "--device", self.device, "--path", PDF)
        self.assertEqual((document["kind"], document["mimeType"], document["sizeBytes"]), ("other", "application/pdf", 13))
        self.assertEqual(self.run_cli("metadata", "--device", self.device, "--path", "DCIM/102MIXED/Thumbs.db", code=1)["error"], "unsupported_type")
        self.assertIn(self.run_cli("list", "--device", "bogus", code=1)["error"], ("unknown_device", "disconnected"))
        self.assertEqual(self.run_cli("list", code=2)["error"], "usage")

    def luma(self, file):
        out = subprocess.run(["ffmpeg", "-v", "error", "-i", file, "-vf", "extractplanes=y,crop=1:1:100:100", "-f", "rawvideo", "-"], capture_output=True).stdout
        return out[0] * 219 / 255 / 10  # Full-range JPEG brightness back to seconds.

    def test_frames_audio_and_coverage(self):
        first = self.clip("extract-frames", MOV, "--start", 0, "--end", 10)
        self.assertEqual((first["frameCount"], first["percentScanned"], first["unscannedRanges"]), (5, 50, [[10, 20]]))
        self.assertEqual(self.status()["skippedSegments"], 1)
        second = self.clip("extract-frames", MOV, "--start", 10)
        self.assertEqual((second["percentScanned"], second["unscannedRanges"]), (100, []))
        dense = self.clip("extract-frames", MOV, "--fps", 2, "--start", 13, "--end", 17)
        self.assertEqual([f["timeSec"] for f in dense["frames"]], [13 + i / 2 for i in range(8)])
        for frame in first["frames"] + second["frames"] + dense["frames"]:
            self.assertAlmostEqual(self.luma(self.ws / frame["file"]), frame["timeSec"], delta=0.15, msg=frame)
        audio = self.clip("extract-audio", MOV)
        self.assertAlmostEqual(audio["durationSec"], 20, delta=0.2)
        probe = subprocess.run(["ffprobe", "-v", "error", "-show_entries", "stream=sample_rate,channels", "-of", "csv=p=0", audio["path"]], capture_output=True, text=True)
        self.assertEqual(probe.stdout.strip(), "16000,1")
        self.assertFalse(self.clip("extract-audio", PORTRAIT)["hasAudio"])
        entry = self.status()["coverage"][0]
        self.assertEqual((entry["percentScanned"], entry["audioWav"], entry["reinspectedRanges"]), (100, True, ["00:13-00:17"]))
        self.assertEqual(self.status()["skippedSegments"], 0)
        self.assertEqual([p.name for p in self.ws.iterdir()], [".mosaic"])
        self.assertEqual({p.name for p in self.data.iterdir()}, {"temp_cache", "status.json", "state.lock"})
        self.assertTrue(first["frames"][0]["file"].startswith(".mosaic/temp_cache/frames/IMG_0001/"))

    def test_audio_files_have_audio_but_no_frames(self):
        self.assertAlmostEqual(self.clip("extract-audio", SONG)["durationSec"], 4, delta=0.2)
        entry = self.status()["coverage"][0]
        self.assertEqual((entry["percentScanned"], entry["audioWav"], self.status()["skippedSegments"]), (100, True, 0))
        for command, path in (("extract-frames", SONG), ("extract-frames", PDF), ("extract-audio", PDF), ("extract-audio", HEIC)):
            self.assertEqual(self.clip(command, path, code=1)["error"], "unsupported_type")

    def test_same_name_clips_do_not_mix(self):
        dirs = [self.clip("extract-frames", path, "--fps", 1)["framesDir"] for path in (MOV, HEIC, PORTRAIT)]
        self.assertEqual(len(set(dirs)), 3)
        self.assertTrue(dirs[0].endswith("/.mosaic/temp_cache/frames/IMG_0001"))
        self.assertEqual([c["percentScanned"] for c in self.status()["coverage"]], [100, 100, 100])
        self.assertEqual(self.status()["coveragePercent"], 100)
        self.run_cli("set-status", "--workspace", self.ws, "--state", "analyzing", "--processed", 3, "--total", 6)
        self.assertEqual((self.status()["coveragePercent"], self.status()["skippedSegments"], self.status()["progressPercent"]), (50, 3, 50))

    def test_sparse_sampling_is_not_coverage(self):
        result = self.clip("extract-frames", MOV, "--fps", 0.1)
        self.assertEqual(result["percentScanned"], 0)
        self.assertIn("warning", result)

    def test_agent_cannot_approve_and_user_decisions_survive(self):
        result = self.select(MOV, PORTRAIT, SHORT, status="approved")
        self.assertEqual(result["byStatus"], {"ai_pick": 3})
        self.assertEqual(len(result["warnings"]), 3)
        self.assertEqual(self.run_cli("pull-approved", "--workspace", self.ws)["pulled"], [])
        self.decide(DCIM_100APPLE_IMG_0001_MOV="approved", DCIM_101APPLE_IMG_0001_MOV="removed_by_user")
        result = self.select(PORTRAIT)
        self.assertEqual(result["byStatus"], {"approved": 1, "removed_by_user": 1})

    def test_selection_validation(self):
        self.assertEqual(self.select(MOV, highlights=[{"startSec": 2, "endSec": 900}], code=1)["error"], "invalid_selection")
        self.assertEqual(self.select(MOV, reason="", code=1)["error"], "invalid_selection")
        self.assertFalse((self.data / "selection.json").exists())
        self.data.mkdir(exist_ok=True)
        (self.data / "selection.json").write_text("{broken")
        self.assertEqual(self.select(MOV, code=1)["error"], "corrupt_selection")
        self.assertEqual((self.data / "selection.json").read_text(), "{broken")

    def test_pull_approved(self):
        self.select(MOV, PORTRAIT, SHORT)
        self.decide(DCIM_100APPLE_IMG_0001_MOV="approved", DCIM_101APPLE_IMG_0001_MOV="added_by_user")
        result = self.run_cli("pull-approved", "--workspace", self.ws)
        self.assertEqual([Path(p["path"]).name for p in result["pulled"]], ["IMG_0001.MOV", "IMG_0001_2.MOV"])
        for source, copy in ((MOV, "IMG_0001.MOV"), (PORTRAIT, "IMG_0001_2.MOV")):
            self.assertEqual((self.data / "selected_media" / copy).read_bytes(), (self.phone / source).read_bytes())
        items = {i["relativePath"]: i for i in json.loads((self.data / "selection.json").read_text())["items"]}
        self.assertEqual(items[PORTRAIT]["pulledLocalPath"], ".mosaic/selected_media/IMG_0001_2.MOV")
        self.assertEqual(items[PORTRAIT]["sha256"], hashlib.sha256((self.phone / PORTRAIT).read_bytes()).hexdigest())
        self.assertNotIn("pulledLocalPath", items[SHORT])
        again = self.run_cli("pull-approved", "--workspace", self.ws)
        self.assertEqual((len(again["pulled"]), len(again["skipped"])), (0, 2))
        self.assertEqual(len(list((self.data / "selected_media").iterdir())), 2)

    def test_pull_approved_audio_and_other(self):
        paths = (SONG, PDF, README)
        self.assertEqual(self.select(*paths)["byStatus"], {"ai_pick": 3})
        selection = json.loads((self.data / "selection.json").read_text())
        self.assertEqual([i["kind"] for i in selection["items"]], ["audio", "other", "other"])
        self.decide(**{path.replace("/", "_").replace(".", "_"): "approved" for path in paths})
        result = self.run_cli("pull-approved", "--workspace", self.ws)
        self.assertEqual((len(result["pulled"]), result["failed"]), (3, []))
        for path in paths:
            self.assertEqual((self.data / "selected_media" / Path(path).name).read_bytes(), (self.phone / path).read_bytes())

    def test_clean_temp_and_storage(self):
        self.clip("extract-frames", MOV)
        outside = self.base / "keep.txt"
        outside.write_text("keep")
        (self.data / "temp_cache/link").symlink_to(outside)
        (self.data / "output").mkdir()
        (self.data / "output/reel.mp4").write_bytes(b"123")
        before = self.run_cli("storage", "--workspace", self.ws)
        self.assertGreater(before["tempCache"]["bytes"], 0)
        self.assertEqual(before["outputs"]["bytes"], 3)
        cleaned = self.run_cli("clean-temp", "--workspace", self.ws)
        self.assertGreater(cleaned["freedBytes"], 0)
        self.assertEqual(list((self.data / "temp_cache").iterdir()), [])
        self.assertTrue(outside.exists() and (self.data / "output/reel.mp4").exists())
        self.assertEqual(self.status()["tempCacheBytes"], 0)
        self.assertIsNotNone(self.status()["tempClearedAt"])

    def test_symlinked_buckets_are_refused(self):
        target = Path(tempfile.mkdtemp(dir=self.base))
        (target / "precious").write_text("x")
        self.data.mkdir(exist_ok=True)
        (self.data / "temp_cache").symlink_to(target)
        self.assertEqual(self.run_cli("clean-temp", "--workspace", self.ws, code=1)["error"], "invalid_workspace")
        self.clip("extract-frames", MOV, code=1)
        self.assertEqual([p.name for p in target.iterdir()], ["precious"])

    def test_symlinked_data_folder_is_refused(self):
        target, workspace = Path(tempfile.mkdtemp(dir=self.base)), Path(tempfile.mkdtemp(dir=self.base))
        (workspace / ".mosaic").symlink_to(target)
        for command in (["set-status", "--state", "idle"], ["clean-temp"]):
            self.assertEqual(self.run_cli(*command, "--workspace", workspace, code=1)["error"], "invalid_workspace")
        self.assertEqual(list(target.iterdir()), [])

    def test_workspace_is_found_from_inside_and_never_nested(self):
        self.run_cli("set-status", "--workspace", self.ws, "--state", "analyzing")
        self.data.joinpath("selection.json").write_text('{"items": []}')
        inside = self.ws / "notes/drafts"
        inside.mkdir(parents=True)
        for cwd in (inside, self.data):
            self.assertEqual(self.run_cli("storage", cwd=cwd)["workspacePath"], str(self.ws))
        nested = self.run_cli("set-status", "--workspace", self.data, "--state", "idle", code=1)
        self.assertEqual(nested["error"], "invalid_workspace")
        self.assertFalse((self.data / ".mosaic").exists())

    def test_concurrent_updates_are_not_lost(self):
        paths = [MOV, PORTRAIT, SHORT, HEIC, "DCIM/100APPLE/small.png"]
        with ThreadPoolExecutor(5) as pool:
            list(pool.map(lambda path: self.clip("extract-frames", path), paths))
        self.assertEqual({c["relativePath"] for c in self.status()["coverage"]}, set(paths))

    def test_local_folder_device(self):
        device = f"local:{self.phone}"
        self.assertEqual(len(self.run_cli("list", "--device", device)), FILE_COUNT)
        root = self.run_cli("folders", "--device", device)[0]
        self.assertEqual((root["name"], root["itemCount"], root["totalBytes"]), ("DCIM", FILE_COUNT, folder_bytes(self.phone, "DCIM")))
        mixed = next(c for c in root["children"] if c["name"] == "102MIXED")
        self.assertEqual((mixed["itemCount"], mixed["totalBytes"]), (4, folder_bytes(self.phone, "DCIM/102MIXED")))
        self.assertEqual(self.run_cli("metadata", "--device", device, "--path", MEMO)["durationSec"], 2)
        self.assertEqual(self.run_cli("metadata", "--device", device, "--path", MOV)["durationSec"], 20)

    def test_android_over_adb(self):
        adb = self.ws / "bin/adb"
        adb.parent.mkdir()
        adb.write_text(FAKE_ADB)
        adb.chmod(adb.stat().st_mode | stat.S_IXUSR)
        env = {"PATH": f"{adb.parent}:{os.environ['PATH']}", "FAKE_DEVICES": "", "ADB_LOG": str(self.ws / "adb.log")}
        devices = {d["id"]: d for d in self.run_cli("devices", **env)}
        self.assertEqual((devices["adb:PIXEL"]["status"], devices["adb:PIXEL"]["itemCount"]), ("ready", FILE_COUNT))
        self.assertEqual(devices["adb:PIXEL"]["totalBytes"], folder_bytes(self.phone, "DCIM"))
        self.assertEqual(self.run_cli("metadata", "--device", "adb:PIXEL", "--path", MEMO, **env)["durationSec"], 2)
        self.assertEqual(devices["adb:SHY"]["status"], "locked")
        info = self.run_cli("metadata", "--device", "adb:PIXEL", "--path", PORTRAIT, **env)
        self.assertEqual((info["height"], info["fps"]), (3840, 60.0))
        frames = self.run_cli("extract-frames", "--workspace", self.ws, "--device", "adb:PIXEL", "--path", MOV, "--start", 12, **env)
        self.assertEqual(frames["frameCount"], 4)
        for line in (self.ws / "adb.log").read_text().splitlines():
            self.assertRegex(line, r"^(devices -l|-s \w+ (shell (find|stat)|exec-out dd if=) ?)")


class MosaicAppMode(BridgeCli):
    """The same behaviours through the running app's HTTP contract (ARCHITECTURE.md section 5)."""

    def setUp(self):
        super().setUp()
        root, seen = self.phone, []
        helper = Server(root)
        self.addCleanup(helper.stop)

        class App(BaseHTTPRequestHandler):
            def log_message(self, *_):
                pass

            def do_GET(self):
                url = urlsplit(self.path)
                parts = [unquote(p) for p in url.path.split("/")[1:]]
                seen.append(url.path)
                headers = {"Range": self.headers["Range"]} if self.headers["Range"] else {}
                if self.headers.get("Authorization") != "Bearer app" and "token=app" not in url.query:
                    return self.reply(401, {}, b'{"error":"unauthorized"}')
                if parts == ["health"]:
                    return self.reply(200, {}, b'{"ok":true}')
                target = "/devices"
                if parts[:2] == ["api", "devices"] and len(parts) > 2:
                    target = f"/devices/{parts[2]}/{parts[3]}?{url.query}"
                elif parts[0] == "media":
                    target = stream_path("/".join(parts[2:]), parts[1])
                response, body = helper.request("GET", target, headers)
                keep = {k: response.headers[k] for k in ("Content-Range", "Accept-Ranges", "Content-Type") if k in response.headers}
                self.reply(response.status, keep, body)

            def reply(self, code, headers, body):
                try:
                    self.send_response(code)
                    for name, value in {**headers, "Content-Length": str(len(body))}.items():
                        self.send_header(name, value)
                    self.end_headers()
                    self.wfile.write(body)
                except OSError:
                    pass

        app = ThreadingHTTPServer(("127.0.0.1", 0), App)
        threading.Thread(target=app.serve_forever, daemon=True).start()
        self.addCleanup(app.server_close)
        self.addCleanup(app.shutdown)
        self.seen, self.port = seen, app.server_address[1]
        info = {"baseUrl": f"http://127.0.0.1:{self.port}", "token": "app", "port": self.port}
        self.data.mkdir()
        (self.data / "bridge.json").write_text(json.dumps(info))

    def tearDown(self):
        (self.data / "bridge.json").unlink(missing_ok=True)

    def test_discovery(self):
        self.run_cli("devices")
        self.assertIn("/api/devices", self.seen)

    def test_explicit_url(self):
        self.run_cli("devices", "--url", f"http://127.0.0.1:{self.port}?token=app")
        self.assertEqual(self.run_cli("devices", "--url", "http://127.0.0.1:9", code=1)["error"], "bridge_unreachable")
        self.assertEqual(self.run_cli("devices", "--url", "http://evil.example", code=1)["error"], "invalid_bridge_url")

    def test_stale_bridge_file_falls_back(self):
        (self.data / "bridge.json").write_text('{"baseUrl":"http://127.0.0.1:9","token":"x"}')
        self.assertEqual(self.run_cli("devices")[0]["id"], "iphone:GOOD")

    def test_frames_audio_and_coverage(self):
        self.assertEqual(self.clip("extract-frames", MOV)["percentScanned"], 100)
        self.assertTrue(any(path.startswith("/media/") for path in self.seen))

    test_local_folder_device = test_android_over_adb = None  # Direct mode only.


FAKE_ADB = r"""#!/usr/bin/env python3
import os, subprocess, sys
args, root = sys.argv[1:], os.environ["FAKE_ROOT"]
with open(os.environ["ADB_LOG"], "a") as log:
    log.write(" ".join(args) + "\n")
if args[0] == "devices":
    sys.exit(print("List of devices attached\nPIXEL device usb:1 model:Pixel_9\nSHY unauthorized usb:2\n"))
command = args[3].replace("/sdcard", root).replace("stat -c '%s|%Y|%n'", "stat -f '%z|%m|%N'").replace("stat -c %s", "stat -f %z")
if args[2] == "exec-out":
    os.execvp("sh", ["sh", "-c", command])
sys.stdout.write(subprocess.run(command, shell=True, capture_output=True, text=True).stdout.replace(root, "/sdcard"))
"""

if __name__ == "__main__":
    unittest.main()
