//! The USB cable as a way between two paired devices.
//!
//! The apps bring a byte stream that runs through the cable (adb provides
//! it). A second iroh endpoint with the same identity sends its packets
//! through that stream and nowhere else. So the cable gets the same keys,
//! encryption and fingerprint rules as the network, and it cannot disturb the
//! connection there.

use std::collections::HashMap;
use std::io::{self, IoSliceMut};
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use iroh::endpoint::transports::{CustomEndpoint, CustomSender, CustomTransport, RecvInfo, Transmit};
use iroh::endpoint::{Connection, QuicTransportConfig, RelayMode, VarInt, presets};
use iroh::{Endpoint, EndpointAddr, EndpointId, SecretKey, TransportAddr};
use iroh_base::CustomAddr;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{Notify, mpsc};

use crate::proto::{Kind, LINK_ALPN, alpn_for};
use crate::{CODE_BYE, Conn, Event, Link};

/// Any number works, as only our own apps see it.
const TRANSPORT: u64 = 0x6d77_745f_7573_6200;
/// Packets wait here while the cable is busy. More would only add delay.
const QUEUE: usize = 256 * 1024;
const DIAL: Duration = Duration::from_secs(5);

fn addr(wire: u64) -> CustomAddr {
    CustomAddr::from_parts(TRANSPORT, &wire.to_be_bytes())
}

fn wire_number(addr: &CustomAddr) -> Option<u64> {
    (addr.id() == TRANSPORT).then(|| addr.data().try_into().ok().map(u64::from_be_bytes))?
}

/// The cable that a connection runs through, if it does.
pub fn wire_of(conn: &Connection) -> Option<u64> {
    conn.paths().iter().find_map(|p| match p.remote_addr() {
        TransportAddr::Custom(a) => wire_number(a),
        _ => None,
    })
}

#[derive(Default, Debug)]
struct Out {
    bytes: Vec<u8>,
    waiting: Vec<Waker>,
}

/// Outgoing side of one plugged in cable.
#[derive(Default, Debug)]
struct Wire {
    out: Mutex<Out>,
    filled: Notify,
}

impl Wire {
    /// Everything that waits to be sent. Lets the endpoint fill the queue again.
    fn take(&self, into: &mut Vec<u8>) {
        let waiting = {
            let mut out = self.out.lock().unwrap();
            std::mem::swap(&mut out.bytes, into);
            std::mem::take(&mut out.waiting)
        };
        waiting.into_iter().for_each(Waker::wake);
    }
}

type Wires = Arc<Mutex<HashMap<u64, Arc<Wire>>>>;
type Packet = (u64, Vec<u8>);

#[derive(Debug)]
struct Transport {
    wires: Wires,
    /// Taken by the one endpoint that is created with this.
    arriving: Mutex<Option<mpsc::Receiver<Packet>>>,
}

impl CustomTransport for Transport {
    fn bind(&self) -> io::Result<Box<dyn CustomEndpoint>> {
        let arriving = self.arriving.lock().unwrap().take().ok_or_else(|| io::Error::other("already in use"))?;
        Ok(Box::new(Socket { wires: self.wires.clone(), arriving, own: n0_watcher::Watchable::new(vec![addr(0)]) }))
    }
}

#[derive(Debug)]
struct Socket {
    wires: Wires,
    arriving: mpsc::Receiver<Packet>,
    own: n0_watcher::Watchable<Vec<CustomAddr>>,
}

impl CustomEndpoint for Socket {
    fn watch_local_addrs(&self) -> n0_watcher::Direct<Vec<CustomAddr>> {
        self.own.watch()
    }

    fn create_sender(&self) -> Arc<dyn CustomSender> {
        Arc::new(Sender(self.wires.clone()))
    }

    fn poll_recv(
        &mut self,
        cx: &mut Context,
        bufs: &mut [IoSliceMut<'_>],
        metas: &mut [noq_udp::RecvMeta],
        infos: &mut [RecvInfo],
    ) -> Poll<io::Result<usize>> {
        let mut count = 0;
        while count < bufs.len() {
            let (wire, packet) = match self.arriving.poll_recv(cx) {
                Poll::Ready(Some(p)) => p,
                Poll::Ready(None) => return Poll::Ready(Err(io::Error::other("cable closed"))),
                Poll::Pending if count > 0 => break,
                Poll::Pending => return Poll::Pending,
            };
            // Like on a network, what does not fit is lost.
            let Some(buf) = bufs[count].get_mut(..packet.len()) else { continue };
            buf.copy_from_slice(&packet);
            metas[count].len = packet.len();
            metas[count].stride = packet.len();
            infos[count] = RecvInfo::new(addr(wire), None);
            count += 1;
        }
        Poll::Ready(Ok(count))
    }

    fn max_transmit_segments(&self) -> NonZeroUsize {
        NonZeroUsize::new(16).unwrap()
    }
}

#[derive(Debug)]
struct Sender(Wires);

impl CustomSender for Sender {
    fn is_valid_send_addr(&self, addr: &CustomAddr) -> bool {
        addr.id() == TRANSPORT
    }

    fn poll_send(&self, cx: &mut Context, dst: &CustomAddr, _: Option<&CustomAddr>, transmit: &Transmit<'_>) -> Poll<io::Result<()>> {
        let wire = wire_number(dst).and_then(|n| self.0.lock().unwrap().get(&n).cloned());
        // Unplugged: the packet is lost, and the connection is about to close.
        let Some(wire) = wire else { return Poll::Ready(Ok(())) };
        let mut out = wire.out.lock().unwrap();
        if out.bytes.len() >= QUEUE {
            if !out.waiting.iter().any(|w| w.will_wake(cx.waker())) {
                out.waiting.push(cx.waker().clone());
            }
            return Poll::Pending;
        }
        let size = transmit.segment_size.unwrap_or(transmit.contents.len()).max(1);
        for packet in transmit.contents.chunks(size) {
            let Ok(len) = u16::try_from(packet.len()) else { continue };
            out.bytes.extend(len.to_be_bytes());
            out.bytes.extend(packet);
        }
        drop(out);
        wire.filled.notify_one();
        Poll::Ready(Ok(()))
    }
}

pub struct Cable {
    pub endpoint: Endpoint,
    wires: Wires,
    arrived: mpsc::Sender<Packet>,
    next: AtomicU64,
}

impl Cable {
    pub async fn new(key: SecretKey) -> Result<Self, String> {
        let wires = Wires::default();
        let (arrived, arriving) = mpsc::channel(512);
        let transport = Transport { wires: wires.clone(), arriving: Mutex::new(Some(arriving)) };
        // Both devices have power, so the connection may stay open.
        let quic = QuicTransportConfig::builder()
            .keep_alive_interval(Duration::from_secs(4))
            .max_idle_timeout(Some(Duration::from_secs(15).try_into().expect("small number")))
            .build();
        let endpoint = Endpoint::builder(presets::Minimal)
            .alpns(vec![alpn_for(LINK_ALPN, key.public()), LINK_ALPN.to_vec()])
            .secret_key(key)
            .relay_mode(RelayMode::Disabled)
            .clear_ip_transports()
            .add_custom_transport(Arc::new(transport))
            .transport_config(quic)
            .bind()
            .await
            .map_err(|e| format!("Kablo bağlantısı başlatılamadı: {e}"))?;
        Ok(Cable { endpoint, wires, arrived, next: AtomicU64::new(1) })
    }

    fn add(&self) -> (u64, Arc<Wire>) {
        let (n, wire) = (self.next.fetch_add(1, SeqCst), Arc::new(Wire::default()));
        self.wires.lock().unwrap().insert(n, wire.clone());
        (n, wire)
    }

    fn remove(&self, n: u64) {
        if let Some(wire) = self.wires.lock().unwrap().remove(&n) {
            wire.take(&mut Vec::new());
        }
    }

    /// Carries packets until the cable is unplugged.
    async fn carry(&self, n: u64, wire: &Wire, stream: impl AsyncRead + AsyncWrite) {
        let (read, mut write) = tokio::io::split(stream);
        let send = async {
            let mut bytes = Vec::new();
            loop {
                wire.take(&mut bytes);
                if bytes.is_empty() {
                    wire.filled.notified().await;
                    continue;
                }
                write.write_all(&bytes).await?;
                write.flush().await?;
                bytes.clear();
            }
        };
        let receive = async {
            let mut read = BufReader::with_capacity(256 * 1024, read);
            loop {
                let mut packet = vec![0; read.read_u16().await? as usize];
                read.read_exact(&mut packet).await?;
                self.arrived.send((n, packet)).await.map_err(io::Error::other)?;
            }
        };
        let _: io::Result<()> = tokio::select! { r = send => r, r = receive => r };
    }
}

/// Cleans up when the cable is gone, also if the app stops waiting for that.
struct Plugged<'a> {
    link: &'a Link,
    cable: &'a Cable,
    n: u64,
}

impl Drop for Plugged<'_> {
    fn drop(&mut self) {
        self.link.unplugged(self.cable, self.n);
    }
}

impl Link {
    async fn cable(&self) -> Result<&Cable, String> {
        let start = || async {
            let cable = Cable::new(self.0.endpoint.secret_key().clone()).await?;
            tokio::spawn(self.clone().accept_loop(cable.endpoint.clone()));
            Ok(cable)
        };
        self.0.cable.get_or_try_init(start).await
    }

    /// Computer side: use a stream that leads to a phone through the cable.
    /// Returns when it is unplugged, or at once with `false` if no paired
    /// phone answers there.
    pub async fn plug_in(&self, stream: impl AsyncRead + AsyncWrite) -> Result<bool, String> {
        let cable = self.cable().await?;
        let (n, wire) = cable.add();
        let _plugged = Plugged { link: self, cable, n };
        let found = AtomicBool::new(false);
        let talk = async {
            let Some(conn) = self.dial_cable(cable, n).await else { return };
            found.store(true, SeqCst);
            conn.conn.closed().await;
        };
        tokio::select! {
            _ = cable.carry(n, &wire, stream) => {}
            _ = talk => {}
        }
        Ok(found.into_inner())
    }

    /// Phone side: the computer connects through this stream.
    pub async fn accept_cable(&self, stream: impl AsyncRead + AsyncWrite) -> Result<(), String> {
        let cable = self.cable().await?;
        let (n, wire) = cable.add();
        let _plugged = Plugged { link: self, cable, n };
        cable.carry(n, &wire, stream).await;
        Ok(())
    }

    /// Which paired phone is it? Only the right one can answer to its key.
    async fn dial_cable(&self, cable: &Cable, n: u64) -> Option<Arc<Conn>> {
        for peer in self.peers().into_iter().filter(|p| p.kind != self.0.kind) {
            let to = EndpointAddr::new(peer.id).with_addrs([TransportAddr::Custom(addr(n))]);
            let Ok(Some(conn)) = tokio::time::timeout(DIAL, crate::connect(&cable.endpoint, to, LINK_ALPN)).await else { continue };
            let conn = self.adopt(conn, true);
            if self.greet(&conn).await.is_ok() {
                return Some(conn);
            }
        }
        None
    }

    fn unplugged(&self, cable: &Cable, n: u64) {
        cable.remove(n);
        let gone: Vec<Arc<Conn>> = {
            let mut cables = self.0.cables.lock().unwrap();
            let ids: Vec<EndpointId> = cables.iter().filter(|(_, c)| c.cable == Some(n)).map(|(id, _)| *id).collect();
            ids.iter().filter_map(|id| cables.remove(id)).collect()
        };
        for conn in &gone {
            // Do not wait for a timeout: running copies go on another way now.
            conn.conn.close(VarInt::from_u32(CODE_BYE), b"unplugged");
            if self.0.kind == Kind::Pc {
                // Have the other way ready before someone needs it.
                let (link, id) = (self.clone(), conn.conn.remote_id());
                tokio::spawn(async move { drop(link.connect(id).await) });
            }
        }
        if !gone.is_empty() {
            self.0.host.event(Event::Route);
        }
    }

    /// The connection through the cable, while it is plugged in.
    pub(crate) fn cabled(&self, id: EndpointId) -> Option<Arc<Conn>> {
        self.0.cables.lock().unwrap().get(&id).filter(|c| c.conn.close_reason().is_none()).cloned()
    }

    /// Waits until there is a cable to this device.
    pub(crate) async fn cable_for(&self, id: EndpointId) -> Arc<Conn> {
        let mut plugged = self.0.plugged.subscribe();
        loop {
            if let Some(conn) = self.cabled(id) {
                return conn;
            }
            if plugged.changed().await.is_err() {
                std::future::pending::<()>().await;
            }
        }
    }

    /// Waits until there is a faster way than this connection.
    pub(crate) async fn better_than(&self, conn: &Conn) {
        if conn.cable.is_some() {
            std::future::pending::<()>().await;
        }
        self.cable_for(conn.conn.remote_id()).await;
    }
}
