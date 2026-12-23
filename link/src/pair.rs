//! Pairing: the computer shows a QR code with a secret that works once, the
//! phone scans it and proves its fingerprint key.

use std::net::{SocketAddr, SocketAddrV4};
use std::time::{Duration, Instant};

use data_encoding::{BASE32_NOPAD, HEXLOWER};
use iroh::endpoint::{Connection, VarInt};
use iroh::{EndpointAddr, EndpointId, TransportAddr};
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{ECDSA_P256_SHA256_ASN1, UnparsedPublicKey};
use crate::proto::{self, Kind, PAIR_ALPN, PairRequest, Relay, Reply};
use crate::{CODE_BYE, DIAL_TIMEOUT, Event, Link, PORT, Peer};

const PREFIX: &str = "MWT1:";
pub const INVITE_LIFETIME: Duration = Duration::from_secs(5 * 60);

/// The content of the QR code. Phones struggle with dense codes, so it is
/// packed tightly: id, secret, addresses, then relay address and token.
#[derive(Clone, Debug, PartialEq)]
pub struct Invite {
    pub id: EndpointId,
    /// 16 random bytes in hex.
    pub secret: String,
    addrs: Vec<SocketAddrV4>,
    relay: Option<Relay>,
}

impl Invite {
    fn encode(&self) -> Result<String, String> {
        let mut out = self.id.as_bytes().to_vec();
        out.extend(HEXLOWER.decode(self.secret.as_bytes()).map_err(|e| e.to_string())?);
        out.push(self.addrs.len() as u8);
        for a in &self.addrs {
            out.extend(a.ip().octets());
            out.extend(a.port().to_be_bytes());
        }
        if let Some(relay) = &self.relay {
            out.extend(relay.url.strip_prefix("https://").unwrap_or(&relay.url).as_bytes());
            out.push(b'\n');
            out.extend(relay.token.as_deref().unwrap_or("").as_bytes());
        }
        // QR codes have a compact form for capital letters and digits.
        Ok(format!("{PREFIX}{}", BASE32_NOPAD.encode(&out)))
    }

    fn decode(text: &str) -> Option<Invite> {
        let bytes = BASE32_NOPAD.decode(text.trim().strip_prefix(PREFIX)?.as_bytes()).ok()?;
        let (id, rest) = bytes.split_first_chunk::<32>()?;
        let (secret, rest) = rest.split_first_chunk::<16>()?;
        let (count, mut rest) = rest.split_first()?;
        let mut addrs = Vec::new();
        for _ in 0..*count {
            let ([a, b, c, d, p, q], more) = rest.split_first_chunk::<6>()?;
            addrs.push(SocketAddrV4::new([*a, *b, *c, *d].into(), u16::from_be_bytes([*p, *q])));
            rest = more;
        }
        let relay = match std::str::from_utf8(rest).ok()? {
            "" => None,
            text => {
                let (url, token) = text.split_once('\n')?;
                let url = if url.contains("://") { url.into() } else { format!("https://{url}") };
                Some(Relay { url, token: (!token.is_empty()).then(|| token.into()) })
            }
        };
        Some(Invite { id: EndpointId::from_bytes(id).ok()?, secret: HEXLOWER.encode(secret), addrs, relay })
    }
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
    Invite::decode(text).ok_or("Bu, MWT Tools eşleme kodu değil.".into())
}

impl Link {
    /// Text for a new QR code. Any earlier code stops working.
    pub fn invite(&self) -> Result<String, String> {
        let secret = random_hex()[..32].to_string();
        *self.0.invite.lock().unwrap() = Some(Open { secret: secret.clone(), until: Instant::now() + INVITE_LIFETIME });
        let invite = Invite {
            id: self.id(),
            secret,
            addrs: {
                let mut v4: Vec<SocketAddrV4> =
                    self.own_addrs().into_iter().filter_map(|a| if let SocketAddr::V4(a) = a { Some(a) } else { None }).collect();
                // Pairing usually happens on a shared network.
                v4.sort_by_key(|a| !a.ip().is_private());
                v4.truncate(2);
                v4
            },
            relay: self.relay(),
        };
        let text = invite.encode()?;
        tokio::spawn(self.clone().knock(invite.secret));
        Ok(text)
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
                let _ = tokio::time::timeout(Duration::from_secs(1), crate::connect(&self.0.endpoint, nobody, PAIR_ALPN)).await;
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
            let request = proto::receive_pairing(&mut recv).await?;
            let about = request.about.clone();
            let reply = match self.check_pairing(id, request) {
                Ok(name) => {
                    self.learn_relay(&about).await;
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
            let mut addr = EndpointAddr::new(invite.id).with_addrs(invite.addrs.iter().map(|a| TransportAddr::Ip((*a).into())));
            if let Some(url) = invite.relay.as_ref().and_then(|r| r.url.parse().ok()) {
                addr = addr.with_relay_url(url);
            }
            let work = async {
                let conn = crate::connect(&self.0.endpoint, addr, PAIR_ALPN).await.ok_or(FAILED)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invites_survive_the_code_and_stay_small() {
        let mut invite = Invite {
            id: iroh::SecretKey::generate().public(),
            secret: "0f".repeat(16),
            addrs: vec!["192.168.1.5:47821".parse().unwrap(), "10.0.0.2:47821".parse().unwrap()],
            relay: None,
        };
        let text = invite.encode().unwrap();
        assert!(text.len() < 110, "{}", text.len());
        assert_eq!(parse_invite(&text).unwrap(), invite);
        invite.relay = Some(Relay { url: "https://relay.example.com".into(), token: Some("ab".repeat(16)) });
        assert_eq!(parse_invite(&invite.encode().unwrap()).unwrap(), invite);
        for bad in ["", "MWT1:", "MWT1:AAAA", "https://example.com", &text[..60]] {
            assert!(parse_invite(bad).is_err());
        }
    }
}
