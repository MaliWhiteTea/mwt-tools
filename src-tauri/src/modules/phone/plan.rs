//! Decides what a copy has to do, before anything is changed.

use std::collections::HashSet;
use std::fs;
use std::path::Path;

use mwt_link::OnConflict;
use mwt_link::files::{self, From};

use super::storage::{Kind, S_IFDIR, S_IFMT, S_IFREG, STAT, parse_stats, quoted, split_parent};
use crate::adb;

/// A file or folder to copy. `rel` is its path below the chosen folder. `src`
/// is missing for folders of this computer.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Item {
    pub src: String,
    pub rel: String,
    pub is_dir: bool,
    pub size: u64,
    pub mtime: i64,
}

/// Everything below `sources` on the phone, folders before their contents.
pub fn expand_phone(serial: &str, sources: &[String]) -> Result<(Vec<Item>, Vec<String>), String> {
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
                    s.path[parent..].split('/').map(files::safe_name).collect::<Vec<_>>().join("/")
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

pub fn expand_local(sources: &[String]) -> (Vec<Item>, Vec<String>) {
    let (found, mut errors) = files::expand(sources);
    let mut items = Vec::new();
    for s in found {
        let (src, is_dir) = match s.from {
            From::Path(path) => match path.into_os_string().into_string() {
                Ok(src) => (src, false),
                Err(path) => {
                    errors.push(format!("Okunamadı: {}", path.display()));
                    continue;
                }
            },
            _ => (String::new(), true),
        };
        items.push(Item { src, rel: s.name, is_dir, size: s.size.unwrap_or(0), mtime: s.mtime });
    }
    (items, errors)
}

pub fn kinds_local(paths: &[String]) -> Result<Vec<Kind>, String> {
    Ok(paths
        .iter()
        .map(|p| match fs::symlink_metadata(p) {
            Err(_) => Kind::Missing,
            Ok(_) if Path::new(p).is_dir() => Kind::Dir,
            Ok(_) => Kind::File,
        })
        .collect())
}

/// "/a/foto.jpg" -> "/a/foto (2).jpg"
pub fn numbered(path: &str, n: u32) -> String {
    let (dir, name) = split_parent(path);
    format!("{dir}/{}", files::numbered(name, n))
}

pub struct Job {
    pub item: Item,
    pub target: String,
    pub replaces: bool,
}

#[derive(Default)]
pub struct Plan {
    /// Folders to create, parents first.
    pub dirs: Vec<String>,
    pub jobs: Vec<Job>,
    pub conflicts: Vec<String>,
    pub skipped: usize,
    pub errors: Vec<String>,
}

pub fn make_plan(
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

    let mut n = 2;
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
