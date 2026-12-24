//! Devices category (Linux and Windows): stays connected to paired phones
//! that run the MWT Tools Android app. The work is done by the `mwt-link`
//! library; this file connects it to the desktop app and its tray icon.

use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use mwt_link::{ASK_ABOVE, Config, EndpointId, Entry, Event, Host, Kind, Link, OnConflict, Options, Outcome, PORT, Peer, Place, Relay, RelayState, Route, Settings};
use serde::Serialize;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, WebviewWindowBuilder};
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_notification::NotificationExt;

use super::{cable, phone};
use crate::updates;

/// Started at login with this argument, the app only shows its tray icon.
pub const HIDDEN: &str = "--hidden";
const PREVIEW_LIMIT: u64 = 40 * 1024 * 1024;

#[derive(Default)]
pub struct DevicesState {
    link: tokio::sync::Mutex<Option<Link>>,
    /// Files that arrived since the last notification.
    arrived: Mutex<Vec<String>>,
}

struct Desktop(AppHandle);

impl Host for Desktop {
    fn event(&self, event: Event) {
        match &event {
            Event::Received { from, name, .. } => notify_soon(&self.0, from.clone(), name.clone()),
            Event::Paired { .. } => {
                // Being always reachable is the point of pairing. It can be
                // turned off again in the settings.
                let _ = set_autostart(&self.0, true);
                show_tray(&self.0);
            }
            _ => {}
        }
        let _ = self.0.emit("devices-event", event);
    }

    /// The phone knows better when its hotspot costs money.
    fn metered(&self) -> bool {
        false
    }

    fn places(&self) -> Vec<Place> {
        phone::find_local_places(&self.0).into_iter().map(|p| Place { name: p.name, path: p.path }).collect()
    }

    /// The user wants to reach the whole computer. The phone has to show a
    /// fingerprint first, which `mwt-link` checks.
    fn visible(&self, _: &Path) -> bool {
        true
    }

    fn neighbours(&self) -> Vec<IpAddr> {
        phone::wifi::gateways().into_iter().map(IpAddr::from).collect()
    }
}

/// One notification for files that arrive together.
fn notify_soon(app: &AppHandle, from: String, name: String) {
    let state = app.state::<DevicesState>();
    let mut arrived = state.arrived.lock().unwrap();
    arrived.push(name);
    if arrived.len() > 1 {
        return;
    }
    drop(arrived);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut seen = 0;
        loop {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let count = app.state::<DevicesState>().arrived.lock().unwrap().len();
            if count == seen {
                break;
            }
            seen = count;
        }
        let names = std::mem::take(&mut *app.state::<DevicesState>().arrived.lock().unwrap());
        let body = match names.as_slice() {
            [one] => one.clone(),
            [first, ..] => format!("{first} ve {} dosya daha", names.len() - 1),
            [] => return,
        };
        let _ = app.notification().builder().title(format!("{from} dosya gönderdi")).body(body).show();
    });
}

// ------------------------------------------------------- always running

fn data_dir(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(app.path().app_local_data_dir().map_err(|e| e.to_string())?.join("devices"))
}

fn inbox(app: &AppHandle) -> Result<PathBuf, String> {
    let base = app.path().download_dir().or_else(|_| app.path().home_dir()).map_err(|e| e.to_string())?;
    Ok(base.join("MWT Tools"))
}

fn computer_name() -> String {
    let name = if cfg!(windows) {
        std::env::var("COMPUTERNAME").ok()
    } else {
        std::fs::read_to_string("/etc/hostname").ok()
    };
    name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).unwrap_or("Bilgisayar".into())
}

fn secret_key(path: &Path) -> Result<[u8; 32], String> {
    match std::fs::read(path) {
        Ok(bytes) => bytes.try_into().map_err(|_| "Cihaz anahtarı bozuk.".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let key = mwt_link::new_secret_key();
            mwt_link::write_private(path, &key)?;
            Ok(key)
        }
        Err(e) => Err(format!("Cihaz anahtarı okunamadı: {e}")),
    }
}

/// The running connection service, started when it is first needed.
pub async fn link(app: &AppHandle) -> Result<Link, String> {
    let state = app.state::<DevicesState>();
    let mut link = state.link.lock().await;
    if let Some(link) = &*link {
        return Ok(link.clone());
    }
    let dir = data_dir(app)?;
    let config = Config {
        settings: Settings { name: computer_name(), inbox: inbox(app)?, ask_above: ASK_ABOVE },
        kind: Kind::Pc,
        secret_key: secret_key(&dir.join("key"))?,
        store: dir.join("peers.json"),
        port: PORT,
    };
    let started = Link::start(config, Desktop(app.clone())).await?;
    tauri::async_runtime::spawn(cable::watch(started.clone()));
    Ok(link.insert(started).clone())
}

/// Someone without paired devices gets no background service at all.
pub fn has_peers(app: &AppHandle) -> bool {
    #[derive(serde::Deserialize)]
    struct Saved {
        peers: Vec<serde_json::Value>,
    }
    data_dir(app)
        .ok()
        .and_then(|d| std::fs::read(d.join("peers.json")).ok())
        .and_then(|b| serde_json::from_slice::<Saved>(&b).ok())
        .is_some_and(|s| !s.peers.is_empty())
}

pub fn show_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
        return;
    }
    // On Windows, creating a window inside an event handler (tray, second
    // start) would block forever, so it is done from another thread.
    let app = app.clone();
    std::thread::spawn(move || create_window(&app, true));
}

fn create_window(app: &AppHandle, visible: bool) {
    let config = app.config().app.windows[0].clone();
    if let Err(e) = WebviewWindowBuilder::from_config(app, &config).and_then(|b| b.visible(visible).build()) {
        eprintln!("window: {e}");
    }
}

/// Creating a tray icon without this library would crash the app.
#[cfg(target_os = "linux")]
fn tray_available() -> bool {
    ["libayatana-appindicator3.so.1", "libappindicator3.so.1", "libayatana-appindicator3.so", "libappindicator3.so"]
        .iter()
        .any(|name| unsafe { libloading::Library::new(name) }.is_ok())
}

#[cfg(windows)]
fn tray_available() -> bool {
    true
}

fn show_tray(app: &AppHandle) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if handle.tray_by_id("main").is_some() || !tray_available() {
            return;
        }
        let build = || -> tauri::Result<()> {
            let open = MenuItem::with_id(&handle, "open", "MWT Tools'u aç", true, None::<&str>)?;
            let quit = MenuItem::with_id(&handle, "quit", "Çık (telefon bağlantısı kesilir)", true, None::<&str>)?;
            let mut tray = TrayIconBuilder::with_id("main")
                .tooltip("MWT Tools")
                .menu(&Menu::with_items(&handle, &[&open, &quit])?)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id().as_ref() {
                    "open" => show_window(app),
                    "quit" => app.exit(0),
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                        show_window(tray.app_handle());
                    }
                });
            if let Some(icon) = handle.default_window_icon() {
                tray = tray.icon(icon.clone());
            }
            tray.build(&handle).map(drop)
        };
        if let Err(e) = build() {
            eprintln!("tray: {e}");
        }
    });
}

pub fn setup(app: &AppHandle) {
    let paired = has_peers(app);
    if paired {
        show_tray(app);
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            if let Err(e) = link(&app).await {
                eprintln!("devices: {e}");
            }
        });
    }
    let hidden = std::env::args().any(|a| a == HIDDEN);
    if hidden && !paired {
        // Left over from a pairing that is gone.
        let _ = set_autostart(app, false);
        app.exit(0);
    } else if !hidden || updates::on_trial() {
        // A new version has to load its first page, also when nobody looks.
        create_window(app, !hidden);
    }
}

/// With paired devices, closing the window only hides it.
pub fn on_window_event(window: &tauri::Window, event: &tauri::WindowEvent) {
    if let tauri::WindowEvent::CloseRequested { api, .. } = event
        && has_peers(window.app_handle())
    {
        api.prevent_close();
        let _ = window.hide();
    }
}

fn set_autostart(app: &AppHandle, on: bool) -> Result<(), String> {
    // A development build must not register itself.
    if cfg!(debug_assertions) {
        return Ok(());
    }
    let launcher = app.autolaunch();
    if launcher.is_enabled().unwrap_or(false) == on {
        return Ok(());
    }
    if on { launcher.enable() } else { launcher.disable() }.map_err(|e| format!("Açılışta başlatma ayarlanamadı: {e}"))
}

// ------------------------------------------------------------- commands

#[derive(Serialize)]
pub struct Device {
    id: String,
    name: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    devices: Vec<Device>,
    relay: Option<RelayState>,
    autostart: bool,
    inbox: String,
}

fn parse(id: &str) -> Result<EndpointId, String> {
    id.parse().map_err(|_| "Bu cihaz tanınmıyor.".into())
}

#[tauri::command]
pub async fn devices_status(app: AppHandle) -> Result<Status, String> {
    let link = link(&app).await?;
    Ok(Status {
        devices: link.peers().into_iter().map(|Peer { id, name, .. }| Device { id: id.to_string(), name }).collect(),
        relay: link.relay_state(),
        autostart: app.autolaunch().is_enabled().unwrap_or(false),
        inbox: mwt_link::slashed(&inbox(&app)?).unwrap_or_default(),
    })
}

/// A new pairing code as an SVG picture.
#[tauri::command]
pub async fn devices_invite(app: AppHandle) -> Result<String, String> {
    let text = link(&app).await?.invite()?;
    let code = qrcode::QrCode::with_error_correction_level(text, qrcode::EcLevel::M).map_err(|e| e.to_string())?;
    Ok(code.render::<qrcode::render::svg::Color>().min_dimensions(400, 400).build())
}

#[tauri::command]
pub async fn devices_cancel_invite(app: AppHandle) -> Result<(), String> {
    link(&app).await?.cancel_invite();
    Ok(())
}

#[tauri::command]
pub async fn devices_unpair(app: AppHandle, id: String) -> Result<(), String> {
    let link = link(&app).await?;
    link.unpair(parse(&id)?).await?;
    if link.peers().is_empty() {
        let _ = set_autostart(&app, false);
        app.remove_tray_by_id("main");
    }
    Ok(())
}

#[tauri::command]
pub async fn devices_ping(app: AppHandle, id: String) -> Result<Route, String> {
    link(&app).await?.ping(parse(&id)?).await
}

#[tauri::command]
pub async fn devices_places(app: AppHandle, id: String) -> Result<Vec<Place>, String> {
    link(&app).await?.places(parse(&id)?).await
}

#[tauri::command]
pub async fn devices_list(app: AppHandle, id: String, path: String) -> Result<Vec<Entry>, String> {
    link(&app).await?.list(parse(&id)?, &path).await
}

#[tauri::command]
pub async fn devices_photo(app: AppHandle, id: String, path: String) -> Result<tauri::ipc::Response, String> {
    let bytes = link(&app).await?.read(parse(&id)?, &path, PREVIEW_LIMIT).await?;
    Ok(tauri::ipc::Response::new(bytes))
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn devices_send(
    app: AppHandle,
    id: String,
    job: u64,
    paths: Vec<String>,
    into: String,
    on_conflict: OnConflict,
    allow_mobile: bool,
) -> Result<Outcome, String> {
    let link = link(&app).await?;
    let (sources, errors) =
        tauri::async_runtime::spawn_blocking(move || mwt_link::expand(&paths)).await.map_err(|e| e.to_string())?;
    link.send(parse(&id)?, job, sources, errors, Some(into), Options { on_conflict, allow_mobile }).await
}

#[tauri::command]
pub async fn devices_fetch(
    app: AppHandle,
    id: String,
    job: u64,
    items: Vec<Entry>,
    dest: String,
    on_conflict: OnConflict,
    allow_mobile: bool,
) -> Result<Outcome, String> {
    link(&app).await?.fetch(parse(&id)?, job, items, Path::new(&dest), Options { on_conflict, allow_mobile }).await
}

/// `backup` is a folder that does not exist yet.
#[tauri::command]
pub async fn devices_delete(
    app: AppHandle,
    id: String,
    job: u64,
    items: Vec<Entry>,
    backup: Option<String>,
    allow_mobile: bool,
) -> Result<Outcome, String> {
    link(&app).await?.delete(parse(&id)?, job, items, backup.as_deref().map(Path::new), allow_mobile).await
}

#[tauri::command]
pub async fn devices_rename(app: AppHandle, id: String, path: String, name: String) -> Result<(), String> {
    link(&app).await?.rename(parse(&id)?, &path, &name).await
}

#[tauri::command]
pub async fn devices_mkdir(app: AppHandle, id: String, parent: String, name: String) -> Result<(), String> {
    link(&app).await?.make_dir(parse(&id)?, &parent, &name).await
}

#[tauri::command]
pub async fn devices_cancel(app: AppHandle, job: u64) -> Result<(), String> {
    link(&app).await?.cancel(job);
    Ok(())
}

#[tauri::command]
pub async fn devices_set_relay(app: AppHandle, url: String, token: String) -> Result<(), String> {
    let (url, token) = (url.trim(), token.trim());
    let relay = match url {
        "" => None,
        _ => Some(Relay {
            url: if url.contains("://") { url.into() } else { format!("https://{url}") },
            token: (!token.is_empty()).then(|| token.into()),
        }),
    };
    link(&app).await?.set_relay(relay).await
}

#[tauri::command]
pub fn devices_set_autostart(app: AppHandle, on: bool) -> Result<(), String> {
    set_autostart(&app, on)
}

#[tauri::command]
pub fn devices_open_inbox(app: AppHandle) -> Result<(), String> {
    let dir = inbox(&app)?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("Klasör açılamadı: {e}"))?;
    let program = if cfg!(windows) { "explorer" } else { "xdg-open" };
    std::process::Command::new(program).arg(dir).spawn().map(drop).map_err(|e| format!("Klasör açılamadı: {e}"))
}
