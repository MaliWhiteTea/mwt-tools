//! Two devices in one process, talking over the real network stack.

use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mwt_link::*;
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair};

#[derive(Clone)]
struct TestHost {
    root: PathBuf,
    events: Arc<Mutex<Vec<Event>>>,
    metered: Arc<AtomicBool>,
}

impl Host for TestHost {
    fn event(&self, event: Event) {
        self.events.lock().unwrap().push(event);
    }
    fn metered(&self) -> bool {
        self.metered.load(SeqCst)
    }
    fn places(&self) -> Vec<Place> {
        vec![Place { name: "Ev".into(), path: slashed(&self.root).unwrap() }]
    }
    fn visible(&self, path: &Path) -> bool {
        path.starts_with(self.root.canonicalize().unwrap())
    }
    fn neighbours(&self) -> Vec<IpAddr> {
        vec![Ipv4Addr::LOCALHOST.into()]
    }
}

struct Device {
    link: Link,
    host: TestHost,
    dir: tempfile::TempDir,
    key: [u8; 32],
}

impl Device {
    async fn new(kind: Kind) -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("files")).unwrap();
        let host = TestHost { root: dir.path().join("files"), events: Default::default(), metered: Default::default() };
        let key = new_secret_key();
        let link = Self::link(kind, key, &dir, &host).await;
        Device { link, host, dir, key }
    }

    async fn link(kind: Kind, secret_key: [u8; 32], dir: &tempfile::TempDir, host: &TestHost) -> Link {
        let config = Config {
            name: format!("{kind:?}"),
            kind,
            secret_key,
            store: dir.path().join("peers.json"),
            inbox: dir.path().join("inbox"),
            port: 0,
        };
        Link::start(config, host.clone()).await.unwrap()
    }

    fn file(&self, name: &str, bytes: &[u8]) -> String {
        let path = self.host.root.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, bytes).unwrap();
        slashed(&path).unwrap()
    }

    fn inbox(&self, name: &str) -> PathBuf {
        self.dir.path().join("inbox").join(name)
    }
}

/// Stands in for the fingerprint key in the phone's secure hardware.
struct Finger(EcdsaKeyPair);

impl Finger {
    fn new() -> Self {
        let rng = SystemRandom::new();
        let doc = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng).unwrap();
        Finger(EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, doc.as_ref(), &rng).unwrap())
    }
    fn public(&self) -> &[u8] {
        self.0.public_key().as_ref()
    }
    fn sign(&self, message: &[u8]) -> Vec<u8> {
        self.0.sign(&SystemRandom::new(), message).unwrap().as_ref().to_vec()
    }
}

async fn pair(pc: &Device, phone: &Device, finger: &Finger) -> Result<(), String> {
    let invite = parse_invite(&pc.link.invite()?)?;
    pair_with(&invite, phone, finger).await
}

async fn pair_with(invite: &Invite, phone: &Device, finger: &Finger) -> Result<(), String> {
    let message = finger_challenge("pair", invite.id, phone.link.id(), &invite.secret);
    phone.link.pair(invite, finger.public(), &finger.sign(&message)).await
}

async fn unlock(pc: &Device, phone: &Device, finger: &Finger) -> Result<(), String> {
    let message = phone.link.unlock_challenge(pc.link.id()).await?;
    phone.link.unlock(pc.link.id(), &finger.sign(&message)).await
}

#[tokio::test(flavor = "multi_thread")]
async fn pairs_once_and_needs_the_fingerprint() {
    let (pc, phone, stranger) = (Device::new(Kind::Pc).await, Device::new(Kind::Phone).await, Device::new(Kind::Phone).await);
    let finger = Finger::new();
    pc.file("gizli.txt", b"merhaba");
    let root = slashed(&pc.host.root).unwrap();

    // A code works once, and only with a valid fingerprint signature.
    let invite = parse_invite(&pc.link.invite().unwrap()).unwrap();
    assert!(phone.link.pair(&invite, finger.public(), &finger.sign(b"something else")).await.is_err());
    assert!(phone.link.peers().is_empty() && pc.link.peers().is_empty());
    pair_with(&invite, &phone, &finger).await.unwrap();
    assert!(pair_with(&invite, &stranger, &Finger::new()).await.unwrap_err().contains("süresi"));
    assert_eq!(pc.link.peers().len(), 1);
    assert_eq!(phone.link.peers()[0].name, "Pc");

    // Browsing the computer is refused until the fingerprint is shown.
    let id = pc.link.id();
    assert_eq!(phone.link.list(id, &root).await.unwrap_err(), LOCKED);
    assert_eq!(phone.link.places(id).await.unwrap_err(), LOCKED);
    assert_eq!(phone.link.read(id, &format!("{root}/gizli.txt"), 100).await.unwrap_err(), LOCKED);
    assert!(unlock(&pc, &phone, &Finger::new()).await.is_err(), "another finger key must not work");
    assert_eq!(phone.link.list(id, &root).await.unwrap_err(), LOCKED);
    unlock(&pc, &phone, &finger).await.unwrap();
    assert_eq!(phone.link.list(id, &root).await.unwrap()[0].name, "gizli.txt");
    assert_eq!(phone.link.read(id, &format!("{root}/gizli.txt"), 100).await.unwrap(), b"merhaba");

    // A signature cannot be used twice, and locking works at once.
    let message = phone.link.unlock_challenge(id).await.unwrap();
    let signature = finger.sign(&message);
    phone.link.unlock(id, &signature).await.unwrap();
    phone.link.lock().await;
    assert!(phone.link.unlock(id, &signature).await.is_err());
    assert_eq!(phone.link.list(id, &root).await.unwrap_err(), LOCKED);

    // Outside of what the host shows, nothing is reachable, also not by link.
    unlock(&pc, &phone, &finger).await.unwrap();
    assert!(phone.link.list(id, "/etc").await.is_err());
    assert!(phone.link.list(id, &format!("{root}/../inbox")).await.is_err());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("/etc/passwd", pc.host.root.join("kaçış")).unwrap();
        assert!(phone.link.read(id, &format!("{root}/kaçış"), 100_000).await.is_err());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn copies_both_ways_without_overwriting() {
    let (pc, phone) = (Device::new(Kind::Pc).await, Device::new(Kind::Phone).await);
    let finger = Finger::new();
    pair(&pc, &phone, &finger).await.unwrap();
    let big: Vec<u8> = (0..20_000_000u32).map(|i| (i * 7 % 251) as u8).collect();

    // Phone -> computer needs no fingerprint. A second copy gets a new name.
    let foto = phone.file("Tatil/şöyle böyle.jpg", &big);
    phone.file("Tatil/boş klasör/x", b"");
    for _ in 0..2 {
        let (sources, errors) = expand(std::slice::from_ref(&foto));
        let r = phone.link.send(pc.link.id(), 1, sources, errors, false).await.unwrap();
        assert_eq!(r, Outcome::Done { copied: 1, errors: vec![] });
    }
    assert!(std::fs::read(pc.inbox("şöyle böyle.jpg")).unwrap() == big);
    assert!(std::fs::read(pc.inbox("şöyle böyle (2).jpg")).unwrap() == big);
    let (sources, errors) = expand(&[slashed(&phone.host.root.join("Tatil")).unwrap()]);
    phone.link.send(pc.link.id(), 2, sources, errors, false).await.unwrap();
    assert!(pc.inbox("Tatil/boş klasör/x").is_file());

    // Computer <- phone, whole folder, twice.
    let id = phone.link.id();
    let root = pc.link.places(id).await.unwrap()[0].path.clone();
    let items = pc.link.list(id, &root).await.unwrap();
    let dest = tempfile::tempdir().unwrap();
    for _ in 0..2 {
        let r = pc.link.fetch(id, 3, items.clone(), dest.path(), false).await.unwrap();
        assert_eq!(r, Outcome::Done { copied: 2, errors: vec![] });
    }
    assert!(std::fs::read(dest.path().join("Tatil (2)/şöyle böyle.jpg")).unwrap() == big);
    assert!(dest.path().join("Tatil/boş klasör/x").is_file());
    assert_eq!(std::fs::read_dir(dest.path()).unwrap().count(), 2);

    // Names cannot lead out of the inbox.
    let bad = Source { name: "../../kaçak.txt".into(), mtime: 0, size: Some(big.len() as u64), from: From::Path(foto.into()) };
    phone.link.send(pc.link.id(), 4, vec![bad], vec![], false).await.unwrap();
    assert!(!pc.dir.path().join("kaçak.txt").exists() && !pc.dir.path().parent().unwrap().join("kaçak.txt").exists());

    let events = pc.host.events.lock().unwrap();
    assert!(events.iter().any(|e| matches!(e, Event::Received { from, .. } if from == "Phone")));
    assert!(matches!(events.iter().rev().find(|e| matches!(e, Event::Busy { .. })), Some(Event::Busy { active: 0 })));
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_leaves_no_half_file() {
    let (pc, phone) = (Device::new(Kind::Pc).await, Device::new(Kind::Phone).await);
    pair(&pc, &phone, &Finger::new()).await.unwrap();
    // Sparse, so it takes no room but long enough to copy.
    let path = phone.host.root.join("büyük.bin");
    std::fs::File::create(&path).unwrap().set_len(8 << 30).unwrap();
    let (sources, _) = expand(&[slashed(&path).unwrap()]);
    let link = phone.link.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(1500)).await;
        link.cancel(9);
    });
    let r = phone.link.send(pc.link.id(), 9, sources, vec![], true).await;
    assert_eq!(r.unwrap_err(), "İptal edildi.");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(std::fs::read_dir(pc.inbox("")).unwrap().count(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn unpairing_reaches_the_other_device() {
    let (pc, phone) = (Device::new(Kind::Pc).await, Device::new(Kind::Phone).await);
    pair(&pc, &phone, &Finger::new()).await.unwrap();
    phone.link.ping(pc.link.id()).await.unwrap();
    pc.link.unpair(phone.link.id()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(phone.link.peers().is_empty());

    // Also when the phone was away at that moment.
    pair(&pc, &phone, &Finger::new()).await.unwrap();
    phone.link.stop().await;
    pc.link.unpair(phone.link.id()).await.unwrap();
    let again = Device::link(Kind::Phone, phone.key, &phone.dir, &phone.host).await;
    assert_eq!(again.peers().len(), 1);
    assert!(again.ping(pc.link.id()).await.is_err());
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(again.peers().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn remembers_devices_after_a_restart() {
    let (pc, phone) = (Device::new(Kind::Pc).await, Device::new(Kind::Phone).await);
    pair(&pc, &phone, &Finger::new()).await.unwrap();
    pc.link.stop().await;
    let again = Device::link(Kind::Pc, pc.key, &pc.dir, &pc.host).await;
    // It listens on another port now and tells the phone about it.
    again.ping(phone.link.id()).await.unwrap();
    phone.link.ping(again.id()).await.unwrap();
}
