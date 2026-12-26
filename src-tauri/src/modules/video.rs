//! Video category: probe a file and export a part of it with a new speed, audio setting or size.

use std::ffi::OsString;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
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
    /// In bytes.
    size: u64,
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
        size: file_size(path),
    })
}

fn file_size(path: &str) -> u64 {
    std::fs::metadata(path).map_or(0, |m| m.len())
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Compress {
    Light,
    Balanced,
    Small,
}

struct Level {
    /// Largest result, as a share of the source. Same numbers as in api.ts.
    share: f64,
    /// Quality to stop at, so an easy picture gets even smaller than that.
    crf: u32,
    /// Longest allowed short side of the picture, in pixels.
    side: u32,
    /// Bits per second.
    audio: f64,
}

impl Compress {
    fn level(self) -> Level {
        match self {
            Compress::Light => Level { share: 0.7, crf: 23, side: 2160, audio: 160_000.0 },
            Compress::Balanced => Level { share: 0.45, crf: 26, side: 1080, audio: 128_000.0 },
            Compress::Small => Level { share: 0.25, crf: 29, side: 720, audio: 96_000.0 },
        }
    }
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
    /// The part to keep, in seconds of the source. Missing means from the
    /// beginning, or up to the end.
    start: Option<f64>,
    end: Option<f64>,
    /// Missing means keep the quality, whatever size that takes.
    compress: Option<Compress>,
}

impl ExportOptions {
    fn check_part(&self) -> Result<(), String> {
        let start = self.start.unwrap_or(0.0);
        let ok = start.is_finite()
            && start >= 0.0
            && self.end.is_none_or(|e| e.is_finite() && e > start)
            && self.duration.is_none_or(|d| start == 0.0 || start < d);
        if ok { Ok(()) } else { Err("Kırpma aralığı geçersiz.".into()) }
    }

    /// How much of the source is kept, in seconds.
    fn part_length(&self) -> Option<f64> {
        let end = match (self.end, self.duration) {
            (Some(e), Some(d)) => Some(e.min(d)),
            (e, d) => e.or(d),
        };
        end.map(|e| e - self.start.unwrap_or(0.0))
    }

    /// Bits per second for sound and picture that keep the result within the
    /// share of its level. None when the length or size of the source is unknown.
    fn rates(&self, level: &Level, speed: f64) -> Option<(f64, f64)> {
        let (whole, part) = (self.duration.filter(|d| *d > 0.0)?, self.part_length()?);
        let bits = Some(file_size(&self.input) as f64 * 8.0).filter(|b| *b > 0.0)? * part / whole * level.share;
        let length = part / speed;
        let sound = if self.mute || !self.has_audio { 0.0 } else { (bits / length * 0.35).clamp(32_000.0, level.audio) };
        // One second more: the encoder may save up that much and spend it at once.
        let picture = (bits - sound * length) / (length + 1.0);
        Some((sound, picture.clamp(30_000.0, 1_000_000_000.0)))
    }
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

/// A picture that stands still where the part begins or ends. Screen recordings
/// store no frames while nothing changes, so a plain cut would miss the picture
/// at the start, or show the last one for too long.
#[derive(Debug)]
struct Still {
    /// Where to start reading, to have the picture that is on screen at the start.
    seek: f64,
    /// Frames per second to fill the gap with.
    rate: f64,
}

const LONGEST_FRAME: f64 = 0.1;

/// None when a plain cut is right, or when the file does not tell.
fn find_still(o: &ExportOptions) -> Option<Still> {
    if o.start.is_none() && o.end.is_none() {
        return None;
    }
    let ffprobe = find_tool("ffprobe")?;
    let read = |args: &[&str]| -> Option<serde_json::Value> {
        let out = command(&ffprobe)
            .args(["-v", "error", "-print_format", "json", "-select_streams", "v:0"])
            .args(args)
            .arg(&o.input)
            .output()
            .ok()?;
        serde_json::from_slice(&out.stdout).ok()
    };
    let about = read(&["-show_entries", "stream=r_frame_rate:format=start_time"])?;
    // Frame times in the file may not start at 0.
    let zero: f64 = about["format"]["start_time"].as_str().and_then(|t| t.parse().ok()).unwrap_or(0.0);
    let last_frame_until = |time: f64| -> Option<f64> {
        // Frames are not stored in order, so read a little further.
        let range = format!("{:.3}%{:.3}", time + zero, time + zero + 1.0);
        let json = read(&["-read_intervals", &range, "-show_entries", "packet=pts_time"])?;
        let times = json["packets"].as_array()?.iter().filter_map(|p| p["pts_time"].as_str()?.parse::<f64>().ok());
        times.map(|t| t - zero).filter(|t| *t <= time).reduce(f64::max)
    };
    let start = o.start.unwrap_or(0.0);
    let first = last_frame_until(start).unwrap_or(start);
    let gap_at_end = || o.end.and_then(|end| Some(end - last_frame_until(end)?)).is_some_and(|gap| gap > LONGEST_FRAME);
    if start - first <= LONGEST_FRAME && !gap_at_end() {
        return None;
    }
    let rate = about["streams"][0]["r_frame_rate"].as_str().and_then(|r| r.split_once('/'));
    let rate = rate.and_then(|(a, b)| Some(a.parse::<f64>().ok()? / b.parse::<f64>().ok()?));
    Some(Still {
        // A hair earlier, so rounding cannot skip the frame itself.
        seek: (first - 0.001).max(0.0),
        rate: rate.filter(|r| (10.0..=120.0).contains(r)).unwrap_or(60.0),
    })
}

fn build_args(o: &ExportOptions, speed: f64, still: Option<&Still>, output: &Path) -> Vec<OsString> {
    let (mut video, mut audio) = (format!("setpts=PTS/{speed:.6}"), atempo_chain(speed));
    let mut a: Vec<OsString> = vec![
        "-y".into(),
        "-hide_banner".into(),
        "-nostats".into(),
        "-progress".into(),
        "pipe:1".into(),
    ];
    // Before -i, so FFmpeg jumps straight to the start and cuts sound and
    // picture at the same moment. Exact, because everything is encoded again.
    let start = o.start.unwrap_or(0.0);
    if let Some(Still { seek, rate }) = still {
        // Reading starts early here, so the filters make the cut.
        let mut cut = format!("start={:.6}", start - seek);
        if let Some(end) = o.end {
            cut += &format!(":end={:.6}", end - seek);
        }
        video = format!("fps={rate:.6},trim={cut},setpts=(PTS-STARTPTS)/{speed:.6}");
        audio = format!("atrim={cut},asetpts=PTS-STARTPTS,{audio}");
        a.extend(["-ss".into(), format!("{seek:.6}").into()]);
    } else {
        if o.start.is_some() {
            a.extend(["-ss".into(), format!("{start:.3}").into()]);
        }
        if let Some(end) = o.end {
            a.extend(["-t".into(), format!("{:.3}", end - start).into()]);
        }
    }
    let level = o.compress.map(Compress::level);
    // H.264 needs even sides. Never makes the picture larger.
    let side = level.as_ref().map_or("min(iw,ih)".into(), |l| format!("min({},min(iw,ih))", l.side));
    video += &format!(",scale=w='if(gt(iw,ih),-2,trunc({side}/2)*2)':h='if(gt(iw,ih),trunc({side}/2)*2,-2)'");
    let rates = level.as_ref().and_then(|l| o.rates(l, speed));
    a.extend([
        "-i".into(),
        o.input.clone().into(),
        "-map".into(),
        "0:v:0".into(),
        "-filter:v".into(),
        video.into(),
        "-c:v".into(),
        "libx264".into(),
        "-preset".into(),
        "medium".into(),
        "-crf".into(),
        level.as_ref().map_or(20, |l| l.crf).to_string().into(),
        "-pix_fmt".into(),
        "yuv420p".into(),
    ]);
    if let Some((_, picture)) = rates {
        a.extend(["-maxrate".into(), format!("{picture:.0}").into(), "-bufsize".into(), format!("{picture:.0}").into()]);
    }
    if o.mute || !o.has_audio {
        a.push("-an".into());
    } else {
        a.extend([
            "-map".into(),
            "0:a:0".into(),
            "-filter:a".into(),
            audio.into(),
            "-c:a".into(),
            "aac".into(),
            "-b:a".into(),
            format!("{:.0}", rates.map(|r| r.0).or(level.map(|l| l.audio)).unwrap_or(192_000.0)).into(),
        ]);
    }
    a.extend(["-movflags".into(), "+faststart".into(), output.into()]);
    a
}

/// Also true for two spellings of one file, such as "a.mp4" and "A.MP4" on Windows.
fn same_file(a: &str, b: &str) -> bool {
    a == b || matches!((std::fs::canonicalize(a), std::fs::canonicalize(b)), (Ok(a), Ok(b)) if a == b)
}

#[derive(Serialize)]
pub struct Saved {
    path: String,
    /// In bytes.
    size: u64,
}

#[tauri::command]
pub async fn export_video(
    app: AppHandle,
    state: State<'_, ExportState>,
    options: ExportOptions,
) -> Result<Saved, String> {
    if same_file(&options.input, &options.output) {
        return Err("Çıktı dosyası kaynak dosyayla aynı olamaz.".into());
    }
    options.check_part()?;
    let speed = sanitize_speed(options.speed)?;
    let ffmpeg = find_tool("ffmpeg").ok_or("FFmpeg bulunamadı. Lütfen FFmpeg kurun.")?;
    let (child, cancelled) = (state.child.clone(), state.cancelled.clone());
    *cancelled.lock().unwrap() = false;
    tauri::async_runtime::spawn_blocking(move || {
        let emit = |p| drop(app.emit("video-export-progress", p));
        export(&ffmpeg, &options, speed, &child, &cancelled, &emit)?;
        Ok(Saved { size: file_size(&options.output), path: options.output })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// "a/tatil.mp4" -> "a/tatil.part.mp4", or another free name. FFmpeg needs the
/// ending, and a name that can be seen is easy to delete if the app is killed.
fn part_name(output: &Path) -> PathBuf {
    let ext = output.extension().map_or("mp4".into(), |e| e.to_string_lossy());
    let part = |n: u32| output.with_extension(if n == 1 { format!("part.{ext}") } else { format!("part{n}.{ext}") });
    (1..).map(part).find(|p| !p.exists()).expect("endless")
}

/// The video gets its real name only once it is complete. Until then, a file
/// that is already there stays as it is.
fn export(
    ffmpeg: &PathBuf,
    options: &ExportOptions,
    speed: f64,
    slot: &Mutex<Option<Child>>,
    cancelled: &Mutex<bool>,
    emit: &dyn Fn(Progress),
) -> Result<(), String> {
    let part = part_name(Path::new(&options.output));
    let result = run(ffmpeg, build_args(options, speed, find_still(options).as_ref(), &part), options.part_length().map(|d| d / speed), slot, emit).and_then(|()| {
        if *cancelled.lock().unwrap() {
            return Err(String::new());
        }
        std::fs::rename(&part, &options.output).map_err(|e| format!("Video kaydedilemedi: {e}"))
    });
    if result.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    if *cancelled.lock().unwrap() && result.is_err() { Err("İptal edildi.".into()) } else { result }
}

/// `duration` is that of the result, in seconds.
fn run(
    ffmpeg: &PathBuf,
    args: Vec<OsString>,
    duration: Option<f64>,
    slot: &Mutex<Option<Child>>,
    emit: &dyn Fn(Progress),
) -> Result<(), String> {
    let mut child = command(ffmpeg)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("FFmpeg başlatılamadı: {e}"))?;
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    *slot.lock().unwrap() = Some(child);

    // Collect stderr in the background so the pipe never fills up.
    let errors = std::thread::spawn(move || {
        let mut lines: Vec<String> = Vec::new();
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            lines.push(line);
            if lines.len() > 30 {
                lines.remove(0);
            }
        }
        lines.join("\n")
    });
    for line in BufReader::new(stdout).lines().map_while(Result::ok) {
        if let Some(us) = line.strip_prefix("out_time_us=").and_then(|v| v.trim().parse::<f64>().ok()) {
            let seconds = us / 1_000_000.0;
            let ratio = duration.filter(|d| *d > 0.0).map(|d| (seconds / d).clamp(0.0, 1.0));
            emit(Progress { ratio, seconds });
        }
    }

    let status = slot.lock().unwrap().take().map(|mut c| c.wait()).transpose().map_err(|e| e.to_string())?;
    let errors = errors.join().unwrap_or_default();
    if status.is_some_and(|s| s.success()) { Ok(()) } else { Err(format!("FFmpeg hata verdi:\n{errors}")) }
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
                start: None,
                end: None,
                compress: None,
            };
            let status = command(&ffmpeg).args(build_args(&opts, speed, None, &output)).output().unwrap();
            assert!(status.status.success(), "{}", String::from_utf8_lossy(&status.stderr));
            let info = probe(&opts.output).unwrap();
            let expected = 4.0 / speed;
            let got = info.duration.unwrap();
            assert!((got - expected).abs() < 0.3, "speed {speed}: got {got}, want {expected}");
            assert_eq!(info.has_audio, !mute);
        }
    }

    /// The picture is one flat gray per second, so a frame tells where it came from.
    /// The second source stands still from 2 to 8, like a screen recording.
    #[test]
    fn export_keeps_only_the_chosen_part() {
        let Some(ffmpeg) = find_tool("ffmpeg") else { return };
        let dir = std::env::temp_dir().join(format!("mwt-tools-test-trim-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (input, output) = (dir.join("in.mp4"), dir.join("out.mp4"));
        let make = |frames: &str| {
            let picture = format!("color=black:size=64x64:rate=25:duration=10,format=gray,geq=lum='20+20*floor(T)',select='{frames}'");
            let made = command(&ffmpeg)
                .args(["-y", "-v", "error", "-f", "lavfi", "-i", &picture, "-f", "lavfi", "-i", "sine=frequency=440:duration=10",
                       "-fps_mode", "vfr", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac"])
                .arg(&input)
                .status()
                .unwrap();
            assert!(made.success());
            std::fs::read(&input).unwrap()
        };
        // Second of the source that is seen `at` seconds into the result.
        let second = |at: f64| {
            let out = command(&ffmpeg)
                .args(["-v", "error", "-ss", &at.to_string(), "-i"])
                .arg(&output)
                .args(["-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "gray", "-"])
                .output()
                .unwrap();
            (out.stdout[64 * 32 + 32] as f64 / 20.0).round() as i32 - 1
        };
        let (slot, cancelled) = (Mutex::new(None), Mutex::new(false));
        let check = |start, end, speed: f64, mute, still, first, last| {
            let options = ExportOptions {
                input: input.to_string_lossy().into(),
                output: output.to_string_lossy().into(),
                speed,
                mute,
                duration: Some(10.0),
                has_audio: true,
                start,
                end,
                compress: None,
            };
            let name = format!("{start:?}-{end:?} at {speed}");
            let length = (end.unwrap_or(10.0) - start.unwrap_or(0.0)) / speed;
            options.check_part().unwrap();
            assert_eq!(options.part_length().unwrap() / speed, length);
            assert_eq!(find_still(&options).is_some(), still, "{name}");
            export(&ffmpeg, &options, speed, &slot, &cancelled, &|_| ()).unwrap();
            let info = probe(&options.output).unwrap();
            let got = info.duration.unwrap();
            assert!((got - length).abs() < 0.15, "{name}: got {got}, want {length}");
            assert_eq!(info.has_audio, !mute);
            assert_eq!((second(0.0), second(length - 0.2)), (first, last), "{name}");
        };
        let before = make("1");
        check(Some(3.0), Some(7.0), 1.0, false, false, 3, 6);
        check(Some(3.0), Some(7.0), 2.0, false, false, 3, 6);
        check(Some(5.0), Some(6.0), 0.5, true, false, 5, 5);
        check(None, Some(2.0), 1.0, false, false, 0, 1);
        check(Some(8.0), None, 1.0, false, false, 8, 9);
        assert_eq!(std::fs::read(&input).unwrap(), before);

        make("lt(t,2)+gte(t,8)");
        check(Some(4.0), Some(6.0), 1.0, false, true, 1, 1);
        check(Some(4.0), Some(6.0), 2.0, true, true, 1, 1);
        check(Some(5.0), Some(9.5), 1.0, false, true, 1, 9);
        check(Some(5.0), None, 1.0, false, true, 1, 9);
        check(Some(0.5), Some(5.0), 1.0, true, true, 0, 1);
        check(None, Some(9.0), 1.0, false, false, 0, 8);

        let part = |start, end| {
            let (input, output) = (String::new(), String::new());
            ExportOptions { input, output, speed: 1.0, mute: false, duration: Some(10.0), has_audio: true, start, end, compress: None }.check_part()
        };
        assert!(part(None, None).is_ok());
        for (start, end) in [(Some(5.0), Some(5.0)), (Some(-1.0), None), (Some(10.0), None), (None, Some(0.0)), (Some(f64::NAN), None)] {
            assert!(part(start, end).is_err(), "{start:?}-{end:?}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The source is noise that is already small, so every level runs into its size limit.
    #[test]
    fn compressing_stays_within_the_limit() {
        let Some(ffmpeg) = find_tool("ffmpeg") else { return };
        let dir = std::env::temp_dir().join(format!("mwt-tools-test-compress-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (input, output) = (dir.join("in.mp4"), dir.join("out.mp4"));
        let make = |size: &str| {
            let picture = format!("testsrc2=size={size}:rate=25:duration=8,noise=alls=40:allf=t");
            let made = command(&ffmpeg)
                .args(["-y", "-v", "error", "-f", "lavfi", "-i", &picture, "-f", "lavfi", "-i", "sine=frequency=440:duration=8",
                       "-c:v", "libx264", "-preset", "veryfast", "-pix_fmt", "yuv444p", "-crf", "36", "-c:a", "aac"])
                .arg(&input)
                .status()
                .unwrap();
            assert!(made.success());
        };
        let (slot, cancelled) = (Mutex::new(None), Mutex::new(false));
        let check = |compress: Option<Compress>, speed, start: Option<f64>, end: Option<f64>, mute, width, height| {
            let options = ExportOptions {
                input: input.to_string_lossy().into(),
                output: output.to_string_lossy().into(),
                speed,
                mute,
                duration: Some(8.0),
                has_audio: true,
                start,
                end,
                compress,
            };
            let part = options.part_length().unwrap();
            let name = format!("{compress:?} {start:?}-{end:?} at {speed}");
            export(&ffmpeg, &options, speed, &slot, &cancelled, &|_| ()).unwrap();
            let info = probe(&options.output).unwrap();
            assert_eq!((info.width, info.height, info.has_audio), (Some(width), Some(height), !mute), "{name}");
            assert!((info.duration.unwrap() - part / speed).abs() < 0.2, "{name}: {:?}", info.duration);
            if let Some(c) = compress {
                let share = info.size as f64 / (file_size(&options.input) as f64 * part / 8.0);
                println!("{name}: {share:.2}");
                assert!(share <= c.level().share * 1.05, "{name}: {share}");
            }
        };
        make("1280x960");
        check(Some(Compress::Light), 1.0, None, None, false, 1280, 960);
        check(Some(Compress::Balanced), 1.0, None, None, false, 1280, 960);
        check(Some(Compress::Small), 1.0, None, None, false, 960, 720);
        check(Some(Compress::Balanced), 2.0, Some(2.0), Some(6.0), false, 1280, 960);
        check(Some(Compress::Balanced), 0.5, None, Some(3.0), true, 1280, 960);
        // Upright, and with odd sides like some screen recordings.
        make("801x1201");
        check(Some(Compress::Small), 1.0, None, None, true, 720, 1080);
        check(None, 1.0, None, Some(1.0), true, 800, 1200);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Neither cancelling nor an error may touch what is already there.
    #[test]
    fn a_failed_export_leaves_everything_as_it_was() {
        let Some(ffmpeg) = find_tool("ffmpeg") else { return };
        let dir = std::env::temp_dir().join(format!("mwt-tools-test-fail-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (input, output) = (dir.join("in.mp4"), dir.join("çıktı.mp4"));
        let made = command(&ffmpeg)
            .args(["-y", "-v", "error", "-f", "lavfi", "-i", "testsrc=size=640x480:rate=30:duration=20", "-c:v", "libx264", "-preset", "ultrafast"])
            .arg(&input)
            .status()
            .unwrap();
        assert!(made.success());
        std::fs::write(&output, "eski").unwrap();
        let options = |input: &Path| ExportOptions {
            input: input.to_string_lossy().into(),
            output: output.to_string_lossy().into(),
            speed: 0.05,
            mute: true,
            duration: Some(20.0),
            has_audio: false,
            start: None,
            end: None,
            compress: None,
        };
        let names = || std::fs::read_dir(&dir).unwrap().count();
        let (slot, cancelled) = (Mutex::new(None::<Child>), Mutex::new(false));
        // Cancelled once the new file is really being written.
        let stop = |_: Progress| {
            if names() == 3 {
                *cancelled.lock().unwrap() = true;
                if let Some(c) = slot.lock().unwrap().as_mut() {
                    let _ = c.kill();
                }
            }
        };
        assert_eq!(export(&ffmpeg, &options(&input), 0.05, &slot, &cancelled, &stop), Err("İptal edildi.".into()));
        assert_eq!((std::fs::read_to_string(&output).unwrap().as_str(), names()), ("eski", 2));

        *cancelled.lock().unwrap() = false;
        assert!(export(&ffmpeg, &options(&dir.join("yok.mp4")), 1.0, &slot, &cancelled, &|_| ()).unwrap_err().contains("FFmpeg"));
        assert_eq!((std::fs::read_to_string(&output).unwrap().as_str(), names()), ("eski", 2));

        export(&ffmpeg, &options(&input), 20.0, &slot, &cancelled, &|_| ()).unwrap();
        assert!(probe(output.to_str().unwrap()).unwrap().duration.is_some());
        assert_eq!(names(), 2);
        std::fs::remove_dir_all(&dir).unwrap();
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
            start: None,
            end: None,
            compress: None,
        };
        let out = command(&ffmpeg).args(build_args(&opts, 100.0, None, &output)).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let info = probe(&opts.output).unwrap();
        let got = info.duration.unwrap();
        assert!((got - 0.6).abs() < 0.3, "got {got}");
        assert!(info.has_audio);
    }
}
