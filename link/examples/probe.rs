//! Shows over time how a paired device is reached, with the network
//! library's own log (RUST_LOG). Runs on a copy of a device's folder, while
//! the app that owns it is closed:
//!
//!     probe <folder with key and peers.json> [seconds] [gateway] [MB]
//!
//! With a size, it also copies a made-up file of so many MB into a new folder
//! on the phone, never over mobile data, and deletes that folder again.

use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use mwt_link::*;

struct Quiet(Option<IpAddr>);

impl Host for Quiet {
    fn event(&self, _: Event) {}
    fn metered(&self) -> bool {
        false
    }
    fn places(&self) -> Vec<Place> {
        vec![]
    }
    fn visible(&self, _: &Path) -> bool {
        false
    }
    fn neighbours(&self) -> Vec<IpAddr> {
        self.0.into_iter().collect()
    }
}

#[tokio::main]
async fn main() -> Result<(), String> {
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::from_default_env()).with_writer(std::io::stderr).init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dir = PathBuf::from(&args[0]);
    let seconds: u64 = args.get(1).map_or(30, |s| s.parse().unwrap());
    let config = Config {
        settings: Settings { name: std::fs::read_to_string("/etc/hostname").unwrap_or_default().trim().into(), inbox: dir.join("inbox"), ask_above: ASK_ABOVE },
        kind: Kind::Pc,
        secret_key: std::fs::read(dir.join("key")).map_err(|e| e.to_string())?.try_into().unwrap(),
        store: dir.join("peers.json"),
        port: PORT,
    };
    let start = Instant::now();
    let link = Link::start(config, Quiet(args.get(2).and_then(|a| a.parse().ok()))).await?;
    let id = link.peers()[0].id;
    while start.elapsed() < Duration::from_secs(seconds) {
        let at = Instant::now();
        let route = link.ping(id).await;
        println!("{:6.1}s  {route:?} after {:?}", start.elapsed().as_secs_f32(), at.elapsed());
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    if let Some(size) = args.get(3) {
        let bytes = size.parse::<usize>().unwrap() << 20;
        let file = dir.join("deneme.bin");
        std::fs::write(&file, vec![7u8; bytes]).map_err(|e| e.to_string())?;
        let root = link.places(id).await?.first().ok_or("no storage")?.path.clone();
        let name = format!("mwt-tools-deneme-{}", std::process::id());
        link.make_dir(id, &root, &name).await?;
        let (sources, errors) = expand(&[slashed(&file).unwrap()]);
        let options = Options { on_conflict: OnConflict::KeepBoth, allow_mobile: false };
        let at = Instant::now();
        let sending = link.send(id, 1, sources, errors, Some(format!("{root}/{name}")), options);
        tokio::pin!(sending);
        let result = loop {
            tokio::select! {
                r = &mut sending => break r,
                _ = tokio::time::sleep(Duration::from_millis(500)) => println!("copying: {:?}", link.ping(id).await),
            }
        };
        println!("{result:?} in {:?}", at.elapsed());
        let made = link.list(id, &root).await?.into_iter().filter(|e| e.name == name).collect();
        println!("cleaned up: {:?}", link.delete(id, 2, made, None, false).await);
    }
    link.stop().await;
    Ok(())
}
