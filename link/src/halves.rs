//! Remembers which files are only half written. Normally they are removed as
//! soon as a copy fails, but a program that is killed cannot do that, so it
//! happens the next time it starts.

use std::collections::BTreeSet;
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

/// Paths can contain line breaks, but never this.
const END: char = '\0';

#[derive(Clone)]
pub struct Halves(Arc<State>);

struct State {
    list: PathBuf,
    open: Mutex<BTreeSet<PathBuf>>,
}

/// A new name for a hidden file.
pub fn temp_name() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    format!(".mwt-{}-{}.part", std::process::id(), COUNTER.fetch_add(1, Relaxed))
}

/// Whatever the list says, nothing but our own files gets deleted.
fn is_ours(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    name.starts_with(".mwt-") && name.ends_with(".part") && fs::symlink_metadata(path).is_ok_and(|m| m.is_file())
}

impl Halves {
    /// Removes what the last run left behind. `list` is a file that only one
    /// running program may use.
    pub fn open(list: PathBuf) -> Self {
        if let Some(dir) = list.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let left = fs::read_to_string(&list).unwrap_or_default();
        let stuck = left
            .split_terminator(END)
            .map(PathBuf::from)
            .filter(|p| is_ours(p) && fs::remove_file(p).is_err_and(|e| e.kind() != ErrorKind::NotFound))
            .collect();
        let halves = Halves(Arc::new(State { list, open: Mutex::new(stuck) }));
        halves.save(&halves.0.open.lock().unwrap());
        halves
    }

    fn save(&self, open: &BTreeSet<PathBuf>) {
        let text: String = open.iter().filter_map(|p| Some(format!("{}{END}", p.to_str()?))).collect();
        let _ = fs::write(&self.0.list, text);
    }

    /// Call this before creating the file.
    pub(crate) fn add(&self, path: &Path) {
        let mut open = self.0.open.lock().unwrap();
        if let Some(text) = path.to_str()
            && open.insert(path.to_path_buf())
        {
            // Not being able to remember it is no reason to refuse a copy.
            let _ = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.0.list)
                .and_then(|mut f| f.write_all(format!("{text}{END}").as_bytes()));
        }
    }

    /// Call this once the file is gone or has its real name.
    pub(crate) fn remove(&self, path: &Path) {
        let mut open = self.0.open.lock().unwrap();
        if open.remove(path) {
            self.save(&open);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::Incoming;

    #[test]
    fn a_killed_program_cleans_up_when_it_starts_again() {
        let (data, dest) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let list = data.path().join("new/half-files");
        let names = || {
            let mut all: Vec<_> = fs::read_dir(dest.path()).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
            all.sort();
            all
        };

        let halves = Halves::open(list.clone());
        let half = |name: &str| {
            let mut file = Incoming::create(&dest.path().join(name), &halves).unwrap();
            file.write(b"half").unwrap();
            file
        };
        half("done.txt").finish(None, 0, false, false).unwrap();
        drop(half("failed.txt"));
        assert_eq!(names(), ["done.txt"]);
        assert_eq!(fs::read_to_string(&list).unwrap(), "");

        // Killed: nothing gets to clean up.
        std::mem::forget(half("a.txt"));
        std::mem::forget(half("b.txt"));
        assert_eq!(names().len(), 3);
        // Even a damaged list must not lead to other files.
        let mine = dest.path().join("done.txt");
        fs::write(&list, format!("{}{}{END}/{END}half", fs::read_to_string(&list).unwrap(), mine.display())).unwrap();
        Halves::open(list.clone());
        assert_eq!(names(), ["done.txt"]);
        assert_eq!(fs::read_to_string(&list).unwrap(), "");
    }
}
