//! One-time carry-over from the Electron build. Its page ran from file://, so macros and rhythm
//! settings sit in Chromium's localStorage LevelDB under %APPDATA%\hero68-config. The keyboard can't
//! read macros back, so without this they would be lost on upgrade.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

const KEYS: [&str; 2] = ["macros", "rhythm-settings"];

/// Chromium stores a value as a marker byte plus either Latin-1 (1) or UTF-16LE (0).
fn decode(v: &[u8]) -> Option<String> {
    match v.split_first()? {
        (1, rest) => Some(rest.iter().map(|&b| b as char).collect()),
        (0, rest) => {
            let units: Vec<u16> = rest.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            String::from_utf16(&units).ok()
        }
        _ => None,
    }
}

fn read() -> Option<HashMap<String, String>> {
    let src = PathBuf::from(std::env::var_os("APPDATA")?).join("hero68-config").join("Local Storage").join("leveldb");
    if !src.is_dir() {
        return None;
    }
    // Work on a copy: the old app may still be open and holding the LOCK file.
    let tmp = std::env::temp_dir().join(format!("hero68-legacy-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).ok()?;
    for entry in fs::read_dir(&src).ok()?.flatten() {
        if entry.file_name() != "LOCK" {
            let _ = fs::copy(entry.path(), tmp.join(entry.file_name()));
        }
    }
    let mut out = HashMap::new();
    if let Ok(mut db) = rusty_leveldb::DB::open(&tmp, rusty_leveldb::Options::default()) {
        for key in KEYS {
            let mut k = b"_file://\x00\x01".to_vec();
            k.extend_from_slice(key.as_bytes());
            if let Some(text) = db.get(&k).and_then(|v| decode(&v)) {
                out.insert(key.to_string(), text);
            }
        }
    }
    let _ = fs::remove_dir_all(&tmp);
    Some(out)
}

/// The old build's saved values by localStorage key (empty if there is no old install).
#[tauri::command]
pub async fn legacy_storage() -> HashMap<String, String> {
    tauri::async_runtime::spawn_blocking(read).await.ok().flatten().unwrap_or_default()
}
