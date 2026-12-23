//! Answering requests of paired devices.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::time::{Duration, Instant};

use iroh::EndpointId;
use iroh::endpoint::{RecvStream, SendStream, VarInt};
use tokio::io::AsyncReadExt;

use crate::files::{self, Incoming};
use crate::pair::{finger_challenge, finger_ok, random_hex};
use crate::proto::{self, Kind, Reply, Request};
use crate::{Active, Event, Link, Peer};

/// A phone needs its fingerprint again after this long without a request.
const UNLOCKED_FOR: Duration = Duration::from_secs(5 * 60);
const NONCE_LIFETIME: Duration = Duration::from_secs(2 * 60);

#[derive(Default)]
pub struct Lock {
    nonce: Option<(String, Instant)>,
    unlocked: Option<Instant>,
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
        let _active = matches!(request, Request::Read { .. } | Request::Put { .. }).then(|| Active::new(&self.0));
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
            Request::Read { path } => {
                let path = self.resolve(path).await?;
                self.send_file(&path, send).await?;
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
            Request::Put { name, dir, size, mtime, into, replace } => {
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
                } else {
                    let path = save_stream(recv, target, size, mtime, replace, |_| Ok(())).await?;
                    let name = path.file_name().map_or(name, |n| n.to_string_lossy().into_owned());
                    let path = path.to_string_lossy().into_owned();
                    // The user is looking at a folder that they chose themselves.
                    self.0.host.event(if chosen {
                        Event::Touched { paths: vec![path] }
                    } else {
                        Event::Received { from: peer.name.clone(), name, path }
                    });
                }
                Reply::Done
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

    async fn send_file(&self, path: &Path, send: &mut SendStream) -> Result<(), String> {
        let read_error = |e: std::io::Error| format!("Dosya okunamadı: {e}");
        // Check before opening: opening a pipe would hang.
        let meta = tokio::fs::metadata(path).await.map_err(read_error)?;
        if !meta.is_file() {
            return Err("Bu bir dosya değil.".into());
        }
        let file = tokio::fs::File::open(path).await.map_err(read_error)?;
        proto::send(send, &Reply::File { size: meta.len(), mtime: files::mtime_of(&meta) }).await?;
        if copy_out(file, send, |_| Ok(())).await.is_err() {
            // The header is out already, so an error can only be a broken stream.
            let _ = send.reset(VarInt::from_u32(1));
        }
        Ok(())
    }
}

pub async fn copy_out(mut file: tokio::fs::File, send: &mut SendStream, mut on: impl FnMut(u64) -> Result<(), String>) -> Result<(), String> {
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

/// Store the rest of a stream as `target`, or under a free name next to it.
pub async fn save_stream(
    recv: &mut RecvStream,
    target: PathBuf,
    size: Option<u64>,
    mtime: i64,
    replace: bool,
    mut on: impl FnMut(u64) -> Result<(), String>,
) -> Result<PathBuf, String> {
    let mut file = blocking(move || Incoming::create(&target)).await?;
    // A reset stream is an error here, so a cancelled file is never kept.
    let mut pending: Vec<u8> = Vec::with_capacity(1 << 20);
    loop {
        let chunk = recv.read_chunk(256 * 1024).await.map_err(proto::wire)?;
        if let Some(chunk) = &chunk {
            pending.extend_from_slice(chunk);
            on(chunk.len() as u64)?;
        }
        if chunk.is_none() || pending.len() >= 1 << 20 {
            (file, pending) = blocking(move || {
                file.write(&pending)?;
                pending.clear();
                Ok((file, pending))
            })
            .await?;
        }
        if chunk.is_none() {
            return blocking(move || file.finish(size, mtime, replace)).await;
        }
    }
}
