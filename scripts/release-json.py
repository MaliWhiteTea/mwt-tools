#!/usr/bin/env python3
"""Lists the files that GitHub built, with their sizes and hashes, so that the
owner's computer can sign them without downloading them.
Usage: release-json.py <folder with one folder per artifact>"""

import hashlib
import json
import sys
from pathlib import Path

ARTIFACTS = {"linux-x86_64": "app-linux", "windows-x86_64": "app-windows", "windows-setup": "app-windows-setup", "android-arm64": "app-android"}

files = {}
for platform, artifact in ARTIFACTS.items():
    [path] = Path(sys.argv[1], artifact).iterdir()
    data = path.read_bytes()
    files[platform] = {"artifact": artifact, "name": path.name, "size": len(data), "sha256": hashlib.sha256(data).hexdigest()}
version = json.loads(Path(__file__).parent.with_name("package.json").read_text())["version"]
print(json.dumps({"version": version, "files": files}, indent=2))
