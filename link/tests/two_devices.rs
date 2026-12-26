//! Two devices in one process, talking over the real network stack.

use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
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
    /// Makes a device answer late, in seconds.
    slow: Arc<AtomicU64>,
}

impl Host for TestHost {
    fn event(&self, event: Event) {
        self.events.lock().unwrap().push(event);
    }
    fn metered(&self) -> bool {
        self.metered.load(SeqCst)
    }
    fn places(&self) -> Vec<Place> {
        std::thread::sleep(Duration::from_secs(self.slow.load(SeqCst)));
        vec![Place { name: "Ev".into(), path: slashed(&self.root).unwrap() }]
    }
    fn visible(&self, path: &Path) -> bool {
        path.starts_with(self.root.canonicalize().unwrap())
    }
    fn neighbours(&self) -> Vec<IpAddr> {
        vec![Ipv4Addr::LOCALHOST.into()]
    }
}

const KEEP: Options = Options { on_conflict: OnConflict::KeepBoth, allow_mobile: false };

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
        let host = TestHost { root: dir.path().join("files"), events: Default::default(), metered: Default::default(), slow: Default::default() };
        let key = new_secret_key();
        let link = Self::link(kind, key, &dir, &host).await;
        Device { link, host, dir, key }
    }

    async fn link(kind: Kind, secret_key: [u8; 32], dir: &tempfile::TempDir, host: &TestHost) -> Link {
        Self::link_on(0, kind, secret_key, dir, host).await
    }

    async fn link_on(port: u16, kind: Kind, secret_key: [u8; 32], dir: &tempfile::TempDir, host: &TestHost) -> Link {
        let config = Config {
            settings: Settings { name: format!("{kind:?}"), inbox: dir.path().join("inbox"), ask_above: ASK_ABOVE },
            kind,
            secret_key,
            store: dir.path().join("peers.json"),
            port,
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
        let r = phone.link.send(pc.link.id(), 1, sources, errors, None, KEEP).await.unwrap();
        assert_eq!(r, Outcome::Done { copied: 1, skipped: 0, errors: vec![] });
    }
    assert!(std::fs::read(pc.inbox("şöyle böyle.jpg")).unwrap() == big);
    assert!(std::fs::read(pc.inbox("şöyle böyle (2).jpg")).unwrap() == big);
    let (sources, errors) = expand(&[slashed(&phone.host.root.join("Tatil")).unwrap()]);
    phone.link.send(pc.link.id(), 2, sources, errors, None, KEEP).await.unwrap();
    assert!(pc.inbox("Tatil/boş klasör/x").is_file());

    // Computer <- phone, whole folder, twice.
    let id = phone.link.id();
    let root = pc.link.places(id).await.unwrap()[0].path.clone();
    let items = pc.link.list(id, &root).await.unwrap();
    let dest = tempfile::tempdir().unwrap();
    for _ in 0..2 {
        let r = pc.link.fetch(id, 3, items.clone(), dest.path(), KEEP).await.unwrap();
        assert_eq!(r, Outcome::Done { copied: 2, skipped: 0, errors: vec![] });
    }
    assert!(std::fs::read(dest.path().join("Tatil/şöyle böyle (2).jpg")).unwrap() == big);
    assert!(dest.path().join("Tatil/boş klasör/x").is_file());
    assert_eq!(std::fs::read_dir(dest.path()).unwrap().count(), 1);

    // Names cannot lead out of the inbox.
    let bad = Source { name: "../../kaçak.txt".into(), mtime: 0, size: Some(big.len() as u64), from: From::Path(foto.into()) };
    phone.link.send(pc.link.id(), 4, vec![bad], vec![], None, KEEP).await.unwrap();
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
    let r = phone.link.send(pc.link.id(), 9, sources, vec![], None, KEEP).await;
    assert_eq!(r.unwrap_err(), "İptal edildi.");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(std::fs::read_dir(pc.inbox("")).unwrap().count(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn unpairing_reaches_the_other_device() {
    let (pc, phone) = (Device::new(Kind::Pc).await, Device::new(Kind::Phone).await);
    pair(&pc, &phone, &Finger::new()).await.unwrap();
    assert_eq!(phone.link.ping(pc.link.id()).await.unwrap(), Route::Local);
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

async fn entries(from: &Device, of: &Device, path: &str) -> Vec<Entry> {
    from.link.list(of.link.id(), path).await.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn asks_before_replacing() {
    let (pc, phone) = (Device::new(Kind::Pc).await, Device::new(Kind::Phone).await);
    pair(&pc, &phone, &Finger::new()).await.unwrap();
    let id = phone.link.id();
    let root = slashed(&phone.host.root).unwrap();
    phone.file("a.txt", b"eski");
    let new = [pc.file("a.txt", b"yeni"), pc.file("b.txt", b"b")];
    let send = |on_conflict| {
        let (sources, errors) = expand(&new);
        pc.link.send(id, 1, sources, errors, Some(root.clone()), Options { on_conflict, allow_mobile: false })
    };
    let read = |name: &str| std::fs::read_to_string(phone.host.root.join(name)).unwrap();

    assert_eq!(send(OnConflict::Ask).await.unwrap(), Outcome::Conflicts { count: 1, names: vec!["a.txt".into()] });
    assert_eq!(std::fs::read_dir(&phone.host.root).unwrap().count(), 1, "asking copies nothing");
    assert_eq!(send(OnConflict::Skip).await.unwrap(), Outcome::Done { copied: 1, skipped: 1, errors: vec![] });
    assert_eq!((read("a.txt"), read("b.txt")), ("eski".into(), "b".into()));
    send(OnConflict::KeepBoth).await.unwrap();
    assert_eq!((read("a.txt"), read("a (2).txt")), ("eski".into(), "yeni".into()));
    send(OnConflict::Overwrite).await.unwrap();
    assert_eq!(read("a.txt"), "yeni");

    // The same in the other direction.
    pc.file("a.txt", b"bilgisayardaki");
    let items = entries(&pc, &phone, &root).await;
    let ask = Options { on_conflict: OnConflict::Ask, allow_mobile: false };
    let r = pc.link.fetch(id, 2, items.clone(), &pc.host.root, ask).await.unwrap();
    assert!(matches!(r, Outcome::Conflicts { count: 2, .. }), "{r:?}");
    assert_eq!(std::fs::read(pc.host.root.join("a.txt")).unwrap(), b"bilgisayardaki");
    pc.link.fetch(id, 2, items, &pc.host.root, Options { on_conflict: OnConflict::Overwrite, allow_mobile: false }).await.unwrap();
    assert_eq!(std::fs::read(pc.host.root.join("a.txt")).unwrap(), b"yeni");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_computer_manages_the_phone_but_not_the_other_way() {
    let (pc, phone) = (Device::new(Kind::Pc).await, Device::new(Kind::Phone).await);
    let finger = Finger::new();
    pair(&pc, &phone, &finger).await.unwrap();
    let id = phone.link.id();
    let root = slashed(&phone.host.root).unwrap();
    phone.file("Tatil/1.jpg", b"bir");
    phone.file("Tatil/alt/2.jpg", b"iki");
    phone.file("kalan.txt", b"kalan");

    pc.link.make_dir(id, &root, "Yeni").await.unwrap();
    assert!(pc.link.make_dir(id, &root, "Yeni").await.is_err());
    assert!(pc.link.make_dir(id, &root, "../kaçak").await.is_err());
    pc.link.rename(id, &format!("{root}/Yeni"), "yeni").await.unwrap();
    assert!(pc.link.rename(id, &format!("{root}/yeni"), "kalan.txt").await.is_err());
    assert!(pc.link.rename(id, &root, "başka").await.is_err(), "never the storage itself");
    assert!(phone.host.root.join("yeni").is_dir());

    // With a backup: everything is copied, then deleted.
    let backup = pc.dir.path().join("yedek/1");
    let pick = |all: Vec<Entry>, name: &str| all.into_iter().filter(|e| e.name == name).collect::<Vec<_>>();
    let holiday = pick(entries(&pc, &phone, &root).await, "Tatil");
    pc.link.delete(id, 3, holiday.clone(), Some(&backup), false).await.unwrap();
    assert!(!phone.host.root.join("Tatil").exists());
    assert_eq!(std::fs::read(backup.join("Tatil/alt/2.jpg")).unwrap(), b"iki");
    assert!(phone.host.root.join("kalan.txt").exists());
    assert!(pc.link.delete(id, 3, holiday, Some(&backup), false).await.is_err(), "an old backup is never reused");

    // What cannot be backed up is not deleted, and leaves no half backup.
    #[cfg(unix)]
    {
        phone.file("Gizemli/x", b"x");
        std::os::unix::net::UnixListener::bind(phone.host.root.join("Gizemli/soket")).unwrap();
        let odd = pick(entries(&pc, &phone, &root).await, "Gizemli");
        let second = pc.dir.path().join("yedek/2");
        assert!(pc.link.delete(id, 4, odd, Some(&second), false).await.unwrap_err().contains("hiçbir şey silinmedi"));
        assert!(phone.host.root.join("Gizemli/x").exists());
    }

    // The phone cannot do any of this, not even after a fingerprint.
    pc.file("önemli.txt", b"x");
    unlock(&pc, &phone, &finger).await.unwrap();
    let pc_root = slashed(&pc.host.root).unwrap();
    let mine = entries(&phone, &pc, &pc_root).await;
    assert!(phone.link.delete(pc.link.id(), 5, mine, None, false).await.is_err());
    assert!(phone.link.rename(pc.link.id(), &format!("{pc_root}/önemli.txt"), "y").await.is_err());
    assert!(phone.link.make_dir(pc.link.id(), &pc_root, "y").await.is_err());
    let (sources, _) = expand(&[slashed(&phone.host.root.join("kalan.txt")).unwrap()]);
    let r = phone.link.send(pc.link.id(), 6, sources, vec![], Some(pc_root), KEEP).await.unwrap();
    assert!(matches!(r, Outcome::Done { copied: 0, .. }), "{r:?}");
    assert!(pc.host.root.join("önemli.txt").exists());
}

/// Deleting thousands of files takes a phone longer than any other answer.
#[tokio::test(flavor = "multi_thread")]
async fn a_long_delete_is_not_an_error() {
    let (pc, phone) = (Device::new(Kind::Pc).await, Device::new(Kind::Phone).await);
    pair(&pc, &phone, &Finger::new()).await.unwrap();
    phone.file("a.txt", b"a");
    let root = slashed(&phone.host.root).unwrap();
    let items = entries(&pc, &phone, &root).await;
    phone.host.slow.store(35, SeqCst);
    let r = pc.link.delete(phone.link.id(), 1, items, None, false).await;
    assert_eq!(r, Ok(Outcome::Done { copied: 1, skipped: 0, errors: vec![] }));
    assert!(!phone.host.root.join("a.txt").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_computer_learns_the_relay_from_the_phone() {
    let (old, new, phone) = (Device::new(Kind::Pc).await, Device::new(Kind::Pc).await, Device::new(Kind::Phone).await);
    // Nothing listens there, which must not get in the way.
    let relay = Relay { url: "https://127.0.0.1:1/".into(), token: Some("x".into()) };
    old.link.set_relay(Some(relay.clone())).await.unwrap();
    let finger = Finger::new();
    pair(&old, &phone, &finger).await.unwrap();
    assert_eq!(phone.link.relay(), Some(relay.clone()));
    pair(&new, &phone, &finger).await.unwrap();
    assert_eq!(new.link.relay(), Some(relay.clone()));
    assert_eq!(phone.link.relay(), Some(relay));
}

#[tokio::test(flavor = "multi_thread")]
async fn searches_in_subfolders() {
    let (pc, phone) = (Device::new(Kind::Pc).await, Device::new(Kind::Phone).await);
    let finger = Finger::new();
    pair(&pc, &phone, &finger).await.unwrap();
    pc.file("a/b/İSTANBUL gezisi.txt", b"x");
    pc.file("ıstanbul.jpg", b"x");
    pc.file(".gizli/istanbul.txt", b"x");
    pc.file("ankara.txt", b"x");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&pc.host.root, pc.host.root.join("a/döngü")).unwrap();
    let (id, root) = (pc.link.id(), slashed(&pc.host.root).unwrap());
    assert_eq!(phone.link.search(id, &root, "istanbul", false).await.unwrap_err(), LOCKED);
    unlock(&pc, &phone, &finger).await.unwrap();
    let names = |f: Found| f.entries.into_iter().map(|e| e.name).collect::<Vec<_>>();
    let found = phone.link.search(id, &root, " istanbul", false).await.unwrap();
    assert!(found.complete);
    assert_eq!(names(found), ["ıstanbul.jpg", "İSTANBUL gezisi.txt"]);
    assert_eq!(names(phone.link.search(id, &root, "istanbul", true).await.unwrap()).len(), 3);
    assert!(phone.link.search(id, "/etc", "a", false).await.is_err());
    assert!(phone.link.search(id, &root, " ", false).await.is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn other_devices_at_an_old_address_do_not_get_in_the_way() {
    let (pc, phone, other) = (Device::new(Kind::Pc).await, Device::new(Kind::Phone).await, Device::new(Kind::Phone).await);
    pair(&pc, &phone, &Finger::new()).await.unwrap();
    // The stranger's address, found by pairing with it from a throwaway device.
    let helper = Device::new(Kind::Pc).await;
    pair(&helper, &other, &Finger::new()).await.unwrap();
    let mut wrong: Vec<_> = helper.link.peers()[0].addrs.clone();
    // The phone itself, as happens behind a shared internet address.
    let own = std::net::UdpSocket::bind("0.0.0.0:0").unwrap().local_addr().unwrap().port();
    wrong.push((Ipv4Addr::LOCALHOST, own).into());

    phone.link.stop().await;
    let file = phone.dir.path().join("peers.json");
    let mut saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    let addrs = saved["peers"][0]["addrs"].as_array_mut().unwrap();
    addrs.splice(0..0, wrong.iter().map(|a| a.to_string().into()));
    std::fs::write(&file, saved.to_string()).unwrap();
    let again = Device::link_on(own, Kind::Phone, phone.key, &phone.dir, &phone.host).await;
    for _ in 0..3 {
        again.ping(pc.link.id()).await.unwrap();
    }
}
/// Stands in for adb: a byte stream between both devices, not faster than
/// about 40 MB/s, that ends for both when the cable is pulled out.
fn plug(pc: &Device, phone: &Device) -> tokio::task::JoinHandle<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let ((a, mut a2), (b, mut b2)) = (tokio::io::duplex(64 * 1024), tokio::io::duplex(64 * 1024));
    let (pc, phone) = (pc.link.clone(), phone.link.clone());
    tokio::spawn(async move { pc.plug_in(a).await });
    tokio::spawn(async move { phone.accept_cable(b).await });
    tokio::spawn(async move {
        let (mut x, mut y) = (vec![0; 64 * 1024], vec![0; 64 * 1024]);
        loop {
            tokio::select! {
                n = a2.read(&mut x) => match n { Ok(n) if n > 0 => b2.write_all(&x[..n]).await.unwrap(), _ => return },
                n = b2.read(&mut y) => match n { Ok(n) if n > 0 => a2.write_all(&y[..n]).await.unwrap(), _ => return },
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
}

async fn wait_for_route(from: &Device, to: &Device, route: Route) {
    for _ in 0..100 {
        if from.link.ping(to.link.id()).await == Ok(route) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("no {route:?}");
}

fn progress(host: &TestHost) -> u64 {
    let events = host.events.lock().unwrap();
    events.iter().rev().find_map(|e| if let Event::Progress { done_bytes, .. } = e { Some(*done_bytes) } else { None }).unwrap_or(0)
}

fn contents(len: usize) -> Vec<u8> {
    // Every place looks different, so that a shifted or repeated piece shows.
    (0..len as u64 / 8).flat_map(|i| i.wrapping_mul(0x9e37_79b9_7f4a_7c15).to_le_bytes()).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_cable_goes_first_and_keeps_the_rules() {
    let (pc, phone) = (Device::new(Kind::Pc).await, Device::new(Kind::Phone).await);
    let finger = Finger::new();
    pair(&pc, &phone, &finger).await.unwrap();
    pc.file("gizli.txt", b"merhaba");
    let root = slashed(&pc.host.root).unwrap();
    assert_eq!(phone.link.ping(pc.link.id()).await, Ok(Route::Local));

    let cable = plug(&pc, &phone);
    wait_for_route(&pc, &phone, Route::Cable).await;
    wait_for_route(&phone, &pc, Route::Cable).await;
    assert!(pc.host.events.lock().unwrap().iter().any(|e| matches!(e, Event::Route)));
    assert_eq!(phone.link.list(pc.link.id(), &root).await.unwrap_err(), LOCKED);
    assert!(unlock(&pc, &phone, &Finger::new()).await.is_err());
    unlock(&pc, &phone, &finger).await.unwrap();
    assert_eq!(phone.link.list(pc.link.id(), &root).await.unwrap().len(), 1);

    // No question about mobile data.
    phone.host.metered.store(true, SeqCst);
    let big = contents(60 << 20);
    let (sources, errors) = expand(&[phone.file("a.bin", &big)]);
    let r = phone.link.send(pc.link.id(), 1, sources, errors, None, KEEP).await.unwrap();
    assert_eq!(r, Outcome::Done { copied: 1, skipped: 0, errors: vec![] });
    assert!(std::fs::read(pc.inbox("a.bin")).unwrap() == big);

    cable.abort();
    wait_for_route(&pc, &phone, Route::Local).await;
    wait_for_route(&phone, &pc, Route::Local).await;

    // A stranger's cable leads nowhere.
    let stranger = Device::new(Kind::Phone).await;
    plug(&pc, &stranger);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(pc.link.ping(phone.link.id()).await, Ok(Route::Local));
    assert!(stranger.link.peers().is_empty());

    // Unpairing works through it too.
    plug(&pc, &phone);
    wait_for_route(&pc, &phone, Route::Cable).await;
    pc.link.unpair(phone.link.id()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(phone.link.peers().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_copy_survives_plugging_and_unplugging() {
    let (pc, phone) = (Device::new(Kind::Pc).await, Device::new(Kind::Phone).await);
    pair(&pc, &phone, &Finger::new()).await.unwrap();
    // The answer to a question about the network would take a while.
    let big = contents(300 << 20);
    let path = phone.file("büyük.bin", &big);
    let dest = tempfile::tempdir().unwrap();

    for to_pc_inbox in [true, false] {
        let mut cable = plug(&pc, &phone);
        wait_for_route(&phone, &pc, Route::Cable).await;
        let (a, b) = (phone.link.clone(), pc.link.clone());
        let (pc_id, phone_id, path, dir) = (pc.link.id(), phone.link.id(), path.clone(), dest.path().to_path_buf());
        let host = if to_pc_inbox { phone.host.clone() } else { pc.host.clone() };
        host.events.lock().unwrap().clear();
        let copy = tokio::spawn(async move {
            if to_pc_inbox {
                let (sources, errors) = expand(&[path]);
                a.send(pc_id, 5, sources, errors, None, KEEP).await
            } else {
                let root = b.places(phone_id).await.unwrap()[0].path.clone();
                let items = b.list(phone_id, &root).await.unwrap();
                b.fetch(phone_id, 5, items, &dir, KEEP).await
            }
        });
        let mut reached = vec![];
        for _ in 0..2 {
            let from = progress(&host);
            while progress(&host) < from + (15 << 20) && !copy.is_finished() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            reached.push(progress(&host));
            cable.abort();
            tokio::time::sleep(Duration::from_millis(50)).await;
            cable = plug(&pc, &phone);
        }
        let r = copy.await.unwrap().unwrap();
        assert_eq!(r, Outcome::Done { copied: 1, skipped: 0, errors: vec![] });
        assert!(reached[0] < big.len() as u64, "{reached:?}");
        let got = if to_pc_inbox { pc.inbox("büyük.bin") } else { dest.path().join("büyük.bin") };
        assert!(std::fs::read(&got).unwrap() == big, "damaged");
        assert_eq!(std::fs::read_dir(got.parent().unwrap()).unwrap().count(), 1, "no half files, no second copy");
        cable.abort();
        wait_for_route(&phone, &pc, Route::Local).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_changed_file_is_never_mixed() {
    let (pc, phone) = (Device::new(Kind::Pc).await, Device::new(Kind::Phone).await);
    pair(&pc, &phone, &Finger::new()).await.unwrap();
    let (old, new) = (vec![1u8; 200 << 20], vec![2u8; 200 << 20]);
    let path = phone.file("a.bin", &old);
    let cable = plug(&pc, &phone);
    wait_for_route(&pc, &phone, Route::Cable).await;
    let root = slashed(&phone.host.root).unwrap();
    let items = entries(&pc, &phone, &root).await;
    let dest = tempfile::tempdir().unwrap();
    let (link, id, dir) = (pc.link.clone(), phone.link.id(), dest.path().to_path_buf());
    let copy = tokio::spawn(async move { link.fetch(id, 5, items, &dir, KEEP).await });
    while progress(&pc.host) < 10 << 20 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // Replaced by another file, as apps do when they save.
    std::fs::write(phone.host.root.join("b.bin"), &new).unwrap();
    let file = std::fs::File::options().write(true).open(phone.host.root.join("b.bin")).unwrap();
    file.set_modified(std::time::SystemTime::now() + Duration::from_secs(60)).unwrap();
    std::fs::rename(phone.host.root.join("b.bin"), &path).unwrap();
    assert!(!copy.is_finished(), "too fast for this test");
    cable.abort();
    copy.await.unwrap().unwrap();
    assert!(std::fs::read(dest.path().join("a.bin")).unwrap() == new);
}
