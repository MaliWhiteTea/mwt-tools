//! MWT Tools backend.
//!
//! Each tool category lives in its own module under `modules/`.
//! To add a new category, create a module there and register its
//! commands in `invoke_handler` below.

#[cfg(any(target_os = "linux", windows))]
mod adb;
mod ffmpeg;
mod modules;

#[cfg(any(target_os = "linux", windows))]
use modules::phone;
use modules::video;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(video::ExportState::default());
    #[cfg(any(target_os = "linux", windows))]
    let builder = builder.manage(phone::PhoneState::default());
    builder
        .invoke_handler(tauri::generate_handler![
            ffmpeg::ffmpeg_status,
            video::probe_video,
            video::export_video,
            video::cancel_export,
            #[cfg(any(target_os = "linux", windows))]
            phone::phone_status,
            #[cfg(any(target_os = "linux", windows))]
            phone::phone_places,
            #[cfg(any(target_os = "linux", windows))]
            phone::local_places,
            #[cfg(any(target_os = "linux", windows))]
            phone::phone_list,
            #[cfg(any(target_os = "linux", windows))]
            phone::local_list,
            #[cfg(any(target_os = "linux", windows))]
            phone::photo_bytes,
            #[cfg(any(target_os = "linux", windows))]
            phone::phone_transfer,
            #[cfg(any(target_os = "linux", windows))]
            phone::phone_delete,
            #[cfg(any(target_os = "linux", windows))]
            phone::phone_rename,
            #[cfg(any(target_os = "linux", windows))]
            phone::phone_mkdir,
            #[cfg(any(target_os = "linux", windows))]
            phone::phone_cancel,
            #[cfg(any(target_os = "linux", windows))]
            phone::wifi::phone_wifi_open,
            #[cfg(any(target_os = "linux", windows))]
            phone::wifi::phone_wifi_reconnect,
            #[cfg(any(target_os = "linux", windows))]
            phone::wifi::phone_wifi_close,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
