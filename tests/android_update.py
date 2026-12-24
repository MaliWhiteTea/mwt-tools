#!/usr/bin/env python3
"""Part of tests/android.sh: the app on the emulator finds a new version on a
local server. It must not use mobile data for it, must refuse a version that
somebody else signed, and must install a good one without asking.
Usage: android_update.py <test key> <signed apk with the test key>"""

import http.server
import json
import subprocess
import sys
import tempfile
import threading
import time
from functools import partial
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent.with_name("scripts")))
import publish  # noqa: E402

APP = "com.maliwhitetea.mwttools"
requests = []


class Handler(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *_):
        requests.append(self.path)


def adb(*command, **options):
    done = subprocess.run(["adb", *command], capture_output=True, text=True, **options)
    if done.returncode:
        raise SystemExit(f"FAILED: adb {' '.join(command)}\n{done.stdout}{done.stderr}")
    return done.stdout


def shell(command):
    return adb("shell", command)


def wait(what, check, seconds=90):
    end = time.time() + seconds
    while time.time() < end:
        if check():
            return print("ok:", what)
        time.sleep(1)
    raise SystemExit(f"FAILED: {what}\nrequests: {requests[-10:]}")


def installed():
    return next(line for line in shell(f"dumpsys package {APP}").splitlines() if "lastUpdateTime" in line)


def uses(dump, transport):
    default = next(line.split(":")[1].strip() for line in dump.splitlines() if "Active default network" in line)
    return any(f"network{{{default}}}" in line and f"Transports: {transport}" in line for line in dump.splitlines())


def look():
    """What Android does every few hours."""
    requests.clear()
    print(shell(f"cmd jobscheduler run -f {APP} 1").strip())
    wait("the app looks for updates", lambda: any("latest.json" in r for r in requests))


def main(key, apk):
    apk = Path(apk).read_bytes()
    root = Path(tempfile.mkdtemp())
    site = root / "updates"
    site.mkdir()
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), partial(Handler, directory=str(root)))
    threading.Thread(target=server.serve_forever, daemon=True).start()

    def offer(version, signer):
        (site / version).mkdir()
        (site / version / "app.apk").write_bytes(apk)
        file = {"name": f"{version}/app.apk", "size": len(apk), "sha256": publish.sha256(apk)}
        (site / "latest.json").write_text(publish.sign(signer, {"app": "mwt-tools", "version": version, "files": {"android-arm64": file}}))

    # A paired computer that is never there. 10.0.2.2 is this machine.
    adb("root")
    adb("wait-for-device")
    shell(f"am force-stop {APP}")
    peer = {"id": publish.public_key(key), "name": "Bilgisayar", "kind": "pc", "addrs": [], "finger_key": None}
    peers = json.dumps({"peers": [peer], "relay": {"url": f"http://10.0.2.2:{server.server_port}", "token": None}})
    data = f"/data/data/{APP}/files"
    owner = shell(f"stat -c %U {data}").strip()
    subprocess.run(["adb", "shell", f"cat > {data}/peers.json"], input=peers, text=True, check=True)
    shell(f"chown {owner}:{owner} {data}/peers.json && restorecon {data}/peers.json")
    # A stopped app does nothing until it is opened again.
    shell(f"am start -W -n {APP}/.MainActivity")
    time.sleep(5)
    shell("input keyevent HOME")
    # What the user allows once in the settings.
    shell(f"appops set {APP} REQUEST_INSTALL_PACKAGES allow")

    def expensive(yes):
        transport = "CELLULAR" if yes else "WIFI"
        # The line of the default network names it and says what it can do.
        dump = lambda: shell("dumpsys connectivity")  # noqa: E731
        for attempt in range(4):
            shell("svc data enable")
            shell(f"svc wifi {'disable' if yes else 'enable'}")
            end = time.time() + 45
            while time.time() < end and not uses(dump(), transport):
                time.sleep(1)
            if uses(dump(), transport):
                break
            # The emulated mobile network sometimes does not come up by itself.
            print(f"no {transport} yet, turning the radios off and on")
            shell("cmd connectivity airplane-mode enable")
            time.sleep(5)
            shell("cmd connectivity airplane-mode disable")
        wait(f"the phone uses {transport}", lambda: uses(dump(), transport))
        time.sleep(3)

    before = installed()
    offer("90.0.0", key)
    expensive(True)
    look()
    time.sleep(10)
    assert not any("app.apk" in r for r in requests), "downloaded over a connection that costs money"
    print("ok: mobile data is not used without asking")

    expensive(False)
    other = root / "other.pem"
    publish.run("openssl", "genpkey", "-algorithm", "ed25519", "-out", other)
    offer("91.0.0", other)
    look()
    time.sleep(10)
    assert not any("app.apk" in r for r in requests) and installed() == before
    print("ok: a version with another signature is ignored")

    offer("92.0.0", key)
    look()
    wait("the new version is installed without a question", lambda: installed() != before)
    wait("the connection is running again", lambda: "LinkService" in shell(f"dumpsys activity services {APP}"))


if __name__ == "__main__":
    main(*sys.argv[1:3])
