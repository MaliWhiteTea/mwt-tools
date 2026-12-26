import { ReactNode, useEffect, useState } from "react";
import { BackIcon } from "../../components/Icons";
import { shownPath } from "../../platform";
import { Direction, Entry, photoBytes } from "./api";
import { DeleteDialog, NameDialog } from "./Dialogs";
import { FilePane } from "./FilePane";
import { formatSize, photoType, stamp } from "./format";
import { PhotoPreview } from "./PhotoPreview";
import { Pane } from "./usePane";

/** What the bar at the bottom shows. */
export type Shown =
  | { kind: "idle" }
  | {
      kind: "running";
      label: string;
      /** Missing while there is nothing to count yet. */
      progress: { file: string; doneBytes: number; totalBytes: number; doneFiles: number; totalFiles: number } | null;
      /** Missing when it is too late to stop. */
      onCancel?: () => void;
    }
  | { kind: "done"; message: string; errors: string[] }
  | { kind: "error"; message: string };

interface Props {
  /** Name of the phone, or of its panel while there is none. */
  title: string;
  pc: Pane;
  phone: Pane;
  /** Nothing can be started while something is running. */
  running: boolean;
  job: Shown;
  onCloseJob: () => void;
  loadPhoto: (entry: Entry) => Promise<ArrayBuffer>;
  onCopy: (direction: Direction) => void;
  onRename: (path: string, name: string) => Promise<void>;
  onMkdir: (parent: string, name: string) => Promise<void>;
  /** `backup` is a folder that does not exist yet. */
  onDelete: (entries: Entry[], backup: string | null) => void;
  /** More buttons above the phone's files. */
  tools?: ReactNode;
  /** Shown instead of the phone's files. */
  empty?: ReactNode;
  /** Shown between the panels and the bar. */
  children?: ReactNode;
}

/** Computer on the left, phone on the right, however the two are connected. */
export function TransferView({ title, pc, phone, running, job, children, ...props }: Props) {
  const [dialog, setDialog] = useState<"delete" | "rename" | "mkdir" | null>(null);
  const phoneReady = !!phone.path && !phone.error;
  const one = phone.selection.length === 1 ? phone.selection[0] : null;

  // Show what changed once a copy or delete ends.
  const ended = job.kind === "done" || job.kind === "error";
  useEffect(() => {
    if (!ended) return;
    pc.refresh();
    phone.refresh();
  }, [ended]);

  function remove(folder: string | null) {
    setDialog(null);
    props.onDelete(phone.selection, folder && shownPath(`${folder.replace(/[\\/]$/, "")}/telefon-yedek-${stamp()}`));
  }

  return (
    <div className="phone-tool">
      <div className="panes">
        <FilePane title="Bilgisayar" pane={pc} locked={running} footer={<Preview pane={pc} load={(e) => photoBytes(null, e)} />} />
        <div className="copy-buttons">
          <button
            className="primary"
            disabled={running || !pc.selection.length || !phoneReady}
            onClick={() => props.onCopy("toPhone")}
            title="Seçilenleri telefona kopyala"
          >
            <span className="flip"><BackIcon /></span>
            Telefona
          </button>
          <button
            className="primary"
            disabled={running || !phone.selection.length || !pc.path || !!pc.error}
            onClick={() => props.onCopy("toPc")}
            title="Seçilenleri bilgisayara kopyala"
          >
            <BackIcon />
            Bilgisayara
          </button>
        </div>
        <FilePane
          title={title}
          pane={phone}
          locked={running}
          footer={<Preview pane={phone} load={props.loadPhoto} />}
          empty={props.empty}
          tools={
            <>
              {props.tools}
              <button disabled={running || !phoneReady} onClick={() => setDialog("mkdir")}>
                Yeni klasör
              </button>
              <button disabled={running || !one} onClick={() => setDialog("rename")}>
                Adlandır
              </button>
              <button className="danger" disabled={running || !phone.selection.length} onClick={() => setDialog("delete")}>
                Sil
              </button>
            </>
          }
        />
      </div>
      {children}
      <JobBar job={job} onClose={props.onCloseJob} />

      {dialog === "delete" && phone.selection.length > 0 && (
        <DeleteDialog
          entries={phone.selection}
          defaultFolder={shownPath(`${pc.places[0]?.path ?? ""}/Telefon Yedekleri`)}
          onDelete={remove}
          onClose={() => setDialog(null)}
        />
      )}
      {dialog === "rename" && one && (
        <NameDialog
          title="Yeniden adlandır"
          initial={one.name}
          action="Kaydet"
          onSubmit={async (name) => {
            await props.onRename(one.path, name);
            phone.refresh();
          }}
          onClose={() => setDialog(null)}
        />
      )}
      {dialog === "mkdir" && phone.path && (
        <NameDialog
          title="Yeni klasör"
          initial="Yeni klasör"
          action="Oluştur"
          onSubmit={async (name) => {
            await props.onMkdir(phone.path!, name);
            phone.refresh();
          }}
          onClose={() => setDialog(null)}
        />
      )}
    </div>
  );
}

function Preview({ pane, load }: { pane: Pane; load: (entry: Entry) => Promise<ArrayBuffer> }) {
  const [entry, ...more] = pane.selection;
  if (!entry || more.length || entry.isDir || !photoType(entry.name)) return null;
  return <PhotoPreview key={entry.path} entry={entry} load={load} />;
}

function JobBar({ job, onClose }: { job: Shown; onClose: () => void }) {
  if (job.kind === "idle") return null;
  if (job.kind === "running") {
    const p = job.progress;
    const ratio = p && p.totalBytes > 0 ? Math.min(1, p.doneBytes / p.totalBytes) : null;
    return (
      <div className="panel job-bar" role="status">
        <div className="progress">
          <div className={`bar ${ratio == null ? "indeterminate" : ""}`} style={ratio != null ? { width: `${ratio * 100}%` } : undefined} />
        </div>
        <div className="job-line">
          <span>
            {job.label}
            {ratio != null ? ` %${Math.floor(ratio * 100)}` : "…"}
          </span>
          {p && (
            <span className="muted job-file">
              {Math.min(p.doneFiles + 1, p.totalFiles)}/{p.totalFiles} · {formatSize(p.doneBytes)} / {formatSize(p.totalBytes)} · {p.file}
            </span>
          )}
          <span className="spacer" />
          {job.onCancel && <button onClick={job.onCancel}>İptal</button>}
        </div>
      </div>
    );
  }
  const errors = job.kind === "done" ? job.errors : [];
  return (
    <div className="panel job-bar" role="status">
      <div className="job-line">
        <span className={job.kind === "error" ? "error" : "success"}>{job.message}</span>
        <span className="spacer" />
        <button onClick={onClose}>Kapat</button>
      </div>
      {errors.length > 0 && (
        <div className="job-errors error">
          {errors.length} dosya kopyalanamadı:{"\n"}
          {errors.slice(0, 50).join("\n")}
        </div>
      )}
    </div>
  );
}
