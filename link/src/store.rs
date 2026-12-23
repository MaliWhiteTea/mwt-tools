//! Paired devices and the relay setting, kept in one private JSON file.

use std::fs;
use std::io::Write;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use iroh::EndpointId;
use serde::{Deserialize, Serialize};

use crate::proto::{Kind, Relay};

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Peer {
    pub id: EndpointId,
    pub name: String,
    pub kind: Kind,
    /// Where the device was last seen.
    pub addrs: Vec<SocketAddr>,
    /// The fingerprint key of a phone, as an uncompressed P-256 point in hex.
    pub finger_key: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Default, PartialEq)]
struct Data {
    peers: Vec<Peer>,
    relay: Option<Relay>,
}

pub struct Store {
    path: PathBuf,
    data: Mutex<Data>,
}

/// Write a file that only this user can read, without ever leaving half of it.
pub fn write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let temp = path.with_extension("tmp");
    let write = || -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let _ = fs::remove_file(&temp);
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&temp, path)
    };
    write().map_err(|e| format!("Ayarlar kaydedilemedi: {e}"))
}

impl Store {
    pub fn open(path: PathBuf) -> Result<Self, String> {
        let data = match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| "Eşleme dosyası bozuk.")?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Data::default(),
            Err(e) => return Err(format!("Eşleme dosyası okunamadı: {e}")),
        };
        Ok(Store { path, data: Mutex::new(data) })
    }

    /// Returns whether anything changed.
    fn change(&self, f: impl FnOnce(&mut Data)) -> Result<bool, String> {
        let mut data = self.data.lock().unwrap();
        let mut next = data.clone();
        f(&mut next);
        if *data == next {
            return Ok(false);
        }
        write_private(&self.path, &serde_json::to_vec_pretty(&next).map_err(|e| e.to_string())?)?;
        *data = next;
        Ok(true)
    }

    pub fn peers(&self) -> Vec<Peer> {
        self.data.lock().unwrap().peers.clone()
    }

    pub fn peer(&self, id: EndpointId) -> Option<Peer> {
        self.data.lock().unwrap().peers.iter().find(|p| p.id == id).cloned()
    }

    pub fn add(&self, peer: Peer) -> Result<(), String> {
        self.change(|d| {
            d.peers.retain(|p| p.id != peer.id);
            d.peers.push(peer);
        })?;
        Ok(())
    }

    pub fn remove(&self, id: EndpointId) -> Result<bool, String> {
        self.change(|d| d.peers.retain(|p| p.id != id))
    }

    /// Remember a new name or new addresses of a paired device.
    pub fn seen(&self, id: EndpointId, name: &str, addrs: &[SocketAddr]) -> Result<bool, String> {
        self.change(|d| {
            if let Some(p) = d.peers.iter_mut().find(|p| p.id == id) {
                p.name = name.to_string();
                if !addrs.is_empty() {
                    p.addrs = addrs.to_vec();
                }
            }
        })
    }

    pub fn relay(&self) -> Option<Relay> {
        self.data.lock().unwrap().relay.clone()
    }

    pub fn set_relay(&self, relay: Option<Relay>) -> Result<bool, String> {
        self.change(|d| d.relay = relay)
    }
}
