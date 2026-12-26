//! Sending files to a paired device and fetching files from it.

use std::collections::{BTreeSet, HashSet};
use std::io::SeekFrom;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::time::{Duration, Instant};

use iroh::EndpointId;
use iroh::endpoint::VarInt;
use serde::{Deserialize, Serialize};
use tokio::io::AsyncSeekExt;

use crate::files::{self, From, Incoming, Source};
use crate::pair::random_hex;
use crate::proto::{self, Amount, Entry, Reply, Request};
use crate::serve::{CODE_MOVING, End, blocking, copy_out, pour};
use crate::{ANSWER_TIMEOUT, ASK_ABOVE, Active, CODE_BYE, Conn, Event, Link, Route, unexpected};

pub const CANCELLED: &str = "İptal edildi.";
const COSTS: &str = "Bağlantı mobil veriye geçti. Mobil veri harcamamak için kalan dosyalar aktarılmadı.";
/// After so many attempts at staying on the shared network, it does not work.
const STRAYS: usize = 3;
/// Give up a file after so many broken connections without any progress.
const TRIES: usize = 3;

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
    allow_mobile: bool,
    /// The connection that may be used without asking about mobile data.
    cleared: Option<Arc<Conn>>,
    /// How often it left the network that both devices share.
    strays: usize,
    _active: Active,
}

impl Job {
    fn new(link: &Link, id: u64, allow_mobile: bool) -> Self {
        let cancel = Arc::new(AtomicBool::new(false));
        link.0.jobs.lock().unwrap().insert(id, cancel.clone());
        Job { link: link.clone(), id, cancel, last: None, done_bytes: 0, total_bytes: 0, done_files: 0, total_files: 0, allow_mobile, cleared: None, strays: 0, _active: Active::new(&link.0) }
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

/// How an attempt at sending a file ended without an error.
enum Sent {
    Complete,
    /// Go on through the cable.
    Moved,
    /// It no longer went through the network that both devices share.
    Strayed,
    /// The other device knows nothing of this file, so start over.
    Unknown,
}

/// A file being fetched, with size and time of the original.
type Half = (Incoming, u64, i64);

/// Decides whether to go on after a connection broke.
struct Retry {
    left: usize,
    furthest: u64,
}

impl Retry {
    fn new(job: &Job) -> Self {
        Retry { left: TRIES, furthest: job.done_bytes }
    }

    fn again(&mut self, job: &Job) -> bool {
        if job.done_bytes > self.furthest {
            *self = Retry::new(job);
        }
        self.left = self.left.saturating_sub(1);
        self.left > 0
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
        self.learn(conn.conn.remote_id(), &peer).await;
        let route = self.settle(conn).await;
        let limit = [own, peer].iter().filter(|a| a.metered).map(|a| a.ask_above.unwrap_or(ASK_ABOVE)).min();
        // Next to each other, using mobile data at all would be a surprise.
        let limit = limit.map(|l| if self.near(conn.conn.remote_id()) { 0 } else { l });
        Ok(limit.is_some_and(|l| bytes > l) && !matches!(route, Route::Cable | Route::Local))
    }

    /// Ask about mobile data and files with the same name, unless that has
    /// been answered already. `None` means go on.
    async fn questions(&self, id: EndpointId, job: &mut Job, taken: &[String], options: Options) -> Result<Option<Outcome>, String> {
        if options.on_conflict == OnConflict::Ask && !taken.is_empty() {
            return Ok(Some(Outcome::Conflicts { count: taken.len(), names: taken.iter().take(50).cloned().collect() }));
        }
        match self.connect_for(id, job).await {
            Err(e) if e == COSTS => Ok(Some(Outcome::MobileData { bytes: job.total_bytes })),
            result => result.map(|_| None),
        }
    }

    /// The best connection right now. If it is not the one that the job began
    /// with, such as after pulling out the cable, it must not silently use up
    /// mobile data.
    async fn connect_for(&self, id: EndpointId, job: &mut Job) -> Result<Arc<Conn>, String> {
        let (mut pulled, mut again) = (false, false);
        loop {
            let conn = job.or_cancel(self.connect(id)).await?;
            if job.cleared.as_ref().is_some_and(|c| Arc::ptr_eq(c, &conn)) {
                return Ok(conn);
            }
            let route = self.settle(&conn).await;
            if !again && self.near(id) && !matches!(route, Route::Cable | Route::Local) && conn.streams.load(SeqCst) == 0 {
                // A new connection tries all addresses at once.
                again = true;
                conn.conn.close(VarInt::from_u32(CODE_BYE), b"detour");
                continue;
            }
            if conn.cable.is_none() && !job.allow_mobile {
                let left = job.total_bytes.saturating_sub(job.done_bytes);
                match job.or_cancel(self.costs_mobile_data(&conn, left)).await {
                    Ok(true) => return Err(COSTS.into()),
                    Ok(false) => {}
                    // Lost just now, so the next one may be better.
                    Err(_) if !pulled && conn.conn.close_reason().is_some() => {
                        pulled = true;
                        continue;
                    }
                    Err(e) => return Err(e),
                }
            }
            job.cleared = Some(conn.clone());
            return Ok(conn);
        }
    }

    /// A copy left the shared network. Look for a way back, or stop before it
    /// silently uses up mobile data.
    fn stray(&self, conn: &Arc<Conn>, job: &mut Job) -> Result<(), String> {
        job.cleared = None;
        job.strays += 1;
        if job.strays == STRAYS && !job.allow_mobile && self.someone_pays(conn.conn.remote_id()) {
            return Err(COSTS.into());
        }
        conn.settled.store(false, SeqCst);
        Ok(())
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
        let mut job = Job::new(self, job, options.allow_mobile);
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
        if let Some(question) = self.questions(id, &mut job, &taken, options).await? {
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
                Err(e) if e == COSTS => {
                    errors.push(e);
                    break;
                }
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
        let mut file = match source.from {
            From::Folder => None,
            From::Path(path) => Some(tokio::fs::File::open(path).await.map_err(|e| format!("Dosya okunamadı: {e}"))?),
            From::Open(file) => Some(tokio::fs::File::from_std(file)),
        };
        // What another app streams to us can be read only once.
        let start = match &mut file {
            Some(f) if f.metadata().await.is_ok_and(|m| m.is_file()) => f.stream_position().await.ok(),
            _ => None,
        };
        let mut put = Request::Put {
            name: source.name.clone(),
            dir: file.is_none(),
            size: source.size,
            mtime: source.mtime,
            into: into.clone(),
            replace,
            token: None,
        };
        let before = job.done_bytes;
        let mut retry = Retry::new(job);
        let mut resume = None;
        loop {
            let conn = self.connect_for(id, job).await?;
            if resume.is_none() && let Some(start) = start {
                // From the beginning, under a name that was never used.
                let Request::Put { token, .. } = &mut put else { unreachable!() };
                *token = Some(random_hex());
                file.as_mut().unwrap().seek(SeekFrom::Start(start)).await.map_err(|e| format!("Dosya okunamadı: {e}"))?;
                job.done_bytes = before;
            }
            let request = resume.as_ref().unwrap_or(&put);
            let result = self.send_part(&conn, job, &source.name, request, file.as_mut(), start, before).await;
            match result {
                Ok(Sent::Complete) => return Ok(()),
                Ok(Sent::Moved) => {}
                Ok(Sent::Strayed) => self.stray(&conn, job)?,
                Ok(Sent::Unknown) if retry.again(job) => {
                    resume = None;
                    continue;
                }
                Ok(Sent::Unknown) => return Err("Dosyanın kalanı gönderilemedi.".into()),
                Err(e) => {
                    job.check()?;
                    if start.is_none() || conn.conn.close_reason().is_none() || !retry.again(job) {
                        return Err(e);
                    }
                }
            }
            if let Request::Put { token: Some(token), .. } = &put {
                resume = Some(Request::Resume { token: token.clone() });
            }
        }
    }

    /// One attempt. `start` is where the contents begin in `file`, unless they
    /// can be read only once, and `before` what the job had done before it.
    #[allow(clippy::too_many_arguments)]
    async fn send_part(
        &self,
        conn: &Arc<Conn>,
        job: &mut Job,
        name: &str,
        request: &Request,
        file: Option<&mut tokio::fs::File>,
        start: Option<u64>,
        before: u64,
    ) -> Result<Sent, String> {
        let (_in_use, mut send, mut recv) = job.or_cancel(self.open(conn, request)).await?;
        let flag = job.cancel.clone();
        // What can be read only once cannot change its way, only stop.
        let guarded = job.strays < STRAYS && (start.is_some() || !job.allow_mobile && self.someone_pays(conn.conn.remote_id()));
        let work = async {
            if let Some(file) = file {
                if matches!(request, Request::Resume { .. }) {
                    let reply = tokio::time::timeout(ANSWER_TIMEOUT, proto::receive_reply(&mut recv)).await;
                    match reply.map_err(|_| crate::UNREACHABLE)?? {
                        Reply::At { bytes } => {
                            let at = SeekFrom::Start(start.unwrap_or(0) + bytes);
                            file.seek(at).await.map_err(|e| format!("Dosya okunamadı: {e}"))?;
                            job.done_bytes = before + bytes;
                        }
                        Reply::Done => return Ok(Sent::Complete),
                        Reply::Unknown => return Ok(Sent::Unknown),
                        other => return Err(unexpected(other)),
                    }
                }
                copy_out(file, &mut send, |n| job.advance(name, n)).await?;
            }
            let _ = send.finish();
            match proto::receive_reply(&mut recv).await? {
                Reply::Done => Ok(Sent::Complete),
                other => Err(unexpected(other)),
            }
        };
        let result = tokio::select! {
            r = work => r,
            _ = cancelled(flag) => Err(CANCELLED.to_string()),
            _ = self.better_than(conn), if start.is_some() => Ok(Sent::Moved),
            _ = self.strayed(conn), if guarded => if start.is_some() { Ok(Sent::Strayed) } else { Err(COSTS.to_string()) },
        };
        match result {
            Ok(Sent::Moved | Sent::Strayed) => drop(send.reset(VarInt::from_u32(CODE_MOVING))),
            // Tells the other side to throw the half file away.
            Err(_) => drop(send.reset(VarInt::from_u32(1))),
            _ => {}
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
        let mut job = Job::new(self, job, options.allow_mobile);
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
                Ok(()) => job.done_files += 1,
                Err(e) if e == COSTS => {
                    errors.push(e);
                    break;
                }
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

    async fn fetch_one(&self, id: EndpointId, job: &mut Job, entry: &Entry, target: PathBuf, replace: bool) -> Result<(), String> {
        let before = job.done_bytes;
        let mut retry = Retry::new(job);
        let mut half = None;
        loop {
            let conn = self.connect_for(id, job).await?;
            match self.fetch_part(&conn, job, entry, &target, before, &mut half).await {
                Ok(true) => {
                    let (file, size, mtime) = half.expect("just completed");
                    return blocking(move || file.finish(Some(size), mtime, replace, true)).await.map(drop);
                }
                Ok(false) if retry.again(job) => {}
                Ok(false) => return Err("Dosya aktarılırken değişti.".into()),
                Err(e) => {
                    job.check()?;
                    if conn.conn.close_reason().is_none() || !retry.again(job) {
                        return Err(e);
                    }
                }
            }
        }
    }

    /// One attempt, which goes on where `half` ends. Is the file complete?
    async fn fetch_part(
        &self,
        conn: &Arc<Conn>,
        job: &mut Job,
        entry: &Entry,
        target: &Path,
        before: u64,
        half: &mut Option<Half>,
    ) -> Result<bool, String> {
        let from = half.as_ref().map_or(0, |h| h.0.written());
        let (reply, _in_use, mut recv) = job.or_cancel(self.ask_on(conn, &Request::Read { path: entry.path.clone(), from })).await?;
        let Reply::File { size, mtime, from: sent_from } = reply else { return Err(unexpected(reply)) };
        let file = match half.take() {
            Some((file, s, m)) if (s, m, from) == (size, mtime, sent_from) => file,
            _ if sent_from == 0 => {
                let (target, halves) = (target.to_path_buf(), self.0.halves.clone());
                blocking(move || Incoming::create(&target, &halves)).await?
            }
            // Changed in the meantime. Two halves of different files must not
            // end up in one.
            _ => return Ok(false),
        };
        job.done_bytes = before + file.written();
        let flag = job.cancel.clone();
        let (guarded, strayed) = (job.strays < STRAYS, AtomicBool::new(false));
        let other_way = async {
            tokio::select! {
                _ = self.better_than(conn) => {}
                _ = self.strayed(conn), if guarded => strayed.store(true, SeqCst),
            }
        };
        let (file, end) = tokio::select! {
            r = pour(&mut recv, file, |n| job.advance(&entry.name, n), other_way) => r?,
            _ = cancelled(flag) => return Err(CANCELLED.to_string()),
        };
        *half = Some((file, size, mtime));
        if strayed.into_inner() && matches!(end, End::Moved) {
            let _ = recv.stop(VarInt::from_u32(CODE_MOVING));
            self.stray(conn, job)?;
        }
        match end {
            End::Complete => Ok(true),
            End::Moved => Ok(false),
            End::Lost(e) | End::Cancelled(e) => Err(e),
        }
    }

    /// Delete files and folders of a phone. With `backup`, a folder that must
    /// not exist yet, they are copied there first, and nothing is deleted
    /// unless that copy is complete.
    pub async fn delete(&self, id: EndpointId, job: u64, items: Vec<Entry>, backup: Option<&Path>, allow_mobile: bool) -> Result<Outcome, String> {
        let mut job = Job::new(self, job, allow_mobile);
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
        let (reply, _in_use, mut recv) = self.ask(id, &Request::Read { path: path.into(), from: 0 }).await?;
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
