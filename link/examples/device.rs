//! A device without a screen, to try real networks between two machines:
//!
//!     device pc <folder>              prints a pairing code and waits
//!     device phone <folder> <code>    pairs, then copies a test file both ways
//!
//! Only files inside <folder> are touched. With MWT_METERED=1, the device says
//! that it is on mobile data, and copies do not use that without asking.

use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use mwt_link::*;
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair};

fn metered() -> bool {
    std::env::var("MWT_METERED").is_ok_and(|v| v == "1")
}

struct Screenless(PathBuf);

impl Host for Screenless {
    fn event(&self, event: Event) {
        if !matches!(event, Event::Progress { .. } | Event::Busy { .. }) {
            println!("{event:?}");
        }
    }
    fn metered(&self) -> bool {
        metered()
    }
    fn places(&self) -> Vec<Place> {
        vec![Place { name: "Deneme".into(), path: slashed(&self.0).unwrap() }]
    }
    fn visible(&self, path: &Path) -> bool {
        path.starts_with(&self.0)
    }
    fn neighbours(&self) -> Vec<IpAddr> {
        std::env::var("MWT_NEIGHBOUR").ok().and_then(|ip| ip.parse().ok()).into_iter().collect()
    }
}

#[tokio::main]
async fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let kind = if args[0] == "pc" { Kind::Pc } else { Kind::Phone };
    let dir = PathBuf::from(&args[1]).canonicalize().map_err(|e| e.to_string())?;
    let config = Config {
        settings: Settings { name: format!("deneme-{}", args[0]), inbox: dir.join("inbox"), ask_above: ASK_ABOVE },
        kind,
        secret_key: new_secret_key(),
        store: dir.join("peers.json"),
        port: PORT,
    };
    let link = Link::start(config, Screenless(dir.clone())).await?;
    if let (Ok(url), token) = (std::env::var("MWT_RELAY"), std::env::var("MWT_RELAY_TOKEN").ok()) {
        link.set_relay(Some(Relay { url, token })).await?;
    }
    for _ in 0..15 {
        tokio::time::sleep(Duration::from_secs(1)).await;
        if link.relay_state().is_none_or(|r| r.connected) {
            break;
        }
    }
    if kind == Kind::Pc {
        println!("relay: {:?}\n{}", link.relay_state(), link.invite()?);
        std::future::pending::<()>().await;
    }

    let rng = SystemRandom::new();
    let doc = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng).unwrap();
    let finger = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, doc.as_ref(), &rng).unwrap();
    let sign = |m: &[u8]| finger.sign(&rng, m).unwrap().as_ref().to_vec();

    let invite = parse_invite(&args[2])?;
    let at = Instant::now();
    link.pair(&invite, finger.public_key().as_ref(), &sign(&finger_challenge("pair", invite.id, link.id(), &invite.secret))).await?;
    println!("paired in {:?}", at.elapsed());
    let pc = invite.id;
    let challenge = link.unlock_challenge(pc).await?;
    link.unlock(pc, &sign(&challenge)).await?;
    println!("unlocked; relay: {:?}", link.relay_state());

    let options = Options { on_conflict: OnConflict::KeepBoth, allow_mobile: !metered() };
    let file = dir.join("deneme.bin");
    std::fs::write(&file, vec![7u8; 60_000_000]).map_err(|e| e.to_string())?;
    let (sources, errors) = expand(&[slashed(&file).unwrap()]);
    let at = Instant::now();
    println!("{:?}", link.send(pc, 1, sources, errors, None, options).await?);
    println!("sent 60 MB in {:?}", at.elapsed());
    let root = link.places(pc).await?[0].path.clone();
    let inbox = link.list(pc, &format!("{root}/inbox")).await?;
    let at = Instant::now();
    println!("{:?}", link.fetch(pc, 2, inbox, &dir, options).await?);
    println!("fetched in {:?}", at.elapsed());
    link.stop().await;
    Ok(())
}
