#!/usr/bin/env python3
"""Mosaic iPhone bridge: strictly READ-ONLY access to an iPhone/iPad's /DCIM over USB (AFC).

Daemon:      iphone_afc_helper.py --serve --port 0 --token <hex>
Standalone:  iphone_afc_helper.py devices
             iphone_afc_helper.py folders <serial>
             iphone_afc_helper.py media   <serial> [--folder DCIM/102APPLE]
             iphone_afc_helper.py pull    <serial> <remote_path> <workspace>/.mosaic/selected_media/<name>

Read-only guarantee
-------------------
`ReadOnlyAfc` is the only object that ever holds an `AfcService`. It exposes directory listing,
stat, open (the mode is hard-coded to "r"), positional read and handle close, and nothing else.
The only bytes this program writes go to this computer: approved copies inside `.mosaic/selected_media/`
(see `LocalCopy`) and photo-thumbnail scratch files that are removed before the response is sent.
"""

from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from importlib.util import find_spec

# ---- Shared with the other script: tools and photos --------------------------------------------------
# media-bridge and iphone_afc_helper.py each run on their own, so both contain this block.
# test_bridge.py fails when the two copies differ.

HEIF_PHOTOS = ("heic", "heif")
RAW_PHOTOS = ("dng", "cr2", "cr3", "nef", "arw", "orf", "rw2", "raw")
# Naming the format stops ImageMagick from guessing it, which could run a script format hidden in a photo.
MAGICK_FORMATS = {
    "jpg": "jpeg", "jpeg": "jpeg", "heic": "heic", "heif": "heic", "png": "png", "webp": "webp", "gif": "gif",
    "bmp": "bmp", "tif": "tiff", "tiff": "tiff", "avif": "avif", "dng": "dng", "cr2": "cr2", "cr3": "cr3",
    "nef": "nef", "arw": "arw", "orf": "orf", "rw2": "rw2",
}  # fmt: skip
EXIF_FILTERS = {
    2: "hflip,", 3: "hflip,vflip,", 4: "vflip,", 5: "transpose=0,", 6: "transpose=1,", 7: "transpose=3,",
    8: "transpose=2,",
}  # fmt: skip


def os_id() -> str:
    return "macos" if sys.platform == "darwin" else "windows" if os.name == "nt" else "linux"


def tool_dirs() -> list[str]:
    """Where tools are installed when PATH is short, as it is for apps started from a desktop."""
    home, system = os.path.expanduser("~"), os_id()
    if system == "windows":
        local = os.environ.get("LOCALAPPDATA") or os.path.join(home, "AppData", "Local")
        programs = os.environ.get("ProgramFiles") or "C:\\Program Files"
        found = [
            os.path.join(home, ".local", "bin"),
            os.path.join(home, "scoop", "shims"),
            os.path.join(local, "Android", "Sdk", "platform-tools"),
            os.path.join(local, "Microsoft", "WinGet", "Links"),
            os.path.join(os.environ.get("ProgramData") or "C:\\ProgramData", "chocolatey", "bin"),
            os.path.join(programs, "ffmpeg", "bin"),
        ]
        if os.path.isdir(programs):  # ImageMagick installs into a folder named after its version.
            found += [os.path.join(programs, name) for name in os.listdir(programs) if name.startswith("ImageMagick")]
    elif system == "macos":
        found = ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", f"{home}/.local/bin"]
        found += [f"{home}/Library/Android/sdk/platform-tools"]
        found += ["/opt/homebrew/opt/ffmpeg-full/bin", "/usr/local/opt/ffmpeg-full/bin"]  # Never linked into bin.
    else:
        found = ["/usr/local/bin", "/usr/bin", "/usr/sbin", "/snap/bin", f"{home}/.local/bin"]
        found += [f"{home}/Android/Sdk/platform-tools"]
    sdk = os.environ.get("ANDROID_HOME") or os.environ.get("ANDROID_SDK_ROOT")
    return [*found, os.path.join(sdk, "platform-tools")] if sdk else found


def which(name: str) -> str | None:
    """PATH first, then the usual folders. On Windows this also finds .exe, .cmd and .bat files."""
    return shutil.which(name) or shutil.which(name, path=os.pathsep.join(tool_dirs()))


def iphone_pythons() -> list[str]:
    """Interpreters of a `uv tool install pymobiledevice3`, best first."""
    home, windows = os.path.expanduser("~"), os_id() == "windows"
    roots = [os.environ.get("UV_TOOL_DIR")]
    if windows:
        roots += [os.path.join(os.environ[name], "uv", "tools") for name in ("APPDATA", "LOCALAPPDATA") if name in os.environ]
    else:
        roots += [os.path.join(os.environ.get("XDG_DATA_HOME") or f"{home}/.local/share", "uv", "tools")]
        roots += [f"{home}/.local/share/uv/tools"]
    python = ("Scripts", "python.exe") if windows else ("bin", "python")
    found = [os.path.join(root, "pymobiledevice3", *python) for root in roots if root]
    try:
        with open(which("pymobiledevice3") or os.devnull, "rb") as script:
            first_line = script.readline().decode("utf-8", "replace").strip()
        if first_line.startswith("#!"):
            found.append(first_line[2:].strip())
    except OSError:
        pass
    return [path for path in dict.fromkeys(found) if os.access(path, os.X_OK)]


def tool_options() -> dict:
    # ffmpeg honours http_proxy, which would send loopback URLs (and tokens) through a proxy.
    env = {key: value for key, value in os.environ.items() if key.lower() not in ("http_proxy", "all_proxy")}
    return {"env": env, "creationflags": getattr(subprocess, "CREATE_NO_WINDOW", 0)}


def try_tool(command: list[str], timeout: float) -> bytes | None:
    """stdout, which may be empty, or None when the tool failed."""
    try:
        result = subprocess.run(
            command, stdin=subprocess.DEVNULL, capture_output=True, timeout=timeout, **tool_options()
        )
    except (OSError, subprocess.TimeoutExpired):
        return None
    return result.stdout if result.returncode == 0 else None


def imagemagick(action: str) -> list[str] | None:
    """The `convert` or `identify` command of ImageMagick 7 or 6."""
    if magick := which("magick"):
        return [magick, "identify"] if action == "identify" else [magick]
    # On Windows, convert.exe is a disk tool.
    old = which(action) if os_id() != "windows" else None
    return [old] if old else None


def open_with_pillow(path: str, ext: str):
    if ext in RAW_PHOTOS or ext == "svg":
        return None  # Pillow would return the tiny preview inside a RAW file.
    try:
        from PIL import Image

        if ext in HEIF_PHOTOS:
            from pillow_heif import register_heif_opener

            register_heif_opener()
    except ImportError:
        return None
    Image.MAX_IMAGE_PIXELS = 400_000_000  # Phones take 200 MP photos.
    return Image.open(path)


def orientation_field(data: bytes) -> tuple[int, str] | None:
    """(offset, byte order) of the EXIF orientation in the first bytes of a JPEG, a TIFF or most RAW files."""
    start = 0
    if data[:2] not in (b"II", b"MM"):
        start = next((at + len(mark) for mark in (b"Exif\0\0", b"CMT1") if (at := data.find(mark)) >= 0), len(data))
    order = {b"II": "little", b"MM": "big"}.get(data[start : start + 2])
    if order is None:
        return None
    first = start + int.from_bytes(data[start + 4 : start + 8], order)
    for entry in range(first + 2, first + 2 + 12 * int.from_bytes(data[first : first + 2], order), 12):
        if int.from_bytes(data[entry : entry + 2], order) == 0x0112:
            return entry + 8, order
    return None


def photo_orientation(path: str, ext: str) -> int:
    """EXIF orientation 1 to 8, from the file itself: sips on recent versions of macOS no longer tells."""
    with open(path, "rb") as photo:
        data = photo.read(512 * 1024)
    if ext in (*HEIF_PHOTOS, "avif"):  # These keep the rotation, counterclockwise, in the header.
        turn = re.search(rb"irot(.)", data.partition(b"mdat")[0], re.DOTALL)
        return {1: 8, 2: 3, 3: 6}.get(turn[1][0] & 3, 1) if turn else 1
    field = orientation_field(data)
    value = int.from_bytes(data[field[0] : field[0] + 2], field[1]) if field else 1
    return value if 1 <= value <= 8 else 1


def size_with_sips(path: str, ext: str) -> tuple[int, int] | None:
    sips = which("sips") if os_id() == "macos" else None
    out = try_tool([sips, "-g", "pixelWidth", "-g", "pixelHeight", path], 30) if sips else None
    values = {key: int(value) for key, value in re.findall(rb"(pixelWidth|pixelHeight): ([0-9]+)", out or b"")}
    if len(values) < 2:
        return None
    width, height = values[b"pixelWidth"], values[b"pixelHeight"]
    return (height, width) if photo_orientation(path, ext) >= 5 else (width, height)


def jpeg_with_sips(path: str, ext: str, target: str, size: int) -> bool:
    sips = which("sips") if os_id() == "macos" else None
    # Mirrored photos are left to the other tools.
    turn = {1: [], 3: ["-r", "180"], 6: ["-r", "90"], 8: ["-r", "270"]}.get(photo_orientation(path, ext))
    if not sips or turn is None:
        return False
    command = [sips, "-s", "format", "jpeg", "-s", "formatOptions", "80", "-Z", str(size), *turn, path, "--out", target]
    if try_tool(command, 90) is None:
        return False
    with open(target, "r+b") as picture:  # sips turns the pixels but keeps the old tag, which would turn them again.
        if field := orientation_field(picture.read(64 * 1024)):
            picture.seek(field[0])
            picture.write((1).to_bytes(2, field[1]))
    return True


def size_with_pillow(path: str, ext: str) -> tuple[int, int] | None:
    image = open_with_pillow(path, ext)
    if image is None:
        return None
    with image:
        if ext in ("tif", "tiff"):  # Pillow versions differ in when they rotate a TIFF.
            from PIL import ImageOps

            return ImageOps.exif_transpose(image).size
        width, height = image.size
        return (height, width) if image.getexif().get(0x0112, 1) in (5, 6, 7, 8) else (width, height)


def jpeg_with_pillow(path: str, ext: str, target: str, size: int) -> bool:
    image = open_with_pillow(path, ext)
    if image is None or image.mode[0] in "IF":  # Pillow clips 16-bit and float images to white.
        return False
    from PIL import Image, ImageOps

    with image:
        profile = image.info.get("icc_profile") if image.mode in ("RGB", "RGBA") else None
        clear = image.mode in ("RGBA", "LA", "PA") or "transparency" in image.info
        picture = image.convert("RGBA") if clear else image.convert("RGB") if image.mode == "P" else image
        picture.thumbnail((size, size))
        picture = ImageOps.exif_transpose(picture)
        if clear:
            background = Image.new("RGB", picture.size, "white")
            background.paste(picture, mask=picture.getchannel("A"))
            picture = background
        picture.convert("RGB").save(target, "JPEG", quality=85, icc_profile=profile)
    return True


def size_with_imagemagick(path: str, ext: str) -> tuple[int, int] | None:
    command = imagemagick("identify")
    if not command or ext not in MAGICK_FORMATS:
        return None
    source = f"{MAGICK_FORMATS[ext]}:{path}[0]"
    fields = (try_tool([*command, "-format", "%w %h %[orientation]\n", source], 60) or b"").decode().split()
    if len(fields) < 2:
        return None
    width, height = int(fields[0]), int(fields[1])
    # HEIC and AVIF arrive already rotated.
    turned = ext not in (*HEIF_PHOTOS, "avif") and fields[2:3] in (["LeftTop"], ["RightTop"], ["RightBottom"], ["LeftBottom"])
    return (height, width) if turned else (width, height)


def jpeg_with_imagemagick(path: str, ext: str, target: str, size: int) -> bool:
    command = imagemagick("convert")
    if not command or ext not in MAGICK_FORMATS:
        return False
    turn = [] if ext in (*HEIF_PHOTOS, "avif") else ["-auto-orient"]
    command += [f"{MAGICK_FORMATS[ext]}:{path}[0]", *turn, "-resize", f"{size}x{size}>", "-background", "white"]
    command += ["-flatten", "-colorspace", "sRGB", "-quality", "85", f"jpeg:{target}"]
    return try_tool(command, 90) is not None


def heif_as_jpeg(path: str, ext: str, folder: str) -> str | None:
    """A full-size, already rotated JPEG made by libheif."""
    convert = (which("heif-convert") or which("heif-dec")) if ext in HEIF_PHOTOS else None
    if not convert:
        return None
    try_tool([convert, "-q", "92", path, os.path.join(folder, "heif.jpg")], 60)
    names = ("heif.jpg", "heif-1.jpg")  # Files with several pictures are numbered.
    return next((full for name in names if os.path.exists(full := os.path.join(folder, name))), None)


def size_with_libheif(path: str, ext: str) -> tuple[int, int] | None:
    with tempfile.TemporaryDirectory(prefix="mosaic-heif-") as folder:
        picture = heif_as_jpeg(path, ext, folder)
        info = ffprobe_photo(picture) if picture else None
    return info[:2] if info else None


def jpeg_with_libheif(path: str, ext: str, target: str, size: int) -> bool:
    with tempfile.TemporaryDirectory(prefix="mosaic-heif-") as folder:
        picture = heif_as_jpeg(path, ext, folder)
        return bool(picture) and ffmpeg_photo(["-noautorotate"], picture, "", target, size)


def ffprobe_photo(path: str) -> tuple[int, int, bool, str] | None:
    """Stored width and height, whether showing it swaps them, and the filters that ffmpeg needs to rotate it."""
    ffprobe = which("ffprobe")
    entries = "stream=width,height:stream_side_data=rotation:frame=width:frame_tags=Orientation:frame_side_data=rotation"
    command = [ffprobe or "", "-v", "error", "-select_streams", "v:0", "-read_intervals", "%+#1", "-show_entries", entries]
    out = try_tool([*command, "-of", "json", path], 30) if ffprobe else None
    raw = json.loads(out) if out else {}
    stream, frame = (raw.get("streams") or [{}])[0], (raw.get("frames") or [{}])[0]
    if not stream.get("width") or not stream.get("height"):
        return None
    side_data = [*stream.get("side_data_list", []), *frame.get("side_data_list", [])]
    rotation = next((data["rotation"] for data in side_data if "rotation" in data), None)
    if rotation is not None:  # Newer versions of ffmpeg read EXIF and rotate on their own.
        return stream["width"], stream["height"], abs(int(rotation)) % 180 == 90, ""
    tag = str(frame.get("tags", {}).get("Orientation", "")).strip()
    orientation = int(tag) if tag.isdigit() else 1
    return stream["width"], stream["height"], orientation in (5, 6, 7, 8), EXIF_FILTERS.get(orientation, "")


def ffmpeg_photo(options: list[str], path: str, filters: str, target: str, size: int) -> bool:
    ffmpeg = which("ffmpeg")
    scale = f"scale=w='if(gte(iw,ih),min(iw,{size}),-2)':h='if(gte(iw,ih),-2,min(ih,{size}))',format=yuvj420p"
    command = [ffmpeg or "", "-nostdin", "-y", "-v", "error", *options, "-i", path, "-map", "0:v:0", "-frames:v", "1"]
    command += ["-vf", filters + scale, "-q:v", "3", "-c:v", "mjpeg", "-f", "image2", "-update", "1", target]
    return bool(ffmpeg) and try_tool(command, 60) is not None


def size_with_ffprobe(path: str, ext: str) -> tuple[int, int] | None:
    # ffmpeg sees one tile of a HEIC and the small preview in a RAW file: a wrong answer rather than a fallback.
    info = ffprobe_photo(path) if ext not in (*HEIF_PHOTOS, *RAW_PHOTOS) else None
    if not info:
        return None
    width, height, swap, _ = info
    return (height, width) if swap else (width, height)


def jpeg_with_ffmpeg(path: str, ext: str, target: str, size: int) -> bool:
    info = ffprobe_photo(path) if ext not in (*HEIF_PHOTOS, *RAW_PHOTOS) else None
    return info is not None and ffmpeg_photo([], path, info[3], target, size)


def photo_size(path: str, ext: str) -> tuple[int, int] | None:
    """Width and height as displayed. The first tool that can read the photo decides."""
    for read in (size_with_sips, size_with_pillow, size_with_imagemagick, size_with_libheif, size_with_ffprobe):
        try:
            if size := read(path, ext):
                return size
        except Exception:  # Pillow raises almost anything for a damaged file. Try the next tool.
            continue
    return None


def photo_to_jpeg(path: str, ext: str, target: str, size: int) -> bool:
    """Write an upright JPEG with a longest edge of `size` to `target`, on this computer."""
    for write in (jpeg_with_sips, jpeg_with_pillow, jpeg_with_imagemagick, jpeg_with_libheif, jpeg_with_ffmpeg):
        try:
            if write(path, ext, target, size) and os.path.getsize(target):
                return True
        except Exception:
            continue
    return False


# ---- End of the shared block -------------------------------------------------------------------------


def _ensure_runtime() -> None:
    """Restart under the interpreter that owns pymobiledevice3 when started with another Python."""
    if all(find_spec(name) for name in ("pymobiledevice3", "starlette", "uvicorn")):
        return
    pythons = iphone_pythons()
    if pythons and not os.environ.get("MOSAIC_HELPER_REEXEC"):
        os.environ["MOSAIC_HELPER_REEXEC"] = "1"
        command = [pythons[0], os.path.abspath(__file__), *sys.argv[1:]]
        if os_id() == "windows":  # There, exec starts a new process and ends this one, which looks like a crash.
            sys.exit(subprocess.run(command).returncode)
        os.execv(command[0], command)
    sys.exit(
        "pymobiledevice3 is not installed. Run: uv tool install pymobiledevice3==11.84.0 --with starlette --with uvicorn --with pillow-heif"
    )


if __name__ == "__main__":
    _ensure_runtime()

import argparse
import asyncio
import hashlib
import hmac
import logging
import posixpath
import secrets
import socket
import time
from contextlib import suppress
from dataclasses import dataclass, field
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Awaitable, Callable, Optional, TypeVar
from urllib.parse import parse_qs, quote

import uvicorn
from pymobiledevice3 import usbmux
from pymobiledevice3.exceptions import (
    AfcException,
    AfcFileNotFoundError,
    DeviceNotFoundError,
    FatalPairingError,
    InvalidConnectionError,
    MuxException,
    NoDeviceConnectedError,
    NotPairedError,
    NotTrustedError,
    PairingError,
    PasscodeRequiredError,
)
from pymobiledevice3.lockdown import create_using_usbmux
from pymobiledevice3.services.afc import AfcService
from starlette.applications import Starlette
from starlette.requests import Request
from starlette.responses import JSONResponse, Response
from starlette.routing import Route

log = logging.getLogger("mosaic.afc")
T = TypeVar("T")

# The same table as `media_type` in src-tauri/src/devices/mod.rs and in media-bridge.
VIDEO_MIME = {
    "mov": "video/quicktime",
    "mp4": "video/mp4",
    "m4v": "video/x-m4v",
    "mkv": "video/x-matroska",
    "avi": "video/x-msvideo",
    "webm": "video/webm",
    "mts": "video/mp2t",
    "m2ts": "video/mp2t",
    "ts": "video/mp2t",
    "3gp": "video/3gpp",
    "wmv": "video/x-ms-wmv",
    "flv": "video/x-flv",
}
PHOTO_MIME = {
    "jpg": "image/jpeg",
    "jpeg": "image/jpeg",
    "heic": "image/heic",
    "heif": "image/heif",
    "png": "image/png",
    "webp": "image/webp",
    "gif": "image/gif",
    "bmp": "image/bmp",
    "tif": "image/tiff",
    "tiff": "image/tiff",
    "dng": "image/x-adobe-dng",
    "cr2": "image/x-canon-cr2",
    "cr3": "image/x-canon-cr3",
    "nef": "image/x-nikon-nef",
    "arw": "image/x-sony-arw",
    "orf": "image/x-olympus-orf",
    "rw2": "image/x-panasonic-rw2",
    "raw": "image/x-panasonic-raw",
    "avif": "image/avif",
    "svg": "image/svg+xml",
}
AUDIO_MIME = {
    "mp3": "audio/mpeg",
    "m4a": "audio/mp4",
    "wav": "audio/wav",
    "aac": "audio/aac",
    "flac": "audio/flac",
    "ogg": "audio/ogg",
    "opus": "audio/opus",
    "aiff": "audio/aiff",
    "aif": "audio/aiff",
    "alac": "audio/alac",
    "wma": "audio/x-ms-wma",
    "caf": "audio/x-caf",
    "amr": "audio/amr",
    "mid": "audio/midi",
    "midi": "audio/midi",
}
# Every other file is still listed, as DEFAULT_MIME. That deliberately covers HTML and XML: a browser
# would run scripts in them.
OTHER_MIME = {
    "pdf": "application/pdf",
    "txt": "text/plain",
    "log": "text/plain",
    "json": "application/json",
    "zip": "application/zip",
    "csv": "text/csv",
    "md": "text/markdown",
    "markdown": "text/markdown",
}
DEFAULT_MIME = "application/octet-stream"
FILE_MIME = {**VIDEO_MIME, **PHOTO_MIME, **AUDIO_MIME, **OTHER_MIME}

LOCKED_MESSAGE = "Unlock your iPhone and tap 'Trust This Computer' to browse read-only."
# PairingError covers PasswordRequired, PairingDialogResponsePending, UserDeniedPairing and InvalidHostID.
LOCKED_ERRORS = (
    PairingError,
    NotPairedError,
    NotTrustedError,
    FatalPairingError,
    PasscodeRequiredError,
    InvalidConnectionError,
    MuxException,
)

CONNECT_TIMEOUT = 10.0
AFC_TIMEOUT = 20.0
TREE_TTL = 15.0
STAT_TTL = 120.0
STAT_CONCURRENCY = 32
FIRST_CHUNK = 128 * 1024
STREAM_CHUNK = 512 * 1024
PULL_CHUNK = 1024 * 1024
THUMB_SIZE = 480
PHOTO_HEADER_BYTES = 512 * 1024
TOTALS_WAIT = 2.5


# --------------------------------------------------------------------------------------------------
# Errors
# --------------------------------------------------------------------------------------------------


class HelperError(Exception):
    def __init__(self, status: int, code: str, message: str) -> None:
        super().__init__(message)
        self.status = status
        self.code = code
        self.message = message

    def body(self) -> dict[str, Any]:
        return {"ok": False, "error": self.code, "message": self.message}


class DeviceLocked(HelperError):
    def __init__(self, name: Optional[str] = None) -> None:
        super().__init__(423, "locked", LOCKED_MESSAGE)
        self.name = name


class SessionLost(Exception):
    """The USB connection dropped while an AFC operation was in flight."""


# --------------------------------------------------------------------------------------------------
# Read-only AFC access
# --------------------------------------------------------------------------------------------------


class ReadOnlyAfc:
    """The complete set of operations Mosaic can perform on an iPhone."""

    def __init__(self, afc: AfcService, lockdown: Any) -> None:
        self.__afc = afc
        self.__lockdown = lockdown
        # pymobiledevice3 leaves in-flight requests pending forever on a clean EOF, so every
        # operation races against this watcher instead of trusting the request to fail.
        self.__closed = asyncio.create_task(afc.wait_terminated())

    @property
    def alive(self) -> bool:
        return not self.__closed.done()

    async def __run(self, operation: Awaitable[T]) -> T:
        task = asyncio.ensure_future(operation)
        try:
            await asyncio.wait({task, self.__closed}, timeout=AFC_TIMEOUT, return_when=asyncio.FIRST_COMPLETED)
            if not task.done():
                raise SessionLost("The iPhone stopped responding.")
            return task.result()
        except AfcException:
            raise  # The device answered with an error status; the connection itself is fine.
        except SessionLost:
            raise
        except Exception as exc:
            raise SessionLost(str(exc) or type(exc).__name__) from exc
        finally:
            if not task.done():
                task.cancel()

    async def listdir(self, path: str) -> list[str]:
        return await self.__run(self.__afc.listdir(path))

    async def stat(self, path: str) -> dict[str, Any]:
        return await self.__run(self.__afc.stat(path))

    async def open_for_reading(self, path: str) -> int:
        return await self.__run(self.__afc.fopen(path, "r"))

    async def pread(self, handle: int, size: int, offset: int) -> bytes:
        return await self.__run(self.__afc.pread(handle, size, offset))

    async def close_handle(self, handle: int) -> None:
        await self.__run(self.__afc.fclose(handle))

    async def disconnect(self) -> None:
        self.__closed.cancel()
        for closing in (self.__afc.aclose(), self.__lockdown.close()):
            with suppress(Exception):
                await asyncio.wait_for(closing, 3)


@dataclass
class FolderScan:
    name: str
    path: str
    files: list[str] = field(default_factory=list)
    children: list["FolderScan"] = field(default_factory=list)

    @property
    def count(self) -> int:
        return len(self.files) + sum(child.count for child in self.children)

    def all_files(self) -> list[str]:
        return self.files + [path for child in self.children for path in child.all_files()]

    def find(self, path: str) -> Optional["FolderScan"]:
        if self.path == path:
            return self
        return next((hit for child in self.children if (hit := child.find(path))), None)

    def to_node(self, sizes: dict[str, int]) -> dict[str, Any]:
        """FolderNode whose count and bytes cover the files in `sizes`, nested folders included."""
        children = [child.to_node(sizes) for child in self.children]
        own = [sizes[path] for path in self.files if path in sizes]
        return {
            "name": self.name,
            "path": self.path,
            "itemCount": len(own) + sum(child["itemCount"] for child in children),
            "totalBytes": sum(own) + sum(child["totalBytes"] for child in children),
            "children": children,
        }


@dataclass
class Session:
    serial: str
    name: str
    product_type: str
    product_version: str
    model: str
    afc: ReadOnlyAfc
    tree: Optional[FolderScan] = None
    tree_expires: float = 0.0
    total_bytes: int = 0
    stats: dict[str, tuple[float, dict[str, Any]]] = field(default_factory=dict)
    probes: dict[tuple[str, int], dict[str, Any]] = field(default_factory=dict)
    scan_lock: asyncio.Lock = field(default_factory=asyncio.Lock)


def bare_serial(device_id: str) -> str:
    return device_id.removeprefix("iphone:")


def clean_media_path(path: str) -> str:
    """Normalise a client path to `DCIM/...`, refusing anything outside the camera roll."""
    parts = [part for part in path.replace("\\", "/").split("/") if part]
    if not parts or parts[0] != "DCIM" or any(part in (".", "..") or "\x00" in part for part in parts):
        raise HelperError(400, "invalid_path", "Only paths inside DCIM can be read.")
    return "/".join(parts)


def extension(path: str) -> str:
    return posixpath.splitext(path)[1].lstrip(".").lower()


def kind_of(path: str) -> str:
    ext = extension(path)
    return "photo" if ext in PHOTO_MIME else "video" if ext in VIDEO_MIME else "audio" if ext in AUDIO_MIME else "other"


def is_junk(name: str) -> bool:
    """Hidden files and what operating systems and cameras leave behind; never listed or served."""
    return name.startswith(".") or name.lower() in ("thumbs.db", "desktop.ini", "icon\r") or extension(name) == "thm"


def clean_file_path(path: str) -> str:
    """A `clean_media_path` that a listing would show."""
    path = clean_media_path(path)
    if any(part.startswith(".") for part in path.split("/")) or is_junk(posixpath.basename(path)):
        raise HelperError(400, "unsupported_type", "System files are not available.")
    return path


def iso_utc(value: Any) -> str:
    # pymobiledevice3 returns naive datetimes in the computer's local time zone.
    return value.astimezone(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


class DeviceManager:
    """Keeps one warm read-only AFC session per device and reconnects after unplug/replug."""

    def __init__(self, include_network: bool = False, totals_wait: Optional[float] = None) -> None:
        self.include_network = include_network
        self.totals_wait = totals_wait  # None waits for exact totals; the server caps it to stay responsive.
        self._totals: dict[str, asyncio.Task[int]] = {}
        self.sessions: dict[str, Session] = {}
        self._locks: dict[str, asyncio.Lock] = {}
        self._names: dict[str, str] = {}

    # ---- discovery and sessions ----

    async def attached(self) -> dict[str, str]:
        """serial -> connection type, preferring USB when a device is visible both ways."""
        found: dict[str, str] = {}
        for device in await usbmux.list_devices():
            if device.is_usb:
                found[device.serial] = device.connection_type
            elif self.include_network:
                found.setdefault(device.serial, device.connection_type)
        return found

    async def session(self, device_id: str) -> Session:
        serial = bare_serial(device_id)
        lock = self._locks.setdefault(serial, asyncio.Lock())
        async with lock:
            current = self.sessions.get(serial)
            if current and current.afc.alive:
                return current
            if current:
                del self.sessions[serial]
                await current.afc.disconnect()
            try:
                session = await asyncio.wait_for(self._connect(serial), CONNECT_TIMEOUT)
            except HelperError:
                raise
            except (NoDeviceConnectedError, DeviceNotFoundError) as exc:
                raise HelperError(404, "disconnected", "This iPhone is no longer connected.") from exc
            except LOCKED_ERRORS as exc:
                log.info("device locked or untrusted: %s", type(exc).__name__)
                raise DeviceLocked(self._names.get(serial)) from exc
            except (asyncio.TimeoutError, TimeoutError) as exc:
                raise HelperError(
                    503, "timeout", "The iPhone did not respond. Unlock it, then reconnect the cable."
                ) from exc
            except Exception as exc:
                log.warning("connect failed: %s: %s", type(exc).__name__, exc)
                raise HelperError(503, "connect_failed", f"Could not open the iPhone ({type(exc).__name__}).") from exc
            self.sessions[serial] = session
            return session

    async def _connect(self, serial: str) -> Session:
        connection_type = (await self.attached()).get(serial)
        if connection_type is None:
            raise HelperError(404, "disconnected", "This iPhone is no longer connected.")
        lockdown = await create_using_usbmux(serial=serial, autopair=False, connection_type=connection_type)
        try:
            values = lockdown.all_values or {}
            name = values.get("DeviceName") or lockdown.display_name or "iPhone"
            self._names[serial] = name
            # With autopair=False an untrusted phone yields an unpaired client rather than an exception.
            if not lockdown.paired:
                raise DeviceLocked(name)
            afc = AfcService(lockdown)
            await afc.connect()
        except BaseException:
            with suppress(Exception):
                await lockdown.close()
            raise
        return Session(
            serial=serial,
            name=name,
            product_type=values.get("ProductType", ""),
            product_version=values.get("ProductVersion", ""),
            model=lockdown.display_name or values.get("ProductType", "iPhone"),
            afc=ReadOnlyAfc(afc, lockdown),
        )

    async def call(self, device_id: str, operation: Callable[[Session], Awaitable[T]]) -> T:
        """Run a read against the device, reconnecting once if the cable or session dropped."""
        for attempt in (1, 2):
            session = await self.session(device_id)
            try:
                return await operation(session)
            except SessionLost as exc:
                await self.drop(session)
                if attempt == 2:
                    raise HelperError(503, "disconnected", "The iPhone disconnected during the read.") from exc
            except AfcFileNotFoundError as exc:
                raise HelperError(404, "not_found", "That file is no longer on the iPhone.") from exc
            except AfcException as exc:
                raise HelperError(502, "afc_error", str(exc)) from exc
        raise AssertionError("unreachable")

    async def drop(self, session: Session) -> None:
        if self.sessions.get(session.serial) is session:
            del self.sessions[session.serial]
        await session.afc.disconnect()

    async def close(self) -> None:
        for task in self._totals.values():
            task.cancel()
        await asyncio.gather(*self._totals.values(), return_exceptions=True)
        for session in list(self.sessions.values()):
            await self.drop(session)

    # ---- catalog ----

    async def list_devices(self) -> list[dict[str, Any]]:
        try:
            serials = await self.attached()
        except Exception as exc:
            log.warning("usbmuxd unavailable: %s", exc)
            return []
        for serial in set(self.sessions) - set(serials):
            await self.drop(self.sessions[serial])
        return list(await asyncio.gather(*(self._describe(serial) for serial in serials)))

    async def _describe(self, serial: str) -> dict[str, Any]:
        info: dict[str, Any] = {
            "id": f"iphone:{serial}",
            "name": self._names.get(serial, "iPhone"),
            "kind": "iphone",
            "protocol": "AFC + ImageCaptureCore" if os_id() == "macos" else "AFC (USB)",
            "status": "ready",
            "mountPath": "/DCIM",
            "itemCount": 0,
            "totalBytes": 0,
            "readOnly": True,
        }
        try:
            session = await self.session(serial)
            info.update(
                name=session.name,
                model=session.model,
                productType=session.product_type,
                productVersion=session.product_version,
                statusMessage=f"{session.model} · iOS {session.product_version}",
            )
            info["itemCount"] = (await self.tree(serial)).count
            info["totalBytes"] = await self._total_bytes(session)
        except DeviceLocked as exc:
            info.update(name=exc.name or info["name"], status="locked", statusMessage=exc.message)
        except HelperError as exc:
            status = "disconnected" if exc.code == "disconnected" else "error"
            info.update(status=status, statusMessage=exc.message)
        return info

    async def _total_bytes(self, session: Session) -> int:
        """Sum of file sizes. A first scan of a huge camera roll keeps running past `totals_wait`."""

        async def total() -> int:
            session.total_bytes = sum(item["sizeBytes"] for item in await self.media(session.serial))
            return session.total_bytes

        task = self._totals.get(session.serial)
        if task is None or task.done():
            task = self._totals[session.serial] = asyncio.create_task(total())
        done, _ = await asyncio.wait({task}, timeout=self.totals_wait)
        return task.result() if done else session.total_bytes

    async def tree(self, device_id: str, refresh: bool = False) -> FolderScan:
        async def scan(session: Session) -> FolderScan:
            async with session.scan_lock:
                if refresh or session.tree is None or time.monotonic() > session.tree_expires:
                    session.tree = await self._scan_folder(session.afc, "DCIM")
                    session.tree_expires = time.monotonic() + TREE_TTL
                return session.tree

        return await self.call(device_id, scan)

    async def _scan_folder(self, afc: ReadOnlyAfc, path: str) -> FolderScan:
        scan = FolderScan(posixpath.basename(path), path)
        unknown = []
        for name in sorted(await afc.listdir("/" + path)):
            if is_junk(name):
                continue
            child, ext = f"{path}/{name}", extension(name)
            # Familiar extensions are files. AAE edit sidecars are common enough to skip the round trip too.
            if ext in FILE_MIME or ext == "aae":
                scan.files.append(child)
            else:
                unknown.append(child)
        for child in unknown:
            try:
                kind = (await afc.stat("/" + child)).get("st_ifmt")
                if kind == "S_IFDIR":
                    scan.children.append(await self._scan_folder(afc, child))
                elif kind == "S_IFREG":
                    scan.files.append(child)
            except AfcException as exc:
                log.warning("skipping unreadable entry %s: %s", child, exc)
        return scan

    async def folders(self, device_id: str, refresh: bool = False) -> list[dict[str, Any]]:
        """The folder tree with exact sizes. The stats behind them are shared with `media`."""
        sizes = {item["relativePath"]: item["sizeBytes"] for item in await self.media(device_id, refresh=refresh)}
        return [(await self.tree(device_id)).to_node(sizes)]

    async def media(self, device_id: str, folder: Optional[str] = None, refresh: bool = False) -> list[dict[str, Any]]:
        folder = clean_media_path(folder) if folder else "DCIM"
        scan = (await self.tree(device_id, refresh)).find(folder)
        if scan is None:
            raise HelperError(404, "not_found", "That folder is not on the iPhone.")
        paths = scan.all_files()

        async def collect(session: Session) -> list[dict[str, Any]]:
            limit = asyncio.Semaphore(STAT_CONCURRENCY)

            async def one(path: str) -> Optional[dict[str, Any]]:
                cached = session.stats.get(path)
                if refresh or cached is None or cached[0] < time.monotonic():
                    async with limit:
                        try:
                            cached = (time.monotonic() + STAT_TTL, await session.afc.stat("/" + path))
                        except AfcException:
                            session.stats.pop(path, None)
                            return None  # Deleted on the phone between listing and stat.
                    session.stats[path] = cached
                return self._item(session, path, cached[1]) if cached[1].get("st_ifmt") == "S_IFREG" else None

            tasks = [asyncio.create_task(one(path)) for path in paths]
            try:
                return [item for item in await asyncio.gather(*tasks) if item]
            finally:
                for task in tasks:
                    task.cancel()
                await asyncio.gather(*tasks, return_exceptions=True)

        items = await self.call(device_id, collect)
        items.sort(key=lambda item: (item["createdAt"], item["relativePath"]), reverse=True)
        return items

    def _item(self, session: Session, path: str, stat: dict[str, Any]) -> dict[str, Any]:
        device_id, ext = f"iphone:{session.serial}", extension(path)
        return {
            "id": media_id(device_id, path),
            "deviceId": device_id,
            "relativePath": path,
            "folderPath": posixpath.dirname(path),
            "filename": posixpath.basename(path),
            "kind": kind_of(path),
            "ext": ext,
            "mimeType": FILE_MIME.get(ext, DEFAULT_MIME),
            "sizeBytes": stat["st_size"],
            "createdAt": iso_utc(stat["st_birthtime"]),
            "modifiedAt": iso_utc(stat["st_mtime"]),
            # Duration, dimensions, codec... appear once /probe has been requested for the file.
            **session.probes.get((path, stat["st_size"]), {}),
        }


def media_id(device_id: str, path: str) -> str:
    """sha256("<deviceId>\\n<relativePath>")[:24]; `media-bridge` uses the same formula."""
    return hashlib.sha256(f"{device_id}\n{path}".encode()).hexdigest()[:24]


class RemoteFile:
    """A file on the iPhone opened read-only; survives one reconnect in the middle of a stream."""

    def __init__(self, manager: DeviceManager, device_id: str, path: str) -> None:
        self.manager = manager
        self.device_id = device_id
        self.path = path
        self.size = 0
        self.modified: Optional[datetime] = None
        self._session: Optional[Session] = None
        self._handle: Optional[int] = None

    async def stat(self) -> "RemoteFile":
        info = await self.manager.call(self.device_id, lambda session: session.afc.stat("/" + self.path))
        if info.get("st_ifmt") != "S_IFREG":
            raise HelperError(404, "not_found", "That path is not a file.")
        self.size, self.modified = info["st_size"], info["st_mtime"]
        return self

    @property
    def etag(self) -> str:
        stamp = int(self.modified.timestamp()) if self.modified else 0
        return f'"{self.size:x}-{stamp:x}"'

    async def pread(self, size: int, offset: int) -> bytes:
        async def read(session: Session) -> bytes:
            if self._handle is None or self._session is not session:
                self._session, self._handle = session, None
                self._handle = await session.afc.open_for_reading("/" + self.path)
            return await session.afc.pread(self._handle, size, offset)

        return await self.manager.call(self.device_id, read)

    async def close(self) -> None:
        session, handle = self._session, self._handle
        self._session = self._handle = None
        if session is None or handle is None or not session.afc.alive:
            return

        async def close_handle() -> None:
            with suppress(SessionLost, AfcException):
                await session.afc.close_handle(handle)

        # Shielded so a cancelled request cannot leak a file handle on the phone.
        await asyncio.shield(asyncio.create_task(close_handle()))


# --------------------------------------------------------------------------------------------------
# HTTP Range streaming
# --------------------------------------------------------------------------------------------------


def parse_range(header: Optional[str], size: int) -> Optional[tuple[int, int]]:
    """Inclusive (start, end), or None to send the whole file. Raises 416 when unsatisfiable."""
    match = re.fullmatch(r"\s*bytes\s*=\s*([0-9]*)\s*-\s*([0-9]*)\s*", header or "", re.IGNORECASE)
    if not match or match.group(1) == match.group(2) == "":
        return None  # Absent, malformed or multi-range: RFC 9110 lets a server ignore it.
    first, last = match.groups()
    if first == "":
        start, end = max(size - int(last), 0), size - 1
        if int(last) == 0:
            start = size
    else:
        start, end = int(first), min(int(last), size - 1) if last else size - 1
        if last and int(last) < start:
            return None
    if start >= size:
        raise HelperError(416, "range_not_satisfiable", "Requested range is outside the file.")
    return start, end


class AfcStreamResponse(Response):
    """Streams a byte range straight from the phone and stops reading once the client goes away."""

    def __init__(self, remote: RemoteFile, byte_range: Optional[tuple[int, int]], send_body: bool) -> None:
        self.remote = remote
        self.send_body = send_body
        self.start, self.end = byte_range or (0, remote.size - 1)
        self.background = None
        self.status_code = 206 if byte_range else 200
        mime = FILE_MIME.get(extension(remote.path), DEFAULT_MIME)
        headers = {
            "Accept-Ranges": "bytes",
            "Content-Length": str(self.end - self.start + 1),
            "Content-Type": mime,
            "ETag": remote.etag,
            # no-store keeps WebKit from writing the video to its own disk cache.
            "Cache-Control": "private, no-store",
            "X-Content-Type-Options": "nosniff",
        }
        if mime == PHOTO_MIME["svg"]:
            # Opened as a page, an SVG could run scripts that read the token from its own URL.
            headers["Content-Security-Policy"] = "sandbox"
        if byte_range:
            headers["Content-Range"] = f"bytes {self.start}-{self.end}/{remote.size}"
        self.init_headers(headers)

    async def __call__(self, scope: Any, receive: Any, send: Any) -> None:
        start_message = {"type": "http.response.start", "status": self.status_code, "headers": self.raw_headers}
        if not self.send_body or self.end < self.start:
            await send(start_message)
            await send({"type": "http.response.body", "body": b""})
            return

        async def disconnected() -> None:
            while (await receive())["type"] != "http.disconnect":
                pass

        watcher = asyncio.create_task(disconnected())
        offset, chunk_size = self.start, FIRST_CHUNK
        try:
            # Read before committing to a status line, so an open failure is still a clean JSON error.
            chunk = await self._read(chunk_size, offset)
            await send(start_message)
            while True:
                offset += len(chunk)
                more = offset <= self.end
                await send({"type": "http.response.body", "body": chunk, "more_body": more})
                if not more or watcher.done():
                    return
                chunk_size = min(chunk_size * 2, STREAM_CHUNK)
                chunk = await self._read(chunk_size, offset)
        finally:
            watcher.cancel()
            await self.remote.close()

    async def _read(self, size: int, offset: int) -> bytes:
        chunk = await self.remote.pread(min(size, self.end - offset + 1), offset)
        if not chunk:
            raise HelperError(502, "short_read", "The file changed on the iPhone while it was being read.")
        return chunk


# --------------------------------------------------------------------------------------------------
# Thumbnails and probing
# --------------------------------------------------------------------------------------------------


def find_tool(name: str) -> str:
    if tool := which(name):
        return tool
    raise HelperError(501, "tool_missing", f"{name} is not installed. Run: media-bridge check-tools")


async def run_tool(*command: str, timeout: float) -> tuple[int, bytes, bytes]:
    process = await asyncio.create_subprocess_exec(
        *command, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE, **tool_options()
    )
    try:
        out, err = await asyncio.wait_for(process.communicate(), timeout)
        return process.returncode or 0, out, err
    except (asyncio.TimeoutError, TimeoutError) as exc:
        raise HelperError(504, "tool_timeout", f"{os.path.basename(command[0])} timed out.") from exc
    finally:
        if process.returncode is None:
            with suppress(ProcessLookupError):
                process.kill()
            await process.wait()


async def read_bytes(remote: RemoteFile, limit: Optional[int] = None) -> bytes:
    size, data = min(remote.size, limit or remote.size), bytearray()
    try:
        while len(data) < size:
            chunk = await remote.pread(min(PULL_CHUNK, size - len(data)), len(data))
            if not chunk:
                break
            data += chunk
        return bytes(data)
    finally:
        await remote.close()


async def photo_thumbnail(remote: RemoteFile) -> bytes:
    ext = extension(remote.path)
    with tempfile.TemporaryDirectory(prefix="mosaic-thumb-") as scratch:
        source, target = f"{scratch}/in.{ext}", f"{scratch}/out.jpg"
        Path(source).write_bytes(await read_bytes(remote))
        dimensions = await asyncio.to_thread(photo_size, source, ext)
        size = min(THUMB_SIZE, max(dimensions or (THUMB_SIZE,)))  # sips would otherwise upscale small images.
        if await asyncio.to_thread(photo_to_jpeg, source, ext, target, size):
            return Path(target).read_bytes()
    raise HelperError(422, "undecodable", "This photo could not be decoded.")


async def video_thumbnail(stream_url: str) -> bytes:
    """ffmpeg seeks over HTTP Range, so only the index and one GOP ever cross the cable."""
    for seek in ("00:00:01", "0"):  # Clips shorter than a second have no frame at 1s.
        code, out, err = await run_tool(
            find_tool("ffmpeg"), "-nostdin", "-v", "error", "-ss", seek, "-i", stream_url, "-map", "0:v:0",
            "-frames:v", "1", "-vf", f"scale={THUMB_SIZE}:-2,format=yuvj420p", "-f", "image2pipe",
            "-vcodec", "mjpeg", "pipe:1", timeout=30,
        )  # fmt: skip
        if code == 0 and out:
            return out
    log.warning("video thumbnail failed: %s", re.sub(r"token=[^&\s]+", "token=***", err.decode("utf-8", "replace")))
    raise HelperError(422, "undecodable", "This video could not be decoded.")


def orientation_of(width: int, height: int) -> str:
    return "square" if width == height else "horizontal" if width > height else "vertical"


def summarize_probe(raw: dict[str, Any]) -> dict[str, Any]:
    """Clip metadata. Audio files only have a duration and codec; their cover art is not a video track."""
    streams = raw.get("streams", [])
    audio = next((s for s in streams if s.get("codec_type") == "audio"), None)
    video = next(
        (s for s in streams if s.get("codec_type") == "video" and not s.get("disposition", {}).get("attached_pic")), None
    )
    if video is None:
        if audio is None:
            raise HelperError(422, "undecodable", "No video or audio track was found.")
        duration = raw.get("format", {}).get("duration") or audio.get("duration")
        return {
            "codec": audio.get("codec_name", ""),
            "hasAudio": True,
            **({"durationSec": round(float(duration), 3)} if duration else {}),
        }
    width, height = int(video.get("width", 0)), int(video.get("height", 0))
    rotation = next((int(d["rotation"]) for d in video.get("side_data_list", []) if "rotation" in d), 0)
    if abs(rotation) % 180 == 90:  # iPhones store portrait clips as rotated landscape.
        width, height = height, width
    result: dict[str, Any] = {
        "width": width,
        "height": height,
        "codec": video.get("codec_name", ""),
        "orientation": orientation_of(width, height),
        "is4k": max(width, height) >= 3840,
        "hasAudio": audio is not None,
    }
    duration = raw.get("format", {}).get("duration") or video.get("duration")
    if duration:
        result["durationSec"] = round(float(duration), 3)
    numerator, _, denominator = (video.get("avg_frame_rate") or "0/0").partition("/")
    if float(numerator) and float(denominator or 1):
        result["fps"] = round(float(numerator) / float(denominator or 1), 2)
    return result


async def probe_clip(stream_url: str) -> dict[str, Any]:
    code, out, _ = await run_tool(
        find_tool("ffprobe"), "-v", "quiet", "-print_format", "json", "-show_format", "-show_streams", stream_url,
        timeout=30,
    )  # fmt: skip
    if code != 0:
        raise HelperError(422, "undecodable", "This clip could not be read.")
    return summarize_probe(json.loads(out))


async def probe_photo(remote: RemoteFile) -> dict[str, Any]:
    ext = extension(remote.path)
    with tempfile.TemporaryDirectory(prefix="mosaic-probe-") as scratch:
        source = f"{scratch}/in.{ext}"
        for limit in (PHOTO_HEADER_BYTES, None):  # The header is nearly always enough.
            Path(source).write_bytes(await read_bytes(remote, limit))
            if dimensions := await asyncio.to_thread(photo_size, source, ext):
                width, height = dimensions
                return {
                    "width": width,
                    "height": height,
                    "codec": ext,
                    "orientation": orientation_of(width, height),
                    "is4k": False,
                }
    raise HelperError(422, "undecodable", "This photo could not be read.")


# --------------------------------------------------------------------------------------------------
# Approved copies onto this computer
# --------------------------------------------------------------------------------------------------


class LocalCopy:
    """An atomic, hashed write on THIS COMPUTER, confined to a `.mosaic/selected_media/` directory."""

    FOLDER = (".mosaic", "selected_media")

    def __init__(self, dest: str) -> None:
        self.path = Path(os.path.normpath(dest))
        parents = [parent for parent in self.path.parents if parent.parts[-2:] == self.FOLDER]
        if not os.path.isabs(dest) or not parents:
            raise HelperError(400, "invalid_destination", "dest must be an absolute path inside .mosaic/selected_media/.")
        self.path.parent.mkdir(parents=True, exist_ok=True)
        root = parents[0].resolve()
        if root.parts[-2:] != self.FOLDER or not self.path.parent.resolve().is_relative_to(root):
            raise HelperError(400, "invalid_destination", "dest escapes .mosaic/selected_media/ through a symlink.")
        if self.path.is_symlink() or self.path.is_dir():
            raise HelperError(400, "invalid_destination", "dest is not a regular file.")
        self.part = self.path.with_name(f"{self.path.name}.{secrets.token_hex(4)}.part")
        self.sha = hashlib.sha256()
        self.size = 0
        self._file = open(self.part, "xb")

    def write(self, chunk: bytes) -> None:
        self._file.write(chunk)
        self.sha.update(chunk)
        self.size += len(chunk)

    def commit(self, expected_size: int) -> str:
        self._file.flush()
        os.fsync(self._file.fileno())
        self._file.close()
        if self.size != expected_size:
            raise HelperError(502, "short_read", "The copy is incomplete; nothing was saved.")
        with open(self.part, "rb") as written:
            on_disk = hashlib.file_digest(written, "sha256").hexdigest()
        if on_disk != self.sha.hexdigest():
            raise HelperError(500, "checksum_mismatch", "The copy did not match the original; nothing was saved.")
        os.replace(self.part, self.path)
        return on_disk

    def discard(self) -> None:
        self._file.close()
        self.part.unlink(missing_ok=True)


async def pull(manager: DeviceManager, device_id: str, path: str, dest: str) -> dict[str, Any]:
    remote = await RemoteFile(manager, device_id, clean_file_path(path)).stat()
    try:
        copy = LocalCopy(dest)
    except OSError as exc:
        raise HelperError(500, "local_write_failed", f"Could not write to .mosaic/selected_media/: {exc.strerror}") from exc
    try:
        if shutil.disk_usage(copy.path.parent).free < remote.size:
            raise HelperError(507, "disk_full", "There is not enough free space on this computer for that file.")
        while copy.size < remote.size:
            chunk = await remote.pread(min(PULL_CHUNK, remote.size - copy.size), copy.size)
            if not chunk:
                break
            await asyncio.to_thread(copy.write, chunk)
        sha256 = await asyncio.to_thread(copy.commit, remote.size)
        return {"ok": True, "dest": str(copy.path), "sizeBytes": copy.size, "sha256": sha256}
    except OSError as exc:
        raise HelperError(500, "local_write_failed", f"Could not write to .mosaic/selected_media/: {exc.strerror}") from exc
    finally:
        copy.discard()
        await remote.close()


# --------------------------------------------------------------------------------------------------
# HTTP server
# --------------------------------------------------------------------------------------------------


class TokenGuard:
    """Rejects any request without the session token. Plain ASGI, so streaming is untouched."""

    def __init__(self, app: Any, token: str) -> None:
        self.app = app
        self.token = token.encode()

    async def __call__(self, scope: Any, receive: Any, send: Any) -> None:
        if scope["type"] == "http" and not self._authorized(scope):
            error = HelperError(401, "unauthorized", "Missing or invalid token.")
            await JSONResponse(error.body(), status_code=401)(scope, receive, send)
            return
        await self.app(scope, receive, send)

    def _authorized(self, scope: Any) -> bool:
        offered = [value.encode() for value in parse_qs(scope["query_string"].decode("latin-1")).get("token", [])]
        for name, value in scope["headers"]:
            if name == b"authorization" and value[:7].lower() == b"bearer ":
                offered.append(value[7:].strip())
        return any(hmac.compare_digest(value, self.token) for value in offered)


def create_app(manager: DeviceManager, port: int, token: str) -> Any:
    photo_jobs, video_jobs, probe_jobs = asyncio.Semaphore(4), asyncio.Semaphore(3), asyncio.Semaphore(4)

    def device_url(action: str, serial: str, path: str) -> str:
        device = quote(bare_serial(serial), safe="")
        return f"http://127.0.0.1:{port}/devices/{device}/{action}?path={quote(path, safe='')}&token={quote(token, safe='')}"

    def with_urls(item: dict[str, Any]) -> dict[str, Any]:
        serial, path = item["deviceId"], item["relativePath"]
        thumb = device_url("thumb", serial, path) if item["kind"] in ("photo", "video") else ""
        return {**item, "thumbUrl": thumb, "streamUrl": device_url("stream", serial, path)}

    def truthy(request: Request, name: str) -> bool:
        return request.query_params.get(name, "").lower() in ("1", "true", "yes")

    def media_target(request: Request) -> tuple[str, str]:
        return request.path_params["serial"], clean_file_path(request.query_params.get("path", ""))

    async def health(_: Request) -> Response:
        try:
            attached: Optional[int] = len(await manager.attached())
        except Exception:
            attached = None
        return JSONResponse(
            {
                "ok": True,
                "service": "mosaic-iphone-afc",
                "readOnly": True,
                "port": port,
                "pid": os.getpid(),
                "usbmuxd": attached is not None,
                "attachedDevices": attached or 0,
                "warmSessions": len(manager.sessions),
            }
        )

    async def devices(_: Request) -> Response:
        return JSONResponse(await manager.list_devices())

    async def folders(request: Request) -> Response:
        return JSONResponse(await manager.folders(request.path_params["serial"], truthy(request, "refresh")))

    async def media(request: Request) -> Response:
        items = await manager.media(
            request.path_params["serial"], request.query_params.get("folder"), truthy(request, "refresh")
        )
        return JSONResponse([with_urls(item) for item in items])

    async def stream(request: Request) -> Response:
        serial, path = media_target(request)
        remote = await RemoteFile(manager, serial, path).stat()
        header = request.headers.get("range")
        if request.headers.get("if-range") not in (None, remote.etag):
            header = None
        try:
            byte_range = parse_range(header, remote.size)
        except HelperError as exc:
            headers = {"Content-Range": f"bytes */{remote.size}", "Accept-Ranges": "bytes"}
            return JSONResponse(exc.body(), status_code=416, headers=headers)
        return AfcStreamResponse(remote, byte_range, send_body=request.method != "HEAD")

    async def thumb(request: Request) -> Response:
        serial, path = media_target(request)
        kind = kind_of(path)
        if kind not in ("photo", "video"):
            raise HelperError(404, "no_thumbnail", "This kind of file has no thumbnail.")
        if kind == "video":
            async with video_jobs:
                data = await video_thumbnail(device_url("stream", serial, path))
        else:
            remote = await RemoteFile(manager, serial, path).stat()
            async with photo_jobs:
                data = await photo_thumbnail(remote)
        # Mosaic's own bounded LRU is the only place thumbnails may persist.
        return Response(data, media_type="image/jpeg", headers={"Cache-Control": "private, no-store"})

    async def probe(request: Request) -> Response:
        serial, path = media_target(request)
        kind = kind_of(path)
        if kind == "other":
            raise HelperError(415, "unsupported_type", "Only photos, videos and audio have metadata to read.")
        remote = await RemoteFile(manager, serial, path).stat()
        session = await manager.session(serial)
        key = (path, remote.size)
        if key not in session.probes:
            async with probe_jobs:
                session.probes[key] = (
                    await probe_photo(remote)
                    if kind == "photo"
                    else await probe_clip(device_url("stream", serial, path))
                )
        return JSONResponse({"relativePath": path, "sizeBytes": remote.size, **session.probes[key]})

    async def pull_file(request: Request) -> Response:
        try:
            body = await request.json()
            path, dest = body["path"], body["dest"]
            if not isinstance(path, str) or not isinstance(dest, str):
                raise TypeError
        except (ValueError, KeyError, TypeError) as exc:
            raise HelperError(400, "invalid_body", 'Expected JSON {"path": "DCIM/...", "dest": "/abs/..."}.') from exc
        return JSONResponse(await pull(manager, request.path_params["serial"], path, dest))

    async def on_error(_: Request, exc: Exception) -> Response:
        assert isinstance(exc, HelperError)
        return JSONResponse(exc.body(), status_code=exc.status)

    app = Starlette(
        routes=[
            Route("/health", health),
            Route("/devices", devices),
            Route("/devices/{serial}/folders", folders),
            Route("/devices/{serial}/media", media),
            Route("/devices/{serial}/stream", stream, methods=["GET", "HEAD"]),
            Route("/devices/{serial}/thumb", thumb),
            Route("/devices/{serial}/probe", probe),
            Route("/devices/{serial}/pull", pull_file, methods=["POST"]),
        ],
        exception_handlers={HelperError: on_error},
    )
    return TokenGuard(app, token)


def parent_watch() -> Callable[[], bool]:
    """A check that is true while the process that started this one is running."""
    parent = os.getppid()
    if os_id() != "windows":
        return lambda: os.getppid() == parent
    import ctypes

    # Windows keeps reporting a dead parent's pid, so hold a handle that shows when it ends.
    kernel32 = ctypes.WinDLL("kernel32")
    kernel32.OpenProcess.restype = ctypes.c_void_p
    kernel32.WaitForSingleObject.argtypes = (ctypes.c_void_p, ctypes.c_uint32)
    synchronize, wait_timeout = 0x00100000, 0x102
    handle = kernel32.OpenProcess(synchronize, False, parent)
    return lambda: not handle or kernel32.WaitForSingleObject(handle, 0) == wait_timeout


async def stop_with_parent(server: uvicorn.Server, parent_runs: Callable[[], bool]) -> None:
    """Mosaic stops this helper when it quits. This covers a crash or a force quit."""
    while parent_runs():
        await asyncio.sleep(1)
    server.should_exit = True


async def serve(port: int, token: str, include_network: bool) -> None:
    parent_runs = parent_watch()
    listener = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    if os_id() != "windows":  # There it would let another program take over the port.
        listener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    listener.bind(("127.0.0.1", port))
    port = listener.getsockname()[1]
    manager = DeviceManager(include_network, TOTALS_WAIT)
    config = uvicorn.Config(
        create_app(manager, port, token),
        log_level="warning",
        access_log=False,  # Request lines carry the token.
        lifespan="off",
        timeout_graceful_shutdown=2,
    )
    server = uvicorn.Server(config)
    listener.listen(128)  # Connections queue from here on, so the ready line below is truthful.
    ready = {"event": "ready", "baseUrl": f"http://127.0.0.1:{port}", "port": port, "token": token}
    print(json.dumps(ready), flush=True)
    watch = asyncio.create_task(stop_with_parent(server, parent_runs))
    try:
        await server.serve(sockets=[listener])
    finally:
        watch.cancel()
        await manager.close()


# --------------------------------------------------------------------------------------------------
# CLI
# --------------------------------------------------------------------------------------------------


async def run_command(args: argparse.Namespace) -> Any:
    manager = DeviceManager(args.include_network)
    try:
        if args.command == "devices":
            return await manager.list_devices()
        if args.command == "folders":
            return await manager.folders(args.serial)
        if args.command == "media":
            # There is no server behind these items, so there are no URLs to hand out.
            return [{**item, "thumbUrl": "", "streamUrl": ""} for item in await manager.media(args.serial, args.folder)]
        return await pull(manager, args.serial, args.remote_path, args.dest_path)
    finally:
        await manager.close()


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description="Read-only iPhone DCIM bridge for Mosaic.")
    parser.add_argument("--serve", action="store_true", help="run the loopback HTTP server")
    parser.add_argument("--port", type=int, default=0, help="loopback port (0 picks a free one)")
    parser.add_argument("--token", default=os.environ.get("MOSAIC_HELPER_TOKEN"), help="session token")
    parser.add_argument("--include-network", action="store_true", help="also use Wi-Fi paired devices")
    commands = parser.add_subparsers(dest="command")
    commands.add_parser("devices", help="list connected iPhones and iPads")
    commands.add_parser("folders", help="print the DCIM folder tree").add_argument("serial")
    media = commands.add_parser("media", help="list files")
    media.add_argument("serial")
    media.add_argument("--folder")
    puller = commands.add_parser("pull", help="copy one file into .mosaic/selected_media/ with SHA-256")
    puller.add_argument("serial")
    puller.add_argument("remote_path")
    puller.add_argument("dest_path")
    return parser


def main() -> int:
    sys.stdout.reconfigure(encoding="utf-8")  # Windows consoles default to a legacy code page.
    logging.basicConfig(level=logging.WARNING, stream=sys.stderr, format="%(name)s: %(message)s")
    parser = build_parser()
    args = parser.parse_args()
    if args.serve:
        with suppress(KeyboardInterrupt):
            asyncio.run(serve(args.port, args.token or secrets.token_hex(24), args.include_network))
        return 0
    if not args.command:
        parser.error("choose a command or pass --serve")
    try:
        print(json.dumps(asyncio.run(run_command(args)), indent=2, ensure_ascii=False))
        return 0
    except HelperError as exc:
        print(json.dumps(exc.body(), indent=2, ensure_ascii=False))
        return 1


if __name__ == "__main__":
    sys.exit(main())
