import { FormEvent, useCallback, useEffect, useMemo, useState } from "react";
import { BackIcon } from "../../components/Icons";
import { shownPath } from "../../platform";
import { Entry, localList, localPlaces, photoBytes, Place } from "../phone/api";
import { ConflictDialog, DeleteDialog, Modal, NameDialog } from "../phone/Dialogs";
import { FilePane } from "../phone/FilePane";
import { formatSize, photoType, stamp } from "../phone/format";
import { PhoneTool } from "../phone/PhoneTool";
import { PhotoPreview } from "../phone/PhotoPreview";
import { Pane, usePane } from "../phone/usePane";
import {
  cancelJob,
  closeJob,
  devicesCancelInvite,
  devicesInvite,
  devicesList,
  devicesMkdir,
  devicesOpenInbox,
  devicesPhoto,
  devicesPing,
  devicesPlaces,
  devicesRename,
  devicesSetAutostart,
  devicesSetRelay,
  devicesStatus,
  DevicesStatus,
  devicesUnpair,
  Job,
  onDeviceEvent,
  Route,
  PairedDevice,
  startJob,
  useJob,
} from "./api";
import "../phone/phone.css";
import "./devices.css";

const NO_PLACES: Place[] = [];
const CABLE = "cable";
/** Remembered while the app runs, so that returning opens the same tab. */
let lastChosen = "";

type Reach = { id: string; state: "searching" } | { id: string; state: "away"; error: string } | { id: string; state: "here"; places: Place[] };

const ROUTES: Record<Route, string> = {
  cable: "Kablo",
  local: "Yerel Ağ",
  internet: "İnternet",
  relay: "Sunucu",
};

export function DevicesTool() {
  const [status, setStatus] = useState<DevicesStatus | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [chosen, setChosen] = useState(lastChosen);
  const [dialog, setDialog] = useState<"pair" | "settings" | null>(null);

  const refresh = useCallback(async () => {
    try {
      const next = await devicesStatus();
      setStatus((old) => (JSON.stringify(old) === JSON.stringify(next) ? old : next));
      setError(null);
    } catch (e) {
      setError(String(e));
    }
  }, []);

  useEffect(() => {
    refresh();
    const timer = setInterval(refresh, 5000);
    const events = onDeviceEvent((e) => {
      if (e.type === "peers" || e.type === "paired") refresh();
      if (e.type === "paired") setDialog((d) => (d === "pair" ? null : d));
    });
    return () => {
      clearInterval(timer);
      events.then((stop) => stop());
    };
  }, [refresh]);

  if (error) return <p className="error">{error}</p>;
  if (!status) return <p className="muted">Açılıyor…</p>;
  const device = status.devices.find((d) => d.id === chosen) ?? (status.devices[0] as PairedDevice | undefined);

  const cable = chosen === CABLE;
  const choose = (id: string) => {
    lastChosen = id;
    setChosen(id);
  };

  return (
    <div className="devices">
      <div className="device-tabs">
        <div role="tablist" aria-label="Cihaz">
          {status.devices.map((d) => (
            <button key={d.id} role="tab" aria-selected={!cable && d === device} onClick={() => choose(d.id)}>
              {d.name}
            </button>
          ))}
          {!device && (
            <button role="tab" aria-selected={!cable} onClick={() => choose("")}>
              Uygulamayla
            </button>
          )}
          <button role="tab" aria-selected={cable} title="Büyük dosyalarda en hızlısı. Telefonda uygulama gerekmez." onClick={() => choose(CABLE)}>
            Kabloyla
          </button>
        </div>
        <button onClick={() => setDialog("settings")}>Ayarlar</button>
      </div>
      <div className="device-body">
        {cable ? (
          <PhoneTool />
        ) : (
          <div className="phone-tool">
            {device ? <Browser key={device.id} device={device} /> : <Welcome onPair={() => setDialog("pair")} onCable={() => choose(CABLE)} />}
          </div>
        )}
      </div>
      {dialog === "pair" && <PairDialog onClose={() => setDialog(null)} />}
      {dialog === "settings" && (
        <SettingsDialog status={status} onChanged={refresh} onPair={() => setDialog("pair")} onClose={() => setDialog(null)} />
      )}
    </div>
  );
}

function Welcome({ onPair, onCable }: { onPair: () => void; onCable: () => void }) {
  return (
    <div className="panel devices-welcome">
      <h2>Telefonunu bir kez eşle</h2>
      <p>Sonra iki cihaz aynı ağda, telefonun hotspot'unda ya da internet üzerinden birbirini kendisi bulur.</p>
      <ol>
        <li>Telefona MWT Tools uygulamasını kur ve aç.</li>
        <li>
          Burada <strong>Eşleme kodu göster</strong>'e bas.
        </li>
        <li>Telefonda kodu okut ve parmak izini göster.</li>
      </ol>
      <p className="muted">
        Dosyalar uçtan uca şifreli gider. Eşledikten sonra uygulama bilgisayar açılınca kendiliğinden başlar ve pencereyi
        kapatsan da çalışmaya devam eder.
      </p>
      <div className="modal-actions">
        <button onClick={onCable}>Uygulamasız, kabloyla kullan</button>
        <button className="primary" onClick={onPair}>
          Eşleme kodu göster
        </button>
      </div>
    </div>
  );
}

function Browser({ device }: { device: PairedDevice }) {
  const [pcPlaces, setPcPlaces] = useState<Place[]>(NO_PLACES);
  const [reach, setReach] = useState<Reach>({ id: device.id, state: "searching" });
  const [route, setRoute] = useState<Route | null>(null);
  const [attempt, setAttempt] = useState(0);
  const [dialog, setDialog] = useState<"delete" | "rename" | "mkdir" | null>(null);
  const job = useJob();
  const running = job.kind === "running";

  useEffect(() => {
    localPlaces().then(setPcPlaces);
  }, []);

  // Look for the phone while this screen is open and visible.
  const here = reach.state === "here";
  useEffect(() => {
    let active = true;
    let timer: ReturnType<typeof setTimeout>;
    async function look() {
      if (document.visibilityState === "visible" && !running) {
        try {
          const found = await devicesPing(device.id);
          if (active) setRoute(found);
          if (!here) {
            const places = await devicesPlaces(device.id);
            if (active) setReach({ id: device.id, state: "here", places });
          }
        } catch (e) {
          if (active) setReach({ id: device.id, state: "away", error: String(e) });
        }
      }
      if (active) timer = setTimeout(look, here ? 20_000 : 5_000);
    }
    if (here) timer = setTimeout(look, 20_000);
    else look();
    return () => {
      active = false;
      clearTimeout(timer);
    };
  }, [device.id, here, running, attempt]);

  // A cable was plugged in or pulled out, perhaps in the middle of a copy.
  useEffect(() => {
    const events = onDeviceEvent((e) => {
      if (e.type !== "route") return;
      setAttempt((a) => a + 1);
      if (here) devicesPing(device.id).then(setRoute, () => {});
    });
    return () => {
      events.then((stop) => stop());
    };
  }, [device.id, here]);

  const places = reach.state === "here" ? reach.places : NO_PLACES;
  const list = useMemo(() => (places.length ? (path: string) => devicesList(device.id, path) : null), [device.id, places]);
  const pc = usePane(localList, pcPlaces);
  const phone = usePane(list, places);

  const ended = job.kind === "done" || job.kind === "error";
  useEffect(() => {
    if (!ended) return;
    pc.refresh();
    phone.refresh();
  }, [ended]);

  const phoneReady = !!phone.path && !phone.error;
  const one = phone.selection.length === 1 ? phone.selection[0] : null;

  function remove(folder: string | null) {
    const backup = folder && `${folder.replace(/\\/g, "/").replace(/\/$/, "")}/telefon-yedek-${stamp()}`;
    setDialog(null);
    startJob({ to: "trash", id: device.id, items: phone.selection, backup });
  }

  return (
    <>
      <div className="panes">
        <FilePane title="Bilgisayar" pane={pc} locked={running} footer={<Preview pane={pc} load={(e) => photoBytes(null, e)} />} />
        <div className="copy-buttons">
          <button
            className="primary"
            disabled={running || !pc.selection.length || !phoneReady}
            onClick={() => startJob({ to: "phone", id: device.id, paths: pc.selection.map((e) => e.path), into: phone.path! })}
            title="Seçilenleri telefonda açık klasöre kopyala"
          >
            <span className="flip"><BackIcon /></span>
            Telefona
          </button>
          <button
            className="primary"
            disabled={running || !phone.selection.length || !pc.path || !!pc.error}
            onClick={() => startJob({ to: "pc", id: device.id, items: phone.selection, dest: pc.path! })}
            title="Seçilenleri bilgisayara kopyala"
          >
            <BackIcon />
            Bilgisayara
          </button>
        </div>
        <FilePane
          title={device.name}
          pane={phone}
          locked={running}
          footer={<Preview pane={phone} load={(e) => devicesPhoto(device.id, e)} />}
          tools={
            <>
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
          empty={
            places.length ? undefined : (
              <div className="no-phone">
                {reach.state === "searching" && <h2>Telefon aranıyor…</h2>}
                {reach.state === "away" && (
                  <>
                    <h2>{device.name} şu an uzakta</h2>
                    <p>{reach.error}</p>
                    <p className="muted">Ulaşılınca burası kendiliğinden açılır. USB hata ayıklama açıksa kabloyu takman da yeter.</p>
                  </>
                )}
                {reach.state === "here" && (
                  <>
                    <h2>Telefonda izin gerekiyor</h2>
                    <p>
                      Telefonda MWT Tools'u aç ve <strong>Tüm dosyalara erişim</strong> iznini ver.
                    </p>
                    <button onClick={() => { setReach({ id: device.id, state: "searching" }); setAttempt(attempt + 1); }}>Yeniden dene</button>
                  </>
                )}
              </div>
            )
          }
        />
      </div>
      {here && route && (
        <p className="muted route" title="Kablo ve Yerel Ağ internet harcamaz.">
          Bağlı · {ROUTES[route]}
        </p>
      )}
      <JobBar job={job} />
      {job.kind === "ask" && (
        <Modal title="Mobil veri kullanılsın mı?" onClose={closeJob}>
          <p>
            Cihazlar aynı ağda değil ve telefon mobil veride. Bu aktarım yaklaşık <strong>{formatSize(job.bytes)}</strong>{" "}
            harcar.
          </p>
          <div className="modal-actions">
            <button onClick={closeJob}>Vazgeç</button>
            <button className="primary" onClick={() => startJob(job.work, { ...job.answers, allowMobile: true })}>
              Devam et
            </button>
          </div>
        </Modal>
      )}
      {job.kind === "conflict" && (
        <ConflictDialog
          names={job.names}
          count={job.count}
          onChoose={(onConflict) => startJob(job.work, { ...job.answers, onConflict })}
          onClose={closeJob}
        />
      )}
      {dialog === "delete" && phone.selection.length > 0 && (
        <DeleteDialog
          entries={phone.selection}
          defaultFolder={shownPath(`${pcPlaces[0]?.path ?? ""}/Telefon Yedekleri`)}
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
            await devicesRename(device.id, one.path, name);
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
            await devicesMkdir(device.id, phone.path!, name);
            phone.refresh();
          }}
          onClose={() => setDialog(null)}
        />
      )}
    </>
  );
}

function Preview({ pane, load }: { pane: Pane; load: (entry: Entry) => Promise<ArrayBuffer> }) {
  const [entry, ...more] = pane.selection;
  if (!entry || more.length || entry.isDir || !photoType(entry.name)) return null;
  return <PhotoPreview key={entry.path} entry={entry} load={load} />;
}

function JobBar({ job }: { job: Job }) {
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
            {job.work.to === "phone" ? "Telefona kopyalanıyor" : job.work.to === "pc" ? "Bilgisayara kopyalanıyor" : job.work.backup ? "Yedekleniyor ve siliniyor" : "Siliniyor"}
            {ratio != null ? ` %${Math.floor(ratio * 100)}` : "…"}
          </span>
          {p && (
            <span className="muted job-file">
              {Math.min(p.doneFiles + 1, p.totalFiles)}/{p.totalFiles} · {formatSize(p.doneBytes)} / {formatSize(p.totalBytes)} · {p.file}
            </span>
          )}
          <span className="spacer" />
          <button onClick={cancelJob}>İptal</button>
        </div>
      </div>
    );
  }
  if (job.kind !== "done" && job.kind !== "error") return null;
  const errors = job.kind === "done" ? job.errors : [];
  return (
    <div className="panel job-bar" role="status">
      <div className="job-line">
        <span className={job.kind === "error" ? "error" : "success"}>{job.message}</span>
        <span className="spacer" />
        <button onClick={closeJob}>Kapat</button>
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

function PairDialog({ onClose }: { onClose: () => void }) {
  const [code, setCode] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    const make = () => devicesInvite().then(setCode, (e) => setError(String(e)));
    make();
    // A code is valid for five minutes, so replace it before that.
    const timer = setInterval(make, 4 * 60_000);
    return () => {
      clearInterval(timer);
      devicesCancelInvite();
    };
  }, []);

  return (
    <Modal title="Telefonla okut" onClose={onClose}>
      {error ? (
        <p className="error">{error}</p>
      ) : (
        <div className="pair-code">{code && <img alt="Eşleme kodu" src={`data:image/svg+xml;utf8,${encodeURIComponent(code)}`} />}</div>
      )}
      <p>
        Telefonda MWT Tools'u aç ve <strong>Bilgisayar eşle</strong>'ye bas. İki cihaz aynı ağda ya da telefonun
        hotspot'unda olsun.
      </p>
      <p className="muted">Kod bir kez çalışır. Kimseyle paylaşma, ekran görüntüsünü alma.</p>
      <div className="modal-actions">
        <button onClick={onClose}>Vazgeç</button>
      </div>
    </Modal>
  );
}

function SettingsDialog(props: { status: DevicesStatus; onChanged: () => Promise<void>; onPair: () => void; onClose: () => void }) {
  const { status, onChanged } = props;
  const [removing, setRemoving] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [url, setUrl] = useState(status.relay?.url ?? "");
  const [token, setToken] = useState("");

  async function run(work: Promise<void>) {
    setError(null);
    try {
      await work;
    } catch (e) {
      setError(String(e));
    }
    await onChanged();
  }

  function saveRelay(e: FormEvent) {
    e.preventDefault();
    run(devicesSetRelay(url, token)).then(() => setToken(""));
  }

  const relay = status.relay;
  return (
    <Modal title="Cihazlarım ayarları" onClose={props.onClose}>
      <h3>Eşli cihazlar</h3>
      {status.devices.length === 0 && <p className="muted">Henüz eşli cihaz yok.</p>}
      {status.devices.map((d) => (
        <div className="setting" key={d.id}>
          <span>{d.name}</span>
          {removing === d.id ? (
            <>
              <button onClick={() => setRemoving(null)}>Vazgeç</button>
              <button className="danger" onClick={() => run(devicesUnpair(d.id)).then(() => setRemoving(null))}>
                Evet, kaldır
              </button>
            </>
          ) : (
            <button className="danger" onClick={() => setRemoving(d.id)}>
              Eşlemeyi kaldır
            </button>
          )}
        </div>
      ))}
      <button onClick={props.onPair}>Yeni cihaz eşle</button>

      <h3>Çalışma</h3>
      <label className="check">
        <input type="checkbox" checked={status.autostart} onChange={(e) => run(devicesSetAutostart(e.target.checked))} />
        Bilgisayar açılınca arka planda başlat
      </label>
      <div className="setting">
        <span className="path" title={shownPath(status.inbox)}>
          Gelen dosyalar: {shownPath(status.inbox)}
        </span>
        <button onClick={() => run(devicesOpenInbox())}>Aç</button>
      </div>

      <h3>Ara sunucu</h3>
      <p className="muted">
        Cihazlar farklı ağlardayken buluşmak için gerekir. Dosyaların içeriğini göremez. Telefon bu ayarı bilgisayardan
        kendisi alır.
      </p>
      <form onSubmit={saveRelay}>
        <input className="text-input" aria-label="Ara sunucu adresi" placeholder="ornek.com" value={url} onChange={(e) => setUrl(e.target.value)} />
        <input
          className="text-input"
          type="password"
          aria-label="Ara sunucu erişim anahtarı"
          placeholder="Erişim anahtarı"
          value={token}
          onChange={(e) => setToken(e.target.value)}
        />
        <div className="setting">
          <span className={relay?.connected ? "success" : "muted"}>
            {!relay ? "Kapalı" : relay.connected ? "Bağlı" : relay.denied ? "Erişim anahtarı kabul edilmedi" : "Bağlanamıyor"}
          </span>
          <button disabled={!!url && !token}>Kaydet</button>
        </div>
      </form>
      {error && <p className="error">{error}</p>}
      <div className="modal-actions">
        <button className="primary" onClick={props.onClose}>
          Kapat
        </button>
      </div>
    </Modal>
  );
}
