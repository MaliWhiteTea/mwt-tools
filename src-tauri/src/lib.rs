//! MWT Tools backend.
//!
//! Each tool category lives in its own module under `modules/`.
//! To add a new category, create a module there and register its
//! commands in `invoke_handler` below.

mod ffmpeg;
mod modules;

use modules::video;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(video::ExportState::default())
        .invoke_handler(tauri::generate_handler![
            ffmpeg::ffmpeg_status,
            video::probe_video,
            video::export_video,
            video::cancel_export,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
