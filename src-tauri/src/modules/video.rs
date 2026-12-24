//! Video category: probe a file and export it with a new speed / audio setting.

use std::io::{BufRead, BufReader};
use std::process::{Child, Stdio};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State};

use crate::ffmpeg::{command, find_tool};

/// Lowest supported speed. There is no upper limit; only a sanity cap so the
/// output never ends up with zero frames.
pub const MIN_SPEED: f64 = 0.01;
pub const MAX_SPEED: f64 = 10_000.0;

fn sanitize_speed(speed: f64) -> Result<f64, String> {
    if !speed.is_finite() || speed <= 0.0 {
        return Err("Geçersiz hız değeri.".into());
    }
    Ok(speed.clamp(MIN_SPEED, MAX_SPEED))
}

#[derive(Default)]
pub struct ExportState {
    child: Arc<Mutex<Option<Child>>>,
    cancelled: Arc<Mutex<bool>>,
}

impl ExportState {
    #[cfg(any(target_os = "linux", windows))]
    pub fn running(&self) -> bool {
        self.child.lock().unwrap().is_some()
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoInfo {
    duration: Option<f64>,
    has_audio: bool,
    width: Option<u32>,
    height: Option<u32>,
}

#[tauri::command]
pub async fn probe_video(path: String) -> Result<VideoInfo, String> {
    tauri::async_runtime::spawn_blocking(move || probe(&path))
        .await
        .map_err(|e| e.to_string())?
}

fn probe(path: &str) -> Result<VideoInfo, String> {
    let ffprobe = find_tool("ffprobe").ok_or("ffprobe bulunamadı")?;
    let out = command(&ffprobe)
        .args(["-v", "error", "-print_format", "json", "-show_format", "-show_streams", path])
        .output()
        .map_err(|e| format!("ffprobe çalıştırılamadı: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    let json: serde_json::Value =
        serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())?;
    let streams = json["streams"].as_array().cloned().unwrap_or_default();
    let video = streams.iter().find(|s| s["codec_type"] == "video");
    Ok(VideoInfo {
        duration: json["format"]["duration"].as_str().and_then(|d| d.parse().ok()),
        has_audio: streams.iter().any(|s| s["codec_type"] == "audio"),
        width: video.and_then(|v| v["width"].as_u64()).map(|v| v as u32),
        height: video.and_then(|v| v["height"].as_u64()).map(|v| v as u32),
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportOptions {
    input: String,
    output: String,
    speed: f64,
    mute: bool,
    /// Source duration in seconds, used for progress reporting.
    duration: Option<f64>,
    has_audio: bool,
}

#[derive(Clone, Serialize)]
struct Progress {
    /// 0.0 – 1.0, or null when the duration is unknown.
    ratio: Option<f64>,
    seconds: f64,
}

/// `atempo` sounds best between 0.5 and 2.0, so chain several for larger changes
/// (100x becomes 6 x 2.0 and a final 1.5625).
fn atempo_chain(speed: f64) -> String {
    let mut parts = Vec::new();
    let mut s = speed;
    while s > 2.0 {
        parts.push("atempo=2.0".to_string());
        s /= 2.0;
    }
    while s < 0.5 {
        parts.push("atempo=0.5".to_string());
        s /= 0.5;
    }
    parts.push(format!("atempo={s:.6}"));
    parts.join(",")
}

pub fn build_args(o: &ExportOptions, speed: f64) -> Vec<String> {
    let mut a: Vec<String> = vec![
        "-y".into(),
        "-hide_banner".into(),
        "-nostats".into(),
        "-progress".into(),
        "pipe:1".into(),
        "-i".into(),
        o.input.clone(),
        "-map".into(),
        "0:v:0".into(),
        "-filter:v".into(),
        format!("setpts=PTS/{speed:.6}"),
        "-c:v".into(),
        "libx264".into(),
        "-preset".into(),
        "medium".into(),
        "-crf".into(),
        "20".into(),
        "-pix_fmt".into(),
        "yuv420p".into(),
    ];
    if o.mute || !o.has_audio {
        a.push("-an".into());
    } else {
        a.extend([
            "-map".into(),
            "0:a:0".into(),
            "-filter:a".into(),
            atempo_chain(speed),
            "-c:a".into(),
            "aac".into(),
            "-b:a".into(),
            "192k".into(),
        ]);
    }
    a.extend(["-movflags".into(), "+faststart".into(), o.output.clone()]);
    a
}

/// Also true for two spellings of one file, such as "a.mp4" and "A.MP4" on Windows.
fn same_file(a: &str, b: &str) -> bool {
    a == b || matches!((std::fs::canonicalize(a), std::fs::canonicalize(b)), (Ok(a), Ok(b)) if a == b)
}

#[tauri::command]
pub async fn export_video(
    app: AppHandle,
    state: State<'_, ExportState>,
    options: ExportOptions,
) -> Result<String, String> {
    if same_file(&options.input, &options.output) {
        return Err("Çıktı dosyası kaynak dosyayla aynı olamaz.".into());
    }
    let speed = sanitize_speed(options.speed)?;
    let ffmpeg = find_tool("ffmpeg").ok_or("FFmpeg bulunamadı. Lütfen FFmpeg kurun.")?;
    let child_slot = state.child.clone();
    let cancelled = state.cancelled.clone();
    *cancelled.lock().unwrap() = false;

    tauri::async_runtime::spawn_blocking(move || {
        let mut child = command(&ffmpeg)
            .args(build_args(&options, speed))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("FFmpeg başlatılamadı: {e}"))?;

        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        *child_slot.lock().unwrap() = Some(child);

        // Collect stderr in the background so the pipe never fills up.
        let err_handle = std::thread::spawn(move || {
            let mut lines: Vec<String> = Vec::new();
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                lines.push(line);
                if lines.len() > 30 {
                    lines.remove(0);
                }
            }
            lines.join("\n")
        });

        let out_duration = options
            .duration
            .map(|d| d / speed);
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Some(v) = line.strip_prefix("out_time_us=") {
                if let Ok(us) = v.trim().parse::<f64>() {
                    let seconds = us / 1_000_000.0;
                    let ratio = out_duration
                        .filter(|d| *d > 0.0)
                        .map(|d| (seconds / d).clamp(0.0, 1.0));
                    let _ = app.emit("video-export-progress", Progress { ratio, seconds });
                }
            }
        }

        let status = child_slot
            .lock()
            .unwrap()
            .take()
            .map(|mut c| c.wait())
            .transpose()
            .map_err(|e| e.to_string())?;
        let stderr_tail = err_handle.join().unwrap_or_default();

        if *cancelled.lock().unwrap() {
            let _ = std::fs::remove_file(&options.output);
            return Err("İptal edildi.".into());
        }
        match status {
            Some(s) if s.success() => Ok(options.output),
            _ => Err(format!("FFmpeg hata verdi:\n{stderr_tail}")),
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn cancel_export(state: State<'_, ExportState>) {
    *state.cancelled.lock().unwrap() = true;
    if let Some(child) = state.child.lock().unwrap().as_mut() {
        let _ = child.kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atempo_chains_stay_in_range() {
        assert_eq!(atempo_chain(1.0), "atempo=1.000000");
        assert_eq!(atempo_chain(4.0), "atempo=2.0,atempo=2.000000");
        assert_eq!(atempo_chain(0.25), "atempo=0.5,atempo=0.500000");
        assert_eq!(atempo_chain(3.0), "atempo=2.0,atempo=1.500000");
        assert_eq!(atempo_chain(100.0).matches("atempo=2.0,").count(), 6);
        assert!(sanitize_speed(0.0).is_err());
        assert!(sanitize_speed(f64::NAN).is_err());
        assert_eq!(sanitize_speed(250.0), Ok(250.0));
    }
}

#[cfg(test)]
mod ffmpeg_tests {
    use super::*;

    /// End-to-end check with a generated clip. Skipped when FFmpeg is missing.
    #[test]
    fn export_changes_duration_and_audio() {
        let Some(ffmpeg) = find_tool("ffmpeg") else { return };
        let dir = std::env::temp_dir().join("mwt-tools-test");
        std::fs::create_dir_all(&dir).unwrap();
        let input = dir.join("in.mp4");
        let ok = command(&ffmpeg)
            .args(["-y", "-v", "error", "-f", "lavfi", "-i", "testsrc=size=320x240:rate=25:duration=4",
                   "-f", "lavfi", "-i", "sine=frequency=440:duration=4", "-shortest",
                   "-c:v", "libx264", "-c:a", "aac"])
            .arg(&input)
            .status()
            .unwrap()
            .success();
        assert!(ok);

        for (speed, mute) in [(2.0, false), (0.25, true), (4.0, false), (8.0, false)] {
            let output = dir.join(format!("out_{speed}_{mute}.mp4"));
            let opts = ExportOptions {
                input: input.to_string_lossy().into(),
                output: output.to_string_lossy().into(),
                speed,
                mute,
                duration: Some(4.0),
                has_audio: true,
            };
            let status = command(&ffmpeg).args(build_args(&opts, speed)).output().unwrap();
            assert!(status.status.success(), "{}", String::from_utf8_lossy(&status.stderr));
            let info = probe(&opts.output).unwrap();
            let expected = 4.0 / speed;
            let got = info.duration.unwrap();
            assert!((got - expected).abs() < 0.3, "speed {speed}: got {got}, want {expected}");
            assert_eq!(info.has_audio, !mute);
        }
    }

    /// 100x on a 60 s clip must give a ~0.6 s file with audio.
    #[test]
    fn export_at_100x() {
        let Some(ffmpeg) = find_tool("ffmpeg") else { return };
        let dir = std::env::temp_dir().join("mwt-tools-test-100x");
        std::fs::create_dir_all(&dir).unwrap();
        let input = dir.join("in.mp4");
        assert!(command(&ffmpeg)
            .args(["-y", "-v", "error", "-f", "lavfi", "-i", "testsrc=size=320x240:rate=30:duration=60",
                   "-f", "lavfi", "-i", "sine=frequency=440:duration=60", "-shortest",
                   "-c:v", "libx264", "-c:a", "aac"])
            .arg(&input)
            .status()
            .unwrap()
            .success());
        let output = dir.join("out_100x.mp4");
        let opts = ExportOptions {
            input: input.to_string_lossy().into(),
            output: output.to_string_lossy().into(),
            speed: 100.0,
            mute: false,
            duration: Some(60.0),
            has_audio: true,
        };
        let out = command(&ffmpeg).args(build_args(&opts, 100.0)).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let info = probe(&opts.output).unwrap();
        let got = info.duration.unwrap();
        assert!((got - 0.6).abs() < 0.3, "got {got}");
        assert!(info.has_audio);
    }
}
