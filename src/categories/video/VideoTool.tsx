import { convertFileSrc } from "@tauri-apps/api/core";
import { open, save } from "@tauri-apps/plugin-dialog";
import { useEffect, useRef, useState } from "react";
import { MuteIcon, VolumeIcon } from "../../components/Icons";
import {
  cancelExport,
  exportVideo,
  ExportProgress,
  ffmpegStatus,
  FfmpegStatus,
  MAX_SPEED,
  MIN_SPEED,
  onExportProgress,
  probeVideo,
  VideoInfo,
} from "./api";
import "./video.css";

const VIDEO_EXTENSIONS = ["mp4", "mkv", "mov", "webm", "avi", "m4v", "flv", "wmv", "mpg", "mpeg"];
const PRESETS = [0.25, 0.5, 1, 1.5, 2, 3, 4];

/** Works with both "/" (Linux, macOS) and "\" (Windows) separators. */
function splitPath(path: string) {
  const i = Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\"));
  const dir = path.slice(0, i + 1);
  const file = path.slice(i + 1);
  const dot = file.lastIndexOf(".");
  return { dir, file, stem: dot > 0 ? file.slice(0, dot) : file };
}

function formatTime(sec: number | null | undefined) {
  if (sec == null || !isFinite(sec)) return "–";
  const s = Math.round(sec);
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const r = s % 60;
  const mm = String(m).padStart(h ? 2 : 1, "0");
  return `${h ? h + ":" : ""}${mm}:${String(r).padStart(2, "0")}`;
}

const formatSpeed = (s: number) => `${Number(s.toFixed(2))}x`;

type ExportState =
  | { kind: "idle" }
  | { kind: "running"; progress: ExportProgress | null }
  | { kind: "done"; output: string }
  | { kind: "error"; message: string };

export function VideoTool() {
  const [ffmpeg, setFfmpeg] = useState<FfmpegStatus | null>(null);
  const [path, setPath] = useState<string | null>(null);
  const [info, setInfo] = useState<VideoInfo | null>(null);
  const [probeError, setProbeError] = useState<string | null>(null);
  const [previewError, setPreviewError] = useState(false);
  const [speed, setSpeed] = useState(1);
  const [muted, setMuted] = useState(false);
  const [exp, setExp] = useState<ExportState>({ kind: "idle" });
  const videoRef = useRef<HTMLVideoElement>(null);

  useEffect(() => {
    ffmpegStatus().then(setFfmpeg).catch(() => setFfmpeg({ available: false, path: null, version: null }));
    const unlisten = onExportProgress((p) =>
      setExp((prev) => (prev.kind === "running" ? { kind: "running", progress: p } : prev)),
    );
    return () => {
      unlisten.then((f) => f());
    };
  }, []);

  // Keep the live preview in sync with the chosen settings.
  useEffect(() => {
    const v = videoRef.current;
    if (!v) return;
    v.playbackRate = speed;
    v.preservesPitch = true;
  }, [speed, path]);

  useEffect(() => {
    if (videoRef.current) videoRef.current.muted = muted;
  }, [muted, path]);

  async function pickVideo() {
    const selected = await open({
      multiple: false,
      directory: false,
      filters: [{ name: "Video", extensions: VIDEO_EXTENSIONS }],
    });
    if (typeof selected !== "string") return;
    setPath(selected);
    setInfo(null);
    setProbeError(null);
    setPreviewError(false);
    setExp({ kind: "idle" });
    try {
      setInfo(await probeVideo(selected));
    } catch (e) {
      setProbeError(String(e));
    }
  }

  async function runExport() {
    if (!path) return;
    const { dir, stem } = splitPath(path);
    const suffix = `${speed !== 1 ? `_${formatSpeed(speed)}` : ""}${muted ? "_sessiz" : ""}` || "_kopya";
    const output = await save({
      defaultPath: `${dir}${stem}${suffix}.mp4`,
      filters: [{ name: "MP4 video", extensions: ["mp4"] }],
    });
    if (!output) return;
    videoRef.current?.pause();
    setExp({ kind: "running", progress: null });
    try {
      const out = await exportVideo({
        input: path,
        output,
        speed,
        mute: muted,
        duration: info?.duration ?? null,
        hasAudio: info?.hasAudio ?? true,
      });
      setExp({ kind: "done", output: out });
    } catch (e) {
      setExp({ kind: "error", message: String(e) });
    }
  }

  const running = exp.kind === "running";
  const ratio = running ? exp.progress?.ratio ?? null : null;
  const newDuration = info?.duration != null ? info.duration / speed : null;
  const noAudio = info != null && !info.hasAudio;

  return (
    <div className="video-tool">
      {ffmpeg && !ffmpeg.available && (
        <div className="panel notice error">
          FFmpeg bulunamadı. Kaydetmek için FFmpeg gerekli. Arch Linux: <code>sudo pacman -S ffmpeg</code>
        </div>
      )}

      {!path ? (
        <div className="panel dropzone">
          <h2>Bir video seç</h2>
          <p className="muted">MP4, MKV, MOV, WebM ve diğer yaygın biçimler desteklenir.</p>
          <button className="primary" onClick={pickVideo}>
            Video seç
          </button>
        </div>
      ) : (
        <div className="video-layout">
          <section className="panel preview">
            <div className="preview-header">
              <span className="file-name" title={path}>
                {splitPath(path).file}
              </span>
              <button onClick={pickVideo} disabled={running}>
                Başka video
              </button>
            </div>
            <div className="player">
              {previewError ? (
                <div className="preview-error">
                  <p>Önizleme oynatılamadı.</p>
                  <p className="muted">
                    Linux'ta video oynatmak için GStreamer eklentileri gerekir:
                    <br />
                    <code>sudo pacman -S gst-plugins-good gst-plugins-bad gst-libav</code>
                  </p>
                  <p className="muted">Kaydetme yine de çalışır.</p>
                </div>
              ) : (
                <video
                  key={path}
                  ref={videoRef}
                  src={convertFileSrc(path)}
                  controls
                  onLoadedMetadata={(e) => {
                    e.currentTarget.playbackRate = speed;
                    e.currentTarget.muted = muted;
                  }}
                  onRateChange={(e) => {
                    // The built-in controls can change the rate; mirror it in the slider.
                    const r = e.currentTarget.playbackRate;
                    if (r >= MIN_SPEED && r <= MAX_SPEED && r !== speed) setSpeed(r);
                  }}
                  onVolumeChange={(e) => setMuted(e.currentTarget.muted)}
                  onError={() => setPreviewError(true)}
                />
              )}
            </div>
            <div className="meta muted">
              {probeError ? (
                <span className="error">Video okunamadı: {probeError}</span>
              ) : info ? (
                <>
                  <span>Süre: {formatTime(info.duration)}</span>
                  {info.width && info.height && (
                    <span>
                      {info.width}×{info.height}
                    </span>
                  )}
                  <span>{info.hasAudio ? "Sesli" : "Ses yok"}</span>
                </>
              ) : (
                <span>Bilgiler okunuyor…</span>
              )}
            </div>
          </section>

          <aside className="panel controls">
            <div className="control">
              <div className="control-head">
                <span className="label">Hız</span>
                <span className="value">{formatSpeed(speed)}</span>
              </div>
              <input
                type="range"
                min={MIN_SPEED}
                max={MAX_SPEED}
                step={0.05}
                value={speed}
                disabled={running}
                onChange={(e) => setSpeed(Number(e.target.value))}
              />
              <div className="presets">
                {PRESETS.map((p) => (
                  <button
                    key={p}
                    className={p === speed ? "active" : ""}
                    disabled={running}
                    onClick={() => setSpeed(p)}
                  >
                    {formatSpeed(p)}
                  </button>
                ))}
              </div>
              <p className="hint muted">
                Yeni süre: <strong>{formatTime(newDuration)}</strong>. Ses perdesi korunur.
              </p>
            </div>

            <div className="control">
              <span className="label">Ses</span>
              <button
                className={`toggle ${muted ? "off" : "on"}`}
                disabled={running || noAudio}
                onClick={() => setMuted((m) => !m)}
              >
                {muted || noAudio ? <MuteIcon /> : <VolumeIcon />}
                {noAudio ? "Videoda ses yok" : muted ? "Ses kapalı" : "Ses açık"}
              </button>
            </div>

            <div className="control export">
              {running ? (
                <>
                  <div className="progress">
                    <div
                      className={`bar ${ratio == null ? "indeterminate" : ""}`}
                      style={ratio != null ? { width: `${ratio * 100}%` } : undefined}
                    />
                  </div>
                  <div className="control-head">
                    <span className="muted">
                      Kaydediliyor{ratio != null ? ` %${Math.round(ratio * 100)}` : "…"}
                    </span>
                    <button onClick={() => cancelExport()}>İptal</button>
                  </div>
                </>
              ) : (
                <button
                  className="primary"
                  disabled={!ffmpeg?.available || !!probeError}
                  onClick={runExport}
                >
                  Yeni dosya olarak kaydet
                </button>
              )}
              {exp.kind === "done" && (
                <p className="success">
                  Kaydedildi: <span className="path">{exp.output}</span>
                </p>
              )}
              {exp.kind === "error" && <p className="error">{exp.message}</p>}
            </div>
          </aside>
        </div>
      )}
    </div>
  );
}
