//! Copies files both ways and deletes them, with progress and cancelling.

use std::collections::HashMap;
use std::fs::{self, File};
use std::net::{Shutdown, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mwt_link::files::Incoming;
use mwt_link::{Halves, OnConflict, Outcome};
use serde::{Deserialize, Serialize};

use super::plan::{Item, Job, expand_local, expand_phone, kinds_local, make_plan};
use super::storage::{Kind, check_item, kinds_phone, quoted, storage_parts, temp_name};
use crate::adb::{self, Sync, quote};

pub const CANCELLED: &str = "İptal edildi.";
/// New files above this size are written under a temporary name first, so a
/// pulled cable does not leave a half file that looks complete.
const STAGE_ABOVE: u64 = 8 * 1024 * 1024;

#[derive(Default)]
pub struct Control {
    pub busy: AtomicBool,
    pub cancel: AtomicBool,
    /// Connection of the running copy; closing it stops a blocked read.
    stream: Mutex<Option<TcpStream>>,
}

impl Control {
    fn check(&self) -> Result<(), String> {
        if self.cancel.load(SeqCst) { Err(CANCELLED.into()) } else { Ok(()) }
    }

    pub fn cancel(&self) {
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
pub struct Busy(pub Arc<Control>);

impl Busy {
    pub fn start(control: &Arc<Control>) -> Result<Self, String> {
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

#[derive(Clone, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    /// "scan", "copy" or "delete"
    pub phase: &'static str,
    pub file: String,
    pub done_bytes: u64,
    pub total_bytes: u64,
    pub done_files: usize,
    pub total_files: usize,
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
pub struct Op<'a> {
    pub serial: &'a str,
    pub control: &'a Control,
    /// Half files on this computer.
    pub halves: &'a Halves,
    pub emit: &'a dyn Fn(Progress),
}

impl Op<'_> {
    /// Without `verify`, a file may still be growing while it is copied.
    fn pull(&self, sync: &mut Sync, job: &Job, verify: bool, on: &mut dyn FnMut(u64) -> Result<(), String>) -> Result<(), String> {
        let mut file = Incoming::create(Path::new(&job.target), self.halves)?;
        sync.recv(&job.item.src, &mut |bytes| {
            file.write(bytes)?;
            on(bytes.len() as u64)
        })?;
        file.finish(verify.then_some(job.item.size), job.item.mtime, job.replaces, verify).map(drop)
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
    fn run_jobs(&self, dir: Direction, jobs: &[Job], verify: bool, errors: &mut Vec<String>) -> Result<usize, String> {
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
                Direction::ToPc => self.pull(&mut conn, job, verify, &mut on),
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

    pub fn transfer(&self, dir: Direction, sources: &[String], dest: &str, policy: OnConflict) -> Result<Outcome, String> {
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
            return Ok(Outcome::Conflicts {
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
        Ok(Outcome::Done { copied, skipped: plan.skipped, errors })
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

    pub fn delete(&self, paths: &[String], backup_dir: Option<&Path>) -> Result<(), String> {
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
