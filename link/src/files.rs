//! Listing, reading and safely storing files. Nothing here ever overwrites
//! or deletes a file of the user.

use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, UNIX_EPOCH};

use crate::proto::Entry;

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
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ["COM", "LPT"].iter().any(|p| stem.strip_prefix(p).is_some_and(|n| n.len() == 1 && n != "0" && n.parse::<u8>().is_ok()));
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

/// `path` itself if it is free, else "name (2)", "name (3)"…
fn candidates(path: &Path) -> impl Iterator<Item = PathBuf> + '_ {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("dosya");
    let (stem, ext) = split_ext(name);
    std::iter::once(path.to_path_buf()).chain((2..10_000).map(move |n| path.with_file_name(format!("{stem} ({n}){ext}"))))
}

pub fn free_folder(path: &Path) -> Result<PathBuf, String> {
    for p in candidates(path) {
        match fs::create_dir(&p) {
            Ok(()) => return Ok(p),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("Klasör oluşturulamadı: {e}")),
        }
    }
    Err("Klasör oluşturulamadı.".into())
}

/// A file being received. It gets its real name only once it is complete;
/// otherwise dropping it removes the half file.
pub struct Incoming {
    file: Option<File>,
    temp: PathBuf,
    target: PathBuf,
    written: u64,
}

impl Incoming {
    pub fn create(target: &Path) -> Result<Self, String> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let parent = target.parent().ok_or("Geçersiz hedef.")?;
        fs::create_dir_all(parent).map_err(|e| format!("Klasör oluşturulamadı: {e}"))?;
        let n = COUNTER.fetch_add(1, Relaxed);
        let temp = parent.join(format!(".mwt-link-{}-{n}.part", std::process::id()));
        let file = OpenOptions::new().write(true).create_new(true).open(&temp).map_err(write_error)?;
        Ok(Incoming { file: Some(file), temp, target: target.to_path_buf(), written: 0 })
    }

    pub fn write(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.written += bytes.len() as u64;
        self.file.as_mut().unwrap().write_all(bytes).map_err(write_error)
    }

    /// Returns where the file ended up.
    pub fn finish(mut self, size: Option<u64>, mtime: i64) -> Result<PathBuf, String> {
        if size.is_some_and(|s| s != self.written) {
            return Err("Dosya eksik geldi.".into());
        }
        let file = self.file.take().unwrap();
        if let Ok(secs) = u64::try_from(mtime)
            && secs > 0
        {
            let _ = file.set_modified(UNIX_EPOCH + Duration::from_secs(secs));
        }
        file.sync_all().map_err(write_error)?;
        drop(file);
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
        let _ = fs::remove_file(&self.temp);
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
