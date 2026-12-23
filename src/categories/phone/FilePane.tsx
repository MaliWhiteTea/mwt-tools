import { ReactNode, useLayoutEffect, useRef, useState } from "react";
import { FileIcon, FolderIcon, RefreshIcon, UpIcon } from "../../components/Icons";
import { Entry } from "./api";
import { formatDate, formatSize } from "./format";
import { contains, Pane, SortKey } from "./usePane";

/** Must match the height of .file-row in phone.css. */
const ROW = 34;

interface Props {
  title: string;
  pane: Pane;
  /** Navigation is blocked while something is being copied. */
  locked: boolean;
  /** Buttons at the top right. */
  tools?: ReactNode;
  footer?: ReactNode;
  /** Shown instead of the list, e.g. when no phone is connected. */
  empty?: ReactNode;
}

export function FilePane({ title, pane, locked, tools, footer, empty }: Props) {
  const { path, place, visible, picked, setPicked } = pane;
  const box = useRef<HTMLDivElement>(null);
  const anchor = useRef(0);
  const [view, setView] = useState({ top: 0, height: 600 });

  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return;
    const measure = () => setView({ top: el.scrollTop, height: el.clientHeight });
    const watcher = new ResizeObserver(measure);
    watcher.observe(el);
    return () => watcher.disconnect();
  }, [empty == null]);

  useLayoutEffect(() => {
    if (box.current) box.current.scrollTop = 0;
    anchor.current = 0;
  }, [path]);

  // Folders above the current one, down from the place we are in.
  const crumbs: { name: string; path: string }[] = [];
  if (path && place) {
    crumbs.push(place);
    let at = place.path.replace(/\/$/, "");
    for (const part of path.slice(at.length).split("/").filter(Boolean)) {
      at += `/${part}`;
      crumbs.push({ name: part, path: at });
    }
  }
  const parent = crumbs[crumbs.length - 2]?.path ?? (place && upFrom(place.path, pane.places));

  function pick(index: number, e: { ctrlKey: boolean; metaKey: boolean; shiftKey: boolean }, toggle = false) {
    const target = visible[index];
    if (e.shiftKey) {
      const [a, b] = [Math.min(anchor.current, index), Math.max(anchor.current, index)];
      setPicked(new Set(visible.slice(a, b + 1).map((x) => x.path)));
      return;
    }
    anchor.current = index;
    if (toggle || e.ctrlKey || e.metaKey) {
      const next = new Set(picked);
      if (!next.delete(target.path)) next.add(target.path);
      setPicked(next);
    } else {
      setPicked(new Set([target.path]));
    }
  }

  const count = pane.selection.length;
  const all = visible.length > 0 && count === visible.length;
  const files = pane.selection.filter((e) => !e.isDir);
  const first = Math.max(0, Math.floor(view.top / ROW) - 8);
  const rows = visible.slice(first, first + Math.ceil(view.height / ROW) + 16);

  return (
    <section className="panel file-pane" aria-label={title}>
      <header className="pane-head">
        <strong>{title}</strong>
        {pane.places.length > 1 && !empty && (
          <select
            aria-label={`${title}: konum`}
            value={place?.path ?? ""}
            disabled={locked}
            onChange={(e) => pane.open(e.target.value)}
          >
            {pane.places.map((p) => (
              <option key={p.path} value={p.path}>
                {p.name}
              </option>
            ))}
          </select>
        )}
        {!empty && tools && <div className="pane-tools">{tools}</div>}
      </header>

      {empty ?? (
        <>
          <div className="pane-path">
            <button className="ghost icon" title="Üst klasör" disabled={!parent || locked} onClick={() => parent && pane.open(parent)}>
              <UpIcon />
            </button>
            <nav className="crumbs" title={path ?? ""}>
              {crumbs.map((c, i) => (
                <button key={c.path} className="ghost" disabled={locked || i === crumbs.length - 1} onClick={() => pane.open(c.path)}>
                  {c.name}
                </button>
              ))}
            </nav>
            <button className="ghost icon" title="Yenile" disabled={pane.loading} onClick={pane.refresh}>
              <RefreshIcon />
            </button>
          </div>

          <div className="pane-options">
            <label>
              <input
                type="checkbox"
                checked={all}
                disabled={!visible.length}
                onChange={() => setPicked(all ? new Set() : new Set(visible.map((e) => e.path)))}
              />
              Tümü
            </label>
            <label>
              <input type="checkbox" checked={pane.hidden} onChange={(e) => pane.setHidden(e.target.checked)} />
              Gizliler
            </label>
            <span className="spacer" />
            <select aria-label={`${title}: sıralama`} value={pane.sort} onChange={(e) => pane.setSort(e.target.value as SortKey)}>
              <option value="name">Ada göre</option>
              <option value="date">En yeni önce</option>
              <option value="size">En büyük önce</option>
            </select>
          </div>

          <div className="file-list" ref={box} onScroll={(e) => setView({ top: e.currentTarget.scrollTop, height: e.currentTarget.clientHeight })}>
            {pane.error ? (
              <p className="error list-note">{pane.error}</p>
            ) : !visible.length ? (
              <p className="muted list-note">{pane.loading ? "Açılıyor…" : "Bu klasör boş."}</p>
            ) : (
              <div style={{ height: visible.length * ROW, paddingTop: first * ROW }}>
                {rows.map((e, i) => (
                  <Row
                    key={e.path}
                    entry={e}
                    selected={picked.has(e.path)}
                    onPick={(ev, toggle) => pick(first + i, ev, toggle)}
                    onOpen={() => e.isDir && !locked && pane.open(e.path)}
                  />
                ))}
              </div>
            )}
          </div>

          <div className="pane-status muted">
            {count
              ? `${count} öğe seçili${files.length ? ` · ${formatSize(files.reduce((n, e) => n + e.size, 0))}` : ""}`
              : `${visible.length} öğe`}
          </div>
          {footer}
        </>
      )}
    </section>
  );
}

/** Leaving "İndirilenler" upwards should lead to the home folder, not stop. */
function upFrom(path: string, places: { path: string }[]) {
  if (path.endsWith("/")) return undefined;
  const cut = path.slice(0, path.lastIndexOf("/"));
  // "/home" is inside "/", "C:/Users" is inside "C:/".
  const parent = cut.includes("/") ? cut : `${cut}/`;
  return places.some((p) => contains(p.path, parent)) ? parent : undefined;
}

function Row(props: {
  entry: Entry;
  selected: boolean;
  onPick: (e: React.MouseEvent, toggle?: boolean) => void;
  onOpen: () => void;
}) {
  const { entry, selected, onPick, onOpen } = props;
  return (
    <div className={`file-row ${selected ? "selected" : ""}`} onClick={(e) => onPick(e)} onDoubleClick={onOpen} title={entry.name}>
      <input
        type="checkbox"
        aria-label={`Seç: ${entry.name}`}
        checked={selected}
        onChange={() => {}}
        onClick={(e) => {
          e.stopPropagation();
          onPick(e, true);
        }}
        onDoubleClick={(e) => e.stopPropagation()}
      />
      <span className={`file-icon ${entry.isDir ? "dir" : ""}`}>{entry.isDir ? <FolderIcon /> : <FileIcon />}</span>
      {entry.isDir ? (
        <button
          className="file-label link"
          onClick={(e) => {
            e.stopPropagation();
            onOpen();
          }}
        >
          {entry.name}
        </button>
      ) : (
        <span className="file-label">{entry.name}</span>
      )}
      <span className="file-size muted">{entry.isDir ? "" : formatSize(entry.size)}</span>
      <span className="file-date muted">{formatDate(entry.mtime)}</span>
    </div>
  );
}
