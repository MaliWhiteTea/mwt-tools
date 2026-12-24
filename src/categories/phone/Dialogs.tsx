import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { FormEvent, ReactNode, useEffect, useRef, useState } from "react";
import { Device, Entry, OnConflict } from "./api";
import { Wifi } from "./wifi";

export function Modal({ title, onClose, children }: { title: string; onClose: () => void; children: ReactNode }) {
  const ref = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    ref.current?.showModal();
  }, []);
  return (
    <dialog ref={ref} className="modal panel" aria-label={title} onClose={onClose}>
      <h2>{title}</h2>
      {children}
    </dialog>
  );
}

function Names({ names, count }: { names: string[]; count: number }) {
  return (
    <ul className="name-list">
      {names.map((n) => (
        <li key={n}>{n}</li>
      ))}
      {count > names.length && <li className="muted">ve {count - names.length} dosya daha</li>}
    </ul>
  );
}

export function NameDialog(props: {
  title: string;
  initial: string;
  action: string;
  onSubmit: (name: string) => Promise<void>;
  onClose: () => void;
}) {
  const [name, setName] = useState(props.initial);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const input = useRef<HTMLInputElement>(null);

  useEffect(() => {
    // Select the name without its extension.
    const dot = props.initial.lastIndexOf(".");
    input.current?.focus();
    input.current?.setSelectionRange(0, dot > 0 ? dot : props.initial.length);
  }, []);

  async function submit(e: FormEvent) {
    e.preventDefault();
    setSaving(true);
    try {
      await props.onSubmit(name.trim());
      props.onClose();
    } catch (err) {
      setError(String(err));
      setSaving(false);
    }
  }

  return (
    <Modal title={props.title} onClose={props.onClose}>
      <form onSubmit={submit}>
        <input ref={input} className="text-input" value={name} aria-label="Ad" onChange={(e) => setName(e.target.value)} />
        {error && <p className="error">{error}</p>}
        <div className="modal-actions">
          <button type="button" onClick={props.onClose}>
            Vazgeç
          </button>
          <button className="primary" disabled={!name.trim() || saving}>
            {props.action}
          </button>
        </div>
      </form>
    </Modal>
  );
}

export function ConflictDialog(props: {
  names: string[];
  count: number;
  onChoose: (choice: Exclude<OnConflict, "ask">) => void;
  onClose: () => void;
}) {
  return (
    <Modal title={`${props.count} dosya hedefte zaten var`} onClose={props.onClose}>
      <Names names={props.names} count={props.count} />
      <p className="muted">Üzerine yazarsan hedefteki eski dosyalar geri getirilemez.</p>
      <div className="modal-actions">
        <button onClick={props.onClose}>Vazgeç</button>
        <button className="danger" onClick={() => props.onChoose("overwrite")}>
          Üzerine yaz
        </button>
        <button onClick={() => props.onChoose("skip")}>Bunları atla</button>
        <button className="primary" onClick={() => props.onChoose("keepBoth")}>
          İkisini de tut
        </button>
      </div>
    </Modal>
  );
}

export function WifiDialog({ device, wifi, onOpen, onCloseAccess, onClose }: {
  device: Device;
  wifi: Wifi;
  onOpen: () => void;
  onCloseAccess: () => void;
  onClose: () => void;
}) {
  const mayBeOpen = device.wireless || wifi.phone?.id === device.serial;
  return (
    <Modal title={device.wireless ? "Kablosuz bağlantı açık" : "Kablosuz bağlantı"} onClose={onClose}>
      {device.wireless ? (
        <p>Kapatırsan telefon ağdan erişime kapanır. Yeniden açmak için bir kez kablo takman gerekir.</p>
      ) : (
        <>
          <p>
            Bilgisayar telefonun hotspot'una bağlı olmalı ya da ikisi aynı Wi-Fi ağında olmalı. Bağlandıktan sonra
            kabloyu çıkarabilirsin.
          </p>
          <p>Telefon yeniden başlayınca kablosuz kapanır. Tekrar açmak için bir kez kablo gerekir.</p>
        </>
      )}
      <p className="muted">
        Açıkken telefon ağdan gelen bağlantıları dinler. Yalnızca telefonda izin verdiğin bilgisayarlar girebilir, ama
        dosyalar ayrıca şifrelenmeden gider. Başkalarının da kullandığı ağlarda işin bitince kapat.
      </p>
      {wifi.error && <p className="error">{wifi.error}</p>}
      {wifi.task && <p role="status">{wifi.task === "close" ? "Kapatılıyor…" : "Bağlanıyor. Telefonda soru çıkarsa izin ver…"}</p>}
      <div className="modal-actions">
        <button onClick={onClose}>Vazgeç</button>
        {mayBeOpen && (
          <button className="danger" disabled={!!wifi.task} onClick={onCloseAccess}>
            Kablosuzu kapat
          </button>
        )}
        {!device.wireless && (
          <button className="primary" disabled={!!wifi.task} onClick={onOpen}>
            Kablosuza geç
          </button>
        )}
      </div>
    </Modal>
  );
}

export function DeleteDialog(props: {
  entries: Entry[];
  defaultFolder: string;
  onDelete: (backupFolder: string | null) => void;
  onClose: () => void;
}) {
  const { entries } = props;
  const [backup, setBackup] = useState(true);
  const [folder, setFolder] = useState(props.defaultFolder);
  const hasFolder = entries.some((e) => e.isDir);

  async function choose() {
    const picked = await openDialog({ directory: true, title: "Yedek klasörü seç" });
    if (typeof picked === "string") setFolder(picked);
  }

  return (
    <Modal title={`Telefondan ${entries.length} öğe silinsin mi?`} onClose={props.onClose}>
      <Names names={entries.map((e) => (e.isDir ? `${e.name}/` : e.name))} count={entries.length} />
      {hasFolder && <p>Klasörler içindeki her şeyle birlikte silinir.</p>}
      <label className="check">
        <input type="checkbox" checked={backup} onChange={(e) => setBackup(e.target.checked)} />
        Silmeden önce bilgisayara yedekle
      </label>
      {backup ? (
        <div className="backup-folder">
          <span className="path" title={folder}>
            {folder}
          </span>
          <button onClick={choose}>Değiştir</button>
        </div>
      ) : (
        <p className="error">Dosyalar çöp kutusuna gitmez. Yedeksiz silersen geri getirilemez.</p>
      )}
      <div className="modal-actions">
        <button onClick={props.onClose}>Vazgeç</button>
        <button className="danger" onClick={() => props.onDelete(backup ? folder : null)}>
          {backup ? "Yedekle ve sil" : "Kalıcı olarak sil"}
        </button>
      </div>
    </Modal>
  );
}
