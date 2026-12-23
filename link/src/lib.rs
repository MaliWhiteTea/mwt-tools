//! Keeps paired devices reachable for each other and moves files between
//! them. The desktop app and the Android app both run this same code.
//!
//! Devices are recognised by their public key and everything between them is
//! end-to-end encrypted by iroh. They connect directly on the same network or
//! across the internet, and through the user's own relay when that fails. A
//! USB cable goes before all of these.

mod cable;
mod files;
mod pair;
mod proto;
mod serve;
mod store;
mod transfer;
pub mod update;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use iroh::endpoint::{ConnectOptions, Connection, ConnectionError, RecvStream, RelayMode, SendStream, VarInt, presets};
use iroh::{Endpoint, EndpointAddr, RelayConfig, RelayMap, RelayUrl, SecretKey, TransportAddr, Watcher};
use serde::Serialize;

pub use files::{From, Source, expand, slashed};
#[cfg(target_os = "android")]
pub use iroh::dns::install_android_jni_context;
pub use iroh::EndpointId;
pub use pair::{Invite, finger_challenge, parse_invite};
pub use proto::{Entry, Found, Kind, Place, Relay};
pub use store::{Peer, write_private};
pub use transfer::{OnConflict, Options, Outcome};

use proto::{About, LINK_ALPN, PAIR_ALPN, Reply, Request};
use store::Store;

/// The port tried first, so that devices can find each other without a relay.
pub const PORT: u16 = 47821;
/// Bigger transfers over mobile data need a yes from the user, unless the
/// device on mobile data has another limit.
pub const ASK_ABOVE: u64 = 50 * 1024 * 1024;

const DIAL_TIMEOUT: Duration = Duration::from_secs(15);
const ANSWER_TIMEOUT: Duration = Duration::from_secs(30);
/// Unused connections are closed, since keeping one open costs battery.
const IDLE_CLOSE: Duration = Duration::from_secs(40);
/// After this long, first check that a connection still works.
const TRUST_FOR: Duration = Duration::from_secs(8);
const CODE_BYE: u32 = 0;
const CODE_UNPAIRED: u32 = 403;

const UNPAIRED: &str = "Eşleme diğer cihazdan kaldırılmış. Yeniden eşlemen gerekiyor.";
const UNREACHABLE: &str = "Cihaza ulaşılamıyor. Açık ve internete ya da aynı ağa bağlı olduğundan emin ol.";
pub const LOCKED: &str = "locked";

/// What the app around this library provides.
pub trait Host: Send + Sync + 'static {
    fn event(&self, event: Event);
    /// Is this device on mobile data?
    fn metered(&self) -> bool;
    /// Starting points for the other device's file browser.
    fn places(&self) -> Vec<Place>;
    /// May paired devices see this (already resolved) path?
    fn visible(&self, path: &Path) -> bool;
    /// Addresses worth trying, such as the phone whose hotspot we are using.
    fn neighbours(&self) -> Vec<IpAddr>;
}

#[derive(Serialize, Clone, Debug)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Event {
    /// Paired devices or their details changed.
    Peers,
    Paired { name: String },
    /// A cable was plugged in or pulled out.
    Route,
    /// Number of requests being served; the device should stay awake above 0.
    Busy { active: usize },
    Received { from: String, name: String, path: String },
    /// Another device changed these paths, so the gallery should look again.
    Touched { paths: Vec<String> },
    #[serde(rename_all = "camelCase")]
    Progress { job: u64, file: String, done_bytes: u64, total_bytes: u64, done_files: usize, total_files: usize },
}

/// What the user may change while the app runs.
#[derive(Clone, Debug)]
pub struct Settings {
    pub name: String,
    /// Received files go here.
    pub inbox: PathBuf,
    /// Ask before using more mobile data than this.
    pub ask_above: u64,
}

pub struct Config {
    pub settings: Settings,
    pub kind: Kind,
    pub secret_key: [u8; 32],
    /// Paired devices are remembered in this file.
    pub store: PathBuf,
    pub port: u16,
}

pub fn new_secret_key() -> [u8; 32] {
    SecretKey::generate().to_bytes()
}

#[derive(Clone)]
pub struct Link(Arc<Inner>);

struct Inner {
    endpoint: Endpoint,
    host: Box<dyn Host>,
    kind: Kind,
    settings: Mutex<Settings>,
    store: Store,
    /// Connections through the network.
    conns: Mutex<HashMap<EndpointId, Arc<Conn>>>,
    cable: tokio::sync::OnceCell<cable::Cable>,
    /// Connections through a cable.
    cables: Mutex<HashMap<EndpointId, Arc<Conn>>>,
    /// Changes whenever a cable is plugged in.
    plugged: tokio::sync::watch::Sender<()>,
    /// Files that are arriving, by sender and token.
    arriving: Mutex<HashMap<(EndpointId, String), Arc<serve::Slot>>>,
    /// Makes sure that a device is dialled only once at a time.
    dialling: Mutex<HashMap<EndpointId, Arc<tokio::sync::Mutex<()>>>>,
    invite: Mutex<Option<pair::Open>>,
    locks: Mutex<HashMap<EndpointId, serve::Lock>>,
    jobs: Mutex<HashMap<u64, Arc<AtomicBool>>>,
    active: AtomicUsize,
    /// Devices that said they are on mobile data.
    metered: Mutex<HashSet<EndpointId>>,
}

struct Conn {
    conn: Connection,
    streams: AtomicUsize,
    used: Mutex<Instant>,
    /// It has had time to find a direct path.
    settled: AtomicBool,
    /// The cable it runs through.
    cable: Option<u64>,
}

/// Counts an open stream until dropped.
struct InUse(Arc<Conn>);

impl InUse {
    fn new(conn: &Arc<Conn>) -> Self {
        conn.streams.fetch_add(1, SeqCst);
        InUse(conn.clone())
    }
}

impl Drop for InUse {
    fn drop(&mut self) {
        *self.0.used.lock().unwrap() = Instant::now();
        self.0.streams.fetch_sub(1, SeqCst);
    }
}

/// Counts work for `Event::Busy` until dropped.
struct Active(Arc<Inner>);

impl Active {
    fn new(inner: &Arc<Inner>) -> Self {
        let active = inner.active.fetch_add(1, SeqCst) + 1;
        inner.host.event(Event::Busy { active });
        Active(inner.clone())
    }
}

impl Drop for Active {
    fn drop(&mut self) {
        let active = self.0.active.fetch_sub(1, SeqCst) - 1;
        self.0.host.event(Event::Busy { active });
    }
}

#[derive(Serialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum Route {
    /// Through a USB cable.
    Cable,
    /// Directly on the same network; costs no internet data.
    Local,
    /// Directly across the internet.
    Internet,
    /// Through the relay.
    Relay,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct RelayState {
    pub url: String,
    pub connected: bool,
    pub denied: bool,
}

fn relay_config(relay: &Relay) -> Result<(RelayUrl, Arc<RelayConfig>), String> {
    let url: RelayUrl = relay.url.parse().map_err(|_| "Ara sunucu adresi geçersiz.")?;
    let mut config = RelayConfig::from(url.clone());
    if let Some(token) = &relay.token {
        config = config.with_auth_token(token.clone());
    }
    Ok((url, Arc::new(config)))
}

fn private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => ip.is_private() || ip.is_link_local() || ip.is_loopback(),
        IpAddr::V6(ip) => match ip.to_ipv4_mapped() {
            Some(ip) => private(ip.into()),
            None => ip.is_unique_local() || ip.is_unicast_link_local() || ip.is_loopback(),
        },
    }
}

impl Link {
    pub async fn start(config: Config, host: impl Host) -> Result<Link, String> {
        let store = Store::open(config.store)?;
        let relays = RelayMap::empty();
        if let Some(relay) = store.relay() {
            let (url, config) = relay_config(&relay)?;
            relays.insert(url, config);
        }
        let id = SecretKey::from_bytes(&config.secret_key).public();
        let alpns: Vec<Vec<u8>> =
            [LINK_ALPN, PAIR_ALPN].iter().flat_map(|p| [proto::alpn_for(p, id), p.to_vec()]).collect();
        let builder = || {
            Endpoint::builder(presets::Minimal)
                .secret_key(SecretKey::from_bytes(&config.secret_key))
                .alpns(alpns.clone())
                .relay_mode(RelayMode::Custom(relays.clone()))
        };
        let fixed = builder()
            .bind_addr((Ipv4Addr::UNSPECIFIED, config.port))
            .and_then(|b| b.bind_addr((Ipv6Addr::UNSPECIFIED, config.port)))
            .map_err(|e| e.to_string())?
            .bind()
            .await;
        let endpoint = match fixed {
            Ok(e) => e,
            // The port is taken: any other one works too, just less well offline.
            Err(_) => builder().bind().await.map_err(|e| format!("Bağlantı başlatılamadı: {e}"))?,
        };
        let link = Link(Arc::new(Inner {
            endpoint,
            host: Box::new(host),
            kind: config.kind,
            settings: Mutex::new(config.settings),
            store,
            conns: Default::default(),
            cable: Default::default(),
            cables: Default::default(),
            plugged: Default::default(),
            arriving: Default::default(),
            dialling: Default::default(),
            invite: Default::default(),
            locks: Default::default(),
            jobs: Default::default(),
            active: Default::default(),
            metered: Default::default(),
        }));
        tokio::spawn(link.clone().accept_loop(link.0.endpoint.clone()));
        tokio::spawn(link.clone().announce_loop());
        Ok(link)
    }

    pub async fn stop(&self) {
        if let Some(cable) = self.0.cable.get() {
            cable.endpoint.close().await;
        }
        self.0.endpoint.close().await;
    }

    pub fn id(&self) -> EndpointId {
        self.0.endpoint.id()
    }

    pub fn settings(&self) -> Settings {
        self.0.settings.lock().unwrap().clone()
    }

    /// Paired devices see a new name the next time they connect.
    pub fn change_settings(&self, settings: Settings) {
        *self.0.settings.lock().unwrap() = settings;
    }

    pub fn peers(&self) -> Vec<Peer> {
        self.0.store.peers()
    }

    /// The app noticed a change of network (Android does not tell us).
    pub async fn network_changed(&self) {
        self.0.endpoint.network_change().await;
    }

    /// Is nothing being copied or read right now?
    pub fn idle(&self) -> bool {
        self.0.active.load(SeqCst) == 0
    }

    /// Does our internet come from a paired phone that is on mobile data?
    pub fn behind_metered_phone(&self) -> bool {
        let metered = self.0.metered.lock().unwrap().clone();
        let gateways = self.0.host.neighbours();
        self.peers().iter().any(|p| metered.contains(&p.id) && p.addrs.iter().any(|a| gateways.contains(&a.ip())))
    }

    // ----------------------------------------------------------- relay

    pub fn relay(&self) -> Option<Relay> {
        self.0.store.relay()
    }

    pub fn relay_state(&self) -> Option<RelayState> {
        let url = self.relay()?.url;
        let all = self.0.endpoint.home_relay_status().get();
        Some(RelayState {
            connected: all.iter().any(|r| r.is_connected()),
            denied: all.iter().any(|r| r.auth_denied_reason().is_some()),
            url,
        })
    }

    pub async fn set_relay(&self, relay: Option<Relay>) -> Result<(), String> {
        let new = relay.as_ref().map(relay_config).transpose()?;
        let old = self.relay();
        if !self.0.store.set_relay(relay)? {
            return Ok(());
        }
        if let Some((url, _)) = old.as_ref().and_then(|r| relay_config(r).ok()) {
            self.0.endpoint.remove_relay(&url).await;
        }
        if let Some((url, config)) = new {
            self.0.endpoint.insert_relay(url, config).await;
        }
        self.0.host.event(Event::Peers);
        Ok(())
    }

    // ----------------------------------------------------- connections

    fn about(&self) -> About {
        let inner = &self.0;
        let settings = self.settings();
        About {
            name: settings.name,
            ask_above: Some(settings.ask_above),
            kind: inner.kind,
            addrs: self.own_addrs(),
            metered: inner.host.metered(),
            relay: inner.store.relay(),
        }
    }

    fn own_addrs(&self) -> Vec<SocketAddr> {
        self.0.endpoint.addr().ip_addrs().copied().take(16).collect()
    }

    /// Take over what a paired device says about itself.
    async fn learn(&self, id: EndpointId, about: &About) {
        {
            let mut metered = self.0.metered.lock().unwrap();
            if about.metered { metered.insert(id) } else { metered.remove(&id) };
        }
        if self.0.store.seen(id, &about.name, &about.addrs).unwrap_or(false) {
            self.0.host.event(Event::Peers);
        }
        self.learn_relay(about).await;
    }

    /// Phones follow their computer. A computer without a relay, such as a
    /// newly installed one, takes the one that the phone already uses.
    pub(crate) async fn learn_relay(&self, about: &About) {
        let follow = match self.0.kind {
            Kind::Phone => about.kind == Kind::Pc,
            Kind::Pc => about.kind == Kind::Phone && self.relay().is_none(),
        };
        if follow && about.relay.is_some() {
            let _ = self.set_relay(about.relay.clone()).await;
        }
    }

    async fn accept_loop(self, endpoint: Endpoint) {
        while let Some(incoming) = endpoint.accept().await {
            let names = incoming.decrypt().and_then(|d| d.alpns()).map(|a| a.filter_map(|n| n.ok().map(|n| n.to_vec())).collect::<Vec<_>>());
            if names.is_some_and(|n| !proto::meant_for(self.id(), &n)) {
                incoming.ignore();
                continue;
            }
            let link = self.clone();
            tokio::spawn(async move {
                let Ok(Ok(conn)) = tokio::time::timeout(DIAL_TIMEOUT, async { incoming.await }).await else { return };
                if conn.alpn().starts_with(PAIR_ALPN) {
                    return link.accept_pairing(conn).await;
                }
                if link.0.store.peer(conn.remote_id()).is_none() {
                    conn.close(VarInt::from_u32(CODE_UNPAIRED), b"unpaired");
                    return;
                }
                link.adopt(conn, false);
            });
        }
    }

    /// Start using a connection, in both directions.
    fn adopt(&self, conn: Connection, dialled: bool) -> Arc<Conn> {
        let (id, cable) = (conn.remote_id(), cable::wire_of(&conn));
        let conn = Arc::new(Conn { conn, streams: AtomicUsize::new(0), used: Mutex::new(Instant::now()), settled: AtomicBool::new(false), cable });
        self.conns_like(&conn).lock().unwrap().insert(id, conn.clone());
        if cable.is_some() {
            self.0.plugged.send_replace(());
            self.0.host.event(Event::Route);
        }
        let (link, task) = (self.clone(), conn.clone());
        tokio::spawn(async move {
            let reason = link.serve(&task, dialled).await;
            link.dropped(id, &task, &reason);
        });
        conn
    }

    fn conns_like(&self, conn: &Conn) -> &Mutex<HashMap<EndpointId, Arc<Conn>>> {
        if conn.cable.is_some() { &self.0.cables } else { &self.0.conns }
    }

    async fn serve(&self, conn: &Arc<Conn>, dialled: bool) -> ConnectionError {
        let mut tick = tokio::time::interval(Duration::from_secs(10));
        loop {
            tokio::select! {
                stream = conn.conn.accept_bi() => match stream {
                    Ok((send, recv)) => {
                        let (link, in_use, id) = (self.clone(), InUse::new(conn), conn.conn.remote_id());
                        tokio::spawn(async move {
                            let _in_use = in_use;
                            link.answer(id, send, recv).await;
                        });
                    }
                    Err(reason) => return reason,
                },
                _ = tick.tick(), if dialled && conn.cable.is_none() => {
                    let idle = conn.used.lock().unwrap().elapsed() > IDLE_CLOSE;
                    if idle && conn.streams.load(SeqCst) == 0 {
                        conn.conn.close(VarInt::from_u32(CODE_BYE), b"idle");
                    }
                }
            }
        }
    }

    fn dropped(&self, id: EndpointId, conn: &Arc<Conn>, reason: &ConnectionError) {
        let mut conns = self.conns_like(conn).lock().unwrap();
        let known = conns.get(&id).is_some_and(|c| Arc::ptr_eq(c, conn));
        if known {
            conns.remove(&id);
        }
        drop(conns);
        if known && conn.cable.is_some() {
            self.0.host.event(Event::Route);
        }
        // The device proved who it is, so it may also end the pairing.
        if is_unpaired(reason) {
            self.forget(id);
        }
    }

    fn forget(&self, id: EndpointId) {
        self.0.locks.lock().unwrap().remove(&id);
        let removed = self.0.store.remove(id).unwrap_or(false);
        for conns in [&self.0.conns, &self.0.cables] {
            if let Some(c) = conns.lock().unwrap().remove(&id) {
                c.conn.close(VarInt::from_u32(CODE_UNPAIRED), b"unpaired");
            }
        }
        if removed {
            self.0.host.event(Event::Peers);
        }
    }

    fn current(&self, id: EndpointId) -> Option<Arc<Conn>> {
        self.cabled(id).or_else(|| self.networked(id))
    }

    fn networked(&self, id: EndpointId) -> Option<Arc<Conn>> {
        self.0.conns.lock().unwrap().get(&id).filter(|c| c.conn.close_reason().is_none()).cloned()
    }

    /// A connection that is known to work, through the cable if there is one.
    async fn connect(&self, id: EndpointId) -> Result<Arc<Conn>, String> {
        tokio::select! {
            biased;
            conn = self.cable_for(id) => Ok(conn),
            conn = self.connect_network(id) => conn,
        }
    }

    async fn connect_network(&self, id: EndpointId) -> Result<Arc<Conn>, String> {
        let gate = self.0.dialling.lock().unwrap().entry(id).or_default().clone();
        let _gate = gate.lock().await;
        if let Some(conn) = self.networked(id) {
            let fresh = conn.streams.load(SeqCst) > 0 || conn.used.lock().unwrap().elapsed() < TRUST_FOR;
            if fresh || tokio::time::timeout(Duration::from_secs(4), self.greet(&conn)).await.is_ok_and(|r| r.is_ok()) {
                return Ok(conn);
            }
            // Probably a network that is gone. Dial again.
            conn.conn.close(VarInt::from_u32(CODE_BYE), b"stale");
        }
        let peer = self.0.store.peer(id).ok_or("Bu cihaz artık eşli değil.")?;
        let conn = self.adopt(self.dial(&peer).await.ok_or(UNREACHABLE)?, true);
        match self.greet(&conn).await {
            Ok(()) => Ok(conn),
            Err(e) => Err(match conn.conn.close_reason() {
                Some(r) if is_unpaired(&r) => UNPAIRED.into(),
                _ => e,
            }),
        }
    }

    /// Try where the device was last seen and, a little later, guesses. They
    /// are separate attempts, because another device answering at a guessed
    /// address makes the whole attempt fail.
    async fn dial(&self, peer: &Peer) -> Option<Connection> {
        let mut known = EndpointAddr::new(peer.id).with_addrs(peer.addrs.iter().copied().map(TransportAddr::Ip));
        if let Some(url) = self.relay().and_then(|r| r.url.parse().ok()) {
            known = known.with_relay_url(url);
        }
        // Unlike the rest of an address, the port rarely changes.
        let ports: BTreeSet<u16> = peer.addrs.iter().map(|a| a.port()).chain([PORT]).collect();
        let guesses = self.0.host.neighbours().into_iter().flat_map(|ip| ports.iter().map(move |p| SocketAddr::new(ip, *p)));
        let guesses: Vec<EndpointAddr> =
            guesses.filter(|a| !peer.addrs.contains(a)).map(|a| EndpointAddr::new(peer.id).with_ip_addr(a)).collect();

        let mut attempts = tokio::task::JoinSet::new();
        for (addr, wait) in std::iter::once((known, 0)).chain(guesses.into_iter().map(|g| (g, 1))) {
            if addr.is_empty() {
                continue;
            }
            let endpoint = self.0.endpoint.clone();
            attempts.spawn(async move {
                tokio::time::sleep(Duration::from_secs(wait)).await;
                connect(&endpoint, addr, LINK_ALPN).await
            });
        }
        let first = async {
            while let Some(result) = attempts.join_next().await {
                if let Ok(Some(conn)) = result {
                    return Some(conn);
                }
            }
            None
        };
        tokio::time::timeout(DIAL_TIMEOUT, first).await.ok().flatten()
    }

    async fn greet(&self, conn: &Arc<Conn>) -> Result<(), String> {
        match self.ask_on(conn, &Request::Hello { about: self.about() }).await?.0 {
            Reply::Hello { about } => {
                self.learn(conn.conn.remote_id(), &about).await;
                Ok(())
            }
            other => Err(unexpected(other)),
        }
    }

    async fn open(&self, conn: &Arc<Conn>, request: &Request) -> Result<(InUse, SendStream, RecvStream), String> {
        let in_use = InUse::new(conn);
        let (mut send, recv) = conn.conn.open_bi().await.map_err(proto::wire)?;
        proto::send(&mut send, request).await?;
        Ok((in_use, send, recv))
    }

    async fn ask_on(&self, conn: &Arc<Conn>, request: &Request) -> Result<(Reply, InUse, RecvStream), String> {
        let ask = async {
            let (in_use, mut send, mut recv) = self.open(conn, request).await?;
            let _ = send.finish();
            Ok((proto::receive_reply(&mut recv).await?, in_use, recv))
        };
        tokio::time::timeout(ANSWER_TIMEOUT, ask).await.map_err(|_| UNREACHABLE)?
    }

    async fn ask(&self, id: EndpointId, request: &Request) -> Result<(Reply, InUse, RecvStream), String> {
        let conn = self.connect(id).await?;
        let result = self.ask_on(&conn, request).await;
        let harmless = matches!(request, Request::Places | Request::List { .. } | Request::Search { .. } | Request::Existing { .. } | Request::Read { .. });
        if result.is_err() && harmless && conn.cable.is_some() && conn.conn.close_reason().is_some() {
            // The cable was just pulled out.
            return self.ask_on(&self.connect(id).await?, request).await;
        }
        result
    }

    /// Tell paired devices where we are whenever that changes, so that they
    /// find us on a hotspot or a network without internet too.
    async fn announce_loop(self) {
        let mut addrs = self.0.endpoint.watch_addr();
        loop {
            // Addresses change several times while a network comes up.
            tokio::time::sleep(Duration::from_secs(3)).await;
            // Only computers announce themselves; it would wake the phone's radio.
            if self.0.kind == Kind::Pc {
                for peer in self.peers() {
                    let link = self.clone();
                    tokio::spawn(async move {
                        if let Ok(conn) = link.connect(peer.id).await {
                            let _ = link.greet(&conn).await;
                        }
                    });
                }
            }
            if addrs.updated().await.is_err() {
                return;
            }
        }
    }

    // -------------------------------------------------- simple requests

    /// Is the device reachable right now, and how?
    pub async fn ping(&self, id: EndpointId) -> Result<Route, String> {
        let conn = self.connect(id).await?;
        Ok(self.settle(&conn).await)
    }

    /// Remove a pairing here and, when the device can be reached, there too.
    pub async fn unpair(&self, id: EndpointId) -> Result<(), String> {
        let conn = self.current(id);
        if let Some(conn) = conn {
            let _ = tokio::time::timeout(Duration::from_secs(3), self.ask_on(&conn, &Request::Unpair)).await;
        }
        // An unreachable device is told when it next tries to connect.
        self.forget(id);
        Ok(())
    }

    pub async fn places(&self, id: EndpointId) -> Result<Vec<Place>, String> {
        match self.ask(id, &Request::Places).await?.0 {
            Reply::Places { places } => Ok(places),
            other => Err(unexpected(other)),
        }
    }

    pub async fn list(&self, id: EndpointId, path: &str) -> Result<Vec<Entry>, String> {
        match self.ask(id, &Request::List { path: path.into() }).await?.0 {
            Reply::List { entries } => Ok(entries),
            other => Err(unexpected(other)),
        }
    }

    /// Search by name in a folder and everything below it.
    pub async fn search(&self, id: EndpointId, path: &str, text: &str, hidden: bool) -> Result<Found, String> {
        match self.ask(id, &Request::Search { path: path.into(), text: text.into(), hidden }).await?.0 {
            Reply::Found { found } => Ok(found),
            other => Err(unexpected(other)),
        }
    }

    pub async fn make_dir(&self, id: EndpointId, parent: &str, name: &str) -> Result<(), String> {
        self.simple(id, &Request::MakeDir { parent: parent.into(), name: name.into() }).await
    }

    pub async fn rename(&self, id: EndpointId, path: &str, name: &str) -> Result<(), String> {
        self.simple(id, &Request::Rename { path: path.into(), name: name.into() }).await
    }

    async fn simple(&self, id: EndpointId, request: &Request) -> Result<(), String> {
        match self.ask(id, request).await?.0 {
            Reply::Done => Ok(()),
            other => Err(unexpected(other)),
        }
    }

    /// First half of unlocking a computer: the bytes the phone has to sign.
    pub async fn unlock_challenge(&self, id: EndpointId) -> Result<Vec<u8>, String> {
        match self.ask(id, &Request::Challenge).await?.0 {
            Reply::Challenge { nonce } => Ok(finger_challenge("unlock", id, self.id(), &nonce)),
            other => Err(unexpected(other)),
        }
    }

    pub async fn unlock(&self, id: EndpointId, signature: &[u8]) -> Result<(), String> {
        let signature = data_encoding::HEXLOWER.encode(signature);
        self.simple(id, &Request::Unlock { signature }).await
    }

    /// Ask for the fingerprint again from now on.
    pub async fn lock(&self) {
        for peer in self.peers() {
            if let Some(conn) = self.current(peer.id) {
                let _ = tokio::time::timeout(Duration::from_secs(3), self.ask_on(&conn, &Request::Lock)).await;
            }
        }
    }

    /// How data reaches this device at the moment.
    fn route(&self, conn: &Conn) -> Route {
        if conn.cable.is_some() {
            return Route::Cable;
        }
        let paths = conn.conn.paths();
        let Some(ip) = paths.iter().find(|p| p.is_selected()).and_then(|p| match p.remote_addr() {
            TransportAddr::Ip(a) => Some(a.ip()),
            _ => None,
        }) else {
            return Route::Relay;
        };
        // Hotspots often give out public IPv6 addresses, all with one prefix.
        let shared = |ip: Ipv6Addr| {
            self.own_addrs().iter().any(|own| matches!(own.ip(), IpAddr::V6(own) if own.segments()[..4] == ip.segments()[..4]))
        };
        let local = private(ip) || matches!(ip, IpAddr::V6(ip) if shared(ip));
        if local { Route::Local } else { Route::Internet }
    }

    /// A connection starts through the relay and moves to a direct path a
    /// moment later. Wait for that before sending files, so that they do not
    /// use up internet data when the devices are next to each other.
    async fn settle(&self, conn: &Conn) -> Route {
        let tries = if conn.settled.swap(true, SeqCst) { 1 } else { 25 };
        for i in 0..tries {
            if self.route(conn) != Route::Relay {
                break;
            }
            if i + 1 < tries {
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
        self.route(conn)
    }
}

/// Dial one device and nobody else.
async fn connect(endpoint: &Endpoint, addr: EndpointAddr, protocol: &[u8]) -> Option<Connection> {
    let name = proto::alpn_for(protocol, addr.id);
    // Older versions only know the plain name.
    let options = ConnectOptions::new().with_additional_alpns(vec![protocol.to_vec()]);
    endpoint.connect_with_opts(addr, &name, options).await.ok()?.await.ok()
}

fn is_unpaired(reason: &ConnectionError) -> bool {
    matches!(reason, ConnectionError::ApplicationClosed(c) if c.error_code == VarInt::from_u32(CODE_UNPAIRED))
}

fn unexpected(reply: Reply) -> String {
    match reply {
        Reply::Error { message } => message,
        Reply::Locked => LOCKED.into(),
        _ => "Diğer cihazdan beklenmeyen bir yanıt geldi.".into(),
    }
}
