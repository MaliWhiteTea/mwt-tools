//! Pairing: the computer shows a QR code with a secret that works once, the
//! phone scans it and proves its fingerprint key.

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use data_encoding::{BASE64URL_NOPAD, HEXLOWER};
use iroh::endpoint::{Connection, VarInt};
use iroh::{EndpointAddr, EndpointId, TransportAddr};
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{ECDSA_P256_SHA256_ASN1, UnparsedPublicKey};
use serde::{Deserialize, Serialize};

use crate::proto::{self, Kind, PAIR_ALPN, PairRequest, Relay, Reply};
use crate::{CODE_BYE, DIAL_TIMEOUT, Event, Link, PORT, Peer};

const PREFIX: &str = "MWT1:";
pub const INVITE_LIFETIME: Duration = Duration::from_secs(5 * 60);

/// The content of the QR code.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Invite {
    #[serde(rename = "i")]
    pub id: EndpointId,
    #[serde(rename = "n")]
    pub name: String,
    #[serde(rename = "s")]
    pub secret: String,
    #[serde(rename = "a")]
    addrs: Vec<SocketAddr>,
    #[serde(rename = "r")]
    relay: Option<Relay>,
}

pub struct Open {
    secret: String,
    until: Instant,
}

pub fn random_hex() -> String {
    let mut bytes = [0u8; 32];
    SystemRandom::new().fill(&mut bytes).expect("system random numbers");
    HEXLOWER.encode(&bytes)
}

/// What the fingerprint key signs. Naming both devices and the purpose makes
/// a signature useless anywhere else.
pub fn finger_challenge(purpose: &str, pc: EndpointId, phone: EndpointId, nonce: &str) -> Vec<u8> {
    format!("mwt-tools {purpose} {pc} {phone} {nonce}").into_bytes()
}

pub fn finger_ok(key: &str, message: &[u8], signature: &str) -> bool {
    let (Ok(key), Ok(signature)) = (HEXLOWER.decode(key.as_bytes()), HEXLOWER.decode(signature.as_bytes())) else {
        return false;
    };
    key.len() == 65 && UnparsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, key).verify(message, &signature).is_ok()
}

pub fn parse_invite(text: &str) -> Result<Invite, String> {
    text.strip_prefix(PREFIX)
        .and_then(|t| BASE64URL_NOPAD.decode(t.as_bytes()).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .ok_or("Bu, MWT Tools eşleme kodu değil.".into())
}

impl Link {
    /// Text for a new QR code. Any earlier code stops working.
    pub fn invite(&self) -> Result<String, String> {
        let secret = random_hex();
        *self.0.invite.lock().unwrap() = Some(Open { secret: secret.clone(), until: Instant::now() + INVITE_LIFETIME });
        let invite = Invite {
            id: self.id(),
            name: self.0.name.clone(),
            secret,
            // A shorter code is easier to scan.
            addrs: self.own_addrs().into_iter().filter(|a| a.is_ipv4()).take(4).collect(),
            relay: self.relay(),
        };
        let json = serde_json::to_vec(&invite).map_err(|e| e.to_string())?;
        tokio::spawn(self.clone().knock(invite.secret));
        Ok(format!("{PREFIX}{}", BASE64URL_NOPAD.encode(&json)))
    }

    /// Firewalls such as firewalld drop what a phone sends us, unless we sent
    /// something to its address and port first. So while a code is shown, send
    /// packets to the phone whose hotspot we are on. Nobody has the made-up
    /// identity they ask for, so nothing more happens.
    async fn knock(self, secret: String) {
        let open = || self.0.invite.lock().unwrap().as_ref().is_some_and(|o| o.secret == secret && o.until > Instant::now());
        while open() {
            for ip in self.0.host.neighbours() {
                let nobody = EndpointAddr::new(iroh::SecretKey::generate().public()).with_ip_addr(SocketAddr::new(ip, PORT));
                let _ = tokio::time::timeout(Duration::from_secs(1), self.0.endpoint.connect(nobody, PAIR_ALPN)).await;
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    }

    pub fn cancel_invite(&self) {
        *self.0.invite.lock().unwrap() = None;
    }

    /// Computer side.
    pub(crate) async fn accept_pairing(&self, conn: Connection) {
        let id = conn.remote_id();
        let work = async {
            let (mut send, mut recv) = conn.accept_bi().await.map_err(proto::wire)?;
            let request: PairRequest = proto::receive_request(&mut recv).await?;
            let reply = match self.check_pairing(id, request) {
                Ok(name) => {
                    self.0.host.event(Event::Peers);
                    self.0.host.event(Event::Paired { name });
                    Reply::Hello { about: self.about() }
                }
                Err(message) => Reply::Error { message },
            };
            proto::send(&mut send, &reply).await?;
            let _ = send.finish();
            // The phone closes the connection once it has read the answer.
            conn.closed().await;
            Ok::<_, String>(())
        };
        let _ = tokio::time::timeout(DIAL_TIMEOUT, work).await;
        conn.close(VarInt::from_u32(CODE_BYE), b"done");
    }

    fn check_pairing(&self, id: EndpointId, request: PairRequest) -> Result<String, String> {
        const EXPIRED: &str = "Kodun süresi dolmuş. Bilgisayarda yeni bir kod aç.";
        let mut invite = self.0.invite.lock().unwrap();
        let open = invite.as_ref().filter(|o| o.until > Instant::now()).ok_or(EXPIRED)?;
        // Compare digests, so that the time taken says nothing about the secret.
        let digest = |s: &str| ring::digest::digest(&ring::digest::SHA256, s.as_bytes());
        if digest(&open.secret).as_ref() != digest(&request.secret).as_ref() {
            return Err(EXPIRED.into());
        }
        let message = finger_challenge("pair", self.id(), id, &open.secret);
        if request.about.kind != Kind::Phone || !finger_ok(&request.finger_key, &message, &request.signature) {
            return Err("Parmak izi doğrulanamadı.".into());
        }
        self.0.store.add(Peer {
            id,
            name: request.about.name.clone(),
            kind: request.about.kind,
            addrs: request.about.addrs,
            finger_key: Some(request.finger_key),
        })?;
        *invite = None;
        Ok(request.about.name)
    }

    /// Phone side. `signature` is over `finger_challenge("pair", …)`.
    pub async fn pair(&self, invite: &Invite, finger_key: &[u8], signature: &[u8]) -> Result<(), String> {
        const FAILED: &str = "Bilgisayara ulaşılamadı. İkisini aynı ağa bağla ya da telefonun hotspot'unu kullan, sonra yeniden dene.";
        // Without the relay we could only reach a computer on the same network.
        let old = self.relay();
        if invite.relay.is_some() {
            self.set_relay(invite.relay.clone()).await?;
        }
        let result = async {
            let mut addr = EndpointAddr::new(invite.id).with_addrs(invite.addrs.iter().copied().map(TransportAddr::Ip));
            if let Some(url) = invite.relay.as_ref().and_then(|r| r.url.parse().ok()) {
                addr = addr.with_relay_url(url);
            }
            let work = async {
                let conn = self.0.endpoint.connect(addr, PAIR_ALPN).await.map_err(|_| FAILED)?;
                let (mut send, mut recv) = conn.open_bi().await.map_err(proto::wire)?;
                let request = PairRequest {
                    secret: invite.secret.clone(),
                    about: self.about(),
                    finger_key: HEXLOWER.encode(finger_key),
                    signature: HEXLOWER.encode(signature),
                };
                proto::send(&mut send, &request).await?;
                let _ = send.finish();
                let reply = proto::receive_reply(&mut recv).await?;
                conn.close(VarInt::from_u32(CODE_BYE), b"done");
                match reply {
                    Reply::Hello { about } => Ok(about),
                    other => Err(crate::unexpected(other)),
                }
            };
            let about = tokio::time::timeout(DIAL_TIMEOUT, work).await.map_err(|_| FAILED.to_string())??;
            self.0.store.add(Peer { id: invite.id, name: about.name, kind: about.kind, addrs: about.addrs, finger_key: None })
        }
        .await;
        match &result {
            Ok(()) => self.0.host.event(Event::Peers),
            Err(_) => drop(self.set_relay(old).await),
        }
        result
    }
}
