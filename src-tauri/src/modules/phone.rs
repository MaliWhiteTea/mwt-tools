//! Phone category (Linux and Windows): browse an Android phone over adb, copy
//! files both ways, and delete, rename or create folders on the phone.
//!
//! Paths on this computer use "/" everywhere, also on Windows ("C:/Users/x"),
//! where every file API accepts it.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::Write;
use std::net::{Shutdown, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::adb::{self, Device, Sync, quote};

#[path = "phone_wifi.rs"]
pub mod wifi;

const CANCELLED: &str = "İptal edildi.";
/// Longest script sent to the phone in one go. Windows limits a whole command
/// line to 32767 characters, and quoting makes it longer.
const MAX_SCRIPT: usize = if cfg!(windows) { 15_000 } else { 30_000 };
/// New files above this size are written under a temporary name first, so a
/// pulled cable does not leave a half file that looks complete.
const STAGE_ABOVE: u64 = 8 * 1024 * 1024;
const PREVIEW_LIMIT: u64 = 40 * 1024 * 1024;

// ---------------------------------------------------------------- paths

/// Split a phone path into its storage root and the part inside it.
/// Only shared storage is allowed: `/sdcard` and SD cards in `/storage/<id>`.
fn storage_parts(path: &str) -> Result<(&str, &str), String> {
    let bad = || format!("Bu konuma erişilemiyor: {path}");
    let root_len = if path == "/sdcard" || path.starts_with("/sdcard/") {
        "/sdcard".len()
    } else {
        let rest = path.strip_prefix("/storage/").ok_or_else(bad)?;
        let id = rest.split('/').next().unwrap_or("");
        if matches!(id, "" | "." | ".." | "emulated" | "self") {
            return Err(bad());
        }
        "/storage/".len() + id.len()
    };
    let inner = path[root_len..].strip_prefix('/').unwrap_or("");
    if path.contains('\0') || (!inner.is_empty() && inner.split('/').any(|c| matches!(c, "" | "." | ".."))) {
        return Err(bad());
    }
    Ok((&path[..root_len], inner))
}

/// Paths that get changed or deleted must be inside a storage, never its root.
fn check_item(path: &str) -> Result<(), String> {
    match storage_parts(path)? {
        (_, "") => Err("Depolamanın kendisi üzerinde bu işlem yapılamaz.".into()),
        _ => Ok(()),
    }
}

fn check_name(name: &str) -> Result<(), String> {
    if name.trim().is_empty() || matches!(name, "." | "..") || name.contains(['/', '\0', '\n']) {
        return Err("Geçersiz ad.".into());
    }
    Ok(())
}

fn split_parent(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

/// A path on this computer, written with "/".
fn local_path(path: &str) -> String {
    if cfg!(windows) { path.replace('\\', "/") } else { path.to_string() }
}

/// Phones allow names that Windows does not. "12:30.jpg" would even be written
/// into a hidden stream of a file called "12", so such names must be changed.
fn windows_name(name: &str) -> String {
    let mut out: String = name
        .chars()
        .map(|c| if c < ' ' || "<>:\"/\\|?*".contains(c) { '_' } else { c })
        .collect();
    if out.ends_with(['.', ' ']) {
        out.pop();
        out.push('_');
    }
    let stem = out.split('.').next().unwrap_or("").trim_end().to_uppercase();
    let numbered = |p: &str| {
        stem.strip_prefix(p).is_some_and(|n| {
            let mut n = n.chars();
            matches!((n.next(), n.next()), (Some('1'..='9' | '¹' | '²' | '³'), None))
        })
    };
    if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$") || numbered("COM") || numbered("LPT") {
        out.insert(0, '_');
    }
    out
}

/// "foto.jpg" -> "foto (2).jpg"
fn numbered(path: &str, n: u32) -> String {
    let (dir, name) = split_parent(path);
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => name.split_at(i),
        _ => (name, ""),
    };
    format!("{dir}/{stem} ({n}){ext}")
}

/// Join arguments into groups that fit in one phone command.
fn chunks(args: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for a in args {
        match out.last_mut() {
            Some(last) if last.len() + a.len() < MAX_SCRIPT => {
                last.push(' ');
                last.push_str(&a);
            }
            _ => out.push(a),
        }
    }
    out
}

fn quoted(paths: &[String]) -> Vec<String> {
    chunks(paths.iter().map(|p| quote(p)))
}

// -------------------------------------------------------------- listing

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    name: String,
    path: String,
    is_dir: bool,
    size: u64,
    /// Seconds since 1970.
    mtime: i64,
    hidden: bool,
}

struct Stat {
    path: String,
    mode: u32,
    size: u64,
    mtime: i64,
}

/// `/` cannot be part of a name, so "/\n" safely ends a record.
const STAT: &str = r"-exec stat -c '%f %s %Y %n/' {} +";
const STAT_FOLLOW: &str = r"-exec stat -L -c '%f %s %Y %n/' {} +";

fn parse_stats(out: &[u8]) -> Result<Vec<Stat>, String> {
    let text = std::str::from_utf8(out).map_err(|_| "Telefonda okunamayan bir dosya adı var.")?;
    text.split_terminator("/\n")
        .map(|rec| {
            let mut f = rec.splitn(4, ' ');
            let mut next = || f.next().ok_or_else(|| format!("Dosya bilgisi okunamadı: {rec}"));
            let bad = |_| format!("Dosya bilgisi okunamadı: {rec}");
            Ok(Stat {
                mode: u32::from_str_radix(next()?, 16).map_err(bad)?,
                size: next()?.parse().map_err(bad)?,
                mtime: next()?.parse().map_err(bad)?,
                path: next()?.to_string(),
            })
        })
        .collect()
}

const S_IFMT: u32 = 0o170000;
const S_IFDIR: u32 = 0o040000;
const S_IFREG: u32 = 0o100000;

fn list_phone(serial: &str, path: &str) -> Result<Vec<Entry>, String> {
    storage_parts(path)?;
    let script = format!("cd {} && find . -mindepth 1 -maxdepth 1 {STAT_FOLLOW}", quote(path));
    let out = adb::shell_raw(serial, &script)?;
    // One unreadable item makes `find` fail, but the rest is still useful.
    if out.code != 0 && out.stdout.is_empty() {
        return Err(if out.stderr.contains("Permission denied") {
            "Android bu klasörün açılmasına izin vermiyor.".into()
        } else if out.stderr.contains("No such file") {
            "Bu klasör artık yok.".into()
        } else {
            out.stderr
        });
    }
    Ok(parse_stats(&out.stdout)?
        .into_iter()
        .map(|s| {
            let name = s.path.trim_start_matches("./").to_string();
            Entry {
                path: format!("{path}/{name}"),
                hidden: name.starts_with('.'),
                name,
                is_dir: s.mode & S_IFMT == S_IFDIR,
                size: s.size,
                mtime: s.mtime,
            }
        })
        .collect())
}

fn mtime_of(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs() as i64)
}

#[cfg(windows)]
fn is_hidden(name: &str, meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
    name.starts_with('.') || meta.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0
}

#[cfg(not(windows))]
fn is_hidden(name: &str, _: &fs::Metadata) -> bool {
    name.starts_with('.')
}

fn list_local(path: &str) -> Result<Vec<Entry>, String> {
    let dir = fs::read_dir(path).map_err(|e| format!("Klasör açılamadı: {e}"))?;
    Ok(dir
        .flatten()
        .filter_map(|e| {
            // On Windows this comes with the listing, so big folders open fast.
            let own = e.metadata().ok()?;
            let meta = if own.is_symlink() { fs::metadata(e.path()).ok()? } else { own.clone() };
            let name = e.file_name().into_string().ok()?;
            Some(Entry {
                hidden: is_hidden(&name, &own),
                name,
                path: local_path(e.path().to_str()?),
                is_dir: meta.is_dir(),
                size: meta.len(),
                mtime: mtime_of(&meta),
            })
        })
        .collect())
}

// ------------------------------------------------------------- planning

/// A file or folder to copy. `rel` is its path below the chosen folder.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
struct Item {
    src: String,
    rel: String,
    is_dir: bool,
    size: u64,
    mtime: i64,
}

/// Everything below `sources` on the phone, folders before their contents.
fn expand_phone(serial: &str, sources: &[String]) -> Result<(Vec<Item>, Vec<String>), String> {
    let mut items = Vec::new();
    let mut errors = Vec::new();
    for group in quoted(sources) {
        let out = adb::shell_raw(serial, &format!("find {group} {STAT}"))?;
        if out.code != 0 {
            errors.push(out.stderr);
        }
        for s in parse_stats(&out.stdout)? {
            // A path can match only one source: they are siblings.
            let parent = sources
                .iter()
                .find(|src| s.path == **src || s.path.strip_prefix(src.as_str()).is_some_and(|r| r.starts_with('/')))
                .map(|src| split_parent(src).0.len() + 1)
                .ok_or("Telefondan beklenmeyen bir dosya yolu geldi.")?;
            let kind = s.mode & S_IFMT;
            if kind != S_IFDIR && kind != S_IFREG {
                errors.push(format!("Atlandı (normal dosya değil): {}", s.path));
                continue;
            }
            items.push(Item {
                rel: if cfg!(windows) {
                    s.path[parent..].split('/').map(windows_name).collect::<Vec<_>>().join("/")
                } else {
                    s.path[parent..].to_string()
                },
                is_dir: kind == S_IFDIR,
                size: if kind == S_IFDIR { 0 } else { s.size },
                mtime: s.mtime,
                src: s.path,
            });
        }
    }
    Ok((items, errors))
}

fn expand_local(sources: &[String]) -> (Vec<Item>, Vec<String>) {
    fn walk(path: &Path, rel: String, top: bool, items: &mut Vec<Item>, errors: &mut Vec<String>) {
        let shown = path.display();
        let (Some(src), Ok(meta)) = (path.to_str(), fs::metadata(path)) else {
            errors.push(format!("Okunamadı: {shown}"));
            return;
        };
        if !meta.is_dir() && !meta.is_file() {
            errors.push(format!("Atlandı (normal dosya değil): {shown}"));
            return;
        }
        // Linked folders can point back to their parent and never end.
        if meta.is_dir() && !top && path.is_symlink() {
            errors.push(format!("Atlandı (klasör bağlantısı): {shown}"));
            return;
        }
        items.push(Item {
            src: src.to_string(),
            rel: rel.clone(),
            is_dir: meta.is_dir(),
            size: if meta.is_dir() { 0 } else { meta.len() },
            mtime: mtime_of(&meta),
        });
        if meta.is_dir() {
            match fs::read_dir(path) {
                Ok(dir) => {
                    for e in dir.flatten() {
                        let rel = format!("{rel}/{}", e.file_name().to_string_lossy());
                        walk(&e.path(), rel, false, items, errors);
                    }
                }
                Err(e) => errors.push(format!("Okunamadı: {shown}: {e}")),
            }
        }
    }
    let (mut items, mut errors) = (Vec::new(), Vec::new());
    for s in sources {
        walk(Path::new(s), split_parent(s).1.to_string(), true, &mut items, &mut errors);
    }
    (items, errors)
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Missing,
    File,
    Dir,
}

fn kinds_local(paths: &[String]) -> Result<Vec<Kind>, String> {
    Ok(paths
        .iter()
        .map(|p| match fs::symlink_metadata(p) {
            Err(_) => Kind::Missing,
            Ok(_) if Path::new(p).is_dir() => Kind::Dir,
            Ok(_) => Kind::File,
        })
        .collect())
}

/// Ask the phone itself, because its storage ignores upper/lower case.
fn kinds_phone(serial: &str, paths: &[String]) -> Result<Vec<Kind>, String> {
    let mut kinds = Vec::with_capacity(paths.len());
    for group in quoted(paths) {
        let script = format!(
            "for p in {group}; do if [ -d \"$p\" ]; then echo d; elif [ -e \"$p\" ]; then echo f; else echo -; fi; done"
        );
        let out = adb::shell(serial, &script)?;
        kinds.extend(String::from_utf8_lossy(&out).lines().map(|l| match l {
            "d" => Kind::Dir,
            "f" => Kind::File,
            _ => Kind::Missing,
        }));
    }
    if kinds.len() != paths.len() {
        return Err("Telefondaki dosyalar kontrol edilemedi.".into());
    }
    Ok(kinds)
}

#[derive(Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum OnConflict {
    Ask,
    Overwrite,
    Skip,
    KeepBoth,
}

struct Job {
    item: Item,
    target: String,
    replaces: bool,
}

#[derive(Default)]
struct Plan {
    /// Folders to create, parents first.
    dirs: Vec<String>,
    jobs: Vec<Job>,
    conflicts: Vec<String>,
    skipped: usize,
    errors: Vec<String>,
}

fn make_plan(
    items: Vec<Item>,
    dest: &str,
    policy: OnConflict,
    kinds: &dyn Fn(&[String]) -> Result<Vec<Kind>, String>,
) -> Result<Plan, String> {
    let dest = dest.trim_end_matches('/');
    let targets: Vec<String> = items.iter().map(|i| format!("{dest}/{}", i.rel)).collect();
    let found = kinds(&targets)?;
    let mut plan = Plan::default();
    let mut taken: HashSet<String> = HashSet::new();
    let mut rename: Vec<(Item, String)> = Vec::new();

    for ((item, target), kind) in items.into_iter().zip(targets).zip(found) {
        if item.is_dir {
            match kind {
                Kind::Missing => plan.dirs.push(target),
                Kind::Dir => {}
                Kind::File => {
                    return Err(format!("\"{}\" adında bir dosya var, aynı adla klasör açılamaz.", item.rel));
                }
            }
            continue;
        }
        // Two names that differ only in case are one file on the phone, so the
        // second one always gets a new name.
        let twin = !taken.insert(target.to_lowercase());
        match kind {
            Kind::Dir => plan.errors.push(format!("{}: aynı adda bir klasör var.", item.rel)),
            _ if twin => rename.push((item, target)),
            Kind::Missing => plan.jobs.push(Job { item, target, replaces: false }),
            Kind::File => match policy {
                OnConflict::Ask => plan.conflicts.push(item.rel),
                OnConflict::Skip => plan.skipped += 1,
                OnConflict::Overwrite => plan.jobs.push(Job { item, target, replaces: true }),
                OnConflict::KeepBoth => rename.push((item, target)),
            },
        }
    }

    let mut n = 1;
    while !rename.is_empty() {
        let names: Vec<String> = rename.iter().map(|(_, t)| numbered(t, n)).collect();
        let found = kinds(&names)?;
        let mut again = Vec::new();
        for (((item, target), name), kind) in rename.into_iter().zip(names).zip(found) {
            if kind == Kind::Missing && taken.insert(name.to_lowercase()) {
                plan.jobs.push(Job { item, target: name, replaces: false });
            } else {
                again.push((item, target));
            }
        }
        rename = again;
        n += 1;
    }
    Ok(plan)
}

// ------------------------------------------------------------- transfer

#[derive(Default)]
struct Control {
    busy: AtomicBool,
    cancel: AtomicBool,
    /// Connection of the running copy; closing it stops a blocked read.
    stream: Mutex<Option<TcpStream>>,
}

impl Control {
    fn check(&self) -> Result<(), String> {
        if self.cancel.load(SeqCst) { Err(CANCELLED.into()) } else { Ok(()) }
    }

    fn cancel(&self) {
        self.cancel.store(true, SeqCst);
        if let Some(s) = self.stream.lock().unwrap().as_ref() {
            let _ = s.shutdown(Shutdown::Both);
        }
    }

    fn connect(&self, serial: &str) -> Result<Sync, String> {
        let sync = Sync::open(serial)?;
        *self.stream.lock().unwrap() = sync.handle();
        // Cancel may have been pressed just before the handle was stored.
        self.check()?;
        Ok(sync)
    }
}

/// Marks the phone as busy until dropped.
struct Busy(Arc<Control>);

impl Busy {
    fn start(control: &Arc<Control>) -> Result<Self, String> {
        if control.busy.swap(true, SeqCst) {
            return Err("Devam eden bir işlem var.".into());
        }
        control.cancel.store(false, SeqCst);
        Ok(Busy(control.clone()))
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        *self.0.stream.lock().unwrap() = None;
        self.0.busy.store(false, SeqCst);
    }
}

#[derive(Default)]
pub struct PhoneState(Arc<Control>);

impl PhoneState {
    pub fn running(&self) -> bool {
        self.0.busy.load(SeqCst)
    }
}

#[derive(Clone, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
struct Progress {
    /// "scan", "copy" or "delete"
    phase: &'static str,
    file: String,
    done_bytes: u64,
    total_bytes: u64,
    done_files: usize,
    total_files: usize,
}

impl Progress {
    fn phase(phase: &'static str) -> Self {
        Progress { phase, file: String::new(), done_bytes: 0, total_bytes: 0, done_files: 0, total_files: 0 }
    }
}

#[derive(Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum Direction {
    ToPhone,
    ToPc,
}

/// One running operation on one phone.
struct Op<'a> {
    serial: &'a str,
    control: &'a Control,
    emit: &'a dyn Fn(Progress),
}

fn temp_name(target: &str) -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, SeqCst);
    format!("{}/.mwt-{}-{n}.part", split_parent(target).0, std::process::id())
}

impl Op<'_> {
    fn pull(&self, sync: &mut Sync, job: &Job, flush: bool, on: &mut dyn FnMut(u64) -> Result<(), String>) -> Result<(), String> {
        let temp = temp_name(&job.target);
        let write_err = |e: std::io::Error| format!("Bilgisayara yazılamadı: {e}");
        let result = (|| {
            let mut file = File::create_new(&temp).map_err(write_err)?;
            sync.recv(&job.item.src, &mut file, on)?;
            file.flush().map_err(write_err)?;
            if let Ok(secs) = u64::try_from(job.item.mtime) {
                let _ = file.set_modified(UNIX_EPOCH + Duration::from_secs(secs));
            }
            if flush {
                file.sync_all().map_err(write_err)?;
                let got = file.metadata().map_err(write_err)?.len();
                if got != job.item.size {
                    return Err("Kopyalanan boyut telefondakiyle aynı değil.".into());
                }
            }
            drop(file);
            fs::rename(&temp, &job.target).map_err(write_err)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temp);
        }
        result
    }

    fn push(&self, sync: &mut Sync, job: &Job, on: &mut dyn FnMut(u64) -> Result<(), String>) -> Result<(), String> {
        let mut file = File::open(&job.item.src).map_err(|e| format!("Bilgisayardan okunamadı: {e}"))?;
        let mtime = u32::try_from(job.item.mtime).unwrap_or(0);
        let staged = job.replaces || job.item.size > STAGE_ABOVE;
        let written = if staged { temp_name(&job.target) } else { job.target.clone() };
        let result = sync.send(&written, mtime, &mut file, on).and_then(|()| {
            if staged {
                adb::shell(self.serial, &format!("mv -f -- {} {}", quote(&written), quote(&job.target)))?;
            }
            Ok(())
        });
        if result.is_err() {
            let _ = adb::shell(self.serial, &format!("rm -f -- {}", quote(&written)));
        }
        result
    }

    /// Copy every job. Returns how many files were copied; files that failed
    /// are added to `errors`. `Err` means the whole operation stopped.
    fn run_jobs(&self, dir: Direction, jobs: &[Job], flush: bool, errors: &mut Vec<String>) -> Result<usize, String> {
        let total_bytes: u64 = jobs.iter().map(|j| j.item.size).sum();
        let mut finished = 0u64;
        let mut copied = 0;
        let mut last: Option<Instant> = None;
        let mut sync = None;
        for (i, job) in jobs.iter().enumerate() {
            self.control.check()?;
            let mut conn = match sync.take() {
                Some(c) => c,
                None => self.control.connect(self.serial)?,
            };
            let mut current = 0u64;
            let mut on = |n: u64| {
                self.control.check()?;
                current += n;
                if last.is_none_or(|t| t.elapsed() >= Duration::from_millis(100)) {
                    last = Some(Instant::now());
                    (self.emit)(Progress {
                        phase: "copy",
                        file: job.item.rel.clone(),
                        done_bytes: finished + current,
                        total_bytes,
                        done_files: i,
                        total_files: jobs.len(),
                    });
                }
                Ok(())
            };
            let result = match dir {
                Direction::ToPc => self.pull(&mut conn, job, flush, &mut on),
                Direction::ToPhone => self.push(&mut conn, job, &mut on),
            };
            match result {
                Ok(()) => {
                    copied += 1;
                    sync = Some(conn);
                }
                Err(e) => {
                    self.control.check()?;
                    // The connection is in an unknown state: drop it. If the
                    // phone is gone, the next `connect` stops the operation.
                    errors.push(format!("{}: {e}", job.item.rel));
                }
            }
            finished += job.item.size;
        }
        Ok(copied)
    }

    fn transfer(&self, dir: Direction, sources: &[String], dest: &str, policy: OnConflict) -> Result<TransferResult, String> {
        (self.emit)(Progress::phase("scan"));
        let (items, mut errors) = match dir {
            Direction::ToPc => {
                sources.iter().try_for_each(|s| check_item(s))?;
                if !Path::new(dest).is_dir() {
                    return Err("Bilgisayardaki hedef klasör artık yok.".into());
                }
                expand_phone(self.serial, sources)?
            }
            Direction::ToPhone => {
                storage_parts(dest)?;
                if kinds_phone(self.serial, &[dest.to_string()])? != [Kind::Dir] {
                    return Err("Telefondaki hedef klasör artık yok.".into());
                }
                expand_local(sources)
            }
        };
        self.control.check()?;
        let plan = match dir {
            Direction::ToPc => make_plan(items, dest, policy, &kinds_local)?,
            Direction::ToPhone => make_plan(items, dest, policy, &|p| kinds_phone(self.serial, p))?,
        };
        if !plan.conflicts.is_empty() {
            return Ok(TransferResult::Conflicts {
                count: plan.conflicts.len(),
                names: plan.conflicts.into_iter().take(50).collect(),
            });
        }
        errors.extend(plan.errors);
        self.control.check()?;
        match dir {
            Direction::ToPc => {
                for d in &plan.dirs {
                    fs::create_dir_all(d).map_err(|e| format!("Klasör oluşturulamadı: {e}"))?;
                }
            }
            Direction::ToPhone => {
                for group in quoted(&plan.dirs) {
                    adb::shell(self.serial, &format!("mkdir -p -- {group}"))?;
                }
            }
        }
        let copied = self.run_jobs(dir, &plan.jobs, false, &mut errors)?;
        Ok(TransferResult::Done { copied, skipped: plan.skipped, errors })
    }

    /// Copy `paths` into the new folder `backup` and make sure nothing is missing.
    fn backup(&self, paths: &[String], backup: &Path) -> Result<(), String> {
        let (items, errors) = expand_phone(self.serial, paths)?;
        if let Some(e) = errors.first() {
            return Err(e.clone());
        }
        let plan = make_plan(items.clone(), backup.to_str().ok_or("Geçersiz yedek klasörü.")?, OnConflict::Ask, &kinds_local)?;
        for d in &plan.dirs {
            fs::create_dir_all(d).map_err(|e| format!("Klasör oluşturulamadı: {e}"))?;
        }
        let mut errors = plan.errors;
        let copied = self.run_jobs(Direction::ToPc, &plan.jobs, true, &mut errors)?;
        if let Some(e) = errors.first() {
            return Err(e.clone());
        }
        if copied != items.iter().filter(|i| !i.is_dir).count() {
            return Err("Bazı dosyalar kopyalanamadı.".into());
        }
        // Something may have been added or changed while copying.
        let (now, errors) = expand_phone(self.serial, paths)?;
        let key = |v: &[Item]| -> HashMap<String, (bool, u64, i64)> {
            v.iter().map(|i| (i.src.clone(), (i.is_dir, i.size, if i.is_dir { 0 } else { i.mtime }))).collect()
        };
        if !errors.is_empty() || key(&now) != key(&items) {
            return Err("Yedek alınırken telefondaki dosyalar değişti.".into());
        }
        Ok(())
    }

    fn delete(&self, paths: &[String], backup_dir: Option<&Path>) -> Result<(), String> {
        paths.iter().try_for_each(|p| check_item(p))?;
        if let Some(dir) = backup_dir {
            (self.emit)(Progress::phase("scan"));
            let parent = dir.parent().ok_or("Geçersiz yedek klasörü.")?;
            fs::create_dir_all(parent)
                .and_then(|()| fs::create_dir(dir))
                .map_err(|e| format!("Yedek klasörü oluşturulamadı, hiçbir şey silinmedi: {e}"))?;
            if let Err(e) = self.backup(paths, dir) {
                // `create_dir` succeeded above, so this folder only holds our copies.
                let _ = fs::remove_dir_all(dir);
                return Err(if e == CANCELLED {
                    "İptal edildi, hiçbir şey silinmedi.".into()
                } else {
                    format!("Yedek alınamadı, hiçbir şey silinmedi: {e}")
                });
            }
        }
        if self.control.check().is_err() {
            return Err("İptal edildi, hiçbir şey silinmedi.".into());
        }
        (self.emit)(Progress::phase("delete"));
        let mut failure = None;
        for group in quoted(paths) {
            if let Err(e) = adb::shell(self.serial, &format!("rm -rf -- {group}")) {
                failure = Some(e);
                break;
            }
        }
        let left = kinds_phone(self.serial, paths)?.iter().filter(|k| **k != Kind::Missing).count();
        if left > 0 || failure.is_some() {
            return Err(format!("{left} öğe silinemedi. {}", failure.unwrap_or_default()));
        }
        Ok(())
    }
}

#[derive(Serialize, Debug)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum TransferResult {
    Conflicts { count: usize, names: Vec<String> },
    Done { copied: usize, skipped: usize, errors: Vec<String> },
}

fn rename(serial: &str, path: &str, new_name: &str) -> Result<(), String> {
    check_item(path)?;
    check_name(new_name)?;
    let (dir, old_name) = split_parent(path);
    if old_name == new_name {
        return Ok(());
    }
    let target = format!("{dir}/{new_name}");
    let (from, to) = (quote(path), quote(&target));
    // For the phone "a.jpg" and "A.jpg" are the same file, so a change of case
    // looks like a name clash and has to go through a temporary name.
    let script = if old_name.to_lowercase() == new_name.to_lowercase() {
        let temp = quote(&temp_name(path));
        format!("mv -- {from} {temp} && {{ [ -e {to} ] || mv -- {temp} {to}; }} || {{ mv -- {temp} {from}; exit 1; }}; [ ! -e {temp} ] || {{ mv -- {temp} {from}; exit 17; }}")
    } else {
        format!("[ -e {to} ] && exit 17; mv -- {from} {to}")
    };
    let out = adb::shell_raw(serial, &script)?;
    match out.code {
        0 => Ok(()),
        17 => Err("Bu adda bir dosya veya klasör zaten var.".into()),
        _ => Err(format!("Yeniden adlandırılamadı: {}", out.stderr)),
    }
}

fn make_dir(serial: &str, parent: &str, name: &str) -> Result<(), String> {
    storage_parts(parent)?;
    check_name(name)?;
    let path = quote(&format!("{parent}/{name}"));
    let out = adb::shell_raw(serial, &format!("[ -e {path} ] && exit 17; mkdir -- {path}"))?;
    match out.code {
        0 => Ok(()),
        17 => Err("Bu adda bir dosya veya klasör zaten var.".into()),
        _ => Err(format!("Klasör oluşturulamadı: {}", out.stderr)),
    }
}

/// Ask Android to refresh its media index so the gallery sees the changes.
/// Best effort, in the background: it can take a while on a full phone.
fn refresh_gallery(serial: &str, path: &str) {
    let Ok((root, _)) = storage_parts(path) else { return };
    let volume = match root.strip_prefix("/storage/") {
        Some(id) => id.to_lowercase(),
        None => "external_primary".into(),
    };
    let serial = serial.to_string();
    std::thread::spawn(move || {
        let _ = adb::shell_raw(
            &serial,
            &format!("content call --uri content://media --method scan_volume --arg {}", quote(&volume)),
        );
    });
}

// ------------------------------------------------------------- commands

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())?
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PhoneStatus {
    adb_installed: bool,
    devices: Vec<Device>,
}

#[tauri::command]
pub async fn phone_status() -> Result<PhoneStatus, String> {
    blocking(|| {
        if adb::find_adb().is_none() {
            return Ok(PhoneStatus { adb_installed: false, devices: vec![] });
        }
        Ok(PhoneStatus { adb_installed: true, devices: adb::devices()? })
    })
    .await
}

#[derive(Serialize)]
pub struct Place {
    pub name: String,
    pub path: String,
}

#[tauri::command]
pub async fn phone_places(serial: String) -> Result<Vec<Place>, String> {
    blocking(move || {
        let mut places = vec![Place { name: "Dahili depolama".into(), path: "/sdcard".into() }];
        let out = adb::shell(&serial, "ls /storage")?;
        for id in String::from_utf8_lossy(&out).lines() {
            // SD cards and USB sticks show up as ids such as 1A2B-3C4D.
            if id.len() == 9 && id.as_bytes()[4] == b'-' {
                places.push(Place { name: format!("SD kart ({id})"), path: format!("/storage/{id}") });
            }
        }
        Ok(places)
    })
    .await
}

#[tauri::command]
pub async fn local_places(app: AppHandle) -> Result<Vec<Place>, String> {
    blocking(move || Ok(find_local_places(&app))).await
}

/// Folders where drives and USB sticks show up.
#[cfg(windows)]
fn drives() -> Vec<Place> {
    unsafe extern "system" {
        fn SetErrorMode(mode: u32) -> u32;
    }
    const SEM_FAILCRITICALERRORS: u32 = 1;
    // Without this, Windows shows a "no disk in the drive" window for every
    // empty card reader.
    unsafe { SetErrorMode(SEM_FAILCRITICALERRORS) };
    ('C'..='Z')
        .map(|c| Place { name: format!("{c}: sürücüsü"), path: format!("{c}:/") })
        .filter(|p| Path::new(&p.path).is_dir())
        .collect()
}

#[cfg(not(windows))]
fn drives() -> Vec<Place> {
    let sticks = std::env::var("USER").map(|u| format!("/run/media/{u}")).ok().filter(|p| Path::new(p).is_dir());
    sticks
        .map(|path| Place { name: "Takılı diskler".into(), path })
        .into_iter()
        .chain([Place { name: "Tüm bilgisayar".into(), path: "/".into() }])
        .collect()
}

pub fn find_local_places(app: &AppHandle) -> Vec<Place> {
    let p = app.path();
    [
        ("Ev", p.home_dir()),
        ("İndirilenler", p.download_dir()),
        ("Masaüstü", p.desktop_dir()),
        ("Belgeler", p.document_dir()),
        ("Resimler", p.picture_dir()),
        ("Videolar", p.video_dir()),
    ]
    .into_iter()
    .filter_map(|(name, dir)| Some((name, dir.ok()?)))
    .filter(|(_, dir)| dir.is_dir())
    .map(|(name, dir)| Place { name: name.into(), path: local_path(&dir.to_string_lossy()) })
    .chain(drives())
    .collect()
}

#[tauri::command]
pub async fn phone_list(serial: String, path: String) -> Result<Vec<Entry>, String> {
    blocking(move || list_phone(&serial, &path)).await
}

#[tauri::command]
pub async fn local_list(path: String) -> Result<Vec<Entry>, String> {
    blocking(move || list_local(&path)).await
}

/// Raw bytes of one photo. `serial` is missing for photos on this computer.
#[tauri::command]
pub async fn photo_bytes(serial: Option<String>, path: String, size: u64) -> Result<tauri::ipc::Response, String> {
    blocking(move || {
        let too_big = || "Fotoğraf önizleme için çok büyük.".to_string();
        if size > PREVIEW_LIMIT {
            return Err(too_big());
        }
        let bytes = match serial {
            None => fs::read(&path).map_err(|e| e.to_string())?,
            Some(serial) => {
                storage_parts(&path)?;
                let mut bytes = Vec::new();
                let mut total = 0;
                Sync::open(&serial)?.recv(&path, &mut bytes, &mut |n| {
                    total += n;
                    if total > PREVIEW_LIMIT { Err(too_big()) } else { Ok(()) }
                })?;
                bytes
            }
        };
        Ok(tauri::ipc::Response::new(bytes))
    })
    .await
}

#[tauri::command]
pub async fn phone_transfer(
    app: AppHandle,
    state: State<'_, PhoneState>,
    serial: String,
    direction: Direction,
    sources: Vec<String>,
    dest: String,
    on_conflict: OnConflict,
) -> Result<TransferResult, String> {
    let busy = Busy::start(&state.0)?;
    blocking(move || {
        let emit = |p| drop(app.emit("phone-progress", p));
        let op = Op { serial: &serial, control: &busy.0, emit: &emit };
        let result = op.transfer(direction, &sources, &dest, on_conflict);
        if direction == Direction::ToPhone && !matches!(result, Ok(TransferResult::Conflicts { .. })) {
            refresh_gallery(&serial, &dest);
        }
        result
    })
    .await
}

#[tauri::command]
pub async fn phone_delete(
    app: AppHandle,
    state: State<'_, PhoneState>,
    serial: String,
    paths: Vec<String>,
    backup_dir: Option<String>,
) -> Result<(), String> {
    let busy = Busy::start(&state.0)?;
    blocking(move || {
        let emit = |p| drop(app.emit("phone-progress", p));
        let op = Op { serial: &serial, control: &busy.0, emit: &emit };
        let backup_dir = backup_dir.map(|d| local_path(&d));
        let result = op.delete(&paths, backup_dir.as_deref().map(Path::new));
        if let Some(p) = paths.first() {
            refresh_gallery(&serial, p);
        }
        result
    })
    .await
}

#[tauri::command]
pub async fn phone_rename(state: State<'_, PhoneState>, serial: String, path: String, new_name: String) -> Result<(), String> {
    let busy = Busy::start(&state.0)?;
    blocking(move || {
        let _busy = busy;
        rename(&serial, &path, &new_name)?;
        refresh_gallery(&serial, &path);
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn phone_mkdir(state: State<'_, PhoneState>, serial: String, parent: String, name: String) -> Result<(), String> {
    let busy = Busy::start(&state.0)?;
    blocking(move || {
        let _busy = busy;
        make_dir(&serial, &parent, &name)
    })
    .await
}

#[tauri::command]
pub fn phone_cancel(state: State<'_, PhoneState>) {
    state.0.cancel();
}

#[cfg(test)]
#[path = "phone_tests.rs"]
mod tests;
