import { useEffect, useMemo, useState } from "react";
import { platform } from "../../platform";
import {
  Device,
  Direction,
  Entry,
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
import { ConflictDialog, WifiDialog } from "./Dialogs";
import { Copy, Job, setJob, useJob } from "./jobStore";
import { Shown, TransferView } from "./TransferView";
import { usePane } from "./usePane";
import { useWifi, Wifi } from "./wifi";
import "./phone.css";

const NO_PLACES: Place[] = [];

export function PhoneTool() {
  const [status, setStatus] = useState<PhoneStatus | null>(null);
  const [statusError, setStatusError] = useState<string | null>(null);
  const [chosen, setChosen] = useState<string | null>(null);
  const [pcPlaces, setPcPlaces] = useState<Place[]>(NO_PLACES);
  const [storage, setStorage] = useState<{ serial: string; places: Place[] } | null>(null);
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

  async function remove(entries: Entry[], backup: string | null) {
    if (!serial) return;
    setJob({ kind: "running", label: backup ? "Önce yedekleniyor" : "Siliniyor", progress: null });
    try {
      await phoneDelete(serial, entries.map((e) => e.path), backup);
      setJob({
        kind: "done",
        message: `${entries.length} öğe telefondan silindi.${backup ? ` Yedeği: ${backup}` : ""}`,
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

  return (
    <TransferView
      title={serial ? device!.model : "Telefon"}
      pc={pc}
      phone={phone}
      running={running}
      job={shown(job)}
      onCloseJob={() => setJob({ kind: "idle" })}
      loadPhoto={(e) => photoBytes(serial, e)}
      onCopy={startCopy}
      onRename={(path, name) => phoneRename(serial!, path, name)}
      onMkdir={(parent, name) => phoneMkdir(serial!, parent, name)}
      onDelete={remove}
      empty={serial && ready ? undefined : <NoPhone status={status} device={device} error={statusError} wifi={wifi} />}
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
        </>
      }
    >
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
    </TransferView>
  );
}

function shown(job: Job): Shown {
  if (job.kind === "conflict") return { kind: "idle" };
  if (job.kind !== "running") return job;
  const p = job.progress;
  return {
    kind: "running",
    label: p?.phase === "scan" ? "Dosyalar taranıyor" : p?.phase === "delete" ? "Siliniyor" : job.label,
    progress: p?.phase === "copy" ? p : null,
    onCancel: p?.phase === "delete" ? undefined : () => phoneCancel(),
  };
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
