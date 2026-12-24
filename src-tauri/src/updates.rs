//! Keeps the installed app up to date (Linux and Windows). `mwt-link` finds
//! and checks new versions; this file decides when to use them and replaces
//! the program.
//!
//! A new version has to prove itself: a copy of the old program waits next to
//! it and puts itself back when the new one does not show its first page.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use mwt_link::update::{self, Update};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_notification::NotificationExt;

use crate::modules::{devices, phone::PhoneState, video::ExportState};

/// First argument of the old program while it watches over the new one.
const FINISH: &str = "--finish-update";
/// Tells the old program that it is back because the new one did not start.
const FAILED: &str = "--update-failed";
/// The new program creates this file when it works.
const PROOF: &str = "MWT_UPDATE_PROOF";
const PROVE_WITHIN: Duration = Duration::from_secs(90);

/// tests/update.py builds the app with its own key and has no time to wait.
const TESTING: bool = option_env!("MWT_UPDATE_KEY").is_some();
const TICK: u64 = if TESTING { 2 } else { 60 };
const CHECK_EVERY: u64 = if TESTING { 3 } else { 6 * 60 * 60 };
const RETRY_AFTER: u64 = if TESTING { 3 } else { 30 * 60 };

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
struct Saved {
    auto: bool,
    /// Time of the last check, in seconds since 1970.
    checked: u64,
    /// The user has been told about this version.
    announced: Option<String>,
    /// Installed before. If it is not the running version, then it did not
    /// work or the user went back, so it is not installed by itself again.
    attempted: Option<String>,
    /// What `previous` next to the program is.
    previous: Option<String>,
}

impl Default for Saved {
    fn default() -> Self {
        Saved { auto: true, checked: 0, announced: None, attempted: None, previous: None }
    }
}

#[derive(Default)]
pub struct UpdateState {
    found: Mutex<Option<Update>>,
    ready: Mutex<Option<PathBuf>>,
    /// Bytes so far, while downloading.
    done: Mutex<Option<u64>>,
    metered: Mutex<bool>,
    /// Only one check, download or installation at a time.
    working: tokio::sync::Mutex<()>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    current: String,
    /// Not for development builds and packages of a Linux distribution.
    supported: bool,
    auto: bool,
    checked: u64,
    version: Option<String>,
    size: u64,
    done: Option<u64>,
    ready: bool,
    metered: bool,
    /// This version is known not to work here.
    failed: bool,
    previous: Option<String>,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn current(app: &AppHandle) -> String {
    app.package_info().version.to_string()
}

// -------------------------------------------------------------- places

/// `mwt-tools` -> `mwt-tools.previous`, `mwt-tools.exe` -> `mwt-tools.previous.exe`
fn beside(exe: &Path, what: &str) -> PathBuf {
    match exe.extension() {
        Some(ext) => exe.with_extension(format!("{what}.{}", ext.to_string_lossy())),
        None => exe.with_extension(what),
    }
}

/// The installed program, unless this is another copy of it.
fn installed(app: &AppHandle) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let ours = if cfg!(windows) {
        exe.with_file_name("uninstall.exe").is_file()
    } else {
        // Where scripts/install-linux.sh puts it.
        exe == app.path().data_dir().ok()?.join("mwt-tools").join("mwt-tools")
    };
    ours.then_some(exe)
}

fn dir(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(app.path().app_local_data_dir().map_err(|e| e.to_string())?.join("updates"))
}

fn saved(app: &AppHandle) -> Saved {
    let read = || serde_json::from_slice(&std::fs::read(dir(app).ok()?.join("state.json")).ok()?).ok();
    read().unwrap_or_default()
}

fn save(app: &AppHandle, change: impl FnOnce(&mut Saved)) -> Result<(), String> {
    static WRITING: Mutex<()> = Mutex::new(());
    let _writing = WRITING.lock().unwrap();
    let mut saved = saved(app);
    change(&mut saved);
    mwt_link::write_private(&dir(app)?.join("state.json"), &serde_json::to_vec(&saved).map_err(|e| e.to_string())?)
}

// ----------------------------------------------- finding and downloading

/// Would a download cost mobile data? When in doubt, it would.
#[cfg(target_os = "linux")]
fn system_metered() -> bool {
    // 2 and 4 are "no" and "probably not".
    Command::new("busctl")
        .args(["get-property", "org.freedesktop.NetworkManager", "/org/freedesktop/NetworkManager", "org.freedesktop.NetworkManager", "Metered"])
        .output()
        .map_or(true, |out| !matches!(String::from_utf8_lossy(&out.stdout).trim(), "u 2" | "u 4"))
}

#[cfg(windows)]
fn system_metered() -> bool {
    use windows::Networking::Connectivity::{NetworkCostType, NetworkInformation};
    let cost = || NetworkInformation::GetInternetConnectionProfile()?.GetConnectionCost()?.NetworkCostType();
    // GitHub's Windows machines answer "unknown".
    !cost().is_ok_and(|cost| cost == NetworkCostType::Unrestricted || TESTING && cost == NetworkCostType::Unknown)
}

async fn metered(app: &AppHandle) -> bool {
    let phone = devices::link(app).await.is_ok_and(|link| link.behind_metered_phone());
    let metered = phone || tauri::async_runtime::spawn_blocking(system_metered).await.unwrap_or(true);
    *app.state::<UpdateState>().metered.lock().unwrap() = metered;
    metered
}

async fn check(app: &AppHandle) -> Result<(), String> {
    let state = app.state::<UpdateState>();
    let relay = devices::link(app).await?.relay().ok_or("Güncellemeler ara sunucudan gelir. Önce Cihazlarım › Ayarlar'da ara sunucuyu ayarla.")?;
    let found = update::check(&relay.url, &current(app)).await?;
    let ready = match &found {
        Some(update) => update::downloaded(update, &dir(app)?.join("files")).await,
        None => None,
    };
    *state.found.lock().unwrap() = found;
    *state.ready.lock().unwrap() = ready;
    save(app, |s| s.checked = now())?;
    metered(app).await;
    changed(app);
    Ok(())
}

async fn download(app: &AppHandle) -> Result<(), String> {
    let state = app.state::<UpdateState>();
    let update = state.found.lock().unwrap().clone().ok_or("Yeni sürüm yok.")?;
    let mut shown = Instant::now();
    *state.done.lock().unwrap() = Some(0);
    changed(app);
    let result = update::download(&update, &dir(app)?.join("files"), |done| {
        *state.done.lock().unwrap() = Some(done);
        if shown.elapsed() > Duration::from_millis(200) {
            shown = Instant::now();
            changed(app);
        }
    })
    .await;
    *state.done.lock().unwrap() = None;
    let result = result.map(|path| *state.ready.lock().unwrap() = Some(path));
    changed(app);
    result
}

fn changed(app: &AppHandle) {
    let _ = app.emit("update-event", update_status(app.clone()));
}

/// Nobody is looking, and nothing is running that a restart would break.
async fn idle(app: &AppHandle) -> bool {
    !visible(app) && ready_to_restart(app).await.is_ok()
}

fn visible(app: &AppHandle) -> bool {
    app.get_webview_window("main").is_some_and(|w| w.is_visible().unwrap_or(true))
}

async fn ready_to_restart(app: &AppHandle) -> Result<(), String> {
    let busy = app.state::<ExportState>().running() || app.state::<PhoneState>().running();
    if busy || !devices::link(app).await?.idle() {
        return Err("Bir aktarım ya da kaydetme sürüyor. Bitince yeniden dene.".into());
    }
    Ok(())
}

fn notify(app: &AppHandle, title: String, body: &str) {
    let _ = app.notification().builder().title(title).body(body).show();
}

pub fn setup(app: &AppHandle) {
    if installed(app).is_none() {
        return;
    }
    if std::env::args().any(|a| a == FAILED) {
        let version = saved(app).attempted.unwrap_or_default();
        notify(app, format!("MWT Tools {version} açılmadı"), "Önceki sürüme dönüldü, çalışmaya devam ediyor.");
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut next = 0;
        loop {
            tokio::time::sleep(Duration::from_secs(TICK)).await;
            // Without paired devices the app makes no connections by itself.
            if !devices::has_peers(&app) || !saved(&app).auto {
                continue;
            }
            let state = app.state::<UpdateState>();
            let Ok(_working) = state.working.try_lock() else { continue };
            if now() >= next {
                next = now()
                    + match check(&app).await {
                        Ok(()) => CHECK_EVERY,
                        Err(e) => {
                            eprintln!("update: {e}");
                            RETRY_AFTER
                        }
                    };
            }
            let Some(update) = state.found.lock().unwrap().clone() else { continue };
            if saved(&app).attempted.as_ref() == Some(&update.version) {
                continue;
            }
            let ready = state.ready.lock().unwrap().is_some();
            if !ready {
                if metered(&app).await {
                    if saved(&app).announced.as_ref() != Some(&update.version) {
                        let _ = save(&app, |s| s.announced = Some(update.version.clone()));
                        notify(
                            &app,
                            format!("MWT Tools {} hazır", update.version),
                            "İnternetin mobil veri olabileceği için indirilmedi. İndirmek için uygulamayı aç.",
                        );
                    }
                } else if let Err(e) = download(&app).await {
                    eprintln!("update: {e}");
                    // Starts again where it stopped, but not every minute.
                    tokio::time::sleep(Duration::from_secs(10 * 60)).await;
                }
            } else if idle(&app).await
                && let Err(e) = install(&app)
            {
                eprintln!("update: {e}");
                let _ = save(&app, |s| s.attempted = Some(update.version.clone()));
            }
        }
    });
}

// ----------------------------------------------------------- replacing

/// Copies through another name, so that no half file is ever in place.
fn put(from: &Path, to: &Path) -> std::io::Result<()> {
    let temp = beside(to, "copy");
    std::fs::copy(from, &temp)?;
    #[cfg(unix)]
    std::fs::set_permissions(&temp, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
    std::fs::File::options().write(true).open(&temp)?.sync_all()?;
    std::fs::rename(&temp, to)
}

fn install(app: &AppHandle) -> Result<(), String> {
    let state = app.state::<UpdateState>();
    let file = state.ready.lock().unwrap().clone().ok_or("Yeni sürüm henüz indirilmedi.")?;
    let version = state.found.lock().unwrap().as_ref().map(|u| u.version.clone()).ok_or("Yeni sürüm yok.")?;
    replace(app, &file, version)
}

/// Hands over to a copy of this program, which puts `file` in its place.
/// From then on, `attempted` is not installed without being asked.
fn replace(app: &AppHandle, file: &Path, attempted: String) -> Result<(), String> {
    let exe = installed(app).ok_or("Bu kopya kendini güncelleyemez.")?;
    let error = |e: std::io::Error| format!("Güncelleme kurulamadı: {e}");
    let (new, previous) = (beside(&exe, "new"), beside(&exe, "previous"));
    put(file, &new).map_err(error)?;
    put(&exe, &previous).map_err(error)?;
    let running = current(app);
    save(app, |s| {
        s.attempted = Some(attempted);
        s.previous = Some(running);
    })?;
    let child = Command::new(&previous)
        .arg(FINISH)
        .arg(&exe)
        .arg(dir(app)?.join("proof"))
        .args((!visible(app)).then_some(devices::HIDDEN))
        .stdin(Stdio::piped())
        .spawn()
        .map_err(error)?;
    // It sees the end of this pipe when this program is gone.
    std::mem::forget(child);
    app.exit(0);
    Ok(())
}

/// Runs in the copy of the old program. Returns false in a normal start.
pub fn finish() -> bool {
    let mut args = std::env::args_os().skip(1);
    if args.next().is_none_or(|a| a != FINISH) {
        return false;
    }
    let (Some(exe), Some(proof)) = (args.next().map(PathBuf::from), args.next().map(PathBuf::from)) else { return true };
    let hidden: Vec<_> = args.collect();
    let _ = std::io::stdin().read_to_end(&mut Vec::new());
    // The system needs a moment to notice that the old one is gone.
    std::thread::sleep(Duration::from_secs(1));
    if !(swap(&beside(&exe, "new"), &exe) && works(&exe, &proof, &hidden)) {
        for _ in 0..20 {
            if std::env::current_exe().and_then(|old| put(&old, &exe)).is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
        let _ = Command::new(&exe).args(&hidden).arg(FAILED).spawn();
    }
    let _ = std::fs::remove_file(&proof);
    true
}

/// Windows refuses while a virus scanner still looks at one of them.
fn swap(new: &Path, exe: &Path) -> bool {
    (0..20).any(|_| std::fs::rename(new, exe).is_ok() || { std::thread::sleep(Duration::from_secs(1)); false })
}

/// Starts the new program and waits until it shows its first page.
fn works(exe: &Path, proof: &Path, hidden: &[std::ffi::OsString]) -> bool {
    let _ = std::fs::remove_file(proof);
    let Ok(mut child) = Command::new(exe).args(hidden).env(PROOF, proof).spawn() else { return false };
    let start = Instant::now();
    while start.elapsed() < PROVE_WITHIN {
        if proof.exists() {
            return true;
        }
        // Closed by the user before that is fine, a crash is not.
        if let Ok(Some(status)) = child.try_wait() {
            return status.success();
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let _ = child.kill();
    let _ = child.wait();
    false
}

/// Has this program just been installed and still has to prove itself?
pub fn on_trial() -> bool {
    std::env::var_os(PROOF).is_some()
}

// ------------------------------------------------------------- commands

/// The first page is on screen.
#[tauri::command]
pub async fn update_works(app: AppHandle) -> Result<(), String> {
    let Some(proof) = std::env::var_os(PROOF) else { return Ok(()) };
    // An app that lost its paired devices does not count as working.
    if devices::has_peers(&app) {
        devices::link(&app).await?;
    }
    std::fs::write(proof, "").map_err(|e| e.to_string())
}

#[tauri::command]
pub fn update_status(app: AppHandle) -> Status {
    let (state, saved) = (app.state::<UpdateState>(), saved(&app));
    let found = state.found.lock().unwrap().clone();
    let exe = installed(&app);
    Status {
        current: current(&app),
        supported: exe.is_some(),
        auto: saved.auto,
        checked: saved.checked,
        failed: found.as_ref().is_some_and(|u| saved.attempted.as_ref() == Some(&u.version)),
        size: found.as_ref().map_or(0, |u| u.size),
        version: found.map(|u| u.version),
        done: *state.done.lock().unwrap(),
        ready: state.ready.lock().unwrap().is_some(),
        metered: *state.metered.lock().unwrap(),
        previous: saved.previous.filter(|_| exe.is_some_and(|e| beside(&e, "previous").is_file())),
    }
}

#[tauri::command]
pub async fn update_check(app: AppHandle) -> Result<(), String> {
    let _working = app.state::<UpdateState>().inner().working.lock().await;
    check(&app).await
}

#[tauri::command]
pub async fn update_download(app: AppHandle) -> Result<(), String> {
    let _working = app.state::<UpdateState>().inner().working.lock().await;
    download(&app).await
}

#[tauri::command]
pub async fn update_install(app: AppHandle) -> Result<(), String> {
    let state = app.state::<UpdateState>();
    let _working = state.working.lock().await;
    ready_to_restart(&app).await?;
    install(&app)
}

#[tauri::command]
pub async fn update_go_back(app: AppHandle) -> Result<(), String> {
    let state = app.state::<UpdateState>();
    let _working = state.working.lock().await;
    ready_to_restart(&app).await?;
    let exe = installed(&app).ok_or("Bu kopya kendini güncelleyemez.")?;
    let running = current(&app);
    replace(&app, &beside(&exe, "previous"), running)
}

#[tauri::command]
pub fn update_set_auto(app: AppHandle, on: bool) -> Result<(), String> {
    save(&app, |s| s.auto = on)
}
