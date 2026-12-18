import { invoke } from "@tauri-apps/api/core";
import { listen, UnlistenFn } from "@tauri-apps/api/event";

export const MIN_SPEED = 0.25;
export const MAX_SPEED = 4;

export interface VideoInfo {
  duration: number | null;
  hasAudio: boolean;
  width: number | null;
  height: number | null;
}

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

export const probeVideo = (path: string) => invoke<VideoInfo>("probe_video", { path });

export const exportVideo = (options: {
  input: string;
  output: string;
  speed: number;
  mute: boolean;
  duration: number | null;
  hasAudio: boolean;
}) => invoke<string>("export_video", { options });

export const cancelExport = () => invoke<void>("cancel_export");

export const onExportProgress = (cb: (p: ExportProgress) => void): Promise<UnlistenFn> =>
  listen<ExportProgress>("video-export-progress", (e) => cb(e.payload));
