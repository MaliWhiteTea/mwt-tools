//! Phone category (Linux and Windows): browse an Android phone over adb, copy
//! files both ways, and delete, rename or create folders on the phone.
//!
//! Paths on this computer use "/" everywhere, also on Windows ("C:/Users/x"),
//! where every file API accepts it. What does not depend on adb is shared with
//! the paired devices, in `mwt_link::files`.

mod copy;
mod plan;
mod storage;
#[cfg(test)]
mod tests;
pub mod wifi;

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering::SeqCst;

use mwt_link::files::{self, slashed};
use mwt_link::{Entry, Halves, OnConflict, Outcome, Place};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use copy::{Busy, Control, Direction, Op};
use storage::{list_phone, make_dir, refresh_gallery, rename, storage_parts};

use crate::adb::{self, Device, Sync};

pub const PREVIEW_LIMIT: u64 = 40 * 1024 * 1024;

pub struct PhoneState {
    control: Arc<Control>,
    halves: Halves,
}

impl PhoneState {
    pub fn running(&self) -> bool {
        self.control.busy.load(SeqCst)
    }
}

/// Also removes half files of a run that was killed.
pub fn setup(app: &AppHandle) -> tauri::Result<()> {
    let halves = Halves::open(app.path().app_local_data_dir()?.join("phone").join("half-files"));
    app.manage(PhoneState { control: Default::default(), halves });
    Ok(())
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
    .filter_map(|(name, dir)| Some(Place { name: name.into(), path: slashed(&dir)? }))
    .chain(drives())
    .collect()
}

#[tauri::command]
pub async fn phone_list(serial: String, path: String) -> Result<Vec<Entry>, String> {
    blocking(move || list_phone(&serial, &path)).await
}

#[tauri::command]
pub async fn local_list(path: String) -> Result<Vec<Entry>, String> {
    blocking(move || files::list(Path::new(&path))).await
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
                Sync::open(&serial)?.recv(&path, &mut |part| {
                    bytes.extend_from_slice(part);
                    if bytes.len() as u64 > PREVIEW_LIMIT { Err(too_big()) } else { Ok(()) }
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
) -> Result<Outcome, String> {
    let (busy, halves) = (Busy::start(&state.control)?, state.halves.clone());
    blocking(move || {
        let emit = |p| drop(app.emit("phone-progress", p));
        let op = Op { serial: &serial, control: &busy.0, halves: &halves, emit: &emit };
        let result = op.transfer(direction, &sources, &dest, on_conflict);
        if direction == Direction::ToPhone && !matches!(result, Ok(Outcome::Conflicts { .. })) {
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
    let (busy, halves) = (Busy::start(&state.control)?, state.halves.clone());
    blocking(move || {
        let emit = |p| drop(app.emit("phone-progress", p));
        let op = Op { serial: &serial, control: &busy.0, halves: &halves, emit: &emit };
        let backup_dir = backup_dir.and_then(|d| slashed(Path::new(&d)));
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
    let busy = Busy::start(&state.control)?;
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
    let busy = Busy::start(&state.control)?;
    blocking(move || {
        let _busy = busy;
        make_dir(&serial, &parent, &name)
    })
    .await
}

#[tauri::command]
pub fn phone_cancel(state: State<'_, PhoneState>) {
    state.control.cancel();
}
