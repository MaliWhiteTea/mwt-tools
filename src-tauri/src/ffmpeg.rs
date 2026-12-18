//! Locating and running FFmpeg in a cross-platform way.
//!
//! Lookup order for each binary (`ffmpeg`, `ffprobe`):
//! 1. A bundled copy next to the app executable (`ffmpeg` / `ffmpeg.exe`),
//!    which is how the Windows build ships it.
//! 2. The system `PATH` (Arch: `pacman -S ffmpeg`).

use std::path::PathBuf;
use std::process::Command;

use serde::Serialize;

fn exe_name(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    }
}

/// Find a tool binary, preferring a bundled copy.
pub fn find_tool(name: &str) -> Option<PathBuf> {
    let file = exe_name(name);
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for candidate in [dir.join(&file), dir.join("binaries").join(&file)] {
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    which::which(name).ok()
}

/// Build a `Command` that does not flash a console window on Windows.
pub fn command(path: &PathBuf) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(path);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

#[derive(Serialize)]
pub struct FfmpegStatus {
    available: bool,
    path: Option<String>,
    version: Option<String>,
}

#[tauri::command]
pub fn ffmpeg_status() -> FfmpegStatus {
    let Some(path) = find_tool("ffmpeg") else {
        return FfmpegStatus { available: false, path: None, version: None };
    };
    let version = command(&path)
        .arg("-version")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| s.lines().next().map(str::to_string));
    FfmpegStatus {
        available: true,
        path: Some(path.to_string_lossy().into_owned()),
        version,
    }
}
