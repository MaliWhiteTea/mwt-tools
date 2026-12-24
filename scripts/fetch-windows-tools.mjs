// Downloads the adb and FFmpeg programs that ship inside the Windows installer
// into src-tauri/windows/tools. Versions and checksums are pinned.
// When changing a version, also update src-tauri/windows/THIRD-PARTY.txt.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const packages = [
  {
    url: "https://dl.google.com/android/repository/platform-tools_r37.0.4-win.zip",
    sha256: "03970b47fa3fa4115287c1ed1a47226bbee4d7af467abf42b31ddcdbac02722a",
    files: {
      "platform-tools/adb.exe": "adb.exe",
      "platform-tools/AdbWinApi.dll": "AdbWinApi.dll",
      "platform-tools/AdbWinUsbApi.dll": "AdbWinUsbApi.dll",
      "platform-tools/NOTICE.txt": "adb-NOTICE.txt",
    },
  },
  {
    url: "https://github.com/GyanD/codexffmpeg/releases/download/9.1/ffmpeg-9.1-essentials_build.zip",
    sha256: "b9bbbb3acece000cbeec994f856649354e52c773807841e78908374b24d658fd",
    files: {
      "ffmpeg-9.1-essentials_build/bin/ffmpeg.exe": "ffmpeg.exe",
      "ffmpeg-9.1-essentials_build/bin/ffprobe.exe": "ffprobe.exe",
      "ffmpeg-9.1-essentials_build/LICENSE": "ffmpeg-LICENSE.txt",
      "ffmpeg-9.1-essentials_build/README.txt": "ffmpeg-README.txt",
    },
  },
];

const target = fileURLToPath(new URL("../src-tauri/windows/tools/", import.meta.url));
mkdirSync(target, { recursive: true });

for (const { url, sha256, files } of packages) {
  // The checksum in the marker makes a version change download again.
  const marker = join(target, `.${sha256}`);
  if (existsSync(marker) && Object.values(files).every((f) => existsSync(join(target, f)))) continue;
  console.log(`Downloading ${url}`);
  const response = await fetch(url);
  if (!response.ok) throw new Error(`${url}: HTTP ${response.status}`);
  const data = Buffer.from(await response.arrayBuffer());
  const got = createHash("sha256").update(data).digest("hex");
  if (got !== sha256) throw new Error(`${url}: wrong checksum ${got}`);

  const temp = mkdtempSync(join(tmpdir(), "mwt-tools-"));
  try {
    const zip = join(temp, "package.zip");
    writeFileSync(zip, data);
    if (process.platform === "win32") {
      // The tar that comes with Windows reads zip files; Git's tar does not.
      execFileSync(join(process.env.SystemRoot, "System32", "tar.exe"), ["-xf", zip, "-C", temp, ...Object.keys(files)]);
    } else {
      execFileSync("unzip", ["-q", zip, ...Object.keys(files), "-d", temp]);
    }
    for (const [from, to] of Object.entries(files)) copyFileSync(join(temp, from), join(target, to));
  } finally {
    rmSync(temp, { recursive: true, force: true });
  }
  writeFileSync(marker, "");
}
console.log(`Windows tools are ready in ${target}`);
