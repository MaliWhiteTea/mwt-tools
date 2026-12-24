//! JNI bridge. Kotlin calls block, so it makes them from background threads.
//! Requests and answers are JSON: `{"ok": …}` or `{"error": "…"}`.

use std::fs::File;
use std::net::IpAddr;
use std::os::android::net::SocketAddrExt;
use std::os::fd::FromRawFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use jni::objects::{GlobalRef, JClass, JIntArray, JLongArray, JObject, JObjectArray, JString, JValue};
use jni::sys::{jboolean, jlong, jstring};
use jni::{JNIEnv, JavaVM};
use mwt_link::{Config, EndpointId, Entry, Event, Host, Kind, Link, OnConflict, Options, PORT, Place, Settings, Source, parse_invite};
use mwt_link::update::{self, Update};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::runtime::Runtime;

static RUNTIME: LazyLock<Runtime> = LazyLock::new(|| {
    // Few threads are plenty for one or two transfers and cost less memory.
    tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("runtime")
});
static LINK: Mutex<Option<Link>> = Mutex::new(None);
/// The newer version found last, and how much of it has been downloaded.
static UPDATE: Mutex<Option<Update>> = Mutex::new(None);
static UPDATE_DONE: AtomicU64 = AtomicU64::new(0);

struct App {
    vm: JavaVM,
    callbacks: GlobalRef,
}

impl App {
    fn call<T>(&self, f: impl FnOnce(&mut JNIEnv, &JObject) -> jni::errors::Result<T>) -> Option<T> {
        let mut env = self.vm.attach_current_thread_as_daemon().ok()?;
        // Threads of the runtime never return to Java, which would otherwise
        // be the moment when these references are freed.
        let result = env.with_local_frame(16, |env| f(env, self.callbacks.as_obj()));
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_describe();
            let _ = env.exception_clear();
        }
        result.ok()
    }
}

impl Host for App {
    fn event(&self, event: Event) {
        let Ok(text) = serde_json::to_string(&event) else { return };
        self.call(|env, app| {
            let text = env.new_string(text)?;
            env.call_method(app, "onEvent", "(Ljava/lang/String;)V", &[JValue::Object(&text)]).map(drop)
        });
    }

    fn metered(&self) -> bool {
        self.call(|env, app| env.call_method(app, "metered", "()Z", &[])?.z()).unwrap_or(true)
    }

    fn places(&self) -> Vec<Place> {
        self.call(|env, app| {
            let text = env.call_method(app, "places", "()Ljava/lang/String;", &[])?.l()?;
            Ok(String::from(env.get_string(&JString::from(text))?))
        })
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
    }

    /// Only shared storage, never this app's own files with its keys.
    fn visible(&self, path: &Path) -> bool {
        self.places().iter().any(|p| Path::new(&p.path).canonicalize().is_ok_and(|root| path.starts_with(root)))
    }

    /// Computers announce themselves, so the phone does not have to search.
    fn neighbours(&self) -> Vec<IpAddr> {
        Vec::new()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Start {
    key: Vec<u8>,
    store: PathBuf,
    settings: Chosen,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Chosen {
    name: String,
    inbox: PathBuf,
    ask_above: u64,
}

impl From<Chosen> for Settings {
    fn from(c: Chosen) -> Self {
        Settings { name: c.name, inbox: c.inbox, ask_above: c.ask_above }
    }
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
enum Call {
    Status,
    Network,
    Settings { settings: Chosen },
    PairMessage { text: String },
    Pair { text: String, finger_key: Vec<u8>, signature: Vec<u8> },
    Unpair { id: EndpointId },
    Ping { id: EndpointId },
    Places { id: EndpointId },
    List { id: EndpointId, path: String },
    Search { id: EndpointId, path: String, text: String, hidden: bool },
    Challenge { id: EndpointId },
    Unlock { id: EndpointId, signature: Vec<u8> },
    Lock,
    Fetch { id: EndpointId, job: u64, items: Vec<Entry>, dest: PathBuf, allow_mobile: bool },
    Cancel { job: u64 },
    UpdateCheck { current: String, dir: PathBuf },
    UpdateDownload { dir: PathBuf },
    UpdateProgress,
}

fn link() -> Result<Link, String> {
    LINK.lock().unwrap().clone().ok_or("Bağlantı henüz başlamadı.".into())
}

async fn run(call: Call) -> Result<Value, String> {
    let link = link()?;
    let json = |v: Result<Value, serde_json::Error>| v.map_err(|e| e.to_string());
    match call {
        Call::Status => Ok(json!({
            "peers": link.peers().iter().map(|p| json!({ "id": p.id, "name": p.name })).collect::<Vec<_>>(),
            "relay": link.relay_state(),
        })),
        Call::Network => Ok(link.network_changed().await.into()),
        Call::Settings { settings } => Ok(link.change_settings(settings.into()).into()),
        Call::PairMessage { text } => {
            let invite = parse_invite(&text)?;
            json(serde_json::to_value(mwt_link::finger_challenge("pair", invite.id, link.id(), &invite.secret)))
        }
        Call::Pair { text, finger_key, signature } => {
            Ok(link.pair(&parse_invite(&text)?, &finger_key, &signature).await?.into())
        }
        Call::Unpair { id } => Ok(link.unpair(id).await?.into()),
        Call::Ping { id } => json(serde_json::to_value(link.ping(id).await?)),
        Call::Places { id } => json(serde_json::to_value(link.places(id).await?)),
        Call::List { id, path } => json(serde_json::to_value(link.list(id, &path).await?)),
        Call::Search { id, path, text, hidden } => json(serde_json::to_value(link.search(id, &path, &text, hidden).await?)),
        Call::Challenge { id } => json(serde_json::to_value(link.unlock_challenge(id).await?)),
        Call::Unlock { id, signature } => Ok(link.unlock(id, &signature).await?.into()),
        Call::Lock => Ok(link.lock().await.into()),
        Call::Fetch { id, job, items, dest, allow_mobile } => {
            json(serde_json::to_value(link.fetch(id, job, items, &dest, Options { on_conflict: OnConflict::KeepBoth, allow_mobile }).await?))
        }
        Call::Cancel { job } => Ok(link.cancel(job).into()),
        Call::UpdateCheck { current, dir } => {
            let relay = link.relay().ok_or("Güncellemeler ara sunucudan gelir. Bilgisayarda ara sunucu ayarlı değil.")?;
            let found = update::check(&relay.url, &current).await?;
            let answer = match &found {
                Some(u) => json!({ "version": u.version, "size": u.size, "file": update::downloaded(u, &dir).await }),
                None => Value::Null,
            };
            *UPDATE.lock().unwrap() = found;
            Ok(answer)
        }
        Call::UpdateDownload { dir } => {
            let update = UPDATE.lock().unwrap().clone().ok_or("Yeni sürüm yok.")?;
            json(serde_json::to_value(update::download(&update, &dir, |done| UPDATE_DONE.store(done, SeqCst)).await?))
        }
        Call::UpdateProgress => Ok(UPDATE_DONE.load(SeqCst).into()),
    }
}

/// The computer reaches us here through adb while a cable is plugged in.
async fn listen_on_cable(link: Link) {
    let listen = || {
        let address = std::os::unix::net::SocketAddr::from_abstract_name("mwt-tools-link")?;
        let listener = std::os::unix::net::UnixListener::bind_addr(&address)?;
        listener.set_nonblocking(true)?;
        tokio::net::UnixListener::from_std(listener)
    };
    let Ok(listener) = listen() else { return };
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            tokio::time::sleep(Duration::from_secs(1)).await;
            continue;
        };
        // adb runs as "shell", or as root on some phones. Other apps have no
        // business here, although they could not get past the keys anyway.
        if stream.peer_cred().is_ok_and(|c| matches!(c.uid(), 0 | 2000)) {
            let link = link.clone();
            tokio::spawn(async move { link.accept_cable(stream).await });
        }
    }
}

fn answer(env: &mut JNIEnv, result: Result<Value, String>) -> jstring {
    let text = match result {
        Ok(v) => json!({ "ok": v }),
        Err(e) => json!({ "error": e }),
    };
    env.new_string(text.to_string()).map_or(std::ptr::null_mut(), |s| s.into_raw())
}

fn text(env: &mut JNIEnv, s: &JString) -> Result<String, String> {
    env.get_string(s).map(String::from).map_err(|e| e.to_string())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_maliwhitetea_mwttools_Native_start(
    mut env: JNIEnv,
    _: JClass,
    context: JObject,
    config: JString,
    callbacks: JObject,
) -> jstring {
    let result = (|| {
        let mut link = LINK.lock().unwrap();
        if link.is_some() {
            return Ok(Value::Null);
        }
        let config: Start = serde_json::from_str(&text(&mut env, &config)?).map_err(|e| e.to_string())?;
        let vm = env.get_java_vm().map_err(|e| e.to_string())?;
        let context = env.new_global_ref(context).map_err(|e| e.to_string())?;
        // Lets the network library read Android's DNS settings. The context
        // is the application, which lives as long as the process.
        static CONTEXT: std::sync::Once = std::sync::Once::new();
        CONTEXT.call_once(|| {
            unsafe { mwt_link::install_android_jni_context(vm.get_java_vm_pointer().cast(), context.as_raw().cast()) };
            std::mem::forget(context);
        });
        let host = App { vm, callbacks: env.new_global_ref(callbacks).map_err(|e| e.to_string())? };
        let config = Config {
            settings: config.settings.into(),
            kind: Kind::Phone,
            secret_key: config.key.try_into().map_err(|_| "Cihaz anahtarı bozuk.")?,
            store: config.store,
            port: PORT,
        };
        let started = RUNTIME.block_on(Link::start(config, host))?;
        RUNTIME.spawn(listen_on_cable(started.clone()));
        *link = Some(started);
        Ok(Value::Null)
    })();
    answer(&mut env, result)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_maliwhitetea_mwttools_Native_call(mut env: JNIEnv, _: JClass, request: JString) -> jstring {
    let result = text(&mut env, &request)
        .and_then(|t| serde_json::from_str::<Call>(&t).map_err(|e| e.to_string()))
        .and_then(|call| RUNTIME.block_on(run(call)));
    answer(&mut env, result)
}

/// Sends files that are already open; this takes over the file descriptors.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_maliwhitetea_mwttools_Native_send(
    mut env: JNIEnv,
    _: JClass,
    id: JString,
    job: jlong,
    names: JObjectArray,
    sizes: JLongArray,
    fds: JIntArray,
    allow_mobile: jboolean,
) -> jstring {
    let result = (|| {
        let error = |e: jni::errors::Error| e.to_string();
        let count = env.get_array_length(&fds).map_err(error)? as usize;
        let (mut raw, mut lengths) = (vec![0; count], vec![0; count]);
        env.get_int_array_region(&fds, 0, &mut raw).map_err(error)?;
        // Own every descriptor first, so that an error cannot leak any.
        let files: Vec<File> = raw.into_iter().map(|fd| unsafe { File::from_raw_fd(fd) }).collect();
        env.get_long_array_region(&sizes, 0, &mut lengths).map_err(error)?;
        let mut sources = Vec::with_capacity(count);
        for (i, file) in files.into_iter().enumerate() {
            let name = JString::from(env.get_object_array_element(&names, i as i32).map_err(error)?);
            sources.push(Source {
                // A shared file's name is one name, never a path.
                name: text(&mut env, &name)?.replace('/', "_"),
                mtime: file.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64),
                size: u64::try_from(lengths[i]).ok(),
                from: mwt_link::From::Open(file),
            });
            env.delete_local_ref(name).map_err(error)?;
        }
        let id: EndpointId = text(&mut env, &id)?.parse().map_err(|_| "Bu cihaz tanınmıyor.")?;
        let outcome = RUNTIME.block_on(link()?.send(
            id,
            job as u64,
            sources,
            Vec::new(),
            None,
            Options { on_conflict: OnConflict::KeepBoth, allow_mobile: allow_mobile != 0 },
        ))?;
        serde_json::to_value(outcome).map_err(|e| e.to_string())
    })();
    answer(&mut env, result)
}
