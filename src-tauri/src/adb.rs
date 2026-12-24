//! Talking to an Android phone through adb.
//!
//! Short commands run through the `adb` binary. File contents go through the
//! adb server's sync protocol directly, because `adb push/pull` only report
//! progress on a terminal, and one connection can carry many files.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Stdio};

use serde::Serialize;

use crate::ffmpeg::{command, find_tool};

/// Largest DATA block the sync protocol allows.
const CHUNK: usize = 64 * 1024;

/// An adb the user installed comes first: two different versions would keep
/// restarting each other's server. The Windows build ships its own as a fallback.
pub fn find_adb() -> Option<PathBuf> {
    which::which("adb").ok().or_else(|| find_tool("adb"))
}

fn adb() -> Result<Command, String> {
    let mut cmd = command(&find_adb().ok_or("adb bulunamadı.")?);
    cmd.stdin(Stdio::null());
    Ok(cmd)
}

/// Turn adb's connection errors into something the user can act on.
fn friendly(msg: &str) -> String {
    let m = msg.trim();
    if m.contains("unauthorized") {
        "Telefon bu bilgisayara henüz izin vermedi.".into()
    } else if m.contains("not found") && m.contains("device") || m.contains("no devices") || m.contains("offline") {
        "Telefonla bağlantı kesildi. Kabloyu ya da kablosuz bağlantıyı kontrol et.".into()
    } else {
        m.to_string()
    }
}

#[derive(Serialize, Debug, PartialEq, Clone, Copy)]
#[serde(rename_all = "camelCase")]
pub enum DeviceState {
    Ready,
    Unauthorized,
    NoPermission,
    Offline,
}

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    pub serial: String,
    pub model: String,
    pub state: DeviceState,
    /// Connected through the network, so the serial is an address.
    pub wireless: bool,
}

pub fn devices() -> Result<Vec<Device>, String> {
    let out = adb()?.args(["devices", "-l"]).output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(friendly(&String::from_utf8_lossy(&out.stderr)));
    }
    Ok(parse_devices(&String::from_utf8_lossy(&out.stdout)))
}

/// Run a short adb command and return everything it printed.
pub fn run(args: &[&str]) -> Result<String, String> {
    let out = adb()?.args(args).output().map_err(|e| e.to_string())?;
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    if out.status.success() { Ok(text) } else { Err(friendly(&text)) }
}

pub fn connect(address: &str) -> Result<(), String> {
    let text = run(&["connect", address])?;
    // Older versions report failure only in the text. A phone that still has
    // to allow this computer "fails to authenticate" but stays connected.
    if text.contains("connected to") || text.contains("failed to authenticate") {
        Ok(())
    } else {
        Err(friendly(&text))
    }
}

/// Forget a network connection. It is fine if there is none.
pub fn disconnect(address: &str) {
    // adb drops it in the background and may still list it as offline.
    for _ in 0..15 {
        let _ = run(&["disconnect", address]);
        if !devices().is_ok_and(|all| all.iter().any(|d| d.serial == address)) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

fn parse_devices(text: &str) -> Vec<Device> {
    text.lines()
        .filter(|l| !l.starts_with("List of devices") && !l.starts_with('*'))
        .filter_map(|line| {
            let (serial, rest) = line.trim().split_once(char::is_whitespace)?;
            let rest = rest.trim_start();
            let state = if rest.starts_with("no permissions") {
                DeviceState::NoPermission
            } else {
                match rest.split_whitespace().next()? {
                    "device" => DeviceState::Ready,
                    "unauthorized" | "authorizing" => DeviceState::Unauthorized,
                    _ => DeviceState::Offline,
                }
            };
            let model = rest
                .split_whitespace()
                .find_map(|w| w.strip_prefix("model:"))
                .map_or_else(|| serial.to_string(), |m| m.replace('_', " "));
            let wireless = serial.parse::<SocketAddr>().is_ok();
            Some(Device { serial: serial.into(), model, state, wireless })
        })
        .collect()
}

/// Quote a string so the phone's shell takes it literally.
pub fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// adb.exe writes its output in text mode, which turns every "\n" into "\r\n".
fn undo_crlf(out: Vec<u8>) -> Vec<u8> {
    let mut fixed = Vec::with_capacity(out.len());
    for b in out {
        if b == b'\n' && fixed.last() == Some(&b'\r') {
            fixed.pop();
        }
        fixed.push(b);
    }
    fixed
}

pub struct ShellOutput {
    pub code: i32,
    pub stdout: Vec<u8>,
    pub stderr: String,
}

/// Run a script on the phone. `Err` means adb itself could not be started.
pub fn shell_raw(serial: &str, script: &str) -> Result<ShellOutput, String> {
    let out = adb()?
        .args(["-s", serial, "shell", "-n", script])
        .output()
        .map_err(|e| e.to_string())?;
    Ok(ShellOutput {
        code: out.status.code().unwrap_or(-1),
        stdout: if cfg!(windows) { undo_crlf(out.stdout) } else { out.stdout },
        stderr: friendly(&String::from_utf8_lossy(&out.stderr)),
    })
}

/// Run a script on the phone and treat a non-zero exit code as an error.
pub fn shell(serial: &str, script: &str) -> Result<Vec<u8>, String> {
    let out = shell_raw(serial, script)?;
    if out.code != 0 {
        return Err(if out.stderr.is_empty() {
            format!("Telefondaki komut başarısız oldu (kod {}).", out.code)
        } else {
            out.stderr
        });
    }
    Ok(out.stdout)
}

/// Where the adb server listens.
pub fn port() -> u16 {
    std::env::var("ANDROID_ADB_SERVER_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(5037)
}

/// One connection to the phone's file sync service.
/// After any error the connection is unusable; open a new one.
pub struct Sync {
    stream: TcpStream,
}

impl Sync {
    pub fn open(serial: &str) -> Result<Self, String> {
        let stream = TcpStream::connect(("127.0.0.1", port()))
            .map_err(|e| format!("adb sunucusuna bağlanılamadı: {e}"))?;
        let mut sync = Sync { stream };
        sync.service(&format!("host:transport:{serial}"))?;
        sync.service("sync:")?;
        Ok(sync)
    }

    /// A second handle, so another thread can shut the connection down.
    pub fn handle(&self) -> Option<TcpStream> {
        self.stream.try_clone().ok()
    }

    fn service(&mut self, name: &str) -> Result<(), String> {
        self.write(format!("{:04x}{name}", name.len()).as_bytes())?;
        let mut status = [0; 4];
        self.read(&mut status)?;
        if &status == b"OKAY" {
            return Ok(());
        }
        let mut len = [0; 4];
        self.read(&mut len)?;
        let len = std::str::from_utf8(&len)
            .ok()
            .and_then(|s| usize::from_str_radix(s, 16).ok())
            .unwrap_or(0);
        let mut msg = vec![0; len];
        self.read(&mut msg)?;
        Err(friendly(&String::from_utf8_lossy(&msg)))
    }

    fn write(&mut self, data: &[u8]) -> Result<(), String> {
        self.stream.write_all(data).map_err(|_| lost())
    }

    fn read(&mut self, buf: &mut [u8]) -> Result<(), String> {
        self.stream.read_exact(buf).map_err(|_| lost())
    }

    /// Read a sync reply header: a four letter id and a number.
    fn header(&mut self) -> Result<([u8; 4], usize), String> {
        let mut h = [0; 8];
        self.read(&mut h)?;
        let id = [h[0], h[1], h[2], h[3]];
        Ok((id, u32::from_le_bytes([h[4], h[5], h[6], h[7]]) as usize))
    }

    fn fail_message(&mut self, len: usize) -> String {
        let mut msg = vec![0; len.min(CHUNK)];
        match self.read(&mut msg) {
            Ok(()) => String::from_utf8_lossy(&msg).into_owned(),
            Err(e) => e,
        }
    }

    fn request(&mut self, id: &[u8; 4], arg: &str) -> Result<(), String> {
        let mut msg = id.to_vec();
        msg.extend((arg.len() as u32).to_le_bytes());
        msg.extend(arg.as_bytes());
        self.write(&msg)
    }

    /// Copy a phone file into `out`. `on_bytes` gets each block's size and can
    /// stop the copy by returning an error.
    pub fn recv(
        &mut self,
        path: &str,
        out: &mut dyn Write,
        on_bytes: &mut dyn FnMut(u64) -> Result<(), String>,
    ) -> Result<(), String> {
        self.request(b"RECV", path)?;
        let mut buf = vec![0; CHUNK];
        loop {
            let (id, len) = self.header()?;
            match &id {
                b"DATA" if len <= CHUNK => {
                    self.read(&mut buf[..len])?;
                    out.write_all(&buf[..len]).map_err(|e| format!("Bilgisayara yazılamadı: {e}"))?;
                    on_bytes(len as u64)?;
                }
                b"DONE" => return Ok(()),
                b"FAIL" => return Err(self.fail_message(len)),
                _ => return Err("Telefondan beklenmeyen bir yanıt geldi.".into()),
            }
        }
    }

    /// Write `input` to a file on the phone, replacing it if it exists.
    pub fn send(
        &mut self,
        path: &str,
        mtime: u32,
        input: &mut dyn Read,
        on_bytes: &mut dyn FnMut(u64) -> Result<(), String>,
    ) -> Result<(), String> {
        // Regular file, rw-r--r--.
        self.request(b"SEND", &format!("{path},{}", 0o100644))?;
        let mut buf = vec![0; 8 + CHUNK];
        buf[..4].copy_from_slice(b"DATA");
        loop {
            let n = input.read(&mut buf[8..]).map_err(|e| format!("Bilgisayardan okunamadı: {e}"))?;
            if n == 0 {
                break;
            }
            buf[4..8].copy_from_slice(&(n as u32).to_le_bytes());
            // The phone only talks this early when it has given up (disk full,
            // no permission), so there is no point in sending the rest.
            if self.reply_waiting() || self.stream.write_all(&buf[..8 + n]).is_err() {
                return self.send_result();
            }
            on_bytes(n as u64)?;
        }
        let mut done = b"DONE".to_vec();
        done.extend(mtime.to_le_bytes());
        if self.stream.write_all(&done).is_err() {
            return self.send_result().and(Err(lost()));
        }
        self.send_result()
    }

    fn send_result(&mut self) -> Result<(), String> {
        match self.header()? {
            (id, _) if &id == b"OKAY" => Ok(()),
            (id, len) if &id == b"FAIL" => Err(self.fail_message(len)),
            _ => Err("Telefondan beklenmeyen bir yanıt geldi.".into()),
        }
    }

    fn reply_waiting(&self) -> bool {
        if self.stream.set_nonblocking(true).is_err() {
            return false;
        }
        let waiting = matches!(self.stream.peek(&mut [0]), Ok(n) if n > 0);
        let _ = self.stream.set_nonblocking(false);
        waiting
    }
}

fn lost() -> String {
    "Telefonla bağlantı kesildi. Kabloyu ya da kablosuz bağlantıyı kontrol et.".into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_device_states() {
        let text = "* daemon started successfully\nList of devices attached\n\
            ABC123                 device usb:1-2 product:x model:Pixel_8 device:y transport_id:2\n\
            DEF456                 unauthorized usb:1-3 transport_id:3\n\
            GHI789                 no permissions (user in plugdev group; are your udev rules wrong?); see [http://x] usb:1-4\n\
            JKL012                 offline usb:1-5\n\
            10.0.0.1:5555          device product:x model:Pixel_8 device:y transport_id:6\n\n";
        let got = parse_devices(text);
        let states: Vec<_> = got.iter().map(|d| d.state).collect();
        use DeviceState::*;
        assert_eq!(states, [Ready, Unauthorized, NoPermission, Offline, Ready]);
        assert_eq!(got.iter().map(|d| d.wireless).collect::<Vec<_>>(), [false, false, false, false, true]);
        assert_eq!(got[0].model, "Pixel 8");
        assert_eq!(got[1].model, "DEF456");
    }

    #[test]
    fn text_mode_output_is_restored() {
        assert_eq!(undo_crlf(b"a/\r\nb\rc/\n\r\r\n".to_vec()), b"a/\nb\rc/\n\r\n");
    }

    #[test]
    fn quotes_shell_specials() {
        assert_eq!(quote("a b"), "'a b'");
        assert_eq!(quote("it's $(x)"), r"'it'\''s $(x)'");
    }
}
