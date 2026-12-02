//! USB HID transport for the keyboard's vendor interface (usage page 0xFF60, report id 9).
//!
//! The command encoding (packet layout, checksum, every read/write) stays in src/protocol.js; this
//! module only moves 63-byte payloads: request/response with timeout and retries, fire-and-forget
//! streaming for the live lighting, unsolicited input reports, and plug/unplug detection.
//!
//! Two handles are opened on the same interface: one reader thread blocks on input reports, while
//! writes go through the other, so a pending read never delays a write.

use std::ffi::CString;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use hidapi::{HidApi, HidDevice};
use tauri::{AppHandle, Emitter};

const VENDOR_ID: u16 = 0x372e;
const PRODUCT_ID: u16 = 0x103e;
const USAGE_PAGE: u16 = 0xff60;
const REPORT_ID: u8 = 9;
const LEN: usize = 63;

struct Waiter {
    cmd: u8,
    idx: u8,
    sub: Option<u8>,
    tx: SyncSender<Vec<u8>>,
}

struct Conn {
    id: u64,
    path: CString,
    writer: Mutex<HidDevice>,
    waiter: Mutex<Option<Waiter>>,
    /// One request/response at a time, as on the device side.
    txn: Mutex<()>,
    alive: AtomicBool,
    streaming: AtomicBool,
}

impl Conn {
    fn write(&self, payload: &[u8]) -> Result<(), String> {
        let mut buf = [0u8; LEN + 1];
        buf[0] = REPORT_ID;
        let n = payload.len().min(LEN);
        buf[1..=n].copy_from_slice(&payload[..n]);
        self.writer.lock().unwrap().write(&buf).map(|_| ()).map_err(|e| e.to_string())
    }
}

pub struct Hid {
    api: Mutex<Option<HidApi>>,
    conn: Mutex<Option<Arc<Conn>>>,
    next_id: AtomicU64,
}

impl Hid {
    pub fn new() -> Self {
        Self { api: Mutex::new(HidApi::new().ok()), conn: Mutex::new(None), next_id: AtomicU64::new(1) }
    }

    fn current(&self) -> Option<Arc<Conn>> {
        self.conn.lock().unwrap().clone().filter(|c| c.alive.load(Ordering::SeqCst))
    }

    /// Path of the keyboard's config interface, after a fresh enumeration.
    fn find(&self) -> Option<CString> {
        let mut guard = self.api.lock().unwrap();
        let api = guard.as_mut()?;
        api.refresh_devices().ok()?;
        let found = api
            .device_list()
            .find(|d| d.vendor_id() == VENDOR_ID && d.product_id() == PRODUCT_ID && d.usage_page() == USAGE_PAGE)
            .map(|d| d.path().to_owned());
        found
    }

    fn open_path(&self, path: &CString) -> Result<(HidDevice, HidDevice), String> {
        let guard = self.api.lock().unwrap();
        let api = guard.as_ref().ok_or("HID is not available")?;
        let reader = api.open_path(path).map_err(|e| e.to_string())?;
        let writer = api.open_path(path).map_err(|e| e.to_string())?;
        Ok((reader, writer))
    }

    /// Marks the connection gone. Emits "hid-disconnect" only when it was live and `notify` is set,
    /// so an unplug reported by both the reader and the watcher fires once.
    fn drop_conn(&self, app: &AppHandle, conn: &Conn, notify: bool) {
        if conn.alive.swap(false, Ordering::SeqCst) {
            if let Some(w) = conn.waiter.lock().unwrap().take() {
                drop(w.tx); // wakes a pending transact with an error
            }
            if notify {
                let _ = app.emit("hid-disconnect", conn.id);
            }
        }
        let mut cur = self.conn.lock().unwrap();
        if cur.as_ref().is_some_and(|c| c.id == conn.id) {
            *cur = None;
        }
    }
}

fn reader_loop(app: AppHandle, hid: Arc<Hid>, conn: Arc<Conn>, dev: HidDevice) {
    let mut buf = [0u8; 64];
    while conn.alive.load(Ordering::SeqCst) {
        match dev.read_timeout(&mut buf, 100) {
            Ok(0) => continue,
            Ok(n) => {
                // Windows hands numbered reports over with the report id in front.
                if buf[0] != REPORT_ID {
                    continue;
                }
                let mut bytes = buf[1..n].to_vec();
                bytes.resize(LEN, 0);
                let mut slot = conn.waiter.lock().unwrap();
                let matched = slot
                    .as_ref()
                    .is_some_and(|w| bytes[0] == w.cmd && bytes[4] == w.idx && w.sub.map_or(true, |s| bytes[1] == s));
                if matched {
                    let w = slot.take().unwrap();
                    let _ = w.tx.try_send(bytes);
                } else {
                    drop(slot);
                    let _ = app.emit("hid-unsolicited", bytes);
                }
            }
            Err(_) => {
                hid.drop_conn(&app, &conn, true);
                return;
            }
        }
    }
}

/// Polls for the keyboard appearing or vanishing (hidapi has no hotplug events). Unplugging and the
/// re-enumeration after a polling-rate change both show up here within about a second.
pub fn start_watcher(app: AppHandle, hid: Arc<Hid>) {
    thread::spawn(move || {
        let mut present = hid.find().is_some();
        loop {
            thread::sleep(Duration::from_millis(1000));
            let path = hid.find();
            let cur = hid.conn.lock().unwrap().clone();
            if let Some(conn) = cur {
                if path.as_ref() != Some(&conn.path) {
                    hid.drop_conn(&app, &conn, true);
                }
            }
            if path.is_some() && !present {
                let _ = app.emit("hid-connect", ());
            }
            present = path.is_some();
        }
    });
}

#[tauri::command]
pub async fn hid_open(app: AppHandle, hid: tauri::State<'_, Arc<Hid>>) -> Result<bool, String> {
    let hid = hid.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let cur = hid.conn.lock().unwrap().clone();
        if let Some(old) = cur {
            hid.drop_conn(&app, &old, false);
        }
        let Some(path) = hid.find() else { return Ok(false) };
        let (reader, writer) = hid.open_path(&path)?;
        let conn = Arc::new(Conn {
            id: hid.next_id.fetch_add(1, Ordering::SeqCst),
            path,
            writer: Mutex::new(writer),
            waiter: Mutex::new(None),
            txn: Mutex::new(()),
            alive: AtomicBool::new(true),
            streaming: AtomicBool::new(false),
        });
        *hid.conn.lock().unwrap() = Some(conn.clone());
        let h = hid.clone();
        thread::spawn(move || reader_loop(app, h, conn, reader));
        Ok(true)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn hid_close(app: AppHandle, hid: tauri::State<'_, Arc<Hid>>) -> Result<(), String> {
    let cur = hid.conn.lock().unwrap().clone();
    if let Some(conn) = cur {
        hid.drop_conn(&app, &conn, false);
    }
    Ok(())
}

/// Sends one 63-byte packet and waits for the reply with the same command byte and packet index
/// (and sub-command, when `match_sub`). Retries on timeout like the WebHID version did.
#[tauri::command]
pub async fn hid_transact(
    hid: tauri::State<'_, Arc<Hid>>,
    packet: Vec<u8>,
    timeout: u64,
    retries: u32,
    match_sub: bool,
) -> Result<Vec<u8>, String> {
    let conn = hid.current().ok_or("Keyboard not connected")?;
    tauri::async_runtime::spawn_blocking(move || {
        let _turn = conn.txn.lock().unwrap();
        let (cmd, sub, idx) = (packet[0], packet[1], packet[4]);
        for _ in 0..=retries {
            if !conn.alive.load(Ordering::SeqCst) {
                break;
            }
            let (tx, rx) = sync_channel(1);
            *conn.waiter.lock().unwrap() = Some(Waiter { cmd, idx, sub: match_sub.then_some(sub), tx });
            if conn.write(&packet).is_ok() {
                if let Ok(reply) = rx.recv_timeout(Duration::from_millis(timeout)) {
                    return Ok(reply);
                }
            }
            conn.waiter.lock().unwrap().take();
            thread::sleep(Duration::from_millis(20));
        }
        Err(format!("No reply to command 0x{cmd:x}"))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Live lighting frames: no reply expected. A frame that arrives while the previous one is still
/// being written is dropped rather than queued, so the board never falls behind the music.
#[tauri::command]
pub async fn hid_stream(hid: tauri::State<'_, Arc<Hid>>, packets: Vec<Vec<u8>>) -> Result<(), String> {
    let Some(conn) = hid.current() else { return Ok(()) };
    if conn.streaming.swap(true, Ordering::SeqCst) {
        return Ok(());
    }
    tauri::async_runtime::spawn_blocking(move || {
        for p in &packets {
            if conn.write(p).is_err() {
                break;
            }
        }
        conn.streaming.store(false, Ordering::SeqCst);
    })
    .await
    .map_err(|e| e.to_string())
}
