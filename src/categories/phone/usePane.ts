import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Entry, Place } from "./api";

export type SortKey = "name" | "date" | "size";

const collator = new Intl.Collator("tr", { numeric: true, sensitivity: "base" });
const compare: Record<SortKey, (a: Entry, b: Entry) => number> = {
  name: (a, b) => collator.compare(a.name, b.name),
  date: (a, b) => b.mtime - a.mtime || collator.compare(a.name, b.name),
  size: (a, b) => b.size - a.size || collator.compare(a.name, b.name),
};

/** Roots ("/" and "C:/") already end with a slash. */
export const contains = (folder: string, path: string) =>
  path === folder || path.startsWith(folder.endsWith("/") ? folder : `${folder}/`);

/**
 * State of one file panel. `list` must keep its identity between renders;
 * null means there is nothing to browse yet (no phone).
 */
export function usePane(list: ((path: string) => Promise<Entry[]>) | null, places: Place[]) {
  const [path, setPath] = useState<string | null>(null);
  const [entries, setEntries] = useState<Entry[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [picked, setPicked] = useState<Set<string>>(new Set());
  const [sort, setSort] = useState<SortKey>("name");
  const [hidden, setHidden] = useState(false);
  const request = useRef(0);

  const load = useCallback(
    async (target: string) => {
      if (!list) return;
      const id = ++request.current;
      setLoading(true);
      try {
        const found = await list(target);
        if (id !== request.current) return;
        setEntries(found);
        setError(null);
        // Keep the selection for items that are still there.
        setPicked((old) => new Set(found.filter((e) => old.has(e.path)).map((e) => e.path)));
      } catch (e) {
        if (id !== request.current) return;
        setEntries([]);
        setPicked(new Set());
        setError(String(e));
      }
      setLoading(false);
    },
    [list],
  );

  // Another phone (or none): start over at its first place.
  useEffect(() => {
    request.current++;
    setPath(list ? (places[0]?.path ?? null) : null);
    setEntries([]);
    setPicked(new Set());
    setError(null);
    setLoading(false);
  }, [list, places]);

  useEffect(() => {
    if (path) load(path);
  }, [path, load]);

  const open = (target: string) => {
    if (target === path) return void load(target);
    setEntries([]);
    setPicked(new Set());
    setError(null);
    setLoading(true);
    setPath(target);
  };

  const visible = useMemo(
    () =>
      entries
        .filter((e) => hidden || !e.hidden)
        .sort((a, b) => Number(b.isDir) - Number(a.isDir) || compare[sort](a, b)),
    [entries, hidden, sort],
  );
  // Hidden items must never be copied or deleted without being seen.
  const selection = useMemo(() => visible.filter((e) => picked.has(e.path)), [visible, picked]);

  // The place we are in: the longest one that contains the path.
  const place = places
    .filter((p) => path && contains(p.path, path))
    .sort((a, b) => b.path.length - a.path.length)[0];

  return {
    path, place, places, visible, selection, picked, setPicked, loading, error, sort, setSort, hidden, setHidden,
    open,
    refresh: () => path && load(path),
  };
}

export type Pane = ReturnType<typeof usePane>;
