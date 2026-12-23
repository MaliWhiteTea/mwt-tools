//! Lets paired phones talk through a USB cable as soon as one is plugged in.
//! adb only carries the bytes: `mwt-link` encrypts them, checks who is there
//! and asks for the fingerprint, just like on a network.

use std::collections::HashMap;
use std::io;
use std::net::SocketAddr;
use std::time::Duration;

use mwt_link::Link;
use tauri::async_runtime::{JoinHandle, spawn, spawn_blocking};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::sleep;

use crate::adb;

/// Where the Android app listens. Only adb may connect there.
const SERVICE: &str = "localabstract:mwt-tools-link";

pub async fn watch(link: Link) {
    loop {
        // Without a paired phone there is no reason to start adb.
        if link.peers().is_empty() {
            sleep(Duration::from_secs(5)).await;
            continue;
        }
        let started = tokio::time::Instant::now();
        if follow(&link).await.is_err() && started.elapsed() < Duration::from_secs(5) {
            // Not running, or someone keeps stopping it.
            let _ = spawn_blocking(|| adb::run(&["start-server"])).await;
            sleep(Duration::from_secs(20)).await;
        }
    }
}

/// Phones that are being served; dropping this stops all of them.
#[derive(Default)]
struct Phones(HashMap<String, JoinHandle<()>>);

impl Drop for Phones {
    fn drop(&mut self) {
        self.0.values().for_each(JoinHandle::abort);
    }
}

/// adb reports every change by itself, so there is no polling.
async fn follow(link: &Link) -> io::Result<()> {
    let mut adb = open(&["host:track-devices"]).await?;
    let mut phones = Phones::default();
    loop {
        let list = read_text(&mut adb).await?;
        let plugged: Vec<&str> = list.lines().filter_map(cable_serial).collect();
        phones.0.retain(|serial, task| {
            let stay = plugged.contains(&serial.as_str());
            if !stay {
                task.abort();
            }
            stay
        });
        for serial in plugged {
            phones.0.entry(serial.into()).or_insert_with(|| spawn(serve(link.clone(), serial.into())));
        }
    }
}

/// The serial of a phone that is ready and really connected by cable.
fn cable_serial(line: &str) -> Option<&str> {
    let (serial, state) = line.split_once('\t')?;
    let network = serial.parse::<SocketAddr>().is_ok() || serial.contains("._tcp") || serial.starts_with("emulator-");
    (state.trim() == "device" && !network).then_some(serial)
}

async fn serve(link: Link, serial: String) {
    let transport = format!("host:transport:{serial}");
    let mut wait = 2;
    loop {
        let found = match open(&[&transport, SERVICE]).await {
            Ok(stream) => link.plug_in(stream).await.unwrap_or(false),
            Err(_) => false,
        };
        // The app may not be installed, or start a little later.
        wait = if found { 2 } else { (wait * 2).min(30) };
        sleep(Duration::from_secs(wait)).await;
    }
}

/// A connection to the adb server, after asking for these services in turn.
async fn open(services: &[&str]) -> io::Result<TcpStream> {
    let mut stream = TcpStream::connect(("127.0.0.1", adb::port())).await?;
    stream.set_nodelay(true)?;
    for service in services {
        stream.write_all(format!("{:04x}{service}", service.len()).as_bytes()).await?;
        let mut status = [0; 4];
        stream.read_exact(&mut status).await?;
        if &status != b"OKAY" {
            return Err(io::Error::other(read_text(&mut stream).await?));
        }
    }
    Ok(stream)
}

async fn read_text(stream: &mut TcpStream) -> io::Result<String> {
    let mut len = [0; 4];
    stream.read_exact(&mut len).await?;
    let len = std::str::from_utf8(&len).ok().and_then(|l| usize::from_str_radix(l, 16).ok());
    let mut text = vec![0; len.ok_or_else(|| io::Error::other("unexpected answer from adb"))?];
    stream.read_exact(&mut text).await?;
    Ok(String::from_utf8_lossy(&text).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_ready_phones_on_a_cable() {
        assert_eq!(cable_serial("ABC123\tdevice"), Some("ABC123"));
        for line in ["ABC123\tunauthorized", "10.0.0.1:5555\tdevice", "emulator-5554\tdevice", "adb-ABC-x._adb-tls-connect._tcp\tdevice", ""] {
            assert_eq!(cable_serial(line), None, "{line}");
        }
    }
}
