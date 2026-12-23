#!/usr/bin/env python3
"""Lets an installed app update itself from a local server: a good version, a
broken one that has to be undone, and one that somebody else signed.

    update.py key <file>             make a key; prints the public half, which
                                     the app is built with (MWT_UPDATE_KEY)
    update.py run <file> <program>   the test; <program> must be such a build

On Windows <program> is the installed one. On Linux it is copied into a
temporary home folder. Run it in dbus-run-session, so that it does not meet an
app that is already running."""

import functools
import http.server
import json
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent.with_name("scripts")))
import publish  # noqa: E402

WINDOWS = os.name == "nt"
PLATFORM = "windows-x86_64" if WINDOWS else "linux-x86_64"
requests = []


class Handler(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *_):
        requests.append(self.path)


def wait(what, check, seconds=90):
    end = time.time() + seconds
    while time.time() < end:
        if check():
            return print("ok:", what, flush=True)
        time.sleep(0.5)
    raise SystemExit(f"FAILED: {what}\nrequests: {requests[-10:]}")


def running(program):
    """Process ids of this very file."""
    if WINDOWS:
        script = f"(Get-Process | Where-Object Path -eq '{program}').Id"
        return subprocess.run(["powershell", "-NoProfile", "-Command", script], capture_output=True, text=True).stdout.split()
    found = []
    for proc in Path("/proc").glob("[0-9]*"):
        try:
            if os.readlink(proc / "exe") == str(program):
                found.append(proc.name)
        except OSError:
            pass
    return found


def main(key, program):
    work = Path(tempfile.mkdtemp())
    environment = dict(os.environ)
    if WINDOWS:
        installed = Path(program)
        data = Path(os.environ["LOCALAPPDATA"], "com.maliwhitetea.mwttools")
    else:
        share = work / "share"
        data = share / "com.maliwhitetea.mwttools"
        installed = share / "mwt-tools/mwt-tools"
        installed.parent.mkdir(parents=True)
        shutil.copy(program, installed)
        # Decides whether the internet connection seems to cost money.
        (work / "bin").mkdir()
        busctl = work / "bin/busctl"
        busctl.write_text("#!/bin/sh\necho u 3\n")
        busctl.chmod(0o755)
        environment |= {
            "HOME": str(work), "XDG_DATA_HOME": str(share), "XDG_CONFIG_HOME": str(work / "config"), "XDG_CACHE_HOME": str(work / "cache"),
            "PATH": f"{work / 'bin'}:{os.environ['PATH']}",
        }
    site = work / "site/updates"
    site.mkdir(parents=True)
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(Handler, directory=str(site.parent)))
    threading.Thread(target=server.serve_forever, daemon=True).start()

    # A paired phone that is never there; the relay is where updates come from.
    (data / "devices").mkdir(parents=True, exist_ok=True)
    peer = {"id": publish.public_key(key), "name": "Telefon", "kind": "phone", "addrs": [], "finger_key": None}
    relay = {"url": f"http://127.0.0.1:{server.server_port}", "token": None}
    (data / "devices/peers.json").write_text(json.dumps({"peers": [peer], "relay": relay}))

    def offer(version, content, signer=key):
        (site / version).mkdir()
        (site / version / "app").write_bytes(content)
        file = {"name": f"{version}/app", "size": len(content), "sha256": publish.sha256(content)}
        text = publish.sign(signer, {"app": "mwt-tools", "version": version, "files": {PLATFORM: file}})
        (site / "new").write_text(text)
        os.replace(site / "new", site / "latest.json")

    def asked(path):
        return any(path in r for r in requests)

    original = installed.read_bytes()
    # The same program still runs with something added at its end.
    good = original + b"good"
    try:
        offer("90.0.0", good)
        subprocess.Popen([str(installed), "--hidden"], env=environment)
        wait("the app looks for updates", lambda: asked("latest.json"))
        if not WINDOWS:
            time.sleep(8)
            assert not asked("90.0.0/app"), "downloaded over a connection that may cost money"
            print("ok: mobile data is not used without asking")
            busctl.write_text("#!/bin/sh\necho u 4\n")
        wait("the new version is in place", lambda: installed.read_bytes() == good)
        wait("it runs, and the old one is done watching", lambda: running(installed) and not running(beside(installed)))
        assert beside(installed).read_bytes() == original

        other = work / "other.pem"
        make_key(other)
        requests.clear()
        offer("91.0.0", original + b"fake", signer=other)
        wait("the app looks again", lambda: len([r for r in requests if "latest.json" in r]) > 2)
        assert not asked("91.0.0/app"), "somebody else's version was downloaded"
        print("ok: a version with another signature is ignored")

        offer("92.0.0", b"#!/bin/sh\nexit 1\n")
        wait("the broken version was tried", lambda: json.loads((data / "updates/state.json").read_text())["attempted"] == "92.0.0")
        wait("the previous version is back", lambda: installed.read_bytes() == good and running(installed), 120)
        requests.clear()
        time.sleep(15)
        assert asked("latest.json") and running(installed) and installed.read_bytes() == good
        print("ok: it stays, and the broken version is not tried again")
    finally:
        for program in (installed, beside(installed)):
            for pid in running(program):
                os.kill(int(pid), signal.SIGTERM)
        server.shutdown()
        time.sleep(1)
        shutil.rmtree(work, ignore_errors=True)


def beside(program):
    return program.with_name("mwt-tools.previous" + program.suffix)


def make_key(path):
    publish.run("openssl", "genpkey", "-algorithm", "ed25519", "-out", path)


if __name__ == "__main__":
    if sys.argv[1] == "key":
        make_key(sys.argv[2])
        print(publish.public_key(sys.argv[2]))
    else:
        main(*sys.argv[2:4])
