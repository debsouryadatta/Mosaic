#!/usr/bin/env python3
"""Runs the real iphone_afc_helper.py against simulated iPhones.

Only usbmuxd/lockdownd are replaced. The genuine pymobiledevice3 AfcService talks to a socket server
that speaks the AFC wire protocol and logs every opcode it receives, so tests can prove that nothing
but reads ever reaches the phone. Run it with the interpreter that has pymobiledevice3.

FAKE_ROOT     directory that plays the phone's media partition (contains DCIM/)
FAKE_DEVICES  comma list of serial=ready|untrusted|passcode|denied|mux, optionally suffixed "@Network"
FAKE_OPLOG    file receiving one line per AFC operation
FAKE_DROP_AT  drop the connection (once) at the Nth positional read
"""

import asyncio
import os
import struct
import sys
import threading
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
import iphone_afc_helper as helper

from pymobiledevice3.exceptions import MuxException, PasswordRequiredError, UserDeniedPairingError
from pymobiledevice3.service_connection import ServiceConnection
from pymobiledevice3.usbmux import MuxDevice

ROOT = Path(os.environ["FAKE_ROOT"]).resolve()
OPLOG = os.environ.get("FAKE_OPLOG", os.devnull)
STATUS, DATA, READ_DIR, STAT, OPEN, OPEN_RES, CLOSE, PREAD = 1, 2, 3, 0x0A, 0x0D, 0x0E, 0x14, 0x27
drop_at = int(os.environ.get("FAKE_DROP_AT", "0"))
reads = 0


def status(code):
    return STATUS, struct.pack("<Q", code)


def handle(opcode, payload, handles):
    global reads
    text = lambda raw: raw.split(b"\0")[0].decode()
    if opcode in (READ_DIR, STAT):
        path = ROOT / text(payload).lstrip("/")
        if not path.exists():
            return status(8)
        if opcode == READ_DIR:
            return DATA, b"".join(n.encode() + b"\0" for n in [".", "..", *os.listdir(path)])
        info = path.stat()
        fields = {
            "st_size": info.st_size,
            "st_blocks": info.st_blocks,
            "st_nlink": 1,
            "st_ifmt": "S_IFDIR" if path.is_dir() else "S_IFREG",
            "st_mtime": info.st_mtime_ns,
            "st_birthtime": info.st_mtime_ns,
        }
        return DATA, b"".join(f"{k}\0{v}\0".encode() for k, v in fields.items())
    if opcode == OPEN:
        mode, path = struct.unpack("<Q", payload[:8])[0], ROOT / text(payload[8:]).lstrip("/")
        if mode != 1:
            return status(10)
        number = max(handles, default=0) + 1
        handles[number] = open(path, "rb")
        return OPEN_RES, struct.pack("<Q", number)
    if opcode == CLOSE:
        handles.pop(struct.unpack("<Q", payload)[0]).close()
        return status(0)
    if opcode == PREAD:
        reads += 1
        if reads == drop_at:
            raise ConnectionResetError
        number, size, offset = struct.unpack("<QQQ", payload)
        return DATA, os.pread(handles[number].fileno(), size, offset)
    return status(10)  # Permission denied: anything else would be a mutation.


async def client(reader, writer):
    handles = {}
    try:
        while True:
            _, total, _, number, opcode = struct.unpack("<8sQQQQ", await reader.readexactly(40))
            payload = await reader.readexactly(total - 40)
            with open(OPLOG, "a") as log:
                log.write(f"{opcode:#x} {struct.unpack('<Q', payload[:8])[0] if opcode == OPEN else ''}\n")
            kind, body = handle(opcode, payload, handles)
            writer.write(struct.pack("<8sQQQQ", b"CFA6LPAA", 40 + len(body), 40 + len(body), number, kind) + body)
            await writer.drain()
    except (asyncio.IncompleteReadError, ConnectionError):
        writer.close()


def start_afc_server():
    ready, port = threading.Event(), []

    async def run():
        server = await asyncio.start_server(client, "127.0.0.1", 0)
        port.append(server.sockets[0].getsockname()[1])
        ready.set()
        await server.serve_forever()

    threading.Thread(target=lambda: asyncio.run(run()), daemon=True).start()
    ready.wait()
    return port[0]


def devices():
    for entry in filter(None, os.environ.get("FAKE_DEVICES", "GOOD=ready").split(",")):
        serial, _, rest = entry.partition("=")
        state, _, link = rest.partition("@")
        yield serial, state, link or "USB"


class FakeLockdown:
    display_name = "iPhone 16 Pro"

    def __init__(self, serial, state):
        self.state = state
        self.paired = state != "untrusted"
        self.all_values = {"DeviceName": f"Phone {serial}", "ProductType": "iPhone17,1", "ProductVersion": "26.2"}

    async def start_lockdown_service(self, name, include_escrow_bag=False):
        assert name.startswith("com.apple.afc")
        if self.state == "passcode":
            raise PasswordRequiredError()
        return await ServiceConnection.create_using_tcp("127.0.0.1", AFC_PORT)

    async def close(self):
        pass


async def list_devices():
    return [MuxDevice(i, serial, link) for i, (serial, _, link) in enumerate(devices())]


async def create_using_usbmux(serial, autopair, connection_type):
    assert autopair is False, "Mosaic must never start pairing on its own"
    state = next(state for s, state, link in devices() if s == serial and link == connection_type)
    if state == "denied":
        raise UserDeniedPairingError()
    if state == "mux":
        raise MuxException("device went away")
    return FakeLockdown(serial, state)


if __name__ == "__main__":
    AFC_PORT = start_afc_server()
    helper.usbmux.list_devices = list_devices
    helper.create_using_usbmux = create_using_usbmux
    sys.exit(helper.main())
