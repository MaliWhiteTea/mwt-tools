//! MWT Tools backend.
//!
//! Each tool category lives in its own module under `modules/`.
//! To add a new category, create a module there and register its
//! commands in `invoke_handler` below.

#[cfg(target_os = "linux")]
mod adb;
mod ffmpeg;
mod modules;

#[cfg(target_os = "linux")]
use modules::phone;
use modules::video;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(video::ExportState::default());
    #[cfg(target_os = "linux")]
    let builder = builder.manage(phone::PhoneState::default());
    builder
        .invoke_handler(tauri::generate_handler![
            ffmpeg::ffmpeg_status,
            video::probe_video,
            video::export_video,
            video::cancel_export,
            #[cfg(target_os = "linux")]
            phone::phone_status,
            #[cfg(target_os = "linux")]
            phone::phone_places,
            #[cfg(target_os = "linux")]
            phone::local_places,
            #[cfg(target_os = "linux")]
            phone::phone_list,
            #[cfg(target_os = "linux")]
            phone::local_list,
            #[cfg(target_os = "linux")]
            phone::photo_bytes,
            #[cfg(target_os = "linux")]
            phone::phone_transfer,
            #[cfg(target_os = "linux")]
            phone::phone_delete,
            #[cfg(target_os = "linux")]
            phone::phone_rename,
            #[cfg(target_os = "linux")]
            phone::phone_mkdir,
            #[cfg(target_os = "linux")]
            phone::phone_cancel,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
