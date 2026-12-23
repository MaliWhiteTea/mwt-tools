//! Sending files to a paired device and fetching files from it.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::time::{Duration, Instant};

use iroh::EndpointId;
use iroh::endpoint::VarInt;
use serde::{Deserialize, Serialize};

use crate::files::{self, From, Source};
use crate::proto::{self, Amount, Entry, Reply, Request};
use crate::serve::{blocking, copy_out, save_stream};
use crate::{ASK_ABOVE, Active, Conn, Event, Link, Route, unexpected};

pub const CANCELLED: &str = "İptal edildi.";

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum OnConflict {
    Ask,
    Overwrite,
    Skip,
    KeepBoth,
}

/// What the user has already decided.
#[derive(Clone, Copy, Debug)]
pub struct Options {
    pub on_conflict: OnConflict,
    pub allow_mobile: bool,
}

/// What to do with each file, given the names that are taken.
struct Choice {
    policy: OnConflict,
    taken: HashSet<String>,
    used: HashSet<String>,
    skipped: usize,
}

impl Choice {
    fn new(policy: OnConflict, taken: Vec<String>) -> Self {
        Choice { policy, taken: taken.into_iter().collect(), used: HashSet::new(), skipped: 0 }
    }

    /// Should this file replace the one that is there? `None` skips it.
    fn replace(&mut self, name: &str) -> Option<bool> {
        // Two names that differ only in case can be one file on the other
        // system, so the second one must not replace the first.
        let twin = !self.used.insert(name.to_lowercase());
        match self.policy {
            _ if !self.taken.contains(name) => Some(false),
            OnConflict::Skip => {
                self.skipped += 1;
                None
            }
            policy => Some(policy == OnConflict::Overwrite && !twin),
        }
    }
}

#[derive(Default)]
struct Tree {
    files: Vec<(Entry, String)>,
    /// Parents first.
    dirs: Vec<String>,
    errors: Vec<String>,
}

impl Tree {
    /// Changes whenever a file changes.
    fn state(&self) -> (BTreeSet<(String, u64, i64)>, BTreeSet<String>) {
        (self.files.iter().map(|(e, _)| (e.path.clone(), e.size, e.mtime)).collect(), self.dirs.iter().cloned().collect())
    }
}

#[derive(Serialize, Debug, PartialEq)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum Outcome {
    /// These files exist already. Ask, then try again with an answer.
    Conflicts { count: usize, names: Vec<String> },
    /// This would use mobile data. Ask, then try again with `allow_mobile`.
    MobileData { bytes: u64 },
    Done { copied: usize, skipped: usize, errors: Vec<String> },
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

    fn skip(&mut self, bytes: u64) {
        self.total_files -= 1;
        self.total_bytes -= bytes;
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

    /// The smallest limit of those devices that are on mobile data decides.
    async fn costs_mobile_data(&self, conn: &Arc<Conn>, bytes: u64) -> Result<bool, String> {
        let own = self.about();
        let peer = match self.ask_on(conn, &Request::Hello { about: own.clone() }).await?.0 {
            Reply::Hello { about } => about,
            other => return Err(unexpected(other)),
        };
        let limit = [own, peer].iter().filter(|a| a.metered).map(|a| a.ask_above.unwrap_or(ASK_ABOVE)).min();
        Ok(limit.is_some_and(|l| bytes > l) && self.settle(conn).await != Route::Local)
    }

    /// Ask about mobile data and files with the same name, unless that has
    /// been answered already. `None` means go on.
    async fn questions(&self, id: EndpointId, job: &Job, taken: &[String], options: Options) -> Result<Option<Outcome>, String> {
        if options.on_conflict == OnConflict::Ask && !taken.is_empty() {
            return Ok(Some(Outcome::Conflicts { count: taken.len(), names: taken.iter().take(50).cloned().collect() }));
        }
        let conn = job.or_cancel(self.connect(id)).await?;
        self.settle(&conn).await;
        if !options.allow_mobile {
            if job.or_cancel(self.costs_mobile_data(&conn, job.total_bytes)).await? {
                return Ok(Some(Outcome::MobileData { bytes: job.total_bytes }));
            }
        }
        Ok(None)
    }

    /// Send files and folders into the folder `into` of a phone, or into the
    /// other device's inbox.
    pub async fn send(
        &self,
        id: EndpointId,
        job: u64,
        sources: Vec<Source>,
        mut errors: Vec<String>,
        into: Option<String>,
        options: Options,
    ) -> Result<Outcome, String> {
        let mut job = Job::new(self, job);
        job.total_bytes = sources.iter().filter_map(|s| s.size).sum();
        job.total_files = sources.iter().filter(|s| !matches!(s.from, From::Folder)).count();
        let taken = match &into {
            Some(into) if options.on_conflict != OnConflict::KeepBoth => {
                let names = sources.iter().filter(|s| !matches!(s.from, From::Folder)).map(|s| s.name.clone()).collect();
                match job.or_cancel(self.ask(id, &Request::Existing { into: into.clone(), names })).await?.0 {
                    Reply::Names { names } => names,
                    other => return Err(unexpected(other)),
                }
            }
            _ => Vec::new(),
        };
        if let Some(question) = self.questions(id, &job, &taken, options).await? {
            return Ok(question);
        }
        let mut choice = Choice::new(options.on_conflict, taken);
        for source in sources {
            job.check()?;
            let name = source.name.clone();
            let before = job.done_bytes;
            let size = source.size.unwrap_or(0);
            let folder = matches!(source.from, From::Folder);
            let Some(replace) = (if folder { Some(false) } else { choice.replace(&name) }) else {
                job.skip(size);
                continue;
            };
            match self.send_one(id, &mut job, source, &into, replace).await {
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
        Ok(Outcome::Done { copied: job.done_files, skipped: choice.skipped, errors })
    }

    async fn send_one(&self, id: EndpointId, job: &mut Job, source: Source, into: &Option<String>, replace: bool) -> Result<(), String> {
        let file = match source.from {
            From::Folder => None,
            From::Path(path) => Some(tokio::fs::File::open(path).await.map_err(|e| format!("Dosya okunamadı: {e}"))?),
            From::Open(file) => Some(tokio::fs::File::from_std(file)),
        };
        let conn = job.or_cancel(self.connect(id)).await?;
        let request =
            Request::Put { name: source.name.clone(), dir: file.is_none(), size: source.size, mtime: source.mtime, into: into.clone(), replace };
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

    /// Find everything below `items`.
    async fn scan(&self, id: EndpointId, job: &Job, items: Vec<Entry>) -> Result<Tree, String> {
        let mut tree = Tree::default();
        let mut open = Vec::new();
        let mut add = |e: Entry, rel: String, top: bool, open: &mut Vec<(String, String)>| match (e.is_dir, e.is_link && !top) {
            (true, true) => tree.errors.push(format!("Atlandı (klasör bağlantısı): {}", e.path)),
            (true, false) => {
                tree.dirs.push(rel.clone());
                open.push((e.path, rel));
            }
            _ => tree.files.push((e, rel)),
        };
        for item in items {
            let rel = files::safe_name(&item.name);
            add(item, rel, true, &mut open);
        }
        let mut unread = Vec::new();
        while let Some((path, rel)) = open.pop() {
            match job.or_cancel(self.list(id, &path)).await {
                Ok(entries) => {
                    for e in entries {
                        let rel = format!("{rel}/{}", files::safe_name(&e.name));
                        add(e, rel, false, &mut open);
                    }
                }
                Err(e) if e == CANCELLED || e == crate::LOCKED => return Err(e),
                Err(e) => unread.push(format!("{path}: {e}")),
            }
        }
        tree.errors.extend(unread);
        Ok(tree)
    }

    /// Copy files and folders of the other device into the folder `dest`.
    pub async fn fetch(&self, id: EndpointId, job: u64, items: Vec<Entry>, dest: &Path, options: Options) -> Result<Outcome, String> {
        let mut job = Job::new(self, job);
        if !dest.is_dir() {
            return Err("Hedef klasör artık yok.".into());
        }
        let tree = self.scan(id, &job, items).await?;
        self.fetch_tree(id, &mut job, tree, dest, options).await
    }

    async fn fetch_tree(&self, id: EndpointId, job: &mut Job, tree: Tree, dest: &Path, options: Options) -> Result<Outcome, String> {
        let Tree { files: found, dirs, mut errors } = tree;
        job.total_bytes = found.iter().map(|(e, _)| e.size).sum();
        job.total_files = found.len();
        let taken = if options.on_conflict == OnConflict::KeepBoth {
            Vec::new()
        } else {
            let (dest, names) = (dest.to_path_buf(), found.iter().map(|(_, rel)| rel.clone()).collect());
            blocking(move || Ok(files::existing(&dest, names))).await?
        };
        if let Some(question) = self.questions(id, job, &taken, options).await? {
            return Ok(question);
        }
        for dir in &dirs {
            std::fs::create_dir_all(files::below(dest, dir)).map_err(|e| format!("Klasör oluşturulamadı: {e}"))?;
        }
        let mut choice = Choice::new(options.on_conflict, taken);
        for (entry, rel) in found {
            job.check()?;
            let Some(replace) = choice.replace(&rel) else {
                job.skip(entry.size);
                continue;
            };
            let before = job.done_bytes;
            match self.fetch_one(id, job, &entry, files::below(dest, &rel), replace).await {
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
        Ok(Outcome::Done { copied: job.done_files, skipped: choice.skipped, errors })
    }

    async fn fetch_one(&self, id: EndpointId, job: &mut Job, entry: &Entry, target: PathBuf, replace: bool) -> Result<PathBuf, String> {
        let (reply, _in_use, mut recv) = job.or_cancel(self.ask(id, &Request::Read { path: entry.path.clone() })).await?;
        let Reply::File { size, mtime } = reply else { return Err(unexpected(reply)) };
        let flag = job.cancel.clone();
        tokio::select! {
            r = save_stream(&mut recv, target, Some(size), mtime, replace, |n| job.advance(&entry.name, n)) => r,
            _ = cancelled(flag) => Err(CANCELLED.to_string()),
        }
    }

    /// Delete files and folders of a phone. With `backup`, a folder that must
    /// not exist yet, they are copied there first, and nothing is deleted
    /// unless that copy is complete.
    pub async fn delete(&self, id: EndpointId, job: u64, items: Vec<Entry>, backup: Option<&Path>, allow_mobile: bool) -> Result<Outcome, String> {
        let mut job = Job::new(self, job);
        let count = items.len();
        let paths = items.iter().map(|e| e.path.clone()).collect();
        let mut expect = None;
        if let Some(dir) = backup {
            let parent = dir.parent().ok_or("Geçersiz yedek klasörü.")?;
            std::fs::create_dir_all(parent)
                .and_then(|()| std::fs::create_dir(dir))
                .map_err(|e| format!("Yedek klasörü oluşturulamadı, hiçbir şey silinmedi: {e}"))?;
            match self.back_up(id, &mut job, items, dir, allow_mobile).await {
                Ok(Ok(amount)) => expect = Some(amount),
                failed => {
                    // `create_dir` succeeded above, so this only holds our copies.
                    let _ = std::fs::remove_dir_all(dir);
                    return match failed {
                        Ok(Err(question)) => Ok(question),
                        Err(e) if e == CANCELLED => Err("İptal edildi, hiçbir şey silinmedi.".into()),
                        Err(e) => Err(format!("Yedek alınamadı, hiçbir şey silinmedi: {e}")),
                        Ok(Ok(_)) => unreachable!(),
                    };
                }
            }
        }
        job.check().map_err(|_| "İptal edildi, hiçbir şey silinmedi.")?;
        // From here on it cannot be cancelled.
        self.simple(id, &Request::Delete { paths, expect }).await?;
        Ok(Outcome::Done { copied: count, skipped: 0, errors: Vec::new() })
    }

    /// `Ok(Err(…))` is a question for the user.
    async fn back_up(&self, id: EndpointId, job: &mut Job, items: Vec<Entry>, dir: &Path, allow_mobile: bool) -> Result<Result<Amount, Outcome>, String> {
        let before = self.scan(id, job, items.clone()).await?;
        if let Some(e) = before.errors.first() {
            return Err(e.clone());
        }
        let expect = Amount {
            items: (before.files.len() + before.dirs.len()) as u64,
            bytes: before.files.iter().map(|(e, _)| e.size).sum(),
        };
        let (state, files) = (before.state(), before.files.len());
        let options = Options { on_conflict: OnConflict::KeepBoth, allow_mobile };
        match self.fetch_tree(id, job, before, dir, options).await? {
            Outcome::Done { errors, .. } if !errors.is_empty() => return Err(errors[0].clone()),
            Outcome::Done { copied, .. } if copied != files => return Err("Bazı dosyalar kopyalanamadı.".into()),
            Outcome::Done { .. } => {}
            question => return Ok(Err(question)),
        }
        // Something may have changed while copying.
        let after = self.scan(id, job, items).await?;
        if !after.errors.is_empty() || after.state() != state {
            return Err("Yedek alınırken telefondaki dosyalar değişti.".into());
        }
        Ok(Ok(expect))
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
