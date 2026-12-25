//! Listing, storing, renaming and deleting files. An existing file is only
//! replaced or deleted when the user asked for exactly that.

use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

use crate::halves::{Halves, temp_name};
use crate::proto::{Amount, Entry, Found};

/// Paths are written with "/" on every system.
pub fn slashed(path: &Path) -> Option<String> {
    let path = path.to_str()?;
    Some(if cfg!(windows) { path.replace('\\', "/") } else { path.to_string() })
}

pub fn mtime_of(meta: &fs::Metadata) -> i64 {
    meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64)
}

#[cfg(windows)]
fn is_hidden(name: &str, meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    name.starts_with('.') || meta.file_attributes() & 0x2 != 0
}

#[cfg(not(windows))]
fn is_hidden(name: &str, _: &fs::Metadata) -> bool {
    name.starts_with('.')
}

pub fn list(path: &Path) -> Result<Vec<Entry>, String> {
    let dir = fs::read_dir(path).map_err(|e| match e.kind() {
        ErrorKind::PermissionDenied => "Bu klasörü açma izni yok.".to_string(),
        ErrorKind::NotFound => "Bu klasör artık yok.".to_string(),
        _ => format!("Klasör açılamadı: {e}"),
    })?;
    Ok(dir
        .flatten()
        .filter_map(|e| {
            let own = e.metadata().ok()?;
            let is_link = own.is_symlink();
            let meta = if is_link { fs::metadata(e.path()).ok()? } else { own.clone() };
            // Reading a pipe or a device could hang forever.
            if !meta.is_dir() && !meta.is_file() {
                return None;
            }
            let name = e.file_name().into_string().ok()?;
            Some(Entry {
                hidden: is_hidden(&name, &own),
                path: slashed(&e.path())?,
                name,
                is_dir: meta.is_dir(),
                is_link,
                size: if meta.is_dir() { 0 } else { meta.len() },
                mtime: mtime_of(&meta),
            })
        })
        .collect())
}

/// Compares names the way people search: "ISTANBUL", "İstanbul" and
/// "ıstanbul" are the same.
fn folded(text: &str) -> String {
    text.to_lowercase().chars().filter(|c| *c != '\u{307}').map(|c| if c == 'ı' { 'i' } else { c }).collect()
}

const FOUND_LIMIT: usize = 500;
const SEARCH_TIME: Duration = Duration::from_secs(20);

/// Nearest matches first. `stop` is asked often, for when nobody waits
/// for the answer any more.
pub fn search(base: &Path, text: &str, hidden: bool, stop: &dyn Fn() -> bool) -> Result<Found, String> {
    let wanted = folded(text.trim());
    if wanted.is_empty() {
        return Err("Aranacak bir ad yaz.".into());
    }
    let until = Instant::now() + SEARCH_TIME;
    let mut entries = Vec::new();
    let mut open = VecDeque::from([base.to_path_buf()]);
    // The first folder has to be readable, others are skipped if they are not.
    list(base)?;
    while let Some(dir) = open.pop_front() {
        if stop() || Instant::now() > until {
            return Ok(Found { entries, complete: false });
        }
        // These are not real files, and there are endless amounts of them.
        if cfg!(target_os = "linux") && ["/proc", "/sys", "/dev", "/run/user"].iter().any(|p| dir == Path::new(p)) {
            continue;
        }
        for e in list(&dir).unwrap_or_default() {
            if e.hidden && !hidden {
                continue;
            }
            if e.is_dir && !e.is_link {
                open.push_back(PathBuf::from(&e.path));
            }
            if folded(&e.name).contains(&wanted) {
                entries.push(e);
                if entries.len() == FOUND_LIMIT {
                    return Ok(Found { entries, complete: false });
                }
            }
        }
    }
    Ok(Found { entries, complete: true })
}

/// A name that every system accepts. Never returns "", "." or "..".
pub fn safe_name(name: &str) -> String {
    let mut out: String =
        name.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c }).collect();
    // Most file systems stop at 255 bytes; keep room for " (2)" and the ending.
    if out.len() > 200 {
        let (stem, ext) = split_ext(&out);
        let ext = if ext.len() <= 20 { ext } else { "" };
        let mut cut = 200 - ext.len();
        while !stem.is_char_boundary(cut.min(stem.len())) {
            cut -= 1;
        }
        out = format!("{}{ext}", &stem[..cut.min(stem.len())]);
    }
    if out.is_empty() || out.ends_with(['.', ' ']) {
        out.pop();
        out.push('_');
    }
    let stem = out.split('.').next().unwrap_or("").trim_end().to_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || ["COM", "LPT"].iter().any(|p| {
            let mut number = stem.strip_prefix(p).unwrap_or("").chars();
            matches!((number.next(), number.next()), (Some('1'..='9' | '¹' | '²' | '³'), None))
        });
    if device {
        out.insert(0, '_');
    }
    out
}

fn split_ext(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(i) if i > 0 => name.split_at(i),
        _ => (name, ""),
    }
}

/// "a/b.jpg" below `base`, with every part made safe.
pub fn below(base: &Path, name: &str) -> PathBuf {
    name.split('/').filter(|p| !p.is_empty()).fold(base.to_path_buf(), |at, part| at.join(safe_name(part)))
}

/// "foto.jpg" -> "foto (2).jpg"
pub fn numbered(name: &str, n: u32) -> String {
    let (stem, ext) = split_ext(name);
    format!("{stem} ({n}){ext}")
}

/// `path` itself if it is free, else "name (2)", "name (3)"…
fn candidates(path: &Path) -> impl Iterator<Item = PathBuf> + '_ {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("dosya");
    std::iter::once(path.to_path_buf()).chain((2..10_000).map(move |n| path.with_file_name(numbered(name, n))))
}

/// Names that a file already has, as this system sees it (phones ignore case).
pub fn existing(base: &Path, names: Vec<String>) -> Vec<String> {
    names.into_iter().filter(|n| fs::symlink_metadata(below(base, n)).is_ok_and(|m| !m.is_dir())).collect()
}

pub fn check_name(name: &str) -> Result<(), String> {
    if name.trim().is_empty() || matches!(name, "." | "..") || name.contains(['/', '\\', '\0', '\n']) {
        return Err("Geçersiz ad.".into());
    }
    Ok(())
}

const TAKEN: &str = "Bu adda bir dosya veya klasör zaten var.";

pub fn make_dir(parent: &Path, name: &str) -> Result<PathBuf, String> {
    check_name(name)?;
    let path = parent.join(name);
    fs::create_dir(&path).map_err(|e| match e.kind() {
        ErrorKind::AlreadyExists => TAKEN.into(),
        _ => format!("Klasör oluşturulamadı: {e}"),
    })?;
    Ok(path)
}

pub fn rename(path: &Path, name: &str) -> Result<PathBuf, String> {
    check_name(name)?;
    let target = path.with_file_name(name);
    let failed = |e: std::io::Error| format!("Yeniden adlandırılamadı: {e}");
    let old = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if old == name {
        return Ok(target);
    }
    // For the phone "a.jpg" and "A.jpg" are the same file, so a change of
    // case looks like a name clash and goes through a temporary name.
    if old.to_lowercase() == name.to_lowercase() {
        let temp = path.with_file_name(format!(".mwt-link-{}.tmp", std::process::id()));
        if fs::symlink_metadata(&temp).is_ok() {
            return Err(TAKEN.into());
        }
        fs::rename(path, &temp).map_err(failed)?;
        let free = fs::symlink_metadata(&target).is_err();
        if let Err(e) = if free { fs::rename(&temp, &target).map_err(failed) } else { Err(TAKEN.into()) } {
            fs::rename(&temp, path).map_err(failed)?;
            return Err(e);
        }
        return Ok(target);
    }
    if fs::symlink_metadata(&target).is_ok() {
        return Err(TAKEN.into());
    }
    fs::rename(path, &target).map_err(failed)?;
    Ok(target)
}

/// Counts everything, also what `list` leaves out.
fn amount(path: &Path, total: &mut Amount) -> std::io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    total.items += 1;
    if meta.is_dir() {
        for e in fs::read_dir(path)? {
            amount(&e?.path(), total)?;
        }
    } else {
        total.bytes += meta.len();
    }
    Ok(())
}

pub fn delete(paths: &[PathBuf], expect: Option<Amount>) -> Result<(), String> {
    if let Some(expect) = expect {
        let mut found = Amount::default();
        for p in paths {
            amount(p, &mut found).map_err(|e| format!("Dosyalar kontrol edilemedi, hiçbir şey silinmedi: {e}"))?;
        }
        if found != expect {
            return Err("Dosyalar yedekle aynı değil, hiçbir şey silinmedi.".into());
        }
    }
    let mut left = 0;
    for p in paths {
        let is_dir = fs::symlink_metadata(p).is_ok_and(|m| m.is_dir());
        let gone = if is_dir { fs::remove_dir_all(p) } else { fs::remove_file(p) };
        if gone.is_err() && fs::symlink_metadata(p).is_ok() {
            left += 1;
        }
    }
    if left > 0 { Err(format!("{left} öğe silinemedi.")) } else { Ok(()) }
}

/// A file being received. It gets its real name only once it is complete;
/// otherwise dropping it removes the half file.
pub struct Incoming {
    file: Option<File>,
    temp: PathBuf,
    target: PathBuf,
    written: u64,
    halves: Halves,
}

impl Incoming {
    pub fn create(target: &Path, halves: &Halves) -> Result<Self, String> {
        let parent = target.parent().ok_or("Geçersiz hedef.")?;
        fs::create_dir_all(parent).map_err(|e| format!("Klasör oluşturulamadı: {e}"))?;
        let temp = parent.join(temp_name());
        halves.add(&temp);
        let file = OpenOptions::new().write(true).create_new(true).open(&temp).map_err(|e| {
            halves.remove(&temp);
            write_error(e)
        })?;
        Ok(Incoming { file: Some(file), temp, target: target.to_path_buf(), written: 0, halves: halves.clone() })
    }

    pub fn write(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.written += bytes.len() as u64;
        self.file.as_mut().unwrap().write_all(bytes).map_err(write_error)
    }

    pub fn written(&self) -> u64 {
        self.written
    }

    /// Returns where the file ended up. With `flush`, it is certain to be on
    /// the disk by then, which takes longer.
    pub fn finish(mut self, size: Option<u64>, mtime: i64, replace: bool, flush: bool) -> Result<PathBuf, String> {
        if size.is_some_and(|s| s != self.written) {
            return Err("Dosya eksik geldi.".into());
        }
        let file = self.file.take().unwrap();
        if let Ok(secs) = u64::try_from(mtime)
            && secs > 0
        {
            let _ = file.set_modified(UNIX_EPOCH + Duration::from_secs(secs));
        }
        if flush {
            file.sync_all().map_err(write_error)?;
        }
        drop(file);
        if replace {
            if self.target.is_dir() {
                return Err("Aynı adda bir klasör var.".into());
            }
            fs::rename(&self.temp, &self.target).map_err(write_error)?;
            return Ok(self.target.clone());
        }
        for path in candidates(&self.target) {
            // Claim the name first, so that no existing file can be replaced.
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(_) => {
                    return fs::rename(&self.temp, &path).map(|()| path.clone()).map_err(|e| {
                        let _ = fs::remove_file(&path);
                        write_error(e)
                    });
                }
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
                Err(e) => return Err(write_error(e)),
            }
        }
        Err("Bu adda çok fazla dosya var.".into())
    }
}

impl Drop for Incoming {
    fn drop(&mut self) {
        drop(self.file.take());
        let gone = fs::remove_file(&self.temp);
        if gone.is_ok() || gone.is_err_and(|e| e.kind() == ErrorKind::NotFound) {
            self.halves.remove(&self.temp);
        }
    }
}

fn write_error(e: std::io::Error) -> String {
    if e.kind() == ErrorKind::StorageFull { "Yer kalmadı.".into() } else { format!("Dosya yazılamadı: {e}") }
}

/// A file or folder on this device that is about to be sent.
pub struct Source {
    pub name: String,
    pub mtime: i64,
    /// Unknown for some files that other Android apps share.
    pub size: Option<u64>,
    pub from: From,
}

pub enum From {
    Folder,
    Path(PathBuf),
    /// Already open, for files shared by other Android apps.
    Open(File),
}

/// Everything below `paths`, folders before their contents.
pub fn expand(paths: &[String]) -> (Vec<Source>, Vec<String>) {
    fn walk(path: &Path, name: String, top: bool, out: &mut Vec<Source>, errors: &mut Vec<String>) {
        let meta = match fs::metadata(path) {
            Ok(m) if m.is_dir() || m.is_file() => m,
            _ => return errors.push(format!("Okunamadı: {}", path.display())),
        };
        // Linked folders can point back to their parent and never end.
        if meta.is_dir() && !top && path.is_symlink() {
            return errors.push(format!("Atlandı (klasör bağlantısı): {}", path.display()));
        }
        let from = if meta.is_dir() { From::Folder } else { From::Path(path.to_path_buf()) };
        out.push(Source { name: name.clone(), mtime: mtime_of(&meta), size: (!meta.is_dir()).then(|| meta.len()), from });
        if meta.is_dir() {
            match fs::read_dir(path) {
                Ok(dir) => {
                    for e in dir.flatten() {
                        walk(&e.path(), format!("{name}/{}", e.file_name().to_string_lossy()), false, out, errors);
                    }
                }
                Err(e) => errors.push(format!("Okunamadı: {}: {e}", path.display())),
            }
        }
    }
    let (mut out, mut errors) = (Vec::new(), Vec::new());
    for p in paths {
        let path = Path::new(p);
        let name = path.file_name().map_or("dosya".into(), |n| n.to_string_lossy().into_owned());
        walk(path, name, true, &mut out, &mut errors);
    }
    (out, errors)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_made_safe_for_every_system() {
        for (theirs, ours) in [
            ("foto.jpg", "foto.jpg"),
            ("şöyle böyle.txt", "şöyle böyle.txt"),
            ("12:30?.jpg", "12_30_.jpg"),
            (r"..\..\x", ".._.._x"),
            ("son.", "son_"),
            ("..", "._"),
            ("", "_"),
            ("nul.txt", "_nul.txt"),
            ("CONIN$", "_CONIN$"),
            ("COM1", "_COM1"),
            ("com².txt", "_com².txt"),
            ("COM10", "COM10"),
            ("Contacts", "Contacts"),
        ] {
            assert_eq!(safe_name(theirs), ours);
        }
        assert_eq!(safe_name(&format!("{}.jpg", "ş".repeat(200))).len(), 200);
    }

    #[test]
    fn numbered_names_keep_the_extension() {
        assert_eq!(numbered("foto.jpg", 2), "foto (2).jpg");
        assert_eq!(numbered("foto", 3), "foto (3)");
        assert_eq!(numbered(".gizli", 2), ".gizli (2)");
    }
}
