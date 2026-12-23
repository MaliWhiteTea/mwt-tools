//! Sending files to a paired device and fetching files from it.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::time::{Duration, Instant};

use iroh::EndpointId;
use iroh::endpoint::VarInt;
use serde::Serialize;

use crate::files::{self, From, Source};
use crate::proto::{self, Entry, Reply, Request};
use crate::serve::{blocking, copy_out, save_stream};
use crate::{ASK_ABOVE, Active, Conn, Event, Link, unexpected};

pub const CANCELLED: &str = "İptal edildi.";

#[derive(Serialize, Debug, PartialEq)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum Outcome {
    /// This would use mobile data. Ask, then try again with `allow_mobile`.
    MobileData { bytes: u64 },
    Done { copied: usize, errors: Vec<String> },
}

/// Progress and cancelling of one transfer.
struct Job {
    link: Link,
    id: u64,
    cancel: Arc<AtomicBool>,
    last: Option<Instant>,
    done_bytes: u64,
    total_bytes: u64,
    done_files: usize,
    total_files: usize,
    _active: Active,
}

impl Job {
    fn new(link: &Link, id: u64) -> Self {
        let cancel = Arc::new(AtomicBool::new(false));
        link.0.jobs.lock().unwrap().insert(id, cancel.clone());
        Job { link: link.clone(), id, cancel, last: None, done_bytes: 0, total_bytes: 0, done_files: 0, total_files: 0, _active: Active::new(&link.0) }
    }

    fn check(&self) -> Result<(), String> {
        if self.cancel.load(SeqCst) { Err(CANCELLED.into()) } else { Ok(()) }
    }

    /// Stops waiting for the network when the user cancels.
    async fn or_cancel<T>(&self, work: impl Future<Output = Result<T, String>>) -> Result<T, String> {
        tokio::select! {
            r = work => r,
            _ = cancelled(self.cancel.clone()) => Err(CANCELLED.into()),
        }
    }

    fn advance(&mut self, file: &str, bytes: u64) -> Result<(), String> {
        self.done_bytes += bytes;
        if self.last.is_none_or(|t| t.elapsed() >= Duration::from_millis(150)) {
            self.last = Some(Instant::now());
            self.link.0.host.event(Event::Progress {
                job: self.id,
                file: file.to_string(),
                done_bytes: self.done_bytes,
                total_bytes: self.total_bytes,
                done_files: self.done_files,
                total_files: self.total_files,
            });
        }
        self.check()
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.link.0.jobs.lock().unwrap().remove(&self.id);
    }
}

async fn cancelled(flag: Arc<AtomicBool>) {
    while !flag.load(SeqCst) {
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

impl Link {
    pub fn cancel(&self, job: u64) {
        if let Some(flag) = self.0.jobs.lock().unwrap().get(&job) {
            flag.store(true, SeqCst);
        }
    }

    async fn costs_mobile_data(&self, conn: &Conn, bytes: u64, peer_metered: bool) -> bool {
        bytes > ASK_ABOVE && (peer_metered || self.0.host.metered()) && !self.is_local(conn).await
    }

    async fn peer_metered(&self, conn: &Arc<Conn>) -> Result<bool, String> {
        match self.ask_on(conn, &Request::Hello { about: self.about() }).await?.0 {
            Reply::Hello { about } => Ok(about.metered),
            other => Err(unexpected(other)),
        }
    }

    /// Send files and folders into the other device's inbox.
    pub async fn send(&self, id: EndpointId, job: u64, sources: Vec<Source>, mut errors: Vec<String>, allow_mobile: bool) -> Result<Outcome, String> {
        let mut job = Job::new(self, job);
        job.total_bytes = sources.iter().filter_map(|s| s.size).sum();
        job.total_files = sources.iter().filter(|s| !matches!(s.from, From::Folder)).count();
        let conn = job.or_cancel(self.connect(id)).await?;
        if !allow_mobile {
            let metered = job.or_cancel(self.peer_metered(&conn)).await?;
            if self.costs_mobile_data(&conn, job.total_bytes, metered).await {
                return Ok(Outcome::MobileData { bytes: job.total_bytes });
            }
        }
        for source in sources {
            job.check()?;
            let name = source.name.clone();
            let before = job.done_bytes;
            let size = source.size.unwrap_or(0);
            let folder = matches!(source.from, From::Folder);
            match self.send_one(id, &mut job, source).await {
                Ok(()) if folder => {}
                Ok(()) => job.done_files += 1,
                Err(e) => {
                    job.check()?;
                    errors.push(format!("{name}: {e}"));
                    // Stop when the device is gone instead of failing for every file.
                    job.or_cancel(self.connect(id)).await?;
                    job.total_files -= usize::from(!folder);
                    job.done_bytes = before + size;
                }
            }
        }
        Ok(Outcome::Done { copied: job.done_files, errors })
    }

    async fn send_one(&self, id: EndpointId, job: &mut Job, source: Source) -> Result<(), String> {
        let file = match source.from {
            From::Folder => None,
            From::Path(path) => Some(tokio::fs::File::open(path).await.map_err(|e| format!("Dosya okunamadı: {e}"))?),
            From::Open(file) => Some(tokio::fs::File::from_std(file)),
        };
        let conn = job.or_cancel(self.connect(id)).await?;
        let request = Request::Put { name: source.name.clone(), dir: file.is_none(), size: source.size, mtime: source.mtime };
        let (_in_use, mut send, mut recv) = job.or_cancel(self.open(&conn, &request)).await?;
        let flag = job.cancel.clone();
        let work = async {
            if let Some(file) = file {
                copy_out(file, &mut send, |n| job.advance(&source.name, n)).await?;
            }
            let _ = send.finish();
            match proto::receive_reply(&mut recv).await? {
                Reply::Done => Ok(()),
                other => Err(unexpected(other)),
            }
        };
        let result = tokio::select! {
            r = work => r,
            _ = cancelled(flag) => Err(CANCELLED.to_string()),
        };
        if result.is_err() {
            // Tells the other side to throw the half file away.
            let _ = send.reset(VarInt::from_u32(1));
        }
        result
    }

    /// Copy files and folders of the other device into the folder `dest`.
    pub async fn fetch(&self, id: EndpointId, job: u64, items: Vec<Entry>, dest: &Path, allow_mobile: bool) -> Result<Outcome, String> {
        let mut job = Job::new(self, job);
        if !dest.is_dir() {
            return Err("Hedef klasör artık yok.".into());
        }
        let mut errors = Vec::new();
        // First find everything, so that the size is known.
        let mut found: Vec<(Entry, PathBuf)> = Vec::new();
        let mut folders: Vec<(String, PathBuf)> = Vec::new();
        let mut roots: Vec<(PathBuf, PathBuf)> = Vec::new();
        for item in items {
            let rel = PathBuf::from(files::safe_name(&item.name));
            if item.is_dir {
                folders.push((item.path, rel.clone()));
                roots.push((rel, PathBuf::new()));
            } else {
                found.push((item, rel));
            }
        }
        let mut dirs = Vec::new();
        while let Some((path, rel)) = folders.pop() {
            match job.or_cancel(self.list(id, &path)).await {
                Ok(entries) => {
                    for e in entries {
                        let rel = rel.join(files::safe_name(&e.name));
                        match (e.is_dir, e.is_link) {
                            (true, true) => errors.push(format!("Atlandı (klasör bağlantısı): {}", e.path)),
                            (true, false) => folders.push((e.path, rel)),
                            _ => found.push((e, rel)),
                        }
                    }
                }
                Err(e) if e == CANCELLED || e == crate::LOCKED => return Err(e),
                Err(e) => errors.push(format!("{path}: {e}")),
            }
            dirs.push(rel);
        }
        job.total_bytes = found.iter().map(|(e, _)| e.size).sum();
        job.total_files = found.len();
        if !allow_mobile {
            let conn = job.or_cancel(self.connect(id)).await?;
            let metered = job.or_cancel(self.peer_metered(&conn)).await?;
            if self.costs_mobile_data(&conn, job.total_bytes, metered).await {
                return Ok(Outcome::MobileData { bytes: job.total_bytes });
            }
        }
        // Chosen folders never mix with one that is already there.
        for (rel, real) in &mut roots {
            let target = dest.join(&*rel);
            *real = blocking(move || files::free_folder(&target)).await?;
        }
        let place = |rel: &Path| {
            roots.iter().find_map(|(root, real)| rel.strip_prefix(root).ok().map(|r| if r.as_os_str().is_empty() { real.clone() } else { real.join(r) }))
        };
        for dir in dirs.iter().filter_map(|d| place(d)) {
            std::fs::create_dir_all(&dir).map_err(|e| format!("Klasör oluşturulamadı: {e}"))?;
        }
        for (entry, rel) in found {
            job.check()?;
            let single = rel.components().count() == 1;
            let target = if single { dest.join(&rel) } else { place(&rel).unwrap_or_else(|| dest.join(&rel)) };
            let before = job.done_bytes;
            match self.fetch_one(id, &mut job, &entry, target).await {
                Ok(_) => job.done_files += 1,
                Err(e) => {
                    job.check()?;
                    if e == crate::LOCKED {
                        return Err(e);
                    }
                    errors.push(format!("{}: {e}", entry.name));
                    job.or_cancel(self.connect(id)).await?;
                    job.total_files -= 1;
                    job.done_bytes = before + entry.size;
                }
            }
        }
        Ok(Outcome::Done { copied: job.done_files, errors })
    }

    async fn fetch_one(&self, id: EndpointId, job: &mut Job, entry: &Entry, target: PathBuf) -> Result<PathBuf, String> {
        let (reply, _in_use, mut recv) = job.or_cancel(self.ask(id, &Request::Read { path: entry.path.clone() })).await?;
        let Reply::File { size, mtime } = reply else { return Err(unexpected(reply)) };
        let flag = job.cancel.clone();
        tokio::select! {
            r = save_stream(&mut recv, target, Some(size), mtime, |n| job.advance(&entry.name, n)) => r,
            _ = cancelled(flag) => Err(CANCELLED.to_string()),
        }
    }

    /// A small file as bytes, for previews.
    pub async fn read(&self, id: EndpointId, path: &str, limit: u64) -> Result<Vec<u8>, String> {
        let (reply, _in_use, mut recv) = self.ask(id, &Request::Read { path: path.into() }).await?;
        match reply {
            Reply::File { size, .. } if size > limit => Err("Önizleme için çok büyük.".into()),
            Reply::File { size, .. } => {
                let bytes = recv.read_to_end(limit as usize).await.map_err(proto::wire)?;
                if bytes.len() as u64 == size { Ok(bytes) } else { Err("Dosya eksik geldi.".into()) }
            }
            other => Err(unexpected(other)),
        }
    }
}
