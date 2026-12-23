import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useSyncExternalStore } from "react";
import { Entry, Place } from "../phone/api";

export interface PairedDevice {
  id: string;
  name: string;
}

export interface DevicesStatus {
  devices: PairedDevice[];
  relay: { url: string; connected: boolean; denied: boolean } | null;
  autostart: boolean;
  inbox: string;
}

export interface TransferProgress {
  job: number;
  file: string;
  doneBytes: number;
  totalBytes: number;
  doneFiles: number;
  totalFiles: number;
}

export type DeviceEvent =
  | { type: "peers" }
  | { type: "paired"; name: string }
  | { type: "busy"; active: number }
  | { type: "received"; from: string; name: string; path: string }
  | ({ type: "progress" } & TransferProgress);

type Outcome = { status: "mobileData"; bytes: number } | { status: "done"; copied: number; errors: string[] };

export const devicesStatus = () => invoke<DevicesStatus>("devices_status");
export const devicesInvite = () => invoke<string>("devices_invite");
export const devicesCancelInvite = () => invoke<void>("devices_cancel_invite");
export const devicesUnpair = (id: string) => invoke<void>("devices_unpair", { id });
export const devicesPing = (id: string) => invoke<void>("devices_ping", { id });
export const devicesPlaces = (id: string) => invoke<Place[]>("devices_places", { id });
export const devicesList = (id: string, path: string) => invoke<Entry[]>("devices_list", { id, path });
export const devicesPhoto = (id: string, entry: Entry) => invoke<ArrayBuffer>("devices_photo", { id, path: entry.path });
export const devicesSetRelay = (url: string, token: string) => invoke<void>("devices_set_relay", { url, token });
export const devicesSetAutostart = (on: boolean) => invoke<void>("devices_set_autostart", { on });
export const devicesOpenInbox = () => invoke<void>("devices_open_inbox");
export const onDeviceEvent = (cb: (e: DeviceEvent) => void) => listen<DeviceEvent>("devices-event", (e) => cb(e.payload));

/** One copy, in either direction. */
export type Work =
  | { to: "phone"; id: string; paths: string[] }
  | { to: "pc"; id: string; items: Entry[]; dest: string };

export type Job =
  | { kind: "idle" }
  | { kind: "running"; id: number; work: Work; progress: TransferProgress | null }
  | { kind: "ask"; work: Work; bytes: number }
  | { kind: "done"; message: string; errors: string[] }
  | { kind: "error"; message: string };

/* Lives outside the screen, so leaving and returning keeps the progress. */
let job: Job = { kind: "idle" };
let listening = false;
const watchers = new Set<() => void>();

function setJob(next: Job) {
  job = next;
  watchers.forEach((w) => w());
}

export const useJob = () =>
  useSyncExternalStore(
    (watcher) => {
      if (!listening) {
        listening = true;
        onDeviceEvent((e) => {
          if (e.type === "progress" && job.kind === "running" && job.id === e.job) setJob({ ...job, progress: e });
        });
      }
      watchers.add(watcher);
      return () => void watchers.delete(watcher);
    },
    () => job,
  );

export const closeJob = () => setJob({ kind: "idle" });
export const cancelJob = () => job.kind === "running" && invoke<void>("devices_cancel", { job: job.id });

export async function startJob(work: Work, allowMobile = false) {
  const id = Date.now();
  setJob({ kind: "running", id, work, progress: null });
  try {
    const { to, ...args } = work;
    const r = await invoke<Outcome>(to === "phone" ? "devices_send" : "devices_fetch", { ...args, job: id, allowMobile });
    if (r.status === "mobileData") return setJob({ kind: "ask", work, bytes: r.bytes });
    const place = to === "phone" ? "telefonun İndirilenler › MWT Tools klasörüne gönderildi" : "bilgisayara kopyalandı";
    setJob({ kind: "done", message: `${r.copied} dosya ${place}.`, errors: r.errors });
  } catch (e) {
    setJob({ kind: "error", message: String(e) });
  }
}
