// No console window in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod hid;
mod legacy;

use std::sync::Arc;

use tauri::{Manager, WebviewWindow};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

/// Native yes/no box (WebView2's own confirm() is titled "tauri.localhost says").
#[tauri::command]
async fn confirm_dialog(window: WebviewWindow, message: String) -> bool {
    window
        .dialog()
        .message(message)
        .title("HERO 68 Config")
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancel)
        .parent(&window)
        .blocking_show()
}

/// Save-as dialog for profile exports. Returns false if the user cancelled.
#[tauri::command]
async fn save_text_file(window: WebviewWindow, name: String, contents: String) -> Result<bool, String> {
    let Some(path) = window
        .dialog()
        .file()
        .set_file_name(&name)
        .add_filter("JSON", &["json"])
        .set_parent(&window)
        .blocking_save_file()
    else {
        return Ok(false);
    };
    let path = path.into_path().map_err(|e| e.to_string())?;
    std::fs::write(path, contents).map_err(|e| e.to_string())?;
    Ok(true)
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let hid = Arc::new(hid::Hid::new());
            hid::start_watcher(app.handle().clone(), hid.clone());
            app.manage(hid);
            app.manage(audio::Audio::default());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            hid::hid_open,
            hid::hid_close,
            hid::hid_transact,
            hid::hid_stream,
            audio::audio_start,
            audio::audio_stop,
            legacy::legacy_storage,
            confirm_dialog,
            save_text_file,
        ])
        .run(tauri::generate_context!())
        .expect("failed to start HERO 68 Config");
}
