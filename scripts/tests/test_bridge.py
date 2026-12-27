#!/usr/bin/env python3
"""End-to-end tests for iphone_afc_helper.py and media-bridge. Run: python3 scripts/tests/test_bridge.py

Needs macOS or Linux, ffmpeg and the pymobiledevice3 tool environment; no phone. See fake_iphone.py. On Linux the HEIC
checks also need ImageMagick or libheif, and are left out without them. Name classes to run them side by side:
python3 scripts/tests/test_bridge.py HelperServer
"""

import ast
import hashlib
import http.client
import importlib.util
import json
import os
import re
import shutil
import signal
import site
import stat
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from concurrent.futures import ThreadPoolExecutor
from functools import cache
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from importlib.machinery import SourceFileLoader
from pathlib import Path
from unittest import mock
from urllib.parse import quote, unquote, urlsplit

SCRIPTS = Path(__file__).resolve().parent.parent
HELPER = SCRIPTS / "iphone_afc_helper.py"
FAKE = SCRIPTS / "tests" / "fake_iphone.py"
BRIDGE = SCRIPTS / "media-bridge"
UV_TOOLS = os.environ.get("UV_TOOL_DIR") or os.path.expanduser("~/.local/share/uv/tools")
PYTHON = f"{UV_TOOLS}/pymobiledevice3/bin/python"
MACOS = sys.platform == "darwin"
MOV, HEIC = "DCIM/100APPLE/IMG_0001.MOV", "DCIM/100APPLE/IMG_0001.HEIC"
PORTRAIT, SHORT = "DCIM/101APPLE/IMG_0001.MOV", "DCIM/101APPLE/IMG_0003.MP4"
AAE, SONG, MEMO = "DCIM/100APPLE/IMG_0001.AAE", "DCIM/102MIXED/song.mp3", "DCIM/102MIXED/Memos/memo.wav"
PDF, README = "DCIM/102MIXED/notes.pdf", "DCIM/102MIXED/README"
FILE_COUNT = 10
READ_OPCODES = {"0x3", "0xa", "0xd", "0x14", "0x27"}  # READ_DIR, GET_FILE_INFO, FILE_OPEN, FILE_CLOSE, pread


def ffmpeg(*args):
    subprocess.run(["ffmpeg", "-v", "error", "-y", *map(str, args)], check=True)


def load_bridge():
    """media-bridge as a module, to try the rules of systems other than this one."""
    loader = SourceFileLoader("media_bridge", str(BRIDGE))
    module = importlib.util.module_from_spec(importlib.util.spec_from_loader("media_bridge", loader))
    with mock.patch.object(sys, "dont_write_bytecode", True):
        loader.exec_module(module)
    return module


bridge = load_bridge()


def tree_state(root):
    return {str(p): (p.stat().st_size, p.stat().st_mtime_ns) for p in sorted(Path(root).rglob("*"))}


def folder_bytes(root, folder, junk=(".hidden.JPG", "IMG_0001.THM", ".DS_Store", "Thumbs.db")):
    return sum(p.stat().st_size for p in (Path(root) / folder).rglob("*") if p.is_file() and p.name not in junk)


@cache
def hevc_encoder():
    """(options, codec) of the best encoder that works here. A listed hardware encoder may lack the hardware."""
    choices = (
        (["-c:v", "hevc_videotoolbox", "-tag:v", "hvc1"], "hevc"),
        (["-c:v", "libx265", "-preset", "ultrafast", "-x265-params", "log-level=error", "-tag:v", "hvc1"], "hevc"),
        (["-c:v", "libx264", "-preset", "ultrafast"], "h264"),
    )
    for options, codec in choices:
        test = ["ffmpeg", "-v", "error", "-f", "lavfi", "-i", "testsrc2=s=640x360:d=0.1", *options, "-f", "null", "-"]
        if subprocess.run(test, capture_output=True).returncode == 0:
            return options, codec
    raise unittest.SkipTest("ffmpeg has no H.264 or HEVC encoder")


def make_heic(source, target):
    """Whether this computer can write the photo and read it back."""
    commands = (["sips", "-s", "format", "heic", source, "--out", target], ["heif-enc", source, "-o", target], ["magick", source, target])
    for command in commands:
        if shutil.which(command[0]) and subprocess.run(list(map(str, command)), capture_output=True).returncode == 0:
            break
    readable = bridge.photo_size(str(target), "heic") is not None
    if not readable:
        target.write_bytes(b"no HEIC encoder")
    return readable


@cache
def phone_template():
    """The simulated phone, encoded once per run. Each test class gets its own copy."""
    scratch = tempfile.TemporaryDirectory()
    unittest.addModuleCleanup(scratch.cleanup)
    root = Path(scratch.name) / "phone"
    root.mkdir()
    return root, encode_phone(root)


def make_phone(root):
    global HEIC_WORKS
    template, HEIC_WORKS = phone_template()
    shutil.copytree(template, root)


HEIC_WORKS = False


def encode_phone(root):
    a, b = root / "DCIM/100APPLE", root / "DCIM/101APPLE"
    a.mkdir(parents=True)
    b.mkdir()
    # Brightness encodes time (10 levels per second), so frame timestamps can be checked exactly.
    ffmpeg("-f", "lavfi", "-i", "color=black:s=320x180:r=30:d=20,format=yuv420p,geq=lum='16+10*T':cb=128:cr=128",
           "-f", "lavfi", "-i", "sine=d=20", "-c:v", "libx264", "-qp", "1", "-c:a", "aac", a / "IMG_0001.MOV")
    ffmpeg("-f", "lavfi", "-i", "testsrc2=s=4032x3024", "-frames:v", "1", root / "x.jpg")
    heic_works = make_heic(root / "x.jpg", a / "IMG_0001.HEIC")
    (root / "x.jpg").unlink()
    ffmpeg("-f", "lavfi", "-i", "testsrc2=s=300x200", "-frames:v", "1", a / "small.png")
    for sidecar in ("IMG_0001.AAE", "IMG_0001.THM", ".hidden.JPG"):
        (a / sidecar).write_bytes(b"x")
    ffmpeg("-f", "lavfi", "-i", "testsrc2=s=3840x2160:r=60:d=3", *hevc_encoder()[0], "-b:v", "60M", root / "t.mov")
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
    return heic_works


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
        self.assertEqual(devices["iphone:GOOD"]["protocol"], "AFC + ImageCaptureCore" if MACOS else "AFC (USB)")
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
            command = ["ffprobe", "-v", "error", "-show_entries", "stream=width,height", "-of", "csv=p=0", file.name]
            out = subprocess.run(command, capture_output=True, text=True).stdout
        return tuple(map(int, out.strip().split(",")))

    def test_thumbnails(self):
        leftovers = set(Path(tempfile.gettempdir()).glob("mosaic-*-*/in.*"))
        for path, expected in ((HEIC, (480, 360)), ("DCIM/100APPLE/small.png", (300, 200)), (MOV, (480, 270)), (PORTRAIT, (480, 854)), (SHORT, (480, 270))):
            if path == HEIC and not HEIC_WORKS:
                continue
            started = time.monotonic()
            response, body = self.server.request("GET", f"/devices/GOOD/thumb?path={path}")
            self.assertEqual((response.status, response.headers["Content-Type"]), (200, "image/jpeg"), body[:200])
            self.assertEqual(self.jpeg_size(body), expected, path)
            print(f"  thumb {path}: {(time.monotonic() - started) * 1000:.0f} ms", file=sys.stderr)
        self.assertEqual(set(Path(tempfile.gettempdir()).glob("mosaic-*-*/in.*")), leftovers)

    def test_probe(self):
        info = self.server.json(f"/devices/GOOD/probe?path={PORTRAIT}")
        self.assertEqual((info["width"], info["height"], info["fps"], info["codec"]), (2160, 3840, 60.0, hevc_encoder()[1]))
        self.assertEqual((info["orientation"], info["is4k"], round(info["durationSec"])), ("vertical", True, 3))
        photo = self.server.json("/devices/GOOD/probe?path=DCIM/100APPLE/small.png")
        self.assertEqual((photo["width"], photo["height"], photo["orientation"]), (300, 200, "horizontal"))
        if HEIC_WORKS:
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
    settings_source = None  # MosaicAppMode asks the app.

    def setUp(self):
        self.ws = Path(tempfile.mkdtemp(dir=self.base))
        self.data = self.ws / ".mosaic"
        self.home = Path(tempfile.mkdtemp(prefix="home-", dir=self.base))  # Keeps the real Mosaic settings out of reach.

    def config_dir(self):
        folder = self.home / ("Library/Application Support" if MACOS else ".config") / "com.mosaic.desktop"
        folder.mkdir(parents=True, exist_ok=True)
        return folder

    def run_cli(self, *args, stdin=None, code=0, cwd=None, **env):
        environment = {key: value for key, value in os.environ.items() if key not in ("XDG_CONFIG_HOME", "MOSAIC_WORKSPACE")}
        environment.update(HOME=str(self.home), UV_TOOL_DIR=UV_TOOLS, PYTHONUSERBASE=site.getuserbase())
        result = subprocess.run(
            [sys.executable, str(BRIDGE), *map(str, args)], input=stdin, capture_output=True, text=True, cwd=cwd or self.ws,
            env={**environment, "MOSAIC_AFC_HELPER": str(FAKE), "FAKE_ROOT": str(self.phone), **env},
        )
        self.stderr = result.stderr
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

    def auto_approve(self, value):
        return self.run_cli("settings", "--workspace", self.ws, "--auto-approve", value)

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
        for item in [*videos, info]:
            self.assertNotIn("thumbUrl", item)
            self.assertNotIn("streamUrl", item)
            self.assertNotIn("token=", json.dumps(item))
        if HEIC_WORKS:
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
        if not HEIC_WORKS:
            self.skipTest("nothing here can write a HEIC")
        dirs = [self.clip("extract-frames", path, "--fps", 1)["framesDir"] for path in (MOV, "DCIM/100APPLE/IMG_0001.HEIC", PORTRAIT)]
        self.assertEqual(len(set(dirs)), 3)
        self.assertTrue(dirs[0].endswith("/.mosaic/temp_cache/frames/IMG_0001"))
        self.assertEqual([c["percentScanned"] for c in self.status()["coverage"]], [100, 100, 100])
        self.assertEqual(self.status()["coveragePercent"], 100)
        self.run_cli("set-status", "--workspace", self.ws, "--state", "analyzing", "--processed", 3, "--total", 6)
        self.assertEqual((self.status()["coveragePercent"], self.status()["skippedSegments"], self.status()["progressPercent"]), (50, 3, 50))

    def test_new_scan_does_not_inherit_coverage_or_clear_picks(self):
        self.clip("extract-frames", SHORT)
        self.select(SHORT)
        before = (self.data / "selection.json").read_bytes()
        self.assertEqual(self.status()["coveragePercent"], 100)
        cmd = ["set-status", "--workspace", self.ws, "--state", "analyzing", "--total", 2]
        self.assertEqual(self.run_cli(*cmd)["coveragePercent"], 50)
        self.assertEqual(self.run_cli(*cmd, "--new-scan", "--processed", 1, code=1)["error"], "invalid_progress")
        self.assertEqual(len(self.status()["coverage"]), 1)
        status = self.run_cli(*cmd, "--new-scan")
        self.assertEqual((status["coverage"], status["coveragePercent"], status["skippedSegments"]), ([], 0, 2))
        self.assertEqual((self.data / "selection.json").read_bytes(), before)

    def test_sparse_sampling_is_not_coverage(self):
        result = self.clip("extract-frames", MOV, "--fps", 0.1)
        self.assertEqual(result["percentScanned"], 0)
        self.assertIn("warning", result)

    def test_agent_cannot_approve_and_user_decisions_survive(self):
        self.auto_approve("off")
        result = self.select(MOV, PORTRAIT, SHORT, status="approved")
        self.assertEqual((result["byStatus"], result["autoApproved"]), ({"ai_pick": 3}, False))
        self.assertEqual(len(result["warnings"]), 3)
        self.assertEqual(self.run_cli("pull-approved", "--workspace", self.ws)["pulled"], [])
        self.decide(DCIM_100APPLE_IMG_0001_MOV="approved", DCIM_101APPLE_IMG_0001_MOV="removed_by_user")
        result = self.select(PORTRAIT)
        self.assertEqual(result["byStatus"], {"approved": 1, "removed_by_user": 1})

    def test_auto_approval_never_brings_back_a_removed_pick(self):
        result = self.select(MOV, PORTRAIT, SHORT, status="approved")
        self.assertEqual((result["autoApproved"], result["byStatus"], result["warnings"]), (True, {"approved": 3}, []))
        self.decide(DCIM_101APPLE_IMG_0001_MOV="removed_by_user", DCIM_101APPLE_IMG_0003_MP4="added_by_user")
        result = self.select(MOV, PORTRAIT, SHORT, HEIC)
        self.assertEqual(result["byStatus"], {"approved": 2, "removed_by_user": 1, "added_by_user": 1})
        self.assertIn("stays removed", result["warnings"][0])
        result = self.select(HEIC, status="removed_by_user")
        self.assertEqual(result["byStatus"], {"approved": 2, "removed_by_user": 1, "added_by_user": 1})
        self.assertEqual(len(result["warnings"]), 1)
        pulled = self.run_cli("pull-approved", "--workspace", self.ws)["pulled"]
        self.assertNotIn(hashlib.sha256((self.phone / PORTRAIT).read_bytes()).hexdigest(), {item["sha256"] for item in pulled})
        self.assertEqual(len(pulled), 3)

    def test_turning_auto_approval_on_approves_pending_proposals_only_when_proposed_again(self):
        self.auto_approve("off")
        self.assertEqual(self.select(MOV, SHORT)["byStatus"], {"ai_pick": 2})
        self.auto_approve("on")
        self.assertEqual({i["status"] for i in json.loads((self.data / "selection.json").read_text())["items"]}, {"ai_pick"})
        self.assertEqual(self.select(MOV, SHORT)["byStatus"], {"approved": 2})

    def test_settings(self):
        settings = lambda: self.run_cli("settings", "--workspace", self.ws)
        path = self.data / "settings.json"
        first = settings()
        self.assertEqual((first["ok"], first["autoApprove"], first["os"]), (True, True, bridge.os_id()))
        self.assertEqual((first["workspace"], first["settingsPath"]), (str(self.ws), str(path)))
        self.assertEqual(first["source"], self.settings_source or "default")
        self.assertFalse(path.exists(), "reading the setting writes nothing")
        for word, value in (("off", False), ("on", True), ("FALSE", False), ("true", True)):
            expected = {"ok": True, "autoApprove": value, "workspace": str(self.ws), "updatedVia": self.settings_source or "file"}
            self.assertEqual(self.auto_approve(word), expected)
            stored = json.loads(path.read_text())
            self.assertEqual((stored["version"], stored["autoApprove"]), (1, value))
            self.assertRegex(stored["updatedAt"], r"^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ$")
            self.assertEqual((settings()["autoApprove"], settings()["source"]), (value, self.settings_source or "workspace"))
        self.assertEqual(self.run_cli("settings", "--auto-approve", "maybe", code=2)["error"], "usage")

    def test_new_proposal_keeps_a_pending_pick_with_a_user_note(self):
        self.auto_approve("off")
        self.select(MOV, SHORT)
        path = self.data / "selection.json"
        fixture = json.loads(path.read_text())
        fixture["items"][0]["userNote"] = "Keep the natural sound"
        path.write_text(json.dumps(fixture))
        result = self.select(PORTRAIT)
        self.assertEqual(result["byStatus"], {"ai_pick": 2})
        items = json.loads(path.read_text())["items"]
        self.assertEqual([item["relativePath"] for item in items], [PORTRAIT, MOV])
        self.assertEqual(items[1]["userNote"], "Keep the natural sound")

    def test_selection_validation(self):
        self.assertEqual(self.select(MOV, SHORT, mediaId="duplicate", code=1)["error"], "invalid_selection")
        self.assertEqual(self.select(MOV, highlights=[{"startSec": 2, "endSec": 900}], code=1)["error"], "invalid_selection")
        self.assertEqual(self.select(MOV, reason="", code=1)["error"], "invalid_selection")
        self.assertFalse((self.data / "selection.json").exists())
        self.data.mkdir(exist_ok=True)
        (self.data / "selection.json").write_text("{broken")
        self.assertEqual(self.select(MOV, code=1)["error"], "corrupt_selection")
        self.assertEqual((self.data / "selection.json").read_text(), "{broken")

    def test_pull_approved(self):
        self.auto_approve("off")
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
        self.auto_approve("off")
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
        paths = [MOV, PORTRAIT, SHORT, "DCIM/100APPLE/small.png", *([HEIC] if HEIC_WORKS else [])]
        with ThreadPoolExecutor(5) as pool:
            list(pool.map(lambda path: self.clip("extract-frames", path), paths))
        self.assertEqual({c["relativePath"] for c in self.status()["coverage"]}, set(paths))

    def test_workspaces_on_devices_are_refused(self):
        places = [self.base / "DCIM/ws", self.base / "dcim"]
        for place in places:
            place.mkdir(parents=True, exist_ok=True)
        for place in [*places, "/Volumes/CARD/ws" if MACOS else "/media/me/CARD/ws"]:
            for command in (["settings", "--auto-approve", "off"], ["clean-temp"], ["headless", "start"]):
                self.assertEqual(self.run_cli(*command, "--workspace", place, code=1)["error"], "invalid_workspace", place)
        self.assertEqual(list(self.base.glob("[dD][cC][iI][mM]/**/.mosaic")), [])

    def test_local_folder_device(self):
        samples = self.ws / "samples"
        samples.mkdir()
        (samples / "source.ts").write_text("export const clip = '🎥';\n")
        (samples / "video.TS").write_bytes(b"\x47\x40\x00\x10\xff")
        items = self.run_cli("list", "--device", f"local:{samples}")
        self.assertEqual({i["filename"]: i["kind"] for i in items}, {"source.ts": "other", "video.TS": "video"})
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

    settings_source = "bridge"

    def setUp(self):
        super().setUp()
        root, seen, workspace = self.phone, [], str(self.ws)
        settings = {"theme": "dark-pure", "autoApprove": True}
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
                if parts == ["health"]:
                    return self.reply(200, {}, json.dumps({"ok": True, "workspace": workspace, "bridgePort": app.server_address[1]}).encode())
                if self.headers.get("Authorization") != "Bearer app" and "token=app" not in url.query:
                    return self.reply(401, {}, b'{"error":"unauthorized"}')
                if parts == ["api", "settings"]:
                    return self.reply(200, {}, json.dumps(settings).encode())
                target = "/devices"
                if parts[:2] == ["api", "devices"] and len(parts) > 2:
                    target = f"/devices/{parts[2]}/{parts[3]}?{url.query}"
                elif parts[0] == "media":
                    target = stream_path("/".join(parts[2:]), parts[1])
                response, body = helper.request("GET", target, headers)
                keep = {k: response.headers[k] for k in ("Content-Range", "Accept-Ranges", "Content-Type") if k in response.headers}
                self.reply(response.status, keep, body)

            def do_POST(self):
                changes = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                if self.path != "/api/settings" or self.headers.get("Authorization") != "Bearer app":
                    return self.reply(401, {}, b'{"error":"unauthorized"}')
                settings.update(changes)
                self.reply(200, {}, json.dumps(settings).encode())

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

    def test_an_app_with_another_workspace_keeps_its_own_setting(self):
        other = Path(tempfile.mkdtemp(dir=self.base))
        (other / ".mosaic").mkdir()
        shutil.copy(self.data / "bridge.json", other / ".mosaic/bridge.json")
        result = self.run_cli("settings", "--workspace", other, "--auto-approve", "off")
        self.assertEqual(result["updatedVia"], "file")
        self.assertTrue(self.run_cli("settings", "--workspace", self.ws)["autoApprove"])
        self.assertFalse(self.run_cli("settings", "--workspace", other)["autoApprove"])

    # Direct mode only.
    test_local_folder_device = test_android_over_adb = test_workspaces_on_devices_are_refused = None


class Tools(BridgeCli):
    """Settings files, tool checks and headless mode. Nothing here needs a phone."""

    @classmethod
    def setUpClass(cls):
        cls.scratch = tempfile.TemporaryDirectory()
        cls.base = Path(cls.scratch.name).resolve()
        cls.phone = cls.base / "phone"
        cls.phone.mkdir()

    @classmethod
    def tearDownClass(cls):
        cls.scratch.cleanup()

    def headless(self, action, code=0, **env):
        result = self.run_cli("headless", action, "--workspace", self.ws, code=code, **env)
        self.assertNotIn("sekret", json.dumps(result) + self.stderr)
        return result

    def fake_app(self, name="mosaic-headless"):
        program = self.base / f"{self.id()}-{name}" / name
        program.parent.mkdir()
        program.write_text(f"#!{sys.executable}\n{FAKE_APP}")
        program.chmod(0o755)
        self.addCleanup(self.kill_leftovers)
        return {"MOSAIC_HEADLESS_BIN": str(program), "FAKE_CONFIG": str(self.config_dir())}

    def kill_leftovers(self):
        try:
            os.kill(json.loads((self.config_dir() / "instance.json").read_text())["pid"], signal.SIGKILL)
        except (OSError, ValueError):
            pass

    def test_global_config_follows_while_no_app_runs(self):
        config = self.config_dir() / "config.json"
        self.auto_approve("off")
        self.assertFalse(config.exists(), "only the app creates its config")
        before = {"settings": {"theme": "light-paper", "autoApprove": True}, "recentWorkspaces": [{"name": "é"}]}
        config.write_text(json.dumps(before))
        self.auto_approve("off")
        self.assertEqual(json.loads(config.read_text()), {**before, "settings": {"theme": "light-paper", "autoApprove": False}})
        self.assertEqual(config.stat().st_mode & 0o777, 0o600)
        config.write_text("{broken")
        self.assertTrue(self.auto_approve("on")["ok"])
        self.assertEqual(config.read_text(), "{broken")

    def test_damaged_settings_never_approve(self):
        self.data.mkdir()
        path = self.data / "settings.json"
        path.write_text("{broken")
        self.assertFalse(self.run_cli("settings", "--workspace", self.ws)["autoApprove"])
        self.auto_approve("on")
        self.assertTrue(self.run_cli("settings", "--workspace", self.ws)["autoApprove"])
        path.write_text(json.dumps({**json.loads(path.read_text()), "extra": 7}))
        self.auto_approve("off")
        self.assertEqual(json.loads(path.read_text())["extra"], 7)

    def test_check_tools(self):
        report = self.run_cli("check-tools")
        self.assertEqual({key: type(value) for key, value in self.run_cli("doctor").items()}, {k: type(v) for k, v in report.items()})
        self.assertEqual((report["ok"], report["os"], report["requiredReady"], report["missingRequired"]), (True, "macos" if MACOS else "linux", True, []))
        self.assertTrue(report["arch"])
        tools = {tool["id"]: tool for tool in report["tools"]}
        self.assertEqual({t for t, tool in tools.items() if tool["required"]}, {"ffmpeg", "ffprobe", "python3"})
        self.assertLessEqual({"uv", "pymobiledevice3", "adb", "mtp-detect", "imagemagick", "whisper", "sox", "yt-dlp", "exiftool", "pillow", "pillow_heif"}, set(tools))
        self.assertEqual(("sips" in tools, "mosaic-iccore" in tools, "usbmuxd" in tools), (MACOS, MACOS, not MACOS))
        for tool in tools.values():
            self.assertIn(tool["category"], ("core", "deviceBridge", "editing"))
            self.assertEqual(tool["installed"], bool(tool["path"]), tool)
            # Homebrew on Linux has no usbmuxd. Such a gap is reported, not hidden.
            self.assertTrue(tool["installed"] or tool["installCommand"] or tool["id"] in " ".join(report["warnings"]), tool)
        self.assertEqual({t for t, tool in tools.items() if not tool["installed"]}, set(report["missingOptional"]))
        self.assertRegex(tools["ffmpeg"]["version"], r"^\d")
        capabilities = report["ffmpegCapabilities"]
        self.assertLessEqual({"drawtext", "subtitles", "ass", "tonemap", "zscale", "loudnorm", "silencedetect", "ebur128"}, set(capabilities))
        self.assertTrue(capabilities["loudnorm"] and isinstance(capabilities["hwEncoders"], list))
        self.assertEqual(set(report["installCommands"]), {"required", "recommendedEditing", "deviceBridges"})

    def test_missing_ffmpeg_comes_with_this_systems_command(self):
        with mock.patch.object(bridge, "which", lambda name: None), mock.patch.object(bridge.os, "geteuid", lambda: 501):
            for system, expected in (("macos", "brew install ffmpeg"), ("windows", "winget install -e --id Gyan.FFmpeg")):
                with mock.patch.object(bridge, "os_id", lambda system=system: system):
                    with self.assertRaisesRegex(bridge.BridgeError, expected):
                        bridge.find_tool("ffmpeg")

    def test_headless_when_stopped(self):
        nothing = {"ok": True, "running": False, "mode": None, "pid": None, "baseUrl": None, "workspace": None, "os": bridge.os_id()}
        self.assertEqual(self.headless("status"), nothing)
        # Left over from a crash: nothing answers there, and pid 1 must not be touched.
        info = {"pid": 1, "mode": "headless", "baseUrl": "http://127.0.0.1:9", "port": 9, "token": "sekret"}
        (self.config_dir() / "instance.json").write_text(json.dumps(info))
        self.assertEqual(self.headless("status"), nothing)
        self.assertEqual((self.headless("stop")["ok"], self.headless("stop")["stopped"]), (True, False))
        self.assertEqual(self.headless("start", code=1, MOSAIC_HEADLESS_BIN="/nowhere/mosaic")["error"], "headless_missing")

    def test_headless_start_and_stop(self):
        env = self.fake_app()
        started = self.headless("start", **env)
        self.assertEqual(set(started), {"ok", "mode", "pid", "baseUrl", "workspace"})
        self.assertEqual((started["mode"], started["workspace"]), ("headless", str(self.ws)))
        status = self.headless("status")
        self.assertEqual({**started, "running": True, "os": bridge.os_id()}, status)
        again = self.headless("start", code=1, **env)
        self.assertEqual((again["error"], again["mode"], again["pid"]), ("already_running", "headless", started["pid"]))
        self.assertIn(f"headless mode (PID {started['pid']})", again["message"])
        self.assertEqual(self.headless("stop"), {"ok": True, "stopped": True, "pid": started["pid"]})
        self.assertFalse(bridge.pid_alive(started["pid"]))
        self.assertFalse(self.headless("status")["running"])

    def test_headless_stop_ends_a_hung_process(self):
        started = self.headless("start", **self.fake_app(), FAKE_STUBBORN="1")
        self.assertTrue(self.headless("stop")["stopped"])
        self.assertFalse(bridge.pid_alive(started["pid"]))

    def test_headless_never_touches_the_desktop_app(self):
        env = self.fake_app()
        self.assertTrue(self.headless("start", **env)["ok"])
        path = self.config_dir() / "instance.json"
        path.write_text(json.dumps({**json.loads(path.read_text()), "mode": "desktop"}))
        status = self.headless("status")
        self.assertEqual((status["running"], status["mode"]), (True, "desktop"))
        self.assertEqual(self.headless("start", code=1, **env)["error"], "already_running")
        self.assertEqual(self.headless("stop", code=1)["error"], "desktop_mode")
        self.assertTrue(bridge.pid_alive(status["pid"]))

    def test_headless_start_failures(self):
        env = self.fake_app()
        refused = self.headless("start", code=1, **env, FAKE_REFUSE="1")
        self.assertEqual((refused["error"], refused["message"]), ("workspace_unavailable", "No."))
        self.assertEqual(self.headless("start", code=1, **env, FAKE_CRASH="1")["error"], "headless_failed")
        self.assertFalse(self.headless("status")["running"])


# Everything that needs the phone runs in BridgeCli.
for name in dir(BridgeCli):
    if name.startswith("test_") and name not in vars(Tools):
        setattr(Tools, name, None)


class OtherSystems(unittest.TestCase):
    """Rules for Linux and Windows, tried on any system."""

    # The mounts and the expected drives are those of the test in src-tauri/src/devices/drives.rs.
    MOUNTS = r"""/dev/nvme0n1p2 / ext4 rw 0 0
proc /proc proc rw 0 0
/dev/nvme0n1p1 /boot/efi vfat rw 0 0
/dev/nvme0n1p3 /home ext4 rw 0 0
/dev/loop3 /snap/core/1 squashfs ro 0 0
/dev/loop9 /media/me/image ext4 ro 0 0
tmpfs /run/user/1000 tmpfs rw 0 0
tmpfs /mnt/wslg tmpfs rw 0 0
C:\134 /mnt/c 9p rw 0 0
cgroup2 /mnt/cgroup cgroup2 rw 0 0
/dev/sda1 /media/me/SAN\040DISK exfat rw 0 0
/dev/sda1 /var/lib/mirror exfat rw 0 0
/dev/sdb1 /run/media/me/CARD vfat rw 0 0
/dev/sdc1 /mnt/CARD vfat rw 0 0
/dev/dm-0 /srv/backup ext4 rw 0 0
/dev/mmcblk0p1 /opt/camera vfat rw 0 0
/dev/nvme0n1p4 /data ext4 rw 0 0
nas:/photos /mnt/nas nfs rw 0 0
"""

    def patch(self, target=bridge, **values):
        for name, value in values.items():
            patcher = mock.patch.object(target, name, value)
            patcher.start()
            self.addCleanup(patcher.stop)

    def linux(self, mounts):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        root = Path(scratch.name).resolve()
        (root / "class").mkdir()

        def disk(bus, name, partitions=()):
            folder = root / "devices" / bus / "block" / name
            (folder / "slaves").mkdir(parents=True)
            (folder / "removable").write_text("0\n")
            (root / "class" / name).symlink_to(folder)
            for partition in partitions:
                (folder / partition).mkdir()
                (folder / partition / "partition").write_text("1\n")
                (root / "class" / partition).symlink_to(folder / partition)
            return folder

        disk("pci0/nvme", "nvme0n1", ["nvme0n1p1", "nvme0n1p2", "nvme0n1p3", "nvme0n1p4"])
        for bus, name in (("usb1/1-1", "sda"), ("usb1/1-2", "sdb"), ("usb2/2-1", "sdc"), ("usb2/2-2", "sdd")):
            disk(f"pci0/{bus}", name, [f"{name}1"])
        card = disk("pci0/mmc", "mmcblk0", ["mmcblk0p1"])
        (card / "device").mkdir()
        (card / "device/type").write_text("SD\n")
        (disk("virtual", "dm-0") / "slaves/sdd1").mkdir()
        real = os.path.isdir
        self.patch(os_id=lambda: "linux", SYSFS_BLOCK=str(root / "class"), read_mounts=lambda: bridge.parse_mounts(mounts), lsblk_removable=set)
        self.patch(os.path, isdir=lambda path: real(path) if str(path).startswith(str(root)) else True)

    def test_linux_drives_match_the_app(self):
        self.linux(self.MOUNTS)
        expected = {
            "CARD": "/run/media/me/CARD", "CARD (sdc1)": "/mnt/CARD", "SAN DISK": "/media/me/SAN DISK", "backup": "/srv/backup",
            "camera": "/opt/camera", "nas": "/mnt/nas",
        }  # fmt: skip
        self.assertEqual({name: path for name, _, path in bridge.linux_drives()}, expected)
        with self.assertRaises(bridge.BridgeError):
            bridge.LocalFolders()._root("volume:GONE")

    def test_linux_workspaces(self):
        self.linux(self.MOUNTS)
        refused = (
            "/media/me/SAN DISK/ws", "/media", "/run/media/me/CARD/ws", "/mnt/c/Users/me/ws", "/run/user/1000/gvfs/gphoto2:host=x/ws",
            "/srv/backup/ws", "/opt/camera/ws", "/var/lib/mirror/ws",
        )  # fmt: skip
        for path in refused:
            self.assertTrue(bridge.on_external_drive(Path(path)), path)
            with self.assertRaises(bridge.BridgeError) as caught:
                bridge.Workspace(Path(path))
            self.assertEqual(caught.exception.code, "invalid_workspace")
        for path in ("/home/me/ws", "/data/ws", "/srv/other", "/run/user/1000/ws", "/mntx/ws", "/tmp/ws"):
            self.assertFalse(bridge.on_external_drive(Path(path)), path)

    def test_a_removable_system_disk_is_not_external(self):
        self.linux("/dev/mmcblk0p1 / ext4 rw 0 0\n/dev/mmcblk0p1 /srv ext4 rw 0 0\n/dev/sda1 /media/pi/USB vfat rw 0 0\n")
        self.assertFalse(bridge.on_external_drive(Path("/home/pi/ws")) or bridge.on_external_drive(Path("/srv/ws")))
        self.assertEqual([name for name, _, _ in bridge.linux_drives()], ["USB"])
        self.patch(lsblk_removable=lambda: {"/dev/mmcblk0p1"})
        self.assertFalse(bridge.on_external_drive(Path("/srv/ws")))

    def test_lsblk(self):
        disks = [
            {"name": "/dev/sda", "rm": False, "tran": "usb", "children": [{"name": "/dev/sda1", "rm": False, "tran": None}]},
            {"name": "/dev/sdb", "rm": "1", "tran": None}, {"name": "/dev/mmcblk0", "rm": False, "hotplug": True, "tran": "mmc"},
            {"name": "/dev/nvme0n1", "rm": "0", "hotplug": "0", "tran": "nvme", "children": [{"name": "/dev/nvme0n1p1"}]},
        ]  # fmt: skip
        self.patch(which=lambda name: name, try_tool=lambda *_: json.dumps({"blockdevices": disks}).encode())
        self.assertEqual(bridge.lsblk_removable(), {"/dev/sda", "/dev/sda1", "/dev/sdb"})
        self.patch(try_tool=lambda *_: None)
        self.assertEqual(bridge.lsblk_removable(), set())

    def test_windows_drives(self):
        types, buses = {"C": 3, "D": 3, "E": 2, "F": 3, "G": 2, "Z": 4}, {"D": 17, "F": 7}
        labels = {"E": "CARD", "F": ""}  # G is a card reader without a card.
        self.patch(os_id=lambda: "windows", windows_drive_type=lambda x: types.get(x, 1), windows_bus_type=buses.get, windows_label=labels.get)
        with mock.patch.dict(os.environ, SystemDrive="C:"):
            self.assertEqual(bridge.windows_drives(), [("E:", "CARD (E:)", "E:\\"), ("F:", "Drive (F:)", "F:\\")])
            for path, external in (("C:\\ws", False), ("D:\\ws", False), ("E:\\ws", True), ("f:\\ws", True), ("G:\\", True), ("\\\\nas\\ws", False), ("\\\\?\\Volume{1}\\ws", True)):
                self.assertEqual(bridge.on_external_drive(path), external, path)

    def test_folders_and_interpreters(self):
        home = os.path.expanduser("~")
        clean = {key: value for key, value in os.environ.items() if key not in ("XDG_CONFIG_HOME", "ANDROID_HOME", "ANDROID_SDK_ROOT")}
        with mock.patch.dict(os.environ, clean, clear=True):
            self.patch(os_id=lambda: "macos")
            self.assertEqual(str(bridge.config_dir()), f"{home}/Library/Application Support/com.mosaic.desktop")
            self.assertIn(f"{home}/Library/Android/sdk/platform-tools", bridge.tool_dirs())
            self.patch(os_id=lambda: "linux")
            self.assertEqual(str(bridge.config_dir()), f"{home}/.config/com.mosaic.desktop")
            self.assertLessEqual({"/usr/sbin", "/snap/bin", f"{home}/Android/Sdk/platform-tools"}, set(bridge.tool_dirs()))
            self.assertNotIn("/opt/homebrew/bin", bridge.tool_dirs())
            for value, expected in (("/cfg", "/cfg/com.mosaic.desktop"), ("relative", f"{home}/.config/com.mosaic.desktop")):
                os.environ["XDG_CONFIG_HOME"] = value
                self.assertEqual(str(bridge.config_dir()), expected)
            self.patch(os_id=lambda: "windows")
            with tempfile.TemporaryDirectory() as data:
                os.environ.update(APPDATA=data, LOCALAPPDATA=f"{data}/local")
                self.assertEqual(bridge.config_dir(), Path(data, "com.mosaic.desktop"))
                self.assertIn(os.path.join(f"{data}/local", "Android", "Sdk", "platform-tools"), bridge.tool_dirs())
                for root in (f"{data}/local", data):
                    python = Path(root, "uv/tools/pymobiledevice3/Scripts/python.exe")
                    python.parent.mkdir(parents=True)
                    python.touch(0o755)
                    self.assertEqual(bridge.iphone_pythons()[0], str(python))

    def test_every_tool_can_be_installed_everywhere(self):
        self.patch(bridge.os, geteuid=lambda: 501)
        systems = {"macos": ["brew"], "linux": ["apt", "dnf", "pacman", "zypper"], "windows": ["winget", "choco"]}
        starts = {"apt": "sudo apt-get install -y", "dnf": "sudo dnf install -y", "pacman": "sudo pacman -S", "zypper": "sudo zypper install", "brew": "brew install", "winget": "winget install", "choco": "choco install"}
        for system, managers in systems.items():
            self.patch(os_id=lambda system=system: system)
            for manager in managers:
                for tool in ("ffmpeg", "ffprobe", "python3", "uv", "adb", "imagemagick", "sox", "exiftool", "yt-dlp", "whisper", "pymobiledevice3", "pillow", "pillow_heif"):
                    command = bridge.install_command(tool, manager)
                    portable = ("uv tool install ", "uv pip install ", "curl -LsSf https://astral.sh/uv/")
                    self.assertTrue(command.startswith((starts[manager], *portable)), (tool, manager, command))
        self.assertEqual(bridge.install_command("adb", "apt"), "sudo apt-get install -y adb")
        self.patch(bridge.os, geteuid=lambda: 0)
        self.patch(which=lambda name: None)
        self.assertEqual(bridge.install_command("adb", "apt"), "apt-get install -y adb")

    def test_both_scripts_contain_the_same_shared_block(self):
        block = lambda path: re.search(r"# ---- Shared with.*?# ---- End of the shared block", path.read_text(), re.S).group()
        self.assertEqual(block(HELPER), block(BRIDGE))

    def test_importing_never_needs_unix(self):
        for path in (BRIDGE, HELPER):
            top = [n for n in ast.parse(path.read_text()).body if isinstance(n, (ast.Import, ast.ImportFrom))]
            self.assertFalse({"fcntl", "msvcrt", "pwd", "PIL", "pillow_heif"} & {a.name for n in top for a in n.names}, path.name)


class Photos(unittest.TestCase):
    """Every photo tool must agree on size and rotation. sips is turned off by pretending this is Linux."""

    TOOLS = {"sips": "macos", "pillow": "linux", "imagemagick": "linux", "ffprobe": "linux"}

    @classmethod
    def setUpClass(cls):
        cls.scratch = tempfile.TemporaryDirectory()
        cls.folder = Path(cls.scratch.name)
        # Left half white, right half black, 400x300. Displayed with orientation 6 (turned right): white on top.
        plain = cls.folder / "plain.jpg"
        ffmpeg("-f", "lavfi", "-i", "color=white:s=400x300", "-vf", "drawbox=x=200:w=200:h=300:color=black:t=fill", "-frames:v", "1", "-update", "1", plain)
        exif = b"Exif\0\0MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x06\0\0\0\0\0\0"
        data = plain.read_bytes()
        turned = data[:2] + b"\xff\xe1" + (len(exif) + 2).to_bytes(2, "big") + exif + data[2:]
        (cls.folder / "turned.jpg").write_bytes(turned)
        ffmpeg("-f", "lavfi", "-i", "testsrc2=s=300x200", "-frames:v", "1", "-update", "1", cls.folder / "small.png")

    @classmethod
    def tearDownClass(cls):
        cls.scratch.cleanup()

    def available(self, tool):
        if tool == "pillow":
            return importlib.util.find_spec("PIL") is not None
        if tool == "imagemagick":
            return bridge.imagemagick("identify") is not None
        return shutil.which(tool) is not None

    def corners(self, path):
        out = subprocess.run(["ffmpeg", "-v", "error", "-i", path, "-vf", "scale=2:2:flags=area,format=gray", "-f", "rawvideo", "-"], capture_output=True).stdout
        return [value > 128 for value in out]

    def test_each_tool_reads_size_and_rotation(self):
        tested = []
        for tool, system in self.TOOLS.items():
            if not self.available(tool):
                continue
            tested.append(tool)
            with self.subTest(tool), mock.patch.object(bridge, "os_id", lambda system=system: system):
                measure = getattr(bridge, f"size_with_{tool}")
                convert = getattr(bridge, f"jpeg_with_{'ffmpeg' if tool == 'ffprobe' else tool}")
                for name, size, small in (("plain.jpg", (400, 300), (200, 150)), ("turned.jpg", (300, 400), (150, 200)), ("small.png", (300, 200), (200, 134))):
                    source, target = str(self.folder / name), str(self.folder / f"{tool}-{name}.jpg")
                    self.assertEqual(measure(source, name[-3:]), size)
                    self.assertTrue(convert(source, name[-3:], target, 200))
                    width, height, swap, _ = bridge.ffprobe_photo(target)
                    self.assertFalse(swap, "the JPEG itself is upright")
                    self.assertLessEqual(max(abs(width - small[0]), abs(height - small[1])), 1, (name, width, height))
                    if name != "small.png":
                        light = [True, True, False, False] if name == "turned.jpg" else [True, False, True, False]
                        self.assertEqual(self.corners(target), light, name)
        self.assertIn("ffprobe", tested)

    def test_rotated_heic(self):
        source, target = self.folder / "turned.heic", str(self.folder / "turned-heic.jpg")
        if not make_heic(self.folder / "turned.jpg", source):
            self.skipTest("nothing here can write a HEIC")
        self.assertEqual(bridge.photo_size(str(source), "heic"), (300, 400))
        self.assertTrue(bridge.photo_to_jpeg(str(source), "heic", target, 200))
        self.assertEqual((bridge.ffprobe_photo(target)[2], self.corners(target)), (False, [True, True, False, False]))

    def test_orientation_is_read_from_the_file(self):
        for order, header in (("big", b"MM\0*\0\0\0\x08"), ("little", b"II*\0\x08\0\0\0")):
            entries = b"".join(v.to_bytes(n, order) for v, n in ((2, 2), (0x010F, 2), (2, 2), (1, 4), (0, 4), (0x0112, 2), (3, 2), (1, 4), (8, 2), (0, 2)))
            for prefix, ext in ((b"\xff\xd8\xff\xe1..Exif\0\0", "jpg"), (b"", "dng"), (b"....ftypcrx CMT1", "cr3")):
                photo = self.folder / f"tag.{ext}"
                photo.write_bytes(prefix + header + entries)
                self.assertEqual(bridge.photo_orientation(str(photo), ext), 8, (order, ext))
        for damaged in (b"", b"MM", b"\xff\xd8Exif\0\0", b"II*\0\xff\xff\xff\xff"):
            photo.write_bytes(damaged)
            self.assertEqual(bridge.photo_orientation(str(photo), "jpg"), 1)

    def test_older_ffmpeg_reports_rotation_as_a_tag(self):
        answer = {"streams": [{"width": 400, "height": 300}], "frames": [{"tags": {"Orientation": "    8"}}]}
        with mock.patch.object(bridge, "try_tool", lambda *_: json.dumps(answer).encode()):
            self.assertEqual(bridge.ffprobe_photo("x.jpg"), (400, 300, True, "transpose=2,"))

    def test_wrong_answers_are_refused(self):
        damaged = self.folder / "damaged.jpg"
        damaged.write_bytes(b"\xff\xd8 not a photo")
        target = str(self.folder / "never.jpg")
        self.assertIsNone(bridge.photo_size(str(damaged), "jpg"))
        self.assertFalse(bridge.photo_to_jpeg(str(damaged), "jpg", target, 100))
        for ext in ("heic", "dng"):  # ffmpeg would return one tile or a tiny preview.
            self.assertIsNone(bridge.size_with_ffprobe(str(self.folder / "plain.jpg"), ext))
            self.assertFalse(bridge.jpeg_with_ffmpeg(str(self.folder / "plain.jpg"), ext, target, 100))


class Decoding(BridgeCli):
    def test_frames_without_hardware_decoding(self):
        folder = self.ws / "bin"
        folder.mkdir()
        wrapper = folder / "ffmpeg"
        wrapper.write_text(f'#!/bin/sh\necho "$@" >> "{self.ws}/calls"\ncase "$*" in *-hwaccel*) exit 1;; esac\nexec "{shutil.which("ffmpeg")}" "$@"\n')
        wrapper.chmod(0o755)
        result = self.clip("extract-frames", MOV, PATH=f"{folder}:{os.environ['PATH']}")
        self.assertEqual((result["ok"], result["frameCount"], result["percentScanned"]), (True, 10, 100))
        calls = (self.ws / "calls").read_text().splitlines()
        self.assertEqual(["-hwaccel" in call for call in calls], [True, False] if MACOS else [False])
        self.assertEqual(len(list(Path(result["framesDir"]).iterdir())), 10)


for name in dir(BridgeCli):
    if name.startswith("test_") and name not in vars(Decoding):
        setattr(Decoding, name, None)


FAKE_APP = r'''
import json, os, sys, threading
from http.server import BaseHTTPRequestHandler, HTTPServer
workspace = sys.argv[sys.argv.index("--workspace") + 1]
if os.environ.get("FAKE_CRASH"):
    sys.exit("something broke")
if os.environ.get("FAKE_REFUSE"):
    sys.exit(print(json.dumps({"ok": False, "error": "workspace_unavailable", "message": "No."})) or 1)
class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_): pass
    def reply(self, code, data):
        body = json.dumps(data).encode()
        self.send_response(code); self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body)
    def do_GET(self):
        self.reply(200, {"ok": True, "workspace": workspace, "bridgePort": port})
    def do_POST(self):
        if self.path != "/api/shutdown" or self.headers.get("Authorization") != "Bearer sekret":
            return self.reply(401, {"error": "unauthorized"})
        self.reply(200, {"ok": True})
        if not os.environ.get("FAKE_STUBBORN"):
            threading.Thread(target=server.shutdown).start()
server = HTTPServer(("127.0.0.1", 0), Handler)
port = server.server_address[1]
info = {"pid": os.getpid(), "mode": "headless", "workspace": workspace, "baseUrl": f"http://127.0.0.1:{port}", "port": port}
os.makedirs(f"{workspace}/.mosaic", exist_ok=True)
files = {f"{os.environ['FAKE_CONFIG']}/instance.json": info, f"{workspace}/.mosaic/bridge.json": {**info, "token": "sekret"}}
for path, data in files.items():
    with open(path, "w") as file:
        json.dump(data, file)
print(json.dumps({"ok": True, **info}), flush=True)
server.serve_forever()
for path in files:
    os.unlink(path)
'''

FAKE_ADB = r"""#!/usr/bin/env python3
import os, subprocess, sys
args, root = sys.argv[1:], os.environ["FAKE_ROOT"]
with open(os.environ["ADB_LOG"], "a") as log:
    log.write(" ".join(args) + "\n")
if args[0] == "devices":
    sys.exit(print("List of devices attached\nPIXEL device usb:1 model:Pixel_9\nSHY unauthorized usb:2\n"))
command = args[3].replace("/sdcard", root)
if sys.platform == "darwin":
    command = command.replace("stat -c '%s|%Y|%n'", "stat -f '%z|%m|%N'").replace("stat -c %s", "stat -f %z")
if args[2] == "exec-out":
    os.execvp("sh", ["sh", "-c", command])
sys.stdout.write(subprocess.run(command, shell=True, capture_output=True, text=True).stdout.replace(root, "/sdcard"))
"""

if __name__ == "__main__":
    unittest.main()
