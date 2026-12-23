//! What two devices say to each other. Every request uses its own stream:
//! a length-prefixed JSON header, then raw file bytes where there are any.

use iroh::endpoint::{RecvStream, SendStream};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

/// Paired devices talk on this protocol, new ones only on `PAIR_ALPN`.
pub const LINK_ALPN: &[u8] = b"mwt-tools/link/1";
pub const PAIR_ALPN: &[u8] = b"mwt-tools/pair/1";

const MAX_PAIR_REQUEST: usize = 16 * 1024;
const MAX_REQUEST: usize = 8 * 1024 * 1024;
const MAX_REPLY: usize = 32 * 1024 * 1024;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Pc,
    Phone,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
pub struct Relay {
    pub url: String,
    pub token: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Place {
    pub name: String,
    pub path: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    /// A link to a folder is shown but never copied as part of its parent.
    #[serde(default)]
    pub is_link: bool,
    pub size: u64,
    /// Seconds since 1970.
    pub mtime: i64,
    pub hidden: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct About {
    pub name: String,
    pub kind: Kind,
    /// Direct addresses, to find each other when there is no internet.
    pub addrs: Vec<std::net::SocketAddr>,
    /// The device is on mobile data right now.
    pub metered: bool,
    /// Computers tell their phones which relay to use.
    pub relay: Option<Relay>,
}

/// Everything below some paths, counted.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug, Default)]
pub struct Amount {
    pub items: u64,
    pub bytes: u64,
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum Request {
    Hello { about: About },
    /// Ask for a challenge that only the phone's fingerprint key can sign.
    Challenge,
    Unlock { signature: String },
    Lock,
    Places,
    List { path: String },
    Read { path: String },
    /// The file follows. `name` may contain folders ("Tatil/1.jpg"). Only a
    /// computer may choose the folder `into`; otherwise it is the inbox.
    /// Without `replace`, an existing file stays and the new one is renamed.
    Put { name: String, dir: bool, size: Option<u64>, mtime: i64, into: Option<String>, replace: bool },
    /// Which of these names are already taken by files?
    Existing { into: String, names: Vec<String> },
    MakeDir { parent: String, name: String },
    Rename { path: String, name: String },
    /// With `expect`, nothing is deleted if the contents are not exactly what
    /// the other side has just backed up.
    Delete { paths: Vec<String>, expect: Option<Amount> },
    Unpair,
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(tag = "re", rename_all = "camelCase")]
pub enum Reply {
    Done,
    Hello { about: About },
    Challenge { nonce: String },
    Places { places: Vec<Place> },
    List { entries: Vec<Entry> },
    Names { names: Vec<String> },
    /// The file follows.
    File { size: u64, mtime: i64 },
    /// A fingerprint is needed first.
    Locked,
    Error { message: String },
}

#[derive(Serialize, Deserialize, Debug)]
pub struct PairRequest {
    pub secret: String,
    pub about: About,
    /// Public part of the phone's fingerprint key and proof that it works.
    pub finger_key: String,
    pub signature: String,
}

pub fn wire(e: impl std::fmt::Display) -> String {
    format!("Bağlantı koptu: {e}")
}

pub async fn send<T: Serialize>(to: &mut SendStream, value: &T) -> Result<(), String> {
    let body = serde_json::to_vec(value).map_err(|e| e.to_string())?;
    let mut frame = (body.len() as u32).to_be_bytes().to_vec();
    frame.extend(body);
    to.write_all(&frame).await.map_err(wire)
}

async fn receive<T: DeserializeOwned>(from: &mut RecvStream, limit: usize) -> Result<T, String> {
    let mut len = [0; 4];
    from.read_exact(&mut len).await.map_err(wire)?;
    let len = u32::from_be_bytes(len) as usize;
    if len > limit {
        return Err("Karşı cihazdan beklenmeyen bir yanıt geldi.".into());
    }
    let mut body = vec![0; len];
    from.read_exact(&mut body).await.map_err(wire)?;
    serde_json::from_slice(&body).map_err(|_| "Diğer cihazdaki uygulamanın sürümü uyumlu değil.".into())
}

pub async fn receive_request(from: &mut RecvStream) -> Result<Request, String> {
    receive(from, MAX_REQUEST).await
}

pub async fn receive_pairing(from: &mut RecvStream) -> Result<PairRequest, String> {
    receive(from, MAX_PAIR_REQUEST).await
}

pub async fn receive_reply(from: &mut RecvStream) -> Result<Reply, String> {
    receive(from, MAX_REPLY).await
}
