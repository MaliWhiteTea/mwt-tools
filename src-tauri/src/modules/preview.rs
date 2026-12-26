//! Hands the chosen video to the player on Linux.
//!
//! WebKitGTK expects the rest of the file when it jumps to a moment. Tauri's
//! asset protocol answers with 1 MB, which the player takes for the end of the
//! video. This small server sends everything, straight from the disk. It only
//! listens on this computer, and only knows the video that is open, under an
//! address that cannot be guessed.

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tauri::State;

#[derive(Default)]
pub struct PreviewState(Mutex<Option<Server>>);

struct Server {
    port: u16,
    /// Address and file of the open video.
    open: Arc<Mutex<(String, PathBuf)>>,
}

#[tauri::command]
pub fn preview_url(state: State<'_, PreviewState>, path: PathBuf) -> Result<String, String> {
    state.url(path).map_err(|e| format!("Önizleme açılamadı: {e}"))
}

impl PreviewState {
    fn url(&self, path: PathBuf) -> std::io::Result<String> {
        let mut secret = [0u8; 16];
        File::open("/dev/urandom")?.read_exact(&mut secret)?;
        let address = format!("/{:032x}", u128::from_ne_bytes(secret));
        let mut server = self.0.lock().unwrap();
        if server.is_none() {
            *server = Some(start()?);
        }
        let server = server.as_ref().unwrap();
        let url = format!("http://127.0.0.1:{}{address}", server.port);
        *server.open.lock().unwrap() = (address, path);
        Ok(url)
    }
}

fn start() -> std::io::Result<Server> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let port = listener.local_addr()?.port();
    let open = Arc::new(Mutex::new((String::new(), PathBuf::new())));
    let shared = open.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let open = shared.clone();
            // The player leaves early all the time, so errors mean nothing here.
            std::thread::spawn(move || drop(answer(stream, &open)));
        }
    });
    Ok(Server { port, open })
}

fn answer(mut stream: TcpStream, open: &Mutex<(String, PathBuf)>) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut lines = BufReader::new((&stream).take(16 * 1024)).lines();
    let request = lines.next().transpose()?.unwrap_or_default();
    let mut range = None;
    for line in lines {
        let line = line?;
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("range") {
                range = Some(value.trim().to_string());
            }
        }
    }
    let mut words = request.split(' ');
    let (method, address) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
    let path = {
        let open = open.lock().unwrap();
        (!open.0.is_empty() && open.0 == address).then(|| open.1.clone())
    };
    let file = path.filter(|_| matches!(method, "GET" | "HEAD")).and_then(|p| Some((File::open(&p).ok()?, p)));
    let Some((mut file, path)) = file else {
        return stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    };
    let size = file.metadata()?.len();
    let (status, first, last) = match range.map(|r| parse_range(&r, size)) {
        None => ("200 OK", 0, size),
        Some(Some((first, last))) => ("206 Partial Content", first, last),
        Some(None) => {
            let head = format!("HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{size}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            return stream.write_all(head.as_bytes());
        }
    };
    let mut head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {}\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nCache-Control: no-store\r\nConnection: close\r\n",
        kind(&path),
        last - first,
    );
    if status.starts_with("206") {
        head += &format!("Content-Range: bytes {first}-{}/{size}\r\n", last - 1);
    }
    stream.write_all((head + "\r\n").as_bytes())?;
    if method == "GET" {
        file.seek(SeekFrom::Start(first))?;
        std::io::copy(&mut file.take(last - first), &mut stream)?;
    }
    Ok(())
}

/// "bytes=5-9" -> (5, 10): the first byte, and the one after the last.
fn parse_range(range: &str, size: u64) -> Option<(u64, u64)> {
    let (first, last) = range.strip_prefix("bytes=")?.split_once('-')?;
    let (first, end) = match (first, last) {
        ("", tail) => (size.saturating_sub(tail.parse().ok()?), size),
        (first, "") => (first.parse().ok()?, size),
        (first, last) => (first.parse().ok()?, last.parse::<u64>().ok()?.saturating_add(1).min(size)),
    };
    (first < end).then_some((first, end))
}

fn kind(path: &Path) -> &'static str {
    let ending = path.extension().map(|e| e.to_string_lossy().to_lowercase());
    match ending.as_deref() {
        Some("mkv") => "video/x-matroska",
        Some("mov") => "video/quicktime",
        Some("webm") => "video/webm",
        Some("avi") => "video/x-msvideo",
        Some("flv") => "video/x-flv",
        Some("wmv") => "video/x-ms-wmv",
        Some("mpg" | "mpeg") => "video/mpeg",
        _ => "video/mp4",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(url: &str, extra: &str) -> (String, Vec<u8>) {
        let (host, address) = url.strip_prefix("http://").unwrap().split_once('/').unwrap();
        let mut stream = TcpStream::connect(host).unwrap();
        stream.write_all(format!("GET /{address} HTTP/1.1\r\nHost: {host}\r\n{extra}\r\n").as_bytes()).unwrap();
        let mut all = Vec::new();
        stream.read_to_end(&mut all).unwrap();
        let end = all.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        (String::from_utf8_lossy(&all[..end]).into(), all[end + 4..].to_vec())
    }

    #[test]
    fn sends_everything_from_the_asked_place_and_only_the_open_video() {
        let dir = std::env::temp_dir().join(format!("mwt-tools-preview-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("bir ş.mp4"), dir.join("iki.mkv"));
        let data: Vec<u8> = (0..5_000_000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(&a, &data).unwrap();
        std::fs::write(&b, "iki").unwrap();
        let state = PreviewState::default();

        let first = state.url(a).unwrap();
        let (head, body) = ask(&first, "");
        assert!(head.starts_with("HTTP/1.1 200") && body == data);
        let (head, body) = ask(&first, "range: bytes=1000000-\r\n");
        assert!(head.starts_with("HTTP/1.1 206") && head.contains("bytes 1000000-4999999/5000000"), "{head}");
        assert!(body == data[1_000_000..]);
        assert_eq!(ask(&first, "Range: bytes=5-9\r\n").1, data[5..10]);
        assert_eq!(ask(&first, "Range: bytes=-4\r\n").1, data[4_999_996..]);
        assert!(ask(&first, "Range: bytes=5000000-\r\n").0.starts_with("HTTP/1.1 416"));

        let second = state.url(b).unwrap();
        assert_eq!(ask(&second, "").1, b"iki");
        assert!(ask(&first, "").0.starts_with("HTTP/1.1 404"));
        let root = second.rsplit_once('/').unwrap().0;
        assert!(ask(&format!("{root}/"), "").0.starts_with("HTTP/1.1 404"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
