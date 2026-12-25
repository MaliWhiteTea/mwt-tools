import { FormEvent, useCallback, useEffect, useMemo, useState } from "react";
import { shownPath } from "../../platform";
import { localList, localPlaces, Place } from "../phone/api";
import { ConflictDialog, Modal } from "../phone/Dialogs";
import { formatSize } from "../phone/format";
import { PhoneTool } from "../phone/PhoneTool";
import { Shown, TransferView } from "../phone/TransferView";
import { usePane } from "../phone/usePane";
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
        ) : device ? (
          <Browser key={device.id} device={device} />
        ) : (
          <Welcome onPair={() => setDialog("pair")} onCable={() => choose(CABLE)} />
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
    <div className="phone-tool">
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
    </div>
  );
}

function Browser({ device }: { device: PairedDevice }) {
  const [pcPlaces, setPcPlaces] = useState<Place[]>(NO_PLACES);
  const [reach, setReach] = useState<Reach>({ id: device.id, state: "searching" });
  const [route, setRoute] = useState<Route | null>(null);
  const [attempt, setAttempt] = useState(0);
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

  return (
    <TransferView
      title={device.name}
      pc={pc}
      phone={phone}
      running={running}
      job={shown(job)}
      onCloseJob={closeJob}
      loadPhoto={(e) => devicesPhoto(device.id, e)}
      onCopy={(direction) =>
        direction === "toPhone"
          ? startJob({ id: device.id, to: "phone", paths: pc.selection.map((e) => e.path), into: phone.path! })
          : startJob({ id: device.id, to: "pc", items: phone.selection, dest: pc.path! })
      }
      onRename={(path, name) => devicesRename(device.id, path, name)}
      onMkdir={(parent, name) => devicesMkdir(device.id, parent, name)}
      onDelete={(items, backup) => startJob({ id: device.id, to: "trash", items, backup })}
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
    >
      {here && route && (
        <p className="muted route" title="Kablo ve Yerel Ağ internet harcamaz.">
          Bağlı · {ROUTES[route]}
        </p>
      )}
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
    </TransferView>
  );
}

function shown(job: Job): Shown {
  if (job.kind === "ask" || job.kind === "conflict") return { kind: "idle" };
  if (job.kind !== "running") return job;
  const { work, progress } = job;
  const label =
    work.to === "phone" ? "Telefona kopyalanıyor"
    : work.to === "pc" ? "Bilgisayara kopyalanıyor"
    : work.backup ? "Yedekleniyor ve siliniyor"
    : "Siliniyor";
  return { kind: "running", label, progress, onCancel: cancelJob };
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
