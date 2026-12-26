import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { listen, UnlistenFn } from "@tauri-apps/api/event";
import { platform } from "../../platform";

/** Lowest speed the backend accepts. There is no practical upper limit. */
export const MIN_SPEED = 0.01;
export const MAX_SPEED = 10000;
/** Range the slider covers (logarithmic). Larger values go in the number box. */
export const SLIDER_MIN = 0.1;
export const SLIDER_MAX = 100;
/** Browsers only play back between these rates; the export has no such limit. */
export const PREVIEW_MIN = 0.0625;
export const PREVIEW_MAX = 16;

export interface VideoInfo {
  duration: number | null;
  hasAudio: boolean;
  width: number | null;
  height: number | null;
  /** In bytes. */
  size: number;
}

export type Compress = "light" | "balanced" | "small";

/** Largest result as a share of the source. Same numbers as in video.rs. */
export const COMPRESS: { id: Compress | null; label: string; share: number; hint: string }[] = [
  { id: null, label: "Kapalı", share: 1, hint: "Görüntü kalitesi korunur, boyut hedeflenmez." },
  { id: "light", label: "Hafif", share: 0.7, hint: "Kalite farkı çoğu videoda göze çarpmaz." },
  { id: "balanced", label: "Dengeli", share: 0.45, hint: "Paylaşmak için uygun. Çözünürlük en fazla 1080p olur." },
  { id: "small", label: "En küçük", share: 0.25, hint: "Kalite belirgin düşebilir. Çözünürlük en fazla 720p olur." },
];

export interface FfmpegStatus {
  available: boolean;
  path: string | null;
  version: string | null;
}

export interface ExportProgress {
  ratio: number | null;
  seconds: number;
}

export const ffmpegStatus = () => invoke<FfmpegStatus>("ffmpeg_status");

/** Address the player loads the video from. See preview.rs for why Linux is different. */
export const previewUrl = async (path: string) =>
  platform === "linux" ? invoke<string>("preview_url", { path }) : convertFileSrc(path);

export const probeVideo = (path: string) => invoke<VideoInfo>("probe_video", { path });

export const exportVideo = (options: {
  input: string;
  output: string;
  speed: number;
  mute: boolean;
  duration: number | null;
  hasAudio: boolean;
  /** The part to keep, in seconds of the source. Null means from the beginning or up to the end. */
  start: number | null;
  end: number | null;
  /** Null means keep the quality, whatever size that takes. */
  compress: Compress | null;
}) => invoke<{ path: string; size: number }>("export_video", { options });

export const cancelExport = () => invoke<void>("cancel_export");

export const onExportProgress = (cb: (p: ExportProgress) => void): Promise<UnlistenFn> =>
  listen<ExportProgress>("video-export-progress", (e) => cb(e.payload));
