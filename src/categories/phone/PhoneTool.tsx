import { useEffect, useMemo, useState } from "react";
import { BackIcon } from "../../components/Icons";
import { platform, shownPath } from "../../platform";
import {
  Device,
  Direction,
  localList,
  localPlaces,
  OnConflict,
  phoneCancel,
  phoneDelete,
  phoneList,
  phoneMkdir,
  phonePlaces,
  phoneRename,
  phoneStatus,
  PhoneStatus,
  phoneTransfer,
  photoBytes,
  Place,
} from "./api";
import { ConflictDialog, DeleteDialog, NameDialog, WifiDialog } from "./Dialogs";
import { FilePane } from "./FilePane";
import { formatSize, photoType, stamp } from "./format";
import { Copy, Job, setJob, useJob } from "./jobStore";
import { PhotoPreview } from "./PhotoPreview";
import { Pane, usePane } from "./usePane";
import { useWifi, Wifi } from "./wifi";
import "./phone.css";

type Dialog = "delete" | "rename" | "mkdir" | null;

const NO_PLACES: Place[] = [];

export function PhoneTool() {
  const [status, setStatus] = useState<PhoneStatus | null>(null);
  const [statusError, setStatusError] = useState<string | null>(null);
  const [chosen, setChosen] = useState<string | null>(null);
  const [pcPlaces, setPcPlaces] = useState<Place[]>(NO_PLACES);
  const [storage, setStorage] = useState<{ serial: string; places: Place[] } | null>(null);
  const [dialog, setDialog] = useState<Dialog>(null);
  const [wifiDevice, setWifiDevice] = useState<Device | null>(null);
  const wifi = useWifi();
  const job = useJob();

  // adb keeps listing a wireless phone for a while after it is gone.
  const found = status?.devices ?? [];
  const devices = found.filter((d) => !(d.wireless && d.state === "offline") || found.length === 1);
  const readyDevices = devices.filter((d) => d.state === "ready");
  // The cable is faster, so it wins unless the user chose otherwise.
  const device =
    devices.find((d) => d.serial === chosen) ?? readyDevices.find((d) => !d.wireless) ?? readyDevices[0] ?? devices[0];
  const serial = device?.state === "ready" ? device.serial : null;

  useEffect(() => {
    localPlaces().then(setPcPlaces);
  }, []);

  // Notice phones being plugged in, unplugged or unlocked.
  useEffect(() => {
    let active = true;
    let timer: ReturnType<typeof setTimeout>;
    async function poll() {
      try {
        const next = await phoneStatus();
        if (!active) return;
        setStatus((old) => (JSON.stringify(old) === JSON.stringify(next) ? old : next));
        setStatusError(null);
      } catch (e) {
        if (!active) return;
        setStatusError(String(e));
      }
      timer = setTimeout(poll, 2000);
    }
    poll();
    return () => {
      active = false;
      clearTimeout(timer);
    };
  }, []);

  useEffect(() => {
    if (!serial) return setStorage(null);
    let active = true;
    phonePlaces(serial)
      .catch(() => [{ name: "Dahili depolama", path: "/sdcard" }])
      .then((places) => active && setStorage({ serial, places }));
    return () => {
      active = false;
    };
  }, [serial]);

  const ready = storage != null && storage.serial === serial;
  const listPhone = useMemo(() => (ready && serial ? (path: string) => phoneList(serial, path) : null), [ready, serial]);
  const pc = usePane(localList, pcPlaces);
  const phone = usePane(listPhone, ready ? storage.places : NO_PLACES);
  const running = job.kind === "running" || wifi.task != null;

  // Show what changed once a copy or delete ends.
  const ended = job.kind === "done" || job.kind === "error";
  useEffect(() => {
    if (!ended) return;
    pc.refresh();
    phone.refresh();
  }, [ended]);

  async function copy(c: Copy, onConflict: OnConflict = "ask") {
    setJob({ kind: "running", label: c.direction === "toPhone" ? "Telefona kopyalanıyor" : "Bilgisayara kopyalanıyor", progress: null });
    try {
      const r = await phoneTransfer({ ...c, onConflict });
      if (r.status === "conflicts") {
        setJob({ kind: "conflict", copy: c, names: r.names, count: r.count });
        return;
      }
      const skipped = r.skipped ? `, ${r.skipped} dosya atlandı` : "";
      setJob({ kind: "done", message: `${r.copied} dosya kopyalandı${skipped}.`, errors: r.errors });
    } catch (e) {
      setJob({ kind: "error", message: String(e) });
    }
  }

  function startCopy(direction: Direction) {
    const [from, to] = direction === "toPhone" ? [pc, phone] : [phone, pc];
    if (!serial || !to.path || !from.selection.length) return;
    copy({ serial, direction, sources: from.selection.map((e) => e.path), dest: to.path });
  }

  async function remove(folder: string | null) {
    if (!serial) return;
    const paths = phone.selection.map((e) => e.path);
    const backup = folder && shownPath(`${folder.replace(/[\\/]$/, "")}/telefon-yedek-${stamp()}`);
    setDialog(null);
    setJob({ kind: "running", label: backup ? "Önce yedekleniyor" : "Siliniyor", progress: null });
    try {
      await phoneDelete(serial, paths, backup);
      setJob({
        kind: "done",
        message: `${paths.length} öğe telefondan silindi.${backup ? ` Yedeği: ${backup}` : ""}`,
        errors: [],
      });
    } catch (e) {
      setJob({ kind: "error", message: String(e) });
    }
  }

  async function openWifi() {
    const opened = await wifi.open(wifiDevice!.serial);
    if (!opened) return;
    // Switch over, so that the cable can go.
    setChosen(opened.result.address);
    setWifiDevice(null);
  }

  async function closeWifi() {
    if (await wifi.close(wifiDevice!.serial)) setWifiDevice(null);
  }

  const home = pcPlaces[0]?.path ?? "";
  const one = phone.selection.length === 1 ? phone.selection[0] : null;

  return (
    <div className="phone-tool">
      <div className="panes">
        <FilePane title="Bilgisayar" pane={pc} locked={running} footer={<Preview pane={pc} serial={null} />} />

        <div className="copy-buttons">
          <button
            className="primary"
            disabled={running || !pc.selection.length || !phone.path || !!phone.error}
            onClick={() => startCopy("toPhone")}
            title="Seçilenleri telefona kopyala"
          >
            <span className="flip"><BackIcon /></span>
            Telefona
          </button>
          <button
            className="primary"
            disabled={running || !phone.selection.length || !pc.path || !!pc.error}
            onClick={() => startCopy("toPc")}
            title="Seçilenleri bilgisayara kopyala"
          >
            <BackIcon />
            Bilgisayara
          </button>
        </div>

        <FilePane
          title={serial ? device!.model : "Telefon"}
          pane={phone}
          locked={running}
          footer={<Preview pane={phone} serial={serial} />}
          empty={
            serial && ready ? undefined : <NoPhone status={status} device={device} error={statusError} wifi={wifi} />
          }
          tools={
            <>
              {devices.length > 1 && (
                <select aria-label="Telefon seç" value={device?.serial} disabled={running} onChange={(e) => setChosen(e.target.value)}>
                  {devices.map((d) => (
                    <option key={d.serial} value={d.serial}>
                      {d.wireless ? "Kablosuz" : "Kablo"} · {d.model}
                    </option>
                  ))}
                </select>
              )}
              <button
                disabled={running}
                title={device?.wireless ? "Kablosuz bağlı" : "Kablosuz bağlan"}
                onClick={() => {
                  wifi.clearError();
                  setWifiDevice(device!);
                }}
              >
                {device?.wireless && <span className="wifi-on" />}
                Kablosuz
              </button>
              <button disabled={running || !phone.path || !!phone.error} onClick={() => setDialog("mkdir")}>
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

      <JobBar job={job} onClose={() => setJob({ kind: "idle" })} />

      {job.kind === "conflict" && (
        <ConflictDialog
          names={job.names}
          count={job.count}
          onChoose={(choice) => copy(job.copy, choice)}
          onClose={() => setJob({ kind: "idle" })}
        />
      )}
      {wifiDevice && (
        <WifiDialog
          device={wifiDevice}
          wifi={wifi}
          onOpen={openWifi}
          onCloseAccess={closeWifi}
          onClose={() => setWifiDevice(null)}
        />
      )}
      {dialog === "delete" && serial && phone.selection.length > 0 && (
        <DeleteDialog
          entries={phone.selection}
          defaultFolder={shownPath(`${home}/Telefon Yedekleri`)}
          onDelete={remove}
          onClose={() => setDialog(null)}
        />
      )}
      {dialog === "rename" && serial && one && (
        <NameDialog
          title="Yeniden adlandır"
          initial={one.name}
          action="Kaydet"
          onSubmit={async (name) => {
            await phoneRename(serial, one.path, name);
            phone.refresh();
          }}
          onClose={() => setDialog(null)}
        />
      )}
      {dialog === "mkdir" && serial && phone.path && (
        <NameDialog
          title="Yeni klasör"
          initial="Yeni klasör"
          action="Oluştur"
          onSubmit={async (name) => {
            await phoneMkdir(serial, phone.path!, name);
            phone.refresh();
          }}
          onClose={() => setDialog(null)}
        />
      )}
    </div>
  );
}

function Preview({ pane, serial }: { pane: Pane; serial: string | null }) {
  const [entry, ...more] = pane.selection;
  if (!entry || more.length || entry.isDir || !photoType(entry.name)) return null;
  return <PhotoPreview key={`${serial}:${entry.path}`} entry={entry} load={(e) => photoBytes(serial, e)} />;
}

function JobBar({ job, onClose }: { job: Job; onClose: () => void }) {
  if (job.kind === "idle" || job.kind === "conflict") return null;
  if (job.kind === "running") {
    const p = job.progress;
    const ratio = p?.phase === "copy" && p.totalBytes > 0 ? Math.min(1, p.doneBytes / p.totalBytes) : null;
    const label = p?.phase === "scan" ? "Dosyalar taranıyor" : p?.phase === "delete" ? "Siliniyor" : job.label;
    return (
      <div className="panel job-bar" role="status">
        <div className="progress">
          <div
            className={`bar ${ratio == null ? "indeterminate" : ""}`}
            style={ratio != null ? { width: `${ratio * 100}%` } : undefined}
          />
        </div>
        <div className="job-line">
          <span>
            {label}
            {ratio != null ? ` %${Math.floor(ratio * 100)}` : "…"}
          </span>
          {ratio != null && p && (
            <span className="muted job-file">
              {p.doneFiles + 1}/{p.totalFiles} · {formatSize(p.doneBytes)} / {formatSize(p.totalBytes)} · {p.file}
            </span>
          )}
          <span className="spacer" />
          {p?.phase !== "delete" && <button onClick={() => phoneCancel()}>İptal</button>}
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

function NoPhone({ status, device, error, wifi }: {
  status: PhoneStatus | null;
  device?: Device;
  error: string | null;
  wifi: Wifi;
}) {
  // A wireless phone that stopped answering is as good as none.
  if (device?.wireless && device.state === "offline") device = undefined;
  if (status?.adbInstalled && !error && !device && wifi.task && wifi.task !== "reconnect") {
    return (
      <div className="no-phone">
        <h2>{wifi.task === "open" ? "Kablosuz bağlanıyor…" : "Kablosuz kapatılıyor…"}</h2>
      </div>
    );
  }
  if (status?.adbInstalled && !error && !device && wifi.phone) return <Reconnect wifi={wifi} />;

  let title = "Telefon aranıyor…";
  let body = null;
  if (error) {
    title = "Telefona bakılamadı";
    body = <p className="error">{error}</p>;
  } else if (status && !status.adbInstalled) {
    title = "adb kurulu değil";
    body = platform === "windows" ? (
      <p>
        <code>adb.exe</code> uygulamayla birlikte gelir ama bulunamadı. Uygulamayı yeniden kur. Antivirüs programı
        dosyayı karantinaya almış da olabilir.
      </p>
    ) : (
      <p>
        Telefonla konuşmak için <code>android-tools</code> paketi gerekir. Terminalde şunu çalıştır:
        <br />
        <code>sudo pacman -S android-tools</code>
      </p>
    );
  } else if (device?.state === "unauthorized") {
    title = "Telefonda izin vermen gerekiyor";
    body = (
      <p>
        Telefonun kilidini aç. <strong>USB hata ayıklamasına izin verilsin mi?</strong> sorusuna izin ver.
        {!device.wireless && " Soru görünmüyorsa kabloyu çıkarıp tekrar tak."}
      </p>
    );
  } else if (device?.state === "noPermission") {
    title = "Bilgisayar telefona erişemiyor";
    body = (
      <p>
        USB erişim kuralları eksik. Şunu çalıştır, sonra kabloyu çıkarıp tekrar tak:
        <br />
        <code>sudo pacman -S android-udev</code>
      </p>
    );
  } else if (device?.state === "offline") {
    title = "Telefon yanıt vermiyor";
    body = <p>Telefonun kilidini aç, kabloyu çıkarıp tekrar tak.</p>;
  } else if (status && !device) {
    title = "Telefonunu USB kablosuyla bağla";
    body = (
      <ol>
        <li>
          Telefonda <strong>Ayarlar › Telefon hakkında</strong> bölümünde <strong>yapı numarasına</strong> (Xiaomi'de{" "}
          <strong>OS sürümüne</strong>) 7 kez dokun.
        </li>
        <li>
          <strong>Geliştirici seçenekleri</strong> içinden <strong>USB hata ayıklama</strong>yı aç.
        </li>
        <li>Kabloyu tak ve telefonda çıkan soruya izin ver.</li>
      </ol>
    );
  }
  return (
    <div className="no-phone">
      <h2>{title}</h2>
      {body}
      {status?.adbInstalled && !device && <p className="muted">Bağlandığında burası kendiliğinden açılır.</p>}
      {platform === "windows" && status?.adbInstalled && !device && !error && (
        <details className="driver-help">
          <summary>Bunları yaptım ama telefon görünmüyor</summary>
          <p>
            Önce başka bir kablo dene, bazı kablolar yalnızca şarj eder. Yine görünmüyorsa Windows'ta telefonun USB
            sürücüsü eksik olabilir:
          </p>
          <ol>
            <li>
              <strong>Ayarlar › Windows Update › Gelişmiş seçenekler › İsteğe bağlı güncellemeler</strong> bölümünde
              telefonunla ilgili bir sürücü varsa kur.
            </li>
            <li>Yoksa telefonunun markasının sitesinden "USB driver" indirip kur.</li>
            <li>Kabloyu çıkarıp tekrar tak.</li>
          </ol>
        </details>
      )}
    </div>
  );
}

function Reconnect({ wifi }: { wifi: Wifi }) {
  return (
    <div className="no-phone">
      <h2>Telefonun bağlı değil</h2>
      <p>Bu telefona daha önce kablosuz bağlandın. Hotspot'u ya da ortak Wi-Fi'yi aç, sonra:</p>
      <button className="primary" disabled={!!wifi.task} onClick={wifi.reconnect}>
        {wifi.task ? "Bağlanıyor…" : "Kablosuz bağlan"}
      </button>
      {wifi.error && (
        <>
          <p className="error">{wifi.error}</p>
          <ul>
            <li>Bilgisayar telefonun hotspot'una ya da aynı Wi-Fi ağına bağlı mı?</li>
            <li>Telefon yeniden başladıysa kabloyu bir kez tak ve <strong>Kablosuz</strong> düğmesiyle tekrar aç.</li>
            <li>Bağlantı açıkken telefonun Wi-Fi adresi değiştiyse yine bir kez kablo takman gerekir.</li>
          </ul>
        </>
      )}
      <p className="muted">
        Kabloyu takarsan burası kendiliğinden açılır.{" "}
        <button className="link-button" disabled={!!wifi.task} onClick={wifi.forget}>
          Bu telefonu unut
        </button>
      </p>
    </div>
  );
}
