import { useSyncExternalStore } from "react";
import { Direction, onPhoneProgress, Progress } from "./api";

export interface Copy {
  serial: string;
  direction: Direction;
  sources: string[];
  dest: string;
}

export type Job =
  | { kind: "idle" }
  | { kind: "running"; label: string; progress: Progress | null }
  | { kind: "conflict"; copy: Copy; names: string[]; count: number }
  | { kind: "done"; message: string; errors: string[] }
  | { kind: "error"; message: string };

/*
 * The running copy lives outside the screen, so going back to the home screen
 * and returning still shows its progress and result.
 */
let job: Job = { kind: "idle" };
let listening = false;
const watchers = new Set<() => void>();

export function setJob(next: Job) {
  job = next;
  watchers.forEach((w) => w());
}

function subscribe(watcher: () => void) {
  if (!listening) {
    listening = true;
    onPhoneProgress((progress) => job.kind === "running" && setJob({ ...job, progress }));
  }
  watchers.add(watcher);
  return () => void watchers.delete(watcher);
}

export const useJob = () => useSyncExternalStore(subscribe, () => job);
