import { open, save } from "@tauri-apps/plugin-dialog";
import { useEffect, useRef, useState } from "react";
import { MuteIcon, VolumeIcon } from "../../components/Icons";
import { platform } from "../../platform";
import {
  cancelExport,
  COMPRESS,
  exportVideo,
  ExportProgress,
  ffmpegStatus,
  FfmpegStatus,
  MAX_SPEED,
  MIN_SPEED,
  onExportProgress,
  PREVIEW_MAX,
  PREVIEW_MIN,
  previewUrl,
  SLIDER_MAX,
  SLIDER_MIN,
  probeVideo,
  VideoInfo,
} from "./api";
import { Part, Trim, WHOLE } from "./Trim";
import "./video.css";

const VIDEO_EXTENSIONS = ["mp4", "mkv", "mov", "webm", "avi", "m4v", "flv", "wmv", "mpg", "mpeg"];
const PRESETS = [0.25, 0.5, 1, 1.5, 2, 4, 8, 16, 50, 100];

const previewRate = (s: number) => Math.min(PREVIEW_MAX, Math.max(PREVIEW_MIN, s));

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
  if (sec < 10) return `${sec.toFixed(sec < 1 ? 2 : 1)} sn`;
  const s = Math.round(sec);
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const r = s % 60;
  const mm = String(m).padStart(h ? 2 : 1, "0");
  return `${h ? h + ":" : ""}${mm}:${String(r).padStart(2, "0")}`;
}

function formatSize(bytes: number) {
  const mb = bytes / 1e6;
  if (mb < 0.1) return `${Math.max(1, Math.round(bytes / 1000))} KB`;
  if (mb >= 1000) return `${(mb / 1000).toLocaleString("tr", { maximumFractionDigits: 1 })} GB`;
  return `${mb.toLocaleString("tr", { maximumFractionDigits: mb < 10 ? 1 : 0 })} MB`;
}

const formatSpeed = (s: number) => `${Number(s.toFixed(2))}x`;

type ExportState =
  | { kind: "idle" }
  | { kind: "running"; progress: ExportProgress | null }
  | { kind: "done"; output: string; size: number; grew: boolean }
  | { kind: "error"; message: string };

export function VideoTool() {
  const [ffmpeg, setFfmpeg] = useState<FfmpegStatus | null>(null);
  const [path, setPath] = useState<string | null>(null);
  const [src, setSrc] = useState<string | undefined>();
  const [info, setInfo] = useState<VideoInfo | null>(null);
  const [probeError, setProbeError] = useState<string | null>(null);
  const [previewError, setPreviewError] = useState(false);
  const [speed, setSpeed] = useState(1);
  const [muted, setMuted] = useState(false);
  const [compress, setCompress] = useState(COMPRESS[0]);
  const [part, setPart] = useState<Part>(WHOLE);
  const [exp, setExp] = useState<ExportState>({ kind: "idle" });
  const [speedText, setSpeedText] = useState("1");
  const videoRef = useRef<HTMLVideoElement>(null);
  /** Where the preview should jump once the jump before it is done. */
  const nextSeek = useRef<number | null>(null);

  function applySpeed(s: number) {
    const v = Math.min(MAX_SPEED, Math.max(MIN_SPEED, Number(s.toFixed(2))));
    setSpeed(v);
    setSpeedText(String(v));
  }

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
    v.playbackRate = previewRate(speed);
    v.preservesPitch = true;
  }, [speed, src]);

  useEffect(() => {
    if (videoRef.current) videoRef.current.muted = muted;
  }, [muted, src]);

  // Playing shows only the chosen part, just like the saved file.
  useEffect(() => {
    const v = videoRef.current;
    if (!v) return;
    const { start, end } = part;
    let frame = 0;
    const watch = () => {
      if (end != null && !v.seeking && v.currentTime >= end) {
        v.pause();
        v.currentTime = end;
      } else if (!v.paused) {
        frame = requestAnimationFrame(watch);
      }
    };
    const onPlay = () => {
      if (v.currentTime < start - 0.05 || (end != null && v.currentTime >= end - 0.05)) v.currentTime = start;
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(watch);
    };
    v.addEventListener("play", onPlay);
    if (!v.paused) onPlay();
    return () => {
      v.removeEventListener("play", onPlay);
      cancelAnimationFrame(frame);
    };
  }, [part, src, previewError]);

  function seek(sec: number) {
    const v = videoRef.current;
    if (!v) return;
    v.pause();
    // Dragging asks for more jumps than the player can make, so keep only the last.
    if (v.seeking) nextSeek.current = sec;
    else v.currentTime = sec;
  }

  async function pickVideo() {
    const selected = await open({
      multiple: false,
      directory: false,
      filters: [{ name: "Video", extensions: VIDEO_EXTENSIONS }],
    });
    if (typeof selected !== "string") return;
    const url = await previewUrl(selected).catch(() => null);
    setPath(selected);
    setSrc(url ?? undefined);
    setInfo(null);
    setPart(WHOLE);
    nextSeek.current = null;
    setProbeError(null);
    setPreviewError(url == null);
    setExp({ kind: "idle" });
    try {
      setInfo(await probeVideo(selected));
    } catch (e) {
      setProbeError(String(e));
    }
  }

  const trimmed = part.start > 0 || part.end != null;
  const partLength = info?.duration != null ? (part.end ?? info.duration) - part.start : null;
  /** What the chosen part takes up in the source, in bytes. */
  const partSize = info?.duration && partLength != null ? (info.size * partLength) / info.duration : null;

  async function runExport() {
    if (!path) return;
    const { dir, stem } = splitPath(path);
    const suffix = `${trimmed ? "_kesit" : ""}${speed !== 1 ? `_${formatSpeed(speed)}` : ""}${muted ? "_sessiz" : ""}${compress.id ? "_kucuk" : ""}` || "_kopya";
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
        start: part.start || null,
        end: part.end,
        compress: compress.id,
      });
      const grew = compress.id != null && partSize != null && out.size >= partSize;
      setExp({ kind: "done", output: out.path, size: out.size, grew });
    } catch (e) {
      setExp({ kind: "error", message: String(e) });
    }
  }

  const running = exp.kind === "running";
  const ratio = running ? exp.progress?.ratio ?? null : null;
  const newDuration = partLength != null ? partLength / speed : null;
  const noAudio = info != null && !info.hasAudio;

  return (
    <div className="video-tool">
      {ffmpeg && !ffmpeg.available && (
        <div className="panel notice error">
          FFmpeg bulunamadı. Kaydetmek için FFmpeg gerekli.{" "}
          {platform === "windows" ? (
            "Uygulamayla birlikte gelir, uygulamayı yeniden kurmayı dene."
          ) : (
            <>
              Arch Linux: <code>sudo pacman -S ffmpeg</code>
            </>
          )}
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
                  {platform === "windows" ? (
                    <p className="muted">Windows bu video biçimini uygulama içinde oynatamıyor.</p>
                  ) : (
                    <p className="muted">
                      Linux'ta video oynatmak için GStreamer eklentileri gerekir:
                      <br />
                      <code>sudo pacman -S gst-plugins-good gst-plugins-bad gst-libav</code>
                    </p>
                  )}
                  <p className="muted">Kaydetme yine de çalışır.</p>
                </div>
              ) : (
                <video
                  key={src}
                  ref={videoRef}
                  src={src}
                  controls
                  onLoadedMetadata={(e) => {
                    e.currentTarget.playbackRate = previewRate(speed);
                    e.currentTarget.muted = muted;
                  }}
                  onRateChange={(e) => {
                    // The built-in controls can change the rate; mirror it in the slider.
                    // Ignore the clamped rate we set ourselves for very high/low speeds.
                    const r = e.currentTarget.playbackRate;
                    if (r !== previewRate(speed)) applySpeed(r);
                  }}
                  onSeeked={(e) => {
                    if (nextSeek.current != null) e.currentTarget.currentTime = nextSeek.current;
                    nextSeek.current = null;
                  }}
                  onVolumeChange={(e) => setMuted(e.currentTarget.muted)}
                  onError={() => setPreviewError(true)}
                />
              )}
            </div>
            {!!info?.duration && (
              <Trim
                duration={info.duration}
                part={part}
                disabled={running}
                position={previewError ? null : () => videoRef.current?.currentTime ?? 0}
                onChange={(p, shown) => {
                  setPart(p);
                  seek(shown);
                }}
              />
            )}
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
                  <span>{formatSize(info.size)}</span>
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
                <label className="speed-input">
                  <input
                    type="number"
                    min={MIN_SPEED}
                    step="any"
                    value={speedText}
                    disabled={running}
                    onChange={(e) => {
                      setSpeedText(e.target.value);
                      const n = Number(e.target.value);
                      if (isFinite(n) && n >= MIN_SPEED && n <= MAX_SPEED) setSpeed(n);
                    }}
                    onBlur={() => setSpeedText(String(speed))}
                  />
                  <span>x</span>
                </label>
              </div>
              <input
                type="range"
                min={Math.log10(SLIDER_MIN)}
                max={Math.log10(SLIDER_MAX)}
                step={0.005}
                value={Math.log10(Math.min(SLIDER_MAX, Math.max(SLIDER_MIN, speed)))}
                disabled={running}
                onChange={(e) => {
                  const s = 10 ** Number(e.target.value);
                  // Snap to round values so 1x, 2x, 10x are easy to hit.
                  applySpeed(s < 2 ? Math.round(s * 20) / 20 : s < 10 ? Math.round(s * 4) / 4 : Math.round(s));
                }}
              />
              <div className="scale muted">
                <span>0.1x</span>
                <span>1x</span>
                <span>10x</span>
                <span>100x</span>
              </div>
              <div className="presets">
                {PRESETS.map((p) => (
                  <button
                    key={p}
                    className={p === speed ? "active" : ""}
                    disabled={running}
                    onClick={() => applySpeed(p)}
                  >
                    {formatSpeed(p)}
                  </button>
                ))}
              </div>
              <p className="hint muted">
                Yeni süre: <strong>{formatTime(newDuration)}</strong>. Ses perdesi korunur. Kutucuğa
                100x, 500x gibi istediğin değeri yazabilirsin.
              </p>
              {previewRate(speed) !== speed && (
                <p className="hint warn">
                  Önizleme en fazla {formatSpeed(previewRate(speed))} oynatabilir. Kaydedilen dosya{" "}
                  {formatSpeed(speed)} olur.
                </p>
              )}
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

            <div className="control">
              <span className="label">Sıkıştırma</span>
              <div className="presets">
                {COMPRESS.map((c) => (
                  <button
                    key={c.label}
                    className={c === compress ? "active" : ""}
                    disabled={running}
                    onClick={() => setCompress(c)}
                  >
                    {c.label}
                  </button>
                ))}
              </div>
              <p className="hint muted">
                {compress.id && partSize != null && (
                  <>
                    Yeni boyut: <strong>en fazla yaklaşık {formatSize(partSize * compress.share)}</strong>.{" "}
                  </>
                )}
                {compress.hint}
                {compress.id && " Önizlemede sıkıştırma görünmez."}
              </p>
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
                  Kaydedildi ({formatSize(exp.size)}): <span className="path">{exp.output}</span>
                </p>
              )}
              {exp.kind === "done" && exp.grew && (
                <p className="hint warn">Bu video zaten iyi sıkıştırılmış, daha fazla küçülmedi.</p>
              )}
              {exp.kind === "error" && <p className="error">{exp.message}</p>}
            </div>
          </aside>
        </div>
      )}
    </div>
  );
}
