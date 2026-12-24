import { invoke } from "@tauri-apps/api/core";
import { listen, UnlistenFn } from "@tauri-apps/api/event";

export interface Device {
  serial: string;
  model: string;
  state: "ready" | "unauthorized" | "noPermission" | "offline";
  wireless: boolean;
}

/** A phone that can be reached again without a cable. */
export interface WifiPhone {
  /** "192.168.1.5:5555", also its serial while connected. */
  address: string;
  /** The phone's own serial number. */
  id: string;
}

export interface PhoneStatus {
  adbInstalled: boolean;
  devices: Device[];
}

export interface Place {
  name: string;
  path: string;
}

export interface Entry {
  name: string;
  path: string;
  isDir: boolean;
  size: number;
  /** Seconds since 1970. */
  mtime: number;
  hidden: boolean;
}

export interface Progress {
  phase: "scan" | "copy" | "delete";
  file: string;
  doneBytes: number;
  totalBytes: number;
  doneFiles: number;
  totalFiles: number;
}

export type Direction = "toPhone" | "toPc";
export type OnConflict = "ask" | "overwrite" | "skip" | "keepBoth";
export type TransferResult =
  | { status: "conflicts"; count: number; names: string[] }
  | { status: "done"; copied: number; skipped: number; errors: string[] };

export const phoneStatus = () => invoke<PhoneStatus>("phone_status");
export const phonePlaces = (serial: string) => invoke<Place[]>("phone_places", { serial });
export const localPlaces = () => invoke<Place[]>("local_places");
export const phoneList = (serial: string, path: string) => invoke<Entry[]>("phone_list", { serial, path });
export const localList = (path: string) => invoke<Entry[]>("local_list", { path });

/** `serial` is null for photos on this computer. */
export const photoBytes = (serial: string | null, entry: Entry) =>
  invoke<ArrayBuffer>("photo_bytes", { serial, path: entry.path, size: entry.size });

export const phoneTransfer = (args: {
  serial: string;
  direction: Direction;
  sources: string[];
  dest: string;
  onConflict: OnConflict;
}) => invoke<TransferResult>("phone_transfer", args);

export const phoneDelete = (serial: string, paths: string[], backupDir: string | null) =>
  invoke<void>("phone_delete", { serial, paths, backupDir });
export const phoneRename = (serial: string, path: string, newName: string) =>
  invoke<void>("phone_rename", { serial, path, newName });
export const phoneMkdir = (serial: string, parent: string, name: string) =>
  invoke<void>("phone_mkdir", { serial, parent, name });
export const phoneCancel = () => invoke<void>("phone_cancel");

export const phoneWifiOpen = (serial: string) => invoke<WifiPhone>("phone_wifi_open", { serial });
export const phoneWifiReconnect = (phone: WifiPhone) => invoke<WifiPhone>("phone_wifi_reconnect", { phone });
export const phoneWifiClose = (serial: string) => invoke<void>("phone_wifi_close", { serial });

export const onPhoneProgress = (cb: (p: Progress) => void): Promise<UnlistenFn> =>
  listen<Progress>("phone-progress", (e) => cb(e.payload));
