import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useCallback, useEffect, useState } from "react";
import { formatSize } from "../categories/phone/format";

interface Status {
  current: string;
  supported: boolean;
  auto: boolean;
  checked: number;
  version: string | null;
  size: number;
  /** Bytes so far, while downloading. */
  done: number | null;
  ready: boolean;
  metered: boolean;
  /** Did not work here or was undone by the user. */
  failed: boolean;
  previous: string | null;
}

/** The version of the app and what to do about a newer one. */
export function Updates() {
  const [status, setStatus] = useState<Status | null>(null);
  const [error, setError] = useState("");
  const [note, setNote] = useState("");
  const [busy, setBusy] = useState(false);

  // Fails on systems that have no updates, where nothing is shown.
  const load = useCallback(() => invoke<Status>("update_status").then(setStatus, () => {}), []);
  useEffect(() => {
    load();
    const stop = listen<Status>("update-event", (e) => setStatus(e.payload));
    return () => void stop.then((f) => f(), () => {});
  }, [load]);

  if (!status) return null;
  if (!status.supported) return <p className="updates muted">Sürüm {status.current}</p>;

  const run = async (command: string, args?: Record<string, unknown>) => {
    setBusy(true);
    setError("");
    setNote("");
    try {
      await invoke(command, args);
      if (command === "update_check") setNote("Denetlendi.");
    } catch (e) {
      setError(String(e));
    }
    await load();
    setBusy(false);
  };
  const { version, done } = status;

  return (
    <section className="updates" aria-label="Güncelleme">
      {version && (
        <div className="panel">
          <strong>MWT Tools {version} hazır</strong>
          {done !== null ? (
            <>
              <progress value={done} max={status.size} />
              <span className="muted">
                {formatSize(done)} / {formatSize(status.size)}
              </span>
            </>
          ) : status.ready ? (
            <>
              <span className="muted">
                {status.failed || !status.auto
                  ? "İndirildi. Kurulunca uygulama yeniden açılır."
                  : "İndirildi. Bu pencere kapalıyken kendiliğinden kurulur, istersen şimdi kur."}
              </span>
              <button className="primary" disabled={busy} onClick={() => run("update_install")}>
                Şimdi kur
              </button>
            </>
          ) : (
            <>
              <span className="muted">
                {status.metered
                  ? `İnternetin mobil veri olabileceği için indirilmedi. ${formatSize(status.size)} harcar.`
                  : `${formatSize(status.size)} indirilecek.`}
              </span>
              <button className="primary" disabled={busy} onClick={() => run("update_download")}>
                İndir
              </button>
            </>
          )}
          {status.failed && (
            <span className="error">Bu sürüm burada açılmadı ya da geri alındı. Bu yüzden kendiliğinden kurulmaz.</span>
          )}
        </div>
      )}
      <div className="updates-row muted">
        <span>Sürüm {status.current}</span>
        <button className="ghost" disabled={busy || done !== null} onClick={() => run("update_check")}>
          Güncelleme denetle
        </button>
        <label>
          <input type="checkbox" checked={status.auto} onChange={(e) => run("update_set_auto", { on: e.target.checked })} />{" "}
          Kendiliğinden güncelle
        </label>
        {status.previous && (
          <button className="ghost" disabled={busy || done !== null} onClick={() => run("update_go_back")}>
            {status.previous} sürümüne dön
          </button>
        )}
      </div>
      {note && !version && <p className="muted">{note} En güncel sürümü kullanıyorsun.</p>}
      {error && <p className="error">{error}</p>}
    </section>
  );
}
