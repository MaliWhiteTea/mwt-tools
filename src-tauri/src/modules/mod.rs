#[cfg(any(target_os = "linux", windows))]
pub mod cable;
#[cfg(any(target_os = "linux", windows))]
pub mod devices;
#[cfg(any(target_os = "linux", windows))]
pub mod phone;
#[cfg(target_os = "linux")]
pub mod preview;
pub mod video;
