//! Wireless adb, for a shared Wi-Fi network and for the phone's own hotspot.
//!
//! Android's "Wireless debugging" setting only works while the phone is a
//! client of a Wi-Fi network, so it is no use on a hotspot. `adb tcpip` works
//! in both cases: started once over USB, the phone listens on a port until it
//! restarts or `adb usb` is sent.

use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream, UdpSocket};
use std::thread::sleep;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::State;

use super::copy::Busy;
use super::{PhoneState, blocking};
use crate::adb::{self, DeviceState};

const PORT: u16 = 5555;
const PAUSE: Duration = Duration::from_millis(400);

/// What the app remembers to reach the phone again without a cable.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct WifiPhone {
    /// "192.168.1.5:5555", which is also its adb serial while connected.
    address: SocketAddrV4,
    /// The phone's own serial number, the same over USB and Wi-Fi.
    id: String,
}

/// The phone's addresses that can be a Wi-Fi network or its hotspot.
fn parse_phone_ips(text: &str) -> Vec<(Ipv4Addr, u32)> {
    // Mobile data and VPN addresses. They can be 10.x.x.x/8, which would seem
    // to contain a hotspot's address.
    const SKIP: [&str; 6] = ["ccmni", "rmnet", "pdp", "tun", "ppp", "ipsec"];
    text.lines()
        .filter_map(|line| {
            let words: Vec<&str> = line.split_whitespace().collect();
            if SKIP.iter().any(|s| words.get(1).is_some_and(|name| name.contains(s))) {
                return None;
            }
            let at = words.iter().position(|w| *w == "inet")?;
            let (ip, prefix) = words.get(at + 1)?.split_once('/')?;
            Some((ip.parse().ok()?, prefix.parse().ok().filter(|p| *p <= 32)?))
        })
        .filter(|(ip, _): &(Ipv4Addr, u32)| !ip.is_loopback())
        .collect()
}

fn same_network(a: Ipv4Addr, b: Ipv4Addr, prefix: u32) -> bool {
    let mask = u32::MAX.checked_shl(32 - prefix).unwrap_or(0);
    u32::from(a) & mask == u32::from(b) & mask
}

/// This computer's address on the way to `ip`. Nothing is sent.
fn own_address_towards(ip: Ipv4Addr) -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect((ip, PORT)).ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(own) => Some(own),
        IpAddr::V6(_) => None,
    }
}

fn phone_ips(serial: &str) -> Result<Vec<(Ipv4Addr, u32)>, String> {
    Ok(parse_phone_ips(&String::from_utf8_lossy(&adb::shell(serial, "ip -o -4 addr")?)))
}

fn property(serial: &str, name: &str) -> Result<String, String> {
    Ok(String::from_utf8_lossy(&adb::shell(serial, &format!("getprop {name}"))?).trim().to_string())
}

/// The port the phone already listens on, if any.
fn open_port(serial: &str) -> Result<Option<u16>, String> {
    Ok(property(serial, "service.adb.tcp.port")?.parse().ok().filter(|p| *p > 0))
}

/// Default gateways of this computer. On a hotspot, that is the phone.
#[cfg(not(windows))]
pub fn gateways() -> Vec<Ipv4Addr> {
    parse_proc_route(&std::fs::read_to_string("/proc/net/route").unwrap_or_default())
}

#[cfg(windows)]
pub fn gateways() -> Vec<Ipv4Addr> {
    crate::ffmpeg::command(&"route".into())
        .args(["print", "-4", "0.0.0.0"])
        .output()
        .map(|out| parse_route_print(&String::from_utf8_lossy(&out.stdout)))
        .unwrap_or_default()
}

#[cfg(any(test, not(windows)))]
fn parse_proc_route(text: &str) -> Vec<Ipv4Addr> {
    text.lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.get(1) != Some(&"00000000") || f.get(7) != Some(&"00000000") {
                return None;
            }
            // The kernel prints the address as a number in memory order.
            let ip = Ipv4Addr::from(u32::from_str_radix(f[2], 16).ok()?.to_ne_bytes());
            (!ip.is_unspecified()).then_some(ip)
        })
        .collect()
}

/// Only the numbers are read, because the headings follow Windows' language.
#[cfg(any(test, windows))]
fn parse_route_print(text: &str) -> Vec<Ipv4Addr> {
    text.lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split_whitespace().collect();
            (f.len() >= 5 && f[0] == "0.0.0.0" && f[1] == "0.0.0.0").then(|| f[2].parse().ok())?
        })
        .collect()
}

fn probe(address: SocketAddrV4) -> std::io::Result<TcpStream> {
    TcpStream::connect_timeout(&SocketAddr::V4(address), Duration::from_secs(3))
}

fn state_of(serial: &str) -> Result<Option<DeviceState>, String> {
    Ok(adb::devices()?.into_iter().find(|d| d.serial == serial).map(|d| d.state))
}

/// Connect to `address` and make sure the phone there is the expected one.
fn connect(address: SocketAddrV4, id: &str) -> Result<(), String> {
    let serial = address.to_string();
    if state_of(&serial)? != Some(DeviceState::Ready) {
        // A dropped connection stays in adb's list and blocks a new one.
        adb::disconnect(&serial);
        // adb itself can wait very long for an address that does not answer.
        probe(address).map_err(|e| e.to_string())?;
        adb::connect(&serial)?;
        // The phone may be asking its owner to allow this computer again.
        let deadline = Instant::now() + Duration::from_secs(30);
        while state_of(&serial)? != Some(DeviceState::Ready) {
            if Instant::now() > deadline {
                adb::disconnect(&serial);
                return Err("Telefon bağlantıya izin vermedi.".into());
            }
            sleep(PAUSE);
        }
    }
    match property(&serial, "ro.serialno") {
        Ok(found) if found == id => Ok(()),
        other => {
            adb::disconnect(&serial);
            Err(other.err().unwrap_or_else(|| "Bu adreste başka bir telefon var.".into()))
        }
    }
}

/// Make a phone on a USB cable reachable over the network and connect to it.
pub(super) fn open(serial: &str) -> Result<WifiPhone, String> {
    let ips: Vec<Ipv4Addr> = phone_ips(serial)?
        .into_iter()
        .filter(|(ip, prefix)| own_address_towards(*ip).is_some_and(|own| same_network(own, *ip, *prefix)))
        .map(|(ip, _)| ip)
        .collect();
    if ips.is_empty() {
        return Err("Telefon ve bilgisayar aynı ağda değil. İkisini aynı Wi-Fi ağına bağla ya da bilgisayarı \
            telefonun hotspot'una bağla. Bilgisayarda VPN açıksa kapatıp tekrar dene."
            .into());
    }
    let id = property(serial, "ro.serialno")?;
    let already = open_port(serial)?;
    let port = already.unwrap_or(PORT);
    if already.is_none() {
        adb::run(&["-s", serial, "tcpip", &port.to_string()])?;
    }
    // The phone restarts its adb service, which takes a moment.
    let deadline = Instant::now() + Duration::from_secs(12);
    let mut last = String::new();
    while Instant::now() < deadline {
        for ip in &ips {
            let address = SocketAddrV4::new(*ip, port);
            match connect(address, &id) {
                Ok(()) => return Ok(WifiPhone { address, id }),
                Err(e) => last = e,
            }
        }
        sleep(PAUSE);
    }
    // Do not leave the phone open to the network for nothing.
    let closed = already.is_some() || adb::run(&["-s", serial, "usb"]).is_ok();
    Err(format!(
        "Telefona kablosuz ulaşılamadı ({last}). Bazı ortak Wi-Fi ağları cihazların birbirini görmesini engeller; \
         telefonun hotspot'uyla dene.{}",
        if closed { "" } else { " Telefondaki kablosuz erişim açık kalmış olabilir, telefonu yeniden başlatınca kapanır." }
    ))
}

/// Find a phone whose port is still open, without a cable.
pub(super) fn reconnect(phone: &WifiPhone) -> Result<WifiPhone, String> {
    let mut addresses = vec![phone.address];
    // A hotspot gets a new address every time it is turned on.
    addresses.extend(gateways().into_iter().map(|ip| SocketAddrV4::new(ip, phone.address.port())));
    addresses.dedup();
    for address in addresses {
        if connect(address, &phone.id).is_ok() {
            return Ok(WifiPhone { address, id: phone.id.clone() });
        }
    }
    Err("Telefona kablosuz ulaşılamadı.".into())
}

/// Stop the phone from listening on the network. Works over USB and Wi-Fi.
pub(super) fn close(serial: &str) -> Result<(), String> {
    let port = open_port(serial)?;
    let ips = phone_ips(serial)?;
    let wireless: Option<SocketAddrV4> = serial.parse().ok();
    // Over Wi-Fi this cuts its own connection, so only the check below counts.
    let sent = adb::run(&["-s", serial, "usb"]);
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        sleep(PAUSE);
        let closed = match wireless {
            Some(address) => probe(address).is_err_and(|e| e.kind() == ErrorKind::ConnectionRefused),
            None => matches!(open_port(serial), Ok(None)),
        };
        if closed {
            break;
        }
        if Instant::now() > deadline {
            return Err(format!(
                "Kablosuz erişimin kapandığı doğrulanamadı. Telefonu yeniden başlatırsan kesin kapanır. {}",
                sent.err().unwrap_or_default()
            ));
        }
    }
    if let Some(address) = wireless {
        adb::disconnect(&address.to_string());
    }
    for (ip, _) in ips {
        adb::disconnect(&SocketAddrV4::new(ip, port.unwrap_or(PORT)).to_string());
    }
    Ok(())
}

#[tauri::command]
pub async fn phone_wifi_open(state: State<'_, PhoneState>, serial: String) -> Result<WifiPhone, String> {
    let busy = Busy::start(&state.control)?;
    blocking(move || {
        let _busy = busy;
        open(&serial)
    })
    .await
}

#[tauri::command]
pub async fn phone_wifi_reconnect(state: State<'_, PhoneState>, phone: WifiPhone) -> Result<WifiPhone, String> {
    let busy = Busy::start(&state.control)?;
    blocking(move || {
        let _busy = busy;
        reconnect(&phone)
    })
    .await
}

#[tauri::command]
pub async fn phone_wifi_close(state: State<'_, PhoneState>, serial: String) -> Result<(), String> {
    let busy = Busy::start(&state.control)?;
    blocking(move || {
        let _busy = busy;
        close(&serial)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mobile_data_is_not_a_local_network() {
        // From a Xiaomi with its hotspot on.
        let text = "1: lo    inet 127.0.0.1/8 scope host lo\\       valid_lft forever preferred_lft forever\n\
            15: ccmni1    inet 10.183.137.155/8 scope global ccmni1\\       valid_lft forever\n\
            56: ap0    inet 10.104.212.62/24 brd 10.104.212.255 scope global ap0\\       valid_lft forever\n";
        assert_eq!(parse_phone_ips(text), [(Ipv4Addr::new(10, 104, 212, 62), 24)]);
    }

    #[test]
    fn networks_are_compared_by_prefix() {
        let ip = |s: &str| s.parse().unwrap();
        assert!(same_network(ip("192.168.1.5"), ip("192.168.1.200"), 24));
        assert!(!same_network(ip("192.168.1.5"), ip("192.168.2.5"), 24));
        assert!(same_network(ip("1.2.3.4"), ip("5.6.7.8"), 0));
        assert!(!same_network(ip("1.2.3.4"), ip("1.2.3.5"), 32));
    }

    #[test]
    fn gateway_is_read_from_both_systems() {
        let phone = [Ipv4Addr::new(10, 104, 212, 62)];
        let linux = "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\n\
            wlo1\t00000000\t3ED4680A\t0003\t0\t0\t600\t00000000\t0\t0\t0\n\
            wlo1\t00D4680A\t00000000\t0001\t0\t0\t600\t00FFFFFF\t0\t0\t0\n";
        assert_eq!(parse_proc_route(linux), phone);
        let windows = "IPv4 Yol Tablosu\r\n===========\r\nEtkin Yollar:\r\n\
            Ağ Hedefi        Ağ Maskesi          Ağ Geçidi       Arabirim  Ölçüt\r\n\
            \u{20}         0.0.0.0          0.0.0.0    10.104.212.62   10.104.212.153     50\r\n\
            \u{20}         0.0.0.0          0.0.0.0         On-link       10.8.0.2      5\r\n";
        assert_eq!(parse_route_print(windows), phone);
    }

    /// Run with: MWT_TEST_PHONE=<serial> cargo test real_wifi -- --ignored --nocapture
    /// Turns wireless access on and off again; touches no files.
    #[test]
    #[ignore = "needs a connected phone on the same network"]
    fn real_wifi_open_reconnect_close() {
        let serial = std::env::var("MWT_TEST_PHONE").expect("set MWT_TEST_PHONE to the phone's serial");
        println!("gateways: {:?}", gateways());
        assert_eq!(open_port(&serial).unwrap(), None, "wireless access is already on");
        let phone = open(&serial).unwrap();
        println!("{phone:?}");
        let wireless = phone.address.to_string();
        let result = std::panic::catch_unwind(|| {
            // The fake phone has no cable that comes back by itself.
            if serial.parse::<SocketAddr>().is_ok() {
                adb::disconnect(&serial);
                adb::connect(&serial).unwrap();
            }
            while state_of(&serial).unwrap() != Some(DeviceState::Ready) {
                sleep(PAUSE);
            }
            assert_eq!(open(&serial).unwrap(), phone, "opening twice is fine");
            adb::disconnect(&wireless);
            assert_eq!(reconnect(&phone).unwrap(), phone);
            let stranger = WifiPhone { id: "baska".into(), ..phone.clone() };
            assert!(reconnect(&stranger).is_err());
            assert_eq!(state_of(&wireless).unwrap(), None, "a different phone is disconnected");
            // The hotspot's address changed. Only the gateway leads to the phone.
            if gateways().contains(phone.address.ip()) {
                let old = WifiPhone { address: SocketAddrV4::new(Ipv4Addr::LOCALHOST, PORT), ..phone.clone() };
                assert_eq!(reconnect(&old).unwrap(), phone);
                println!("found through the gateway");
            }
            reconnect(&phone).unwrap();
        });
        // Close it over Wi-Fi if possible, as the user would.
        close(&wireless).or_else(|_| close(&serial)).unwrap();
        result.unwrap();
        assert_eq!(state_of(&wireless).unwrap(), None);
        assert_eq!(probe(phone.address).unwrap_err().kind(), ErrorKind::ConnectionRefused);
        assert!(reconnect(&phone).is_err());
    }
}
