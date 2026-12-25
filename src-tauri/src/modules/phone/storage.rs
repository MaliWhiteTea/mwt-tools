//! Files on the phone: checking paths, listing, renaming and creating folders,
//! all with short scripts in the phone's own shell.

use mwt_link::Entry;
use mwt_link::files::check_name;

use crate::adb::{self, quote};

/// Longest script sent to the phone in one go. Windows limits a whole command
/// line to 32767 characters, and quoting makes it longer.
pub const MAX_SCRIPT: usize = if cfg!(windows) { 15_000 } else { 30_000 };

// ---------------------------------------------------------------- paths

/// Split a phone path into its storage root and the part inside it.
/// Only shared storage is allowed: `/sdcard` and SD cards in `/storage/<id>`.
pub fn storage_parts(path: &str) -> Result<(&str, &str), String> {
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
pub fn check_item(path: &str) -> Result<(), String> {
    match storage_parts(path)? {
        (_, "") => Err("Depolamanın kendisi üzerinde bu işlem yapılamaz.".into()),
        _ => Ok(()),
    }
}

pub fn split_parent(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

/// A new hidden name next to `target`.
pub fn temp_name(target: &str) -> String {
    format!("{}/{}", split_parent(target).0, mwt_link::temp_name())
}

/// Join arguments into groups that fit in one phone command.
pub fn chunks(args: impl IntoIterator<Item = String>) -> Vec<String> {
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

pub fn quoted(paths: &[String]) -> Vec<String> {
    chunks(paths.iter().map(|p| quote(p)))
}

// -------------------------------------------------------------- listing

pub struct Stat {
    pub path: String,
    pub mode: u32,
    pub size: u64,
    pub mtime: i64,
}

/// `/` cannot be part of a name, so "/\n" safely ends a record.
pub const STAT: &str = r"-exec stat -c '%f %s %Y %n/' {} +";
pub const STAT_FOLLOW: &str = r"-exec stat -L -c '%f %s %Y %n/' {} +";

pub fn parse_stats(out: &[u8]) -> Result<Vec<Stat>, String> {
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

pub const S_IFMT: u32 = 0o170000;
pub const S_IFDIR: u32 = 0o040000;
pub const S_IFREG: u32 = 0o100000;

pub fn list_phone(serial: &str, path: &str) -> Result<Vec<Entry>, String> {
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
                is_link: false,
                is_dir: s.mode & S_IFMT == S_IFDIR,
                size: s.size,
                mtime: s.mtime,
            }
        })
        .collect())
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Missing,
    File,
    Dir,
}

/// Ask the phone itself, because its storage ignores upper/lower case.
pub fn kinds_phone(serial: &str, paths: &[String]) -> Result<Vec<Kind>, String> {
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

// ------------------------------------------------------------- changing

pub fn rename(serial: &str, path: &str, new_name: &str) -> Result<(), String> {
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

pub fn make_dir(serial: &str, parent: &str, name: &str) -> Result<(), String> {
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
pub fn refresh_gallery(serial: &str, path: &str) {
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
