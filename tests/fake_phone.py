"""A pretend Android phone for automated tests, reachable with `adb connect`.

It speaks the device side of the adb protocol (shell v2, sync, tcpip and usb)
and runs the commands in this computer's own shell, with /sdcard as its storage.
On Windows that shell is Git Bash, whose files ignore upper/lower case just like
a phone's.

Usage: python fake_phone.py [port]
"""

import os
import queue
import socket
import struct
import subprocess
import sys
import threading
import time

PORT = int(sys.argv[1]) if len(sys.argv) > 1 else 5599
WINDOWS = os.name == "nt"
BASH = r"C:\Program Files\Git\usr\bin\bash.exe" if WINDOWS else "/bin/bash"
ROOT = r"C:\Program Files\Git" if WINDOWS else ""
MAX_DATA = 256 * 1024
PAUSE = 0.001  # Per block. Without it copies end before a test can cancel them.
SERIAL = "SAHTE123"
BANNER = b"device::ro.product.name=sahte;ro.product.model=Sahte Telefon;ro.product.device=sahte;features=shell_v2,cmd"


def own_ip():
    """This computer's network address. Nothing is sent."""
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
        s.connect(("192.0.2.1", 9))
        return s.getsockname()[0]


class Wireless:
    """The port a real phone opens after `adb tcpip` and closes after `adb usb`."""

    server, port, phones = None, 0, set()

    @classmethod
    def restart(cls, port):
        if cls.server:
            if not WINDOWS:  # Linux keeps the port open while accept() waits.
                cls.server.shutdown(socket.SHUT_RDWR)
            cls.server.close()
        cls.server, cls.port = None, port
        for phone in list(cls.phones):  # adbd restarts, so every connection drops.
            phone.drop()
        if port:
            cls.server = socket.create_server((own_ip(), port))
            threading.Thread(target=accept, args=(cls.server,), daemon=True).start()


def accept(server):
    while True:
        try:
            connection, _ = server.accept()
        except OSError:
            return
        connection.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        threading.Thread(target=Phone(connection).run, daemon=True).start()


def read_exact(sock, n):
    data = bytearray()
    while len(data) < n:
        part = sock.recv(n - len(data))
        if not part:
            raise EOFError
        data += part
    return bytes(data)


class Stream:
    """One service opened by the computer."""

    def __init__(self, phone, local, remote):
        self.phone, self.local, self.remote = phone, local, remote
        self.incoming, self.acks = queue.Queue(), queue.Queue()
        self.buffer = b""

    def read(self, n):
        while len(self.buffer) < n:
            part = self.incoming.get()
            if part is None:
                raise EOFError
            self.buffer += part
            self.phone.send(b"OKAY", self.local, self.remote)
        data, self.buffer = self.buffer[:n], self.buffer[n:]
        return data

    def write(self, data):
        for i in range(0, len(data), MAX_DATA):
            self.phone.send(b"WRTE", self.local, self.remote, data[i : i + MAX_DATA])
            if self.acks.get() is None:
                raise EOFError

    def closed(self):
        self.incoming.put(None)
        self.acks.put(None)


class Phone:
    def __init__(self, sock):
        self.sock, self.lock, self.streams = sock, threading.Lock(), {}
        Wireless.phones.add(self)

    def drop(self):
        try:
            self.sock.shutdown(socket.SHUT_RDWR)
        except OSError:
            pass

    def send(self, command, arg0, arg1, data=b""):
        magic = struct.unpack("<I", command)[0] ^ 0xFFFFFFFF
        with self.lock:
            self.sock.sendall(struct.pack("<4s5I", command, arg0, arg1, len(data), sum(data) & 0xFFFFFFFF, magic) + data)

    def run(self):
        next_id = 1
        try:
            while True:
                command, arg0, arg1, size, _, _ = struct.unpack("<4s5I", read_exact(self.sock, 24))
                data = read_exact(self.sock, size)
                if command == b"CNXN":
                    self.send(b"CNXN", 0x01000001, MAX_DATA, BANNER)
                elif command == b"OPEN":
                    stream = Stream(self, next_id, arg0)
                    self.streams[next_id] = stream
                    next_id += 1
                    threading.Thread(target=self.serve, args=(stream, data.rstrip(b"\0").decode()), daemon=True).start()
                elif arg1 in self.streams:
                    stream = self.streams[arg1]
                    if command == b"WRTE":
                        stream.incoming.put(data)
                    elif command == b"OKAY":
                        stream.acks.put(True)
                    elif command == b"CLSE":
                        stream.closed()
        except (EOFError, OSError):
            for stream in list(self.streams.values()):
                stream.closed()
        finally:
            Wireless.phones.discard(self)
            self.sock.close()

    def serve(self, stream, service):
        try:
            kind, _, rest = service.partition(":")
            if kind.split(",")[0] == "shell" and "v2" in kind:
                self.send(b"OKAY", stream.local, stream.remote)
                shell(stream, rest)
            elif kind == "sync":
                self.send(b"OKAY", stream.local, stream.remote)
                sync(stream)
            elif kind in ("tcpip", "usb"):
                self.send(b"OKAY", stream.local, stream.remote)
                stream.write(b"restarting\n")
                threading.Timer(0.3, Wireless.restart, [int(rest or 0)]).start()
            else:
                print("unknown service:", service, flush=True)
        except (EOFError, OSError):
            pass
        finally:
            self.streams.pop(stream.local, None)
            try:
                self.send(b"CLSE", stream.local, stream.remote)
            except OSError:
                pass


def shell(stream, script):
    env = {**os.environ, "LC_ALL": "C.UTF-8"}
    phone_commands = f"""
        getprop() {{ case $1 in ro.serialno) echo {SERIAL};; service.adb.tcp.port) echo {Wireless.port};; esac; }}
        ip() {{ echo '9: wlan0    inet {own_ip()}/24 scope global wlan0'; }}
    """
    source = f"export PATH=/usr/bin:$PATH\n{phone_commands}\n{script}\n".encode()
    done = subprocess.run([BASH, "--noprofile", "--norc"], input=source, capture_output=True, env=env)
    for kind, data in ((1, done.stdout), (2, done.stderr)):
        for i in range(0, len(data), 32768):
            part = data[i : i + 32768]
            stream.write(struct.pack("<BI", kind, len(part)) + part)
    stream.write(struct.pack("<BIB", 3, 1, done.returncode & 0xFF))


def sync(stream):
    while True:
        command, size = struct.unpack("<4sI", stream.read(8))
        if command == b"QUIT":
            return
        path = stream.read(size).decode()
        if command == b"SEND":
            path = path.rpartition(",")[0]
        try:
            if command == b"RECV":
                send_file(stream, ROOT + path)
            elif command == b"SEND":
                receive_file(stream, ROOT + path)
            else:
                raise OSError(f"unsupported: {command}")
        except EOFError:
            raise
        except OSError as e:
            message = str(e).encode()
            stream.write(struct.pack("<4sI", b"FAIL", len(message)) + message)
            return


def send_file(stream, path):
    with open(path, "rb") as f:
        while part := f.read(65536):
            time.sleep(PAUSE)
            stream.write(struct.pack("<4sI", b"DATA", len(part)) + part)
    stream.write(struct.pack("<4sI", b"DONE", 0))


def receive_file(stream, path):
    try:
        with open(path, "wb") as f:
            while True:
                command, value = struct.unpack("<4sI", stream.read(8))
                if command == b"DONE":
                    break
                time.sleep(PAUSE)
                f.write(stream.read(value))
    except EOFError:
        os.remove(path)  # A real phone also drops a file that was cut off.
        raise
    os.utime(path, (value, value))
    stream.write(struct.pack("<4sI", b"OKAY", 0))


try:
    os.makedirs(ROOT + "/sdcard", exist_ok=True)
except PermissionError:
    print("no /sdcard: only the wireless test will work", flush=True)
server = socket.create_server(("127.0.0.1", PORT))
print(f"fake phone on 127.0.0.1:{PORT}", flush=True)
accept(server)
