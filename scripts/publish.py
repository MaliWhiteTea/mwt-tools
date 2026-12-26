#!/usr/bin/env python3
"""Publishes a new version of the apps, without anybody's help.

GitHub builds and tests every push. When a new version is on main and its tests
passed, this script signs it on the owner's computer and puts it on the owner's
server, where the installed apps find it. The keys never leave this computer.
The large files go from GitHub straight to the server; only the Android app has
to come here, because Android's signature is made over the whole file.

    publish.py              publish if there is something new (what the timer does)
    publish.py --now        the same, without asking about mobile data
    publish.py install      run every hour from now on
    publish.py uninstall    stop doing that
    publish.py withdraw     no longer offer the current version to the apps

Everything private is in ~/.config/mwt-tools/publish.json:
    {"ssh": ["ssh", "-i", "…", "user@server"], "url": "https://relay.example.com"}
"""

import datetime
import hashlib
import io
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import urllib.error
import urllib.request
import zipfile
from pathlib import Path

REPO = "MaliWhiteTea/mwt-tools"
HOME = Path.home()
CONFIG = HOME / ".config/mwt-tools/publish.json"
KEYS = HOME / ".config/mwt-tools-android"  # The whole folder is worth a backup.
STATE = HOME / ".local/state/mwt-tools/publish.json"
INSTALLED = HOME / ".local/share/mwt-tools-publish/publish.py"
UNITS = HOME / ".config/systemd/user"
SDK = Path(os.environ.get("ANDROID_HOME", HOME / "Android/Sdk"))
REMOTE = "/var/www/mwt-updates"
APK = "MWT-Tools.apk"
# The names on the server.
NAMES = {"linux-x86_64": "mwt-tools", "windows-x86_64": "mwt-tools.exe", "windows-setup": "MWT-Tools-setup.exe", "android-arm64": APK}

# Runs on the server. It only touches its own folder, and the apps see the new
# version only after every file has been checked.
SERVER = r'''
import hashlib, io, json, os, pathlib, shutil, urllib.request, zipfile
def publish(root, version, files, latest):
    root = pathlib.Path(root)
    new, coming = root / version, root / ".coming"
    new.mkdir(exist_ok=True)
    for f in files:
        name = f["name"].split("/")[1]
        if f["url"]:
            with urllib.request.urlopen(f["url"], timeout=60) as answer:
                archive = zipfile.ZipFile(io.BytesIO(answer.read()))
            data = archive.read(f["member"])
        else:
            data = (coming / name).read_bytes()
        if len(data) != f["size"] or hashlib.sha256(data).hexdigest() != f["sha256"]:
            raise SystemExit(name + " is not the file that was signed")
        (new / name).write_bytes(data)
        # For a new device: always the same address.
        (root / (name + ".tmp")).unlink(missing_ok=True)
        os.link(new / name, root / (name + ".tmp"))
        os.replace(root / (name + ".tmp"), root / name)
    (root / "latest.tmp").write_text(latest)
    os.replace(root / "latest.tmp", root / "latest.json")
    shutil.rmtree(coming, ignore_errors=True)
    versions = [d for d in root.iterdir() if d.is_dir() and d.name.replace(".", "").isdigit()]
    for old in sorted(versions, key=lambda d: [int(n) for n in d.name.split(".")])[:-3]:
        shutil.rmtree(old)
'''


class Stop(Exception):
    """Nothing can be published now, for a reason worth showing."""


def run(*command, **options):
    done = subprocess.run([str(c) for c in command], capture_output=True, **options)
    if done.returncode:
        raise Stop(f"{command[0]}: {done.stderr.decode(errors='replace').strip()[-400:]}")
    return done.stdout


def number(version):
    if not re.fullmatch(r"\d{1,4}\.\d{1,2}\.\d{1,2}", version):
        raise Stop(f"Sürüm numarası okunamadı: {version}")
    return [int(n) for n in version.split(".")]


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def sign(key, manifest):
    """latest.json: the manifest as text and an Ed25519 signature of it."""
    text = json.dumps(manifest, sort_keys=True)
    with tempfile.NamedTemporaryFile(delete=False) as file:
        file.write(text.encode())
    try:
        signature = run("openssl", "pkeyutl", "-sign", "-rawin", "-inkey", key, "-in", file.name)
    finally:
        os.unlink(file.name)
    return json.dumps({"manifest": text, "signature": signature.hex()})


def public_key(key):
    return run("openssl", "pkey", "-in", key, "-pubout", "-outform", "DER")[-32:].hex()


# ------------------------------------------------------------------ GitHub


def github(path, *more):
    return run("gh", "api", f"repos/{REPO}/{path}", *more)


def artifact(artifacts, name):
    found = [a for a in artifacts if a["name"] == name and not a["expired"]]
    if not found:
        raise Stop(f"GitHub'da {name} paketi yok (süresi dolmuş olabilir). Derlemeyi yeniden çalıştır.")
    # Running failed jobs again leaves the packages of the first try there too.
    return max(found, key=lambda a: a["created_at"])


def unpack(artifacts, name):
    archive = zipfile.ZipFile(io.BytesIO(github(f"actions/artifacts/{artifact(artifacts, name)['id']}/zip")))
    [member] = archive.namelist()
    return archive.read(member)


def short_lived_url(artifacts, name):
    """An address that works for a minute, so that the server needs no GitHub account."""

    class Stay(urllib.request.HTTPRedirectHandler):
        def redirect_request(self, *_):
            return None

    token = run("gh", "auth", "token").decode().strip()
    url = f"https://api.github.com/repos/{REPO}/actions/artifacts/{artifact(artifacts, name)['id']}/zip"
    try:
        urllib.request.build_opener(Stay).open(urllib.request.Request(url, headers={"Authorization": f"Bearer {token}"}), timeout=30)
    except urllib.error.HTTPError as answer:
        if answer.code == 302:
            return answer.headers["Location"]
    raise Stop("GitHub indirme adresi vermedi.")


# ------------------------------------------------------------ this computer


def notify(title, text, button=None):
    """With a button, waits and tells whether it was pressed."""
    command = ["notify-send", "--app-name=MWT Tools", title, text]
    if button:
        command += ["--urgency=critical", f"--action=yes={button}"]
    try:
        return subprocess.run(command, capture_output=True).stdout.strip() == b"yes"
    except FileNotFoundError:
        return False


def metered():
    get = ["busctl", "get-property", "org.freedesktop.NetworkManager", "/org/freedesktop/NetworkManager"]
    try:
        answer = subprocess.run([*get, "org.freedesktop.NetworkManager", "Metered"], capture_output=True).stdout.strip()
    except FileNotFoundError:
        return True
    return answer not in (b"u 2", b"u 4")


def load(path):
    return json.loads(path.read_text()) if path.exists() else {}


def remember(**change):
    STATE.parent.mkdir(parents=True, exist_ok=True)
    STATE.write_text(json.dumps(load(STATE) | change))


def sign_apk(unsigned):
    """Signs with the key that the installed app was signed with."""
    settings = dict(line.split("=", 1) for line in (KEYS / "keystore.properties").read_text().split("\n") if "=" in line)
    tools = max((SDK / "build-tools").iterdir(), key=lambda d: [int(n) for n in re.findall(r"\d+", d.name)])
    with tempfile.TemporaryDirectory() as folder:
        before, after = Path(folder, "before.apk"), Path(folder, APK)
        before.write_bytes(unsigned)
        password = {"env": os.environ | {"MWT_STORE_PASSWORD": settings["storePassword"].strip()}}
        run(
            tools / "apksigner", "sign", "--ks", settings["storeFile"].strip(), "--ks-key-alias", settings["keyAlias"].strip(),
            "--ks-pass", "env:MWT_STORE_PASSWORD", "--key-pass", "env:MWT_STORE_PASSWORD", "--out", after, before, **password,
        )
        run(tools / "apksigner", "verify", after)
        return after.read_bytes()


# -------------------------------------------------------------------- work


def latest(config):
    """The version that the apps are offered now."""
    try:
        with urllib.request.urlopen(f"{config['url'].rstrip('/')}/updates/latest.json", timeout=30) as answer:
            return json.loads(json.loads(answer.read())["manifest"])["version"]
    except urllib.error.HTTPError as error:
        if error.code == 404:
            return "0.0.0"
        raise


def publish(ask):
    config, state = load(CONFIG), load(STATE)
    if not config:
        raise Stop(f"{CONFIG} yok.")
    # Costs a few kilobytes, which matters because this runs every hour.
    commit = github("commits/main", "-H", "Accept: application/vnd.github.sha").decode().strip()
    if commit == state.get("commit"):
        return print("Yeni bir şey yok.")
    # Only what this repository's own main branch built, never a pull request.
    runs = json.loads(github(f"actions/workflows/build.yml/runs?branch=main&event=push&head_sha={commit}"))["workflow_runs"]
    runs = [r for r in runs if r["head_repository"]["full_name"] == REPO and r["head_sha"] == commit]
    if not runs or runs[0]["status"] != "completed":
        return print("GitHub henüz derliyor.")
    if runs[0]["conclusion"] != "success":
        if state.get("failed") != runs[0]["id"]:
            notify("MWT Tools yayınlanmadı", "Son değişikliklerin testleri geçmedi. Cihazlar eski sürümde kalıyor.")
            remember(failed=runs[0]["id"])
        return print("Testler geçmedi:", runs[0]["html_url"])

    artifacts = json.loads(github(f"actions/runs/{runs[0]['id']}/artifacts?per_page=100"))["artifacts"]
    release = json.loads(unpack(artifacts, "release"))
    version = release["version"]
    today = str(datetime.date.today())
    try:
        offered = latest(config)
    except OSError as error:
        # GitHub answered, so there is internet, but this network does not let
        # us through to the server. Nobody would notice that otherwise.
        if state.get("unreachable") != today and number(version) > number(state.get("version", "0.0.0")):
            notify(f"MWT Tools {version} yayınlanamıyor", "Bu ağdan güncelleme sunucusuna ulaşılamıyor. Başka bir ağda ya da hotspot'ta kendiliğinden yeniden denenir.")
            remember(unreachable=today)
        raise Stop(f"Sunucuya bu ağdan ulaşılamıyor: {error}")
    if number(version) <= max(number(offered), number(state.get("version", "0.0.0"))):
        remember(commit=commit)
        return print(f"Sürüm numarası değişmemiş ({version}).")

    apk_size = artifact(artifacts, "app-android")["size_in_bytes"]
    if ask and metered():
        if state.get("asked") == [version, today]:
            return print("Bugün zaten soruldu.")
        # The Android app travels here and back.
        cost = f"İnternetin mobil veri olabilir. Yayınlamak yaklaşık {round(2 * apk_size / 1e6)} MB harcar."
        answer = notify(f"MWT Tools {version} yayınlanmaya hazır", cost, "Yayınla")
        # Only now: a question that a shutdown took away is asked again.
        remember(asked=[version, today])
        if not answer:
            return print("Mobil veri için izin verilmedi.")

    print(f"{version} yayınlanıyor.")
    unsigned = unpack(artifacts, "app-android")
    if sha256(unsigned) != release["files"]["android-arm64"]["sha256"]:
        raise Stop("Telefon uygulaması eksik indi.")
    apk = sign_apk(unsigned)
    run(*config["ssh"], f"mkdir -p {REMOTE}/.coming && cat > {REMOTE}/.coming/{APK}", input=apk)

    files = {}
    for platform, file in release["files"].items():
        files[platform] = {"name": f"{version}/{NAMES[platform]}", "size": file["size"], "sha256": file["sha256"]}
    files["android-arm64"] = {"name": f"{version}/{APK}", "size": len(apk), "sha256": sha256(apk)}
    signed = sign(KEYS / "update-key.pem", {"app": "mwt-tools", "version": version, "files": files})
    jobs = []
    for platform, file in files.items():
        source = release["files"][platform]
        url = None if platform == "android-arm64" else short_lived_url(artifacts, source["artifact"])
        jobs.append(file | {"url": url, "member": source["name"]})
    # JSON inside JSON is also a valid Python string.
    arguments = json.dumps(json.dumps([REMOTE, version, jobs, signed]))
    run(*config["ssh"], "python3 -", input=f"{SERVER}\npublish(*json.loads({arguments}))\n".encode())
    if latest(config) != version:
        raise Stop("Sunucu yeni sürümü göstermiyor.")
    remember(commit=commit, version=version)
    notify(f"MWT Tools {version} yayınlandı", "Cihazların birkaç saat içinde kendini günceller.")
    print("Yayınlandı.")


def withdraw():
    run(*load(CONFIG)["ssh"], f"rm -f {REMOTE}/latest.json")
    print("Cihazlara artık yeni sürüm sunulmuyor. Düzeltmeyi daha yüksek bir sürüm numarasıyla main'e ekle.")


def install():
    INSTALLED.parent.mkdir(parents=True, exist_ok=True)
    UNITS.mkdir(parents=True, exist_ok=True)
    # A copy, because the repository may have another branch checked out.
    shutil.copy(__file__, INSTALLED)
    (UNITS / "mwt-tools-publish.service").write_text(
        "[Unit]\nDescription=Publish new versions of MWT Tools\n\n"
        f"[Service]\nType=oneshot\nExecStart=/usr/bin/python3 {INSTALLED}\nTimeoutStartSec=infinity\nNice=10\n"
    )
    (UNITS / "mwt-tools-publish.timer").write_text(
        "[Unit]\nDescription=Look for a new version of MWT Tools every hour\n\n"
        "[Timer]\nOnStartupSec=5min\nOnUnitInactiveSec=1h\n\n[Install]\nWantedBy=timers.target\n"
    )
    run("systemctl", "--user", "daemon-reload")
    run("systemctl", "--user", "enable", "--now", "mwt-tools-publish.timer")
    print("Kuruldu. Yeni sürümler artık saatte bir denetlenip kendiliğinden yayınlanır.")


def uninstall():
    run("systemctl", "--user", "disable", "--now", "mwt-tools-publish.timer")
    for unit in ("service", "timer"):
        (UNITS / f"mwt-tools-publish.{unit}").unlink(missing_ok=True)
    print("Kaldırıldı.")


if __name__ == "__main__":
    arguments = sys.argv[1:]
    jobs = {"install": install, "uninstall": uninstall, "withdraw": withdraw, "--now": lambda: publish(ask=False)}
    if arguments and arguments[0] not in jobs:
        sys.exit(__doc__)
    try:
        jobs[arguments[0]]() if arguments else publish(ask=True)
    except (Stop, OSError) as error:
        # Usually no internet. The next run tries again.
        sys.exit(f"Yayınlanamadı: {error}")
