//! Answering requests of paired devices.

use std::io::SeekFrom;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::time::{Duration, Instant};

use iroh::EndpointId;
use iroh::endpoint::{ReadError, RecvStream, SendStream, VarInt};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::sync::{OwnedMutexGuard, watch};

use crate::files::{self, Incoming};
use crate::pair::{finger_challenge, finger_ok, random_hex};
use crate::proto::{self, Kind, Reply, Request};
use crate::{Active, Event, Link, Peer};

/// A phone needs its fingerprint again after this long without a request.
const UNLOCKED_FOR: Duration = Duration::from_secs(5 * 60);
const NONCE_LIFETIME: Duration = Duration::from_secs(2 * 60);
/// Half files wait this long for the rest.
const KEEP_HALF: Duration = Duration::from_secs(2 * 60);

/// A stream was given up because the rest comes another way.
pub const CODE_MOVING: u32 = 2;

#[derive(Default)]
pub struct Lock {
    nonce: Option<(String, Instant)>,
    unlocked: Option<Instant>,
}

/// A file that is being received, whichever connection it comes through.
pub struct Slot {
    /// Counts the attempts. A new one ends the one before.
    turn: watch::Sender<u64>,
    state: Arc<tokio::sync::Mutex<Arriving>>,
}

#[derive(Default)]
enum Arriving {
    #[default]
    Nothing,
    Half(Incoming, Wanted),
    Done,
}

/// What to do with a file once it is complete.
struct Wanted {
    name: String,
    size: Option<u64>,
    mtime: i64,
    replace: bool,
    /// The user is looking at a folder that they chose themselves.
    chosen: bool,
}

/// One attempt at receiving a file that can be continued.
struct Turn {
    key: (EndpointId, String),
    slot: Arc<Slot>,
    number: u64,
    state: OwnedMutexGuard<Arriving>,
}

pub async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tokio::task::spawn_blocking(f).await.map_err(|e| e.to_string())?
}

impl Link {
    pub(crate) async fn answer(&self, id: EndpointId, mut send: SendStream, mut recv: RecvStream) {
        let request = match proto::receive_request(&mut recv).await {
            Ok(r) => r,
            // Perhaps a request that only newer versions know.
            Err(message) => {
                let _ = proto::send(&mut send, &Reply::Error { message }).await;
                let _ = send.finish();
                return;
            }
        };
        // The pairing may have ended while this connection was open.
        let Some(peer) = self.0.store.peer(id) else { return };
        let _active = matches!(request, Request::Read { .. } | Request::Put { .. } | Request::Resume { .. } | Request::Delete { .. }).then(|| Active::new(&self.0));
        let unpair = matches!(request, Request::Unpair);
        let result = self.reply(&peer, request, &mut send, &mut recv).await;
        let done = match result {
            Ok(Some(reply)) => proto::send(&mut send, &reply).await,
            Ok(None) => Ok(()),
            Err(message) => proto::send(&mut send, &Reply::Error { message }).await,
        };
        if done.is_err() {
            return;
        }
        let _ = send.finish();
        if unpair {
            let _ = tokio::time::timeout(Duration::from_secs(2), send.stopped()).await;
            self.forget(id);
        }
    }

    /// `None` when the answer has already been sent.
    async fn reply(&self, peer: &Peer, request: Request, send: &mut SendStream, recv: &mut RecvStream) -> Result<Option<Reply>, String> {
        let private = matches!(request, Request::Places | Request::List { .. } | Request::Search { .. } | Request::Read { .. });
        if private && !self.may_browse(peer) {
            return Ok(Some(Reply::Locked));
        }
        // Phones can add files to the computer's inbox, but never change it.
        let changes = match &request {
            Request::Put { into, replace, .. } => into.is_some() || *replace,
            Request::Existing { .. } | Request::MakeDir { .. } | Request::Rename { .. } | Request::Delete { .. } => true,
            _ => false,
        };
        if changes && (peer.kind != Kind::Pc || self.0.kind != Kind::Phone) {
            return Err("Bu işleme izin yok.".into());
        }
        Ok(Some(match request {
            Request::Hello { about } => {
                self.learn(peer.id, &about).await;
                if self.0.kind == Kind::Phone {
                    // Android does not say when the hotspot is turned on. A
                    // new address reaches the computer over this connection.
                    self.network_changed().await;
                }
                Reply::Hello { about: self.about() }
            }
            Request::Challenge => {
                let nonce = random_hex();
                self.0.locks.lock().unwrap().entry(peer.id).or_default().nonce = Some((nonce.clone(), Instant::now()));
                Reply::Challenge { nonce }
            }
            Request::Unlock { signature } => {
                self.check_unlock(peer, &signature)?;
                Reply::Done
            }
            Request::Lock => {
                self.0.locks.lock().unwrap().remove(&peer.id);
                Reply::Done
            }
            Request::Places => Reply::Places { places: self.0.host.places() },
            Request::List { path } => {
                let path = self.resolve(path).await?;
                Reply::List { entries: blocking(move || files::list(&path)).await? }
            }
            Request::Search { path, text, hidden } => {
                let path = self.resolve(path).await?;
                let gone = Arc::new(AtomicBool::new(false));
                let flag = gone.clone();
                let search = blocking(move || files::search(&path, &text, hidden, &|| flag.load(SeqCst)));
                tokio::select! {
                    found = search => Reply::Found { found: found? },
                    // The phone searches for something else by now.
                    _ = send.stopped() => {
                        gone.store(true, SeqCst);
                        return Ok(None);
                    }
                }
            }
            Request::Read { path, from } => {
                let path = self.resolve(path).await?;
                let result = self.send_file(&path, from, send).await;
                // Copying a big file is not the same as doing nothing.
                self.still_browsing(peer);
                result?;
                return Ok(None);
            }
            Request::Existing { into, names } => {
                let into = self.resolve(into).await?;
                Reply::Names { names: blocking(move || Ok(files::existing(&into, names))).await? }
            }
            Request::MakeDir { parent, name } => {
                let parent = self.resolve(parent).await?;
                blocking(move || files::make_dir(&parent, &name)).await?;
                Reply::Done
            }
            Request::Rename { path, name } => {
                let old = self.resolve_item(path).await?;
                let from = old.clone();
                let new = blocking(move || files::rename(&from, &name)).await?;
                self.touched([old, new]);
                Reply::Done
            }
            Request::Delete { paths, expect } => {
                let mut items = Vec::new();
                for p in paths {
                    items.push(self.resolve_item(p).await?);
                }
                let gone = items.clone();
                let result = blocking(move || files::delete(&items, expect)).await;
                self.touched(gone);
                result?;
                Reply::Done
            }
            Request::Put { name, dir, size, mtime, into, replace, token } => {
                let chosen = into.is_some();
                let base = match into {
                    Some(into) => self.resolve(into).await?,
                    None => self.settings().inbox,
                };
                let target = files::below(&base, &name);
                if target == base {
                    return Err("Geçersiz ad.".into());
                }
                if dir {
                    blocking(move || std::fs::create_dir_all(&target).map_err(|e| format!("Klasör oluşturulamadı: {e}"))).await?;
                    return Ok(Some(Reply::Done));
                }
                let halves = self.0.halves.clone();
                let file = blocking(move || Incoming::create(&target, &halves)).await?;
                let turn = token.map(|t| self.first_turn((peer.id, t)));
                self.take_in(peer, recv, file, Wanted { name, size, mtime, replace, chosen }, turn).await?
            }
            Request::Resume { token } => {
                let Some(mut turn) = self.next_turn((peer.id, token)).await else { return Ok(Some(Reply::Unknown)) };
                match std::mem::take(&mut *turn.state) {
                    Arriving::Nothing => Reply::Unknown,
                    Arriving::Done => {
                        // Only the answer got lost.
                        *turn.state = Arriving::Done;
                        Reply::Done
                    }
                    Arriving::Half(file, wanted) => {
                        if let Err(e) = proto::send(send, &Reply::At { bytes: file.written() }).await {
                            self.keep(turn, Arriving::Half(file, wanted));
                            return Err(e);
                        }
                        self.take_in(peer, recv, file, wanted, Some(turn)).await?
                    }
                }
            }
            Request::Unpair => Reply::Done,
        }))
    }

    /// Phones must have shown a fingerprint recently. The check happens here,
    /// on the computer, so a changed phone app cannot skip it.
    fn may_browse(&self, peer: &Peer) -> bool {
        if peer.kind != Kind::Phone {
            return true;
        }
        let mut locks = self.0.locks.lock().unwrap();
        let Some(at) = locks.get_mut(&peer.id).and_then(|l| l.unlocked.as_mut()) else { return false };
        let ok = at.elapsed() < UNLOCKED_FOR;
        if ok {
            *at = Instant::now();
        }
        ok
    }

    fn still_browsing(&self, peer: &Peer) {
        if let Some(at) = self.0.locks.lock().unwrap().get_mut(&peer.id).and_then(|l| l.unlocked.as_mut()) {
            *at = Instant::now();
        }
    }

    // ------------------------------------------------- arriving files

    fn first_turn(&self, key: (EndpointId, String)) -> Turn {
        let slot = Arc::new(Slot { turn: watch::Sender::new(0), state: Default::default() });
        let state = slot.state.clone().try_lock_owned().expect("nobody else knows it yet");
        self.0.arriving.lock().unwrap().insert(key.clone(), slot.clone());
        Turn { key, slot, number: 0, state }
    }

    /// Ends the attempt that is running, which may not have noticed yet that
    /// its connection is gone.
    async fn next_turn(&self, key: (EndpointId, String)) -> Option<Turn> {
        let slot = self.0.arriving.lock().unwrap().get(&key).cloned()?;
        let mut number = 0;
        slot.turn.send_modify(|t| {
            *t += 1;
            number = *t;
        });
        let state = tokio::time::timeout(Duration::from_secs(10), slot.state.clone().lock_owned()).await.ok()?;
        Some(Turn { key, slot, number, state })
    }

    /// Remember how far a file got, for a while.
    fn keep(&self, mut turn: Turn, state: Arriving) {
        *turn.state = state;
        let Turn { key, slot, number, state } = turn;
        drop(state);
        let link = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(KEEP_HALF).await;
            if *slot.turn.borrow() == number {
                link.0.arriving.lock().unwrap().remove(&key);
            }
        });
    }

    async fn take_in(&self, peer: &Peer, recv: &mut RecvStream, file: Incoming, wanted: Wanted, turn: Option<Turn>) -> Result<Reply, String> {
        let next = async {
            match &turn {
                Some(t) => drop(t.slot.turn.subscribe().wait_for(|n| *n != t.number).await),
                None => std::future::pending().await,
            }
        };
        let result = match pour(recv, file, |_| Ok(()), next).await {
            Ok((file, End::Complete)) => {
                let Wanted { size, mtime, replace, .. } = wanted;
                blocking(move || file.finish(size, mtime, replace, true)).await
            }
            Ok((file, End::Moved | End::Lost(_))) if turn.is_some() => {
                self.keep(turn.unwrap(), Arriving::Half(file, wanted));
                return Err("Dosyanın kalanı bekleniyor.".into());
            }
            Ok((_, End::Lost(e) | End::Cancelled(e))) => Err(e),
            Ok((_, End::Moved)) => unreachable!("only with a turn"),
            Err(e) => Err(e),
        };
        match (&result, turn) {
            (Ok(_), Some(turn)) => self.keep(turn, Arriving::Done),
            (Err(_), Some(turn)) => drop(self.0.arriving.lock().unwrap().remove(&turn.key)),
            _ => {}
        }
        let path = result?;
        let name = path.file_name().map_or(wanted.name, |n| n.to_string_lossy().into_owned());
        let path = path.to_string_lossy().into_owned();
        self.0.host.event(if wanted.chosen {
            Event::Touched { paths: vec![path] }
        } else {
            Event::Received { from: peer.name.clone(), name, path }
        });
        Ok(Reply::Done)
    }

    fn check_unlock(&self, peer: &Peer, signature: &str) -> Result<(), String> {
        const FAILED: &str = "Parmak izi doğrulanamadı.";
        let mut locks = self.0.locks.lock().unwrap();
        let lock = locks.get_mut(&peer.id).ok_or(FAILED)?;
        // Every challenge can be answered once.
        let (nonce, at) = lock.nonce.take().ok_or(FAILED)?;
        let message = finger_challenge("unlock", self.id(), peer.id, &nonce);
        let key = peer.finger_key.as_deref().ok_or(FAILED)?;
        if at.elapsed() > NONCE_LIFETIME || !finger_ok(key, &message, signature) {
            return Err(FAILED.into());
        }
        lock.unlocked = Some(Instant::now());
        Ok(())
    }

    /// Follow links first, so that a link cannot lead out of what is visible.
    async fn resolve(&self, path: String) -> Result<PathBuf, String> {
        let link = self.clone();
        blocking(move || {
            let asked = PathBuf::from(&path);
            let real = asked.canonicalize().map_err(|e| match e.kind() {
                std::io::ErrorKind::PermissionDenied => "Buraya erişim izni yok.",
                _ => "Bu dosya veya klasör artık yok.",
            })?;
            if !asked.is_absolute() || !link.0.host.visible(&real) {
                return Err("Buraya erişim izni yok.".into());
            }
            // Keep the path as asked: Windows' resolved form looks different.
            Ok(asked)
        })
        .await
    }

    /// Something that gets changed or deleted: never a whole storage.
    async fn resolve_item(&self, path: String) -> Result<PathBuf, String> {
        let path = self.resolve(path).await?;
        let link = self.clone();
        blocking(move || {
            let real = path.canonicalize().map_err(|e| e.to_string())?;
            let root = link.0.host.places().iter().any(|p| Path::new(&p.path).canonicalize().is_ok_and(|r| r == real));
            if root { Err("Depolamanın kendisi üzerinde bu işlem yapılamaz.".into()) } else { Ok(path) }
        })
        .await
    }

    fn touched(&self, paths: impl IntoIterator<Item = PathBuf>) {
        let paths = paths.into_iter().map(|p| p.to_string_lossy().into_owned()).collect();
        self.0.host.event(Event::Touched { paths });
    }

    async fn send_file(&self, path: &Path, from: u64, send: &mut SendStream) -> Result<(), String> {
        let read_error = |e: std::io::Error| format!("Dosya okunamadı: {e}");
        // Check before opening: opening a pipe would hang.
        let meta = tokio::fs::metadata(path).await.map_err(read_error)?;
        if !meta.is_file() {
            return Err("Bu bir dosya değil.".into());
        }
        let mut file = tokio::fs::File::open(path).await.map_err(read_error)?;
        // A file that got shorter has changed, so it starts over.
        let from = if from <= meta.len() { from } else { 0 };
        file.seek(SeekFrom::Start(from)).await.map_err(read_error)?;
        proto::send(send, &Reply::File { size: meta.len(), mtime: files::mtime_of(&meta), from }).await?;
        if copy_out(&mut file, send, |_| Ok(())).await.is_err() {
            // The header is out already, so an error can only be a broken stream.
            let _ = send.reset(VarInt::from_u32(1));
        }
        Ok(())
    }
}

pub async fn copy_out(file: &mut tokio::fs::File, send: &mut SendStream, mut on: impl FnMut(u64) -> Result<(), String>) -> Result<(), String> {
    let mut buffer = vec![0; 256 * 1024];
    loop {
        let n = file.read(&mut buffer).await.map_err(|e| format!("Dosya okunamadı: {e}"))?;
        if n == 0 {
            return Ok(());
        }
        send.write_all(&buffer[..n]).await.map_err(proto::wire)?;
        on(n as u64)?;
    }
}

/// Why a stream of file contents ended.
pub enum End {
    Complete,
    /// The rest comes another way.
    Moved,
    /// The connection broke.
    Lost(String),
    /// The other side gave up.
    Cancelled(String),
}

/// Write what arrives into `file`, until the end or until `moved`. The caller
/// decides what becomes of the file.
pub async fn pour(
    recv: &mut RecvStream,
    mut file: Incoming,
    mut on: impl FnMut(u64) -> Result<(), String>,
    moved: impl Future<Output = ()>,
) -> Result<(Incoming, End), String> {
    let mut pending: Vec<u8> = Vec::with_capacity(1 << 20);
    tokio::pin!(moved);
    loop {
        let end = tokio::select! {
            chunk = recv.read_chunk(256 * 1024) => match chunk {
                Ok(Some(chunk)) => {
                    pending.extend_from_slice(&chunk);
                    on(chunk.len() as u64)?;
                    None
                }
                Ok(None) => Some(End::Complete),
                Err(ReadError::Reset(code)) if code == VarInt::from_u32(CODE_MOVING) => Some(End::Moved),
                Err(e @ ReadError::ConnectionLost(_)) => Some(End::Lost(proto::wire(e))),
                Err(e) => Some(End::Cancelled(proto::wire(e))),
            },
            _ = &mut moved => Some(End::Moved),
        };
        if end.is_some() || pending.len() >= 1 << 20 {
            (file, pending) = blocking(move || {
                file.write(&pending)?;
                pending.clear();
                Ok((file, pending))
            })
            .await?;
        }
        if let Some(end) = end {
            return Ok((file, end));
        }
    }
}
