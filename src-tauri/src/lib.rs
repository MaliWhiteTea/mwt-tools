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
mod updates;

#[cfg(any(target_os = "linux", windows))]
use modules::{devices, phone};
use modules::video;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    #[cfg(any(target_os = "linux", windows))]
    if updates::finish() {
        return;
    }
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(video::ExportState::default());
    #[cfg(any(target_os = "linux", windows))]
    let builder = builder
        // Must come first: a second start only shows the running app.
        .plugin(tauri_plugin_single_instance::init(|app, args, _| {
            if !args.iter().any(|a| a == devices::HIDDEN) {
                devices::show_window(app);
            }
        }))
        .plugin(tauri_plugin_autostart::init(Default::default(), Some(vec![devices::HIDDEN])))
        .plugin(tauri_plugin_notification::init())
        .manage(devices::DevicesState::default())
        .manage(updates::UpdateState::default())
        .setup(|app| {
            phone::setup(app.handle())?;
            devices::setup(app.handle());
            updates::setup(app.handle());
            Ok(())
        })
        .on_window_event(devices::on_window_event);
    #[cfg(target_os = "linux")]
    let builder = builder.manage(modules::preview::PreviewState::default());
    builder
        .invoke_handler(tauri::generate_handler![
            ffmpeg::ffmpeg_status,
            video::probe_video,
            video::export_video,
            video::cancel_export,
            #[cfg(target_os = "linux")]
            modules::preview::preview_url,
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
            #[cfg(any(target_os = "linux", windows))]
            devices::devices_status,
            #[cfg(any(target_os = "linux", windows))]
            devices::devices_invite,
            #[cfg(any(target_os = "linux", windows))]
            devices::devices_cancel_invite,
            #[cfg(any(target_os = "linux", windows))]
            devices::devices_unpair,
            #[cfg(any(target_os = "linux", windows))]
            devices::devices_ping,
            #[cfg(any(target_os = "linux", windows))]
            devices::devices_places,
            #[cfg(any(target_os = "linux", windows))]
            devices::devices_list,
            #[cfg(any(target_os = "linux", windows))]
            devices::devices_photo,
            #[cfg(any(target_os = "linux", windows))]
            devices::devices_send,
            #[cfg(any(target_os = "linux", windows))]
            devices::devices_fetch,
            #[cfg(any(target_os = "linux", windows))]
            devices::devices_delete,
            #[cfg(any(target_os = "linux", windows))]
            devices::devices_rename,
            #[cfg(any(target_os = "linux", windows))]
            devices::devices_mkdir,
            #[cfg(any(target_os = "linux", windows))]
            devices::devices_cancel,
            #[cfg(any(target_os = "linux", windows))]
            devices::devices_set_relay,
            #[cfg(any(target_os = "linux", windows))]
            devices::devices_set_autostart,
            #[cfg(any(target_os = "linux", windows))]
            devices::devices_open_inbox,
            #[cfg(any(target_os = "linux", windows))]
            updates::update_works,
            #[cfg(any(target_os = "linux", windows))]
            updates::update_status,
            #[cfg(any(target_os = "linux", windows))]
            updates::update_check,
            #[cfg(any(target_os = "linux", windows))]
            updates::update_download,
            #[cfg(any(target_os = "linux", windows))]
            updates::update_install,
            #[cfg(any(target_os = "linux", windows))]
            updates::update_go_back,
            #[cfg(any(target_os = "linux", windows))]
            updates::update_set_auto,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
