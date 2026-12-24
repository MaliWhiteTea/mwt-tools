//! Finds, downloads and checks new versions of the apps. They come from the
//! user's own relay server, but only what was signed with the owner's key is
//! accepted, so somebody who takes over the server cannot spread a fake one.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ring::digest::{Context, SHA256};
use ring::signature::{ED25519, UnparsedPublicKey};
use serde::Deserialize;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt, SeekFrom};

/// The public half of the key that signs releases. Tests build the app with
/// a key of their own.
const KEY: &str = match option_env!("MWT_UPDATE_KEY") {
    Some(key) => key,
    None => "cd5cec108e2cfdbd21e5d0530ebd6c1360842003ac4084cb56a95a83e945200c",
};
/// Which of the files of a release belongs to this device.
const PLATFORM: &str = if cfg!(target_os = "android") {
    "android-arm64"
} else if cfg!(windows) {
    "windows-x86_64"
} else {
    "linux-x86_64"
};
const MANIFEST_LIMIT: usize = 64 * 1024;
const FAILED: &str = "Güncelleme sunucusuna ulaşılamadı.";
const FAKE: &str = "Güncelleme bizim imzamızı taşımıyor, kurulmadı.";

/// `latest.json` on the server. The manifest is JSON inside a string, so
/// that the signed bytes are exactly the ones that are read.
#[derive(Deserialize)]
struct Signed {
    manifest: String,
    signature: String,
}

#[derive(Deserialize)]
struct Manifest {
    app: String,
    version: String,
    files: HashMap<String, File>,
}

#[derive(Deserialize)]
struct File {
    /// Relative to `latest.json`.
    name: String,
    size: u64,
    sha256: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Update {
    pub version: String,
    pub size: u64,
    url: String,
    sha256: String,
}

fn number(version: &str) -> Option<[u32; 3]> {
    let parts: Vec<u32> = version.split('.').map(|p| p.parse().ok()).collect::<Option<_>>()?;
    parts.try_into().ok()
}

/// Is `version` newer than `than`? Anything unreadable is not.
pub fn newer(version: &str, than: &str) -> bool {
    matches!((number(version), number(than)), (Some(a), Some(b)) if a > b)
}

fn folder(relay: &str) -> String {
    format!("{}/updates/", relay.trim_end_matches('/'))
}

/// Takes the update for this device out of a signed `latest.json`.
fn read(bytes: &[u8], key: &str, base: &str, current: &str) -> Result<Option<Update>, String> {
    let signed: Signed = serde_json::from_slice(bytes).map_err(|_| "Güncelleme bilgisi okunamadı.")?;
    let hex = |text: &str| data_encoding::HEXLOWER.decode(text.as_bytes()).map_err(|_| FAKE);
    UnparsedPublicKey::new(&ED25519, hex(key)?)
        .verify(signed.manifest.as_bytes(), &hex(&signed.signature)?)
        .map_err(|_| FAKE)?;
    let mut manifest: Manifest = serde_json::from_str(&signed.manifest).map_err(|_| "Güncelleme bilgisi okunamadı.")?;
    if manifest.app != "mwt-tools" {
        return Err(FAKE.into());
    }
    // An old release is signed too, so it must never replace a newer one.
    if !newer(&manifest.version, current) {
        return Ok(None);
    }
    Ok(manifest.files.remove(PLATFORM).map(|f| Update {
        version: manifest.version,
        size: f.size,
        url: format!("{base}{}", f.name),
        sha256: f.sha256,
    }))
}

#[allow(deprecated, reason = "iroh uses ring too, and a second library would make the apps bigger")]
fn client() -> Result<reqwest::Client, String> {
    let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
    let roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.into() };
    let tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_root_certificates(roots)
        .with_no_client_auth();
    reqwest::Client::builder()
        .tls_backend_preconfigured(tls)
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())
}

/// Asks the server at `relay` for something newer than `current`. This costs
/// a few kilobytes.
pub async fn check(relay: &str, current: &str) -> Result<Option<Update>, String> {
    let base = folder(relay);
    let mut answer = client()?.get(format!("{base}latest.json")).send().await.map_err(|_| FAILED)?;
    // Nothing has been released yet.
    if answer.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !answer.status().is_success() {
        return Err(FAILED.into());
    }
    let mut bytes = Vec::new();
    while let Some(part) = answer.chunk().await.map_err(|_| FAILED)? {
        bytes.extend_from_slice(&part);
        if bytes.len() > MANIFEST_LIMIT {
            return Err("Güncelleme bilgisi okunamadı.".into());
        }
    }
    read(&bytes, KEY, &base, current)
}

async fn has_hash(path: &Path, sha256: &str) -> bool {
    let Ok(mut file) = tokio::fs::File::open(path).await else { return false };
    let (mut hash, mut buffer) = (Context::new(&SHA256), vec![0; 256 * 1024]);
    loop {
        match file.read(&mut buffer).await {
            Ok(0) => return data_encoding::HEXLOWER.encode(hash.finish().as_ref()) == sha256,
            Ok(n) => hash.update(&buffer[..n]),
            Err(_) => return false,
        }
    }
}

/// Where `download` puts this update, if it is complete and unchanged.
pub async fn downloaded(update: &Update, dir: &Path) -> Option<PathBuf> {
    let path = dir.join(&update.version);
    has_hash(&path, &update.sha256).await.then_some(path)
}

/// Downloads into `dir`, which is used for nothing else, and returns the file.
/// A download that was interrupted goes on where it stopped.
pub async fn download(update: &Update, dir: &Path, mut progress: impl FnMut(u64)) -> Result<PathBuf, String> {
    if let Some(path) = downloaded(update, dir).await {
        return Ok(path);
    }
    let disk = |e: std::io::Error| format!("Güncelleme kaydedilemedi: {e}");
    let part = dir.join(format!("{}.part", update.version));
    std::fs::create_dir_all(dir).map_err(disk)?;
    for old in std::fs::read_dir(dir).map_err(disk)?.flatten() {
        if old.path() != part {
            let _ = std::fs::remove_file(old.path());
        }
    }
    // Not opened for appending: Windows could not empty such a file.
    let mut file = tokio::fs::OpenOptions::new().create(true).write(true).truncate(false).open(&part).await.map_err(disk)?;
    let mut done = file.seek(SeekFrom::End(0)).await.map_err(disk)?;
    if done < update.size {
        let mut request = client()?.get(&update.url);
        if done > 0 {
            request = request.header("Range", format!("bytes={done}-"));
        }
        let mut answer = request.send().await.map_err(|_| FAILED)?;
        match answer.status().as_u16() {
            206 if done > 0 => {}
            200 => {
                file.set_len(0).await.map_err(disk)?;
                done = file.seek(SeekFrom::Start(0)).await.map_err(disk)?;
            }
            _ => return Err(FAILED.into()),
        }
        while let Some(bytes) = answer.chunk().await.map_err(|_| "Güncelleme indirilirken bağlantı kesildi.")? {
            done += bytes.len() as u64;
            if done > update.size {
                break;
            }
            file.write_all(&bytes).await.map_err(disk)?;
            progress(done);
        }
    }
    file.sync_all().await.map_err(disk)?;
    drop(file);
    if done < update.size {
        return Err("Güncelleme indirilirken bağlantı kesildi.".into());
    }
    if done > update.size || !has_hash(&part, &update.sha256).await {
        let _ = std::fs::remove_file(&part);
        return Err(FAKE.into());
    }
    let path = dir.join(&update.version);
    std::fs::rename(&part, &path).map_err(disk)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use tokio::net::TcpListener;

    const NEW: &[u8] = b"the new version";

    fn hex(bytes: &[u8]) -> String {
        data_encoding::HEXLOWER.encode(bytes)
    }

    fn signed(pair: &Ed25519KeyPair, app: &str, version: &str) -> Vec<u8> {
        let hash = ring::digest::digest(&SHA256, NEW);
        let manifest = serde_json::json!({
            "app": app, "version": version,
            "files": { PLATFORM: { "name": format!("{version}/app"), "size": NEW.len(), "sha256": hex(hash.as_ref()) } },
        })
        .to_string();
        let signature = hex(pair.sign(manifest.as_bytes()).as_ref());
        serde_json::json!({ "manifest": manifest, "signature": signature }).to_string().into_bytes()
    }

    #[test]
    fn versions_are_compared_as_numbers() {
        assert!(newer("0.10.0", "0.9.9"));
        assert!(!newer("0.9.9", "0.9.9"));
        assert!(!newer("0.9.8", "0.9.9"));
        assert!(!newer("1.0", "0.9.9"));
        assert!(!newer("1.0.x", "0.9.9"));
    }

    #[test]
    fn only_newer_releases_with_our_signature_count() {
        let (ours, other) = (Ed25519KeyPair::from_seed_unchecked(&[1; 32]).unwrap(), Ed25519KeyPair::from_seed_unchecked(&[2; 32]).unwrap());
        let key = hex(ours.public_key().as_ref());
        let base = folder("https://example.com/");
        let update = read(&signed(&ours, "mwt-tools", "1.2.0"), &key, &base, "1.1.9").unwrap().unwrap();
        assert_eq!(update.url, "https://example.com/updates/1.2.0/app");
        // Same version, and an old release that is played back.
        assert_eq!(read(&signed(&ours, "mwt-tools", "1.2.0"), &key, &base, "1.2.0"), Ok(None));
        assert_eq!(read(&signed(&ours, "mwt-tools", "1.0.0"), &key, &base, "1.2.0"), Ok(None));
        // Another key, another app and changed text.
        assert_eq!(read(&signed(&other, "mwt-tools", "1.2.0"), &key, &base, "1.1.9"), Err(FAKE.into()));
        assert_eq!(read(&signed(&ours, "other", "1.2.0"), &key, &base, "1.1.9"), Err(FAKE.into()));
        let changed = String::from_utf8(signed(&ours, "mwt-tools", "1.2.0")).unwrap().replace("1.2.0", "9.2.0");
        assert_eq!(read(changed.as_bytes(), &key, &base, "1.1.9"), Err(FAKE.into()));
    }

    /// Answers every request with `body`, honouring ranges like nginx.
    async fn serve(body: &'static [u8]) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut request = vec![0; 4096];
                let n = stream.read(&mut request).await.unwrap();
                let request = String::from_utf8_lossy(&request[..n]).to_lowercase();
                let from = request.split("range: bytes=").nth(1).and_then(|r| r.split('-').next()?.parse::<usize>().ok());
                let (status, body) = from.map_or(("200 OK", body), |from| ("206 Partial Content", &body[from..]));
                let head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                stream.write_all(head.as_bytes()).await.unwrap();
                stream.write_all(body).await.unwrap();
            }
        });
        format!("http://{address}/")
    }

    #[tokio::test]
    async fn a_download_continues_and_is_checked() {
        let dir = tempfile::tempdir().unwrap();
        let update = Update {
            version: "1.2.0".into(),
            size: NEW.len() as u64,
            url: serve(NEW).await,
            sha256: hex(ring::digest::digest(&SHA256, NEW).as_ref()),
        };
        std::fs::write(dir.path().join("1.1.0"), "left over").unwrap();
        std::fs::write(dir.path().join("1.2.0.part"), &NEW[..5]).unwrap();
        let mut seen = 0;
        let path = download(&update, dir.path(), |n| seen = n).await.unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), NEW);
        assert_eq!(seen, NEW.len() as u64);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);

        // Changed after the download, or changed on the server.
        std::fs::write(&path, "something else").unwrap();
        assert_eq!(downloaded(&update, dir.path()).await, None);
        for body in [b"the bad version".as_slice(), b"much longer than what was signed"] {
            let fake = Update { url: serve(body).await, ..update.clone() };
            assert_eq!(download(&fake, dir.path(), |_| ()).await, Err(FAKE.into()));
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        }
    }
}
