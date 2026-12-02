// Bridge to the Rust backend (src-tauri). The page has no bundler, so it uses the global API that
// tauri.conf.json's withGlobalTauri exposes.

const T = window.__TAURI__;
export const invoke = T.core.invoke;
export const listen = T.event.listen;
export const currentWindow = () => T.window.getCurrentWindow();

// Native yes/no box in place of confirm().
export const confirmDialog = (message) => invoke("confirm_dialog", { message });

// Save-as dialog; resolves false if the user cancelled.
export const saveTextFile = (name, contents) => invoke("save_text_file", { name, contents });

// First start after the Electron build: copy its saved macros and rhythm settings over, since the
// keyboard can't give macros back. Runs once; values already set here are kept.
export async function migrateLegacyStorage() {
  if (localStorage.getItem("legacy-migrated")) return;
  try {
    const old = await invoke("legacy_storage");
    for (const [key, value] of Object.entries(old)) {
      if (localStorage.getItem(key) === null) localStorage.setItem(key, value);
    }
  } catch {}
  localStorage.setItem("legacy-migrated", "1");
}
