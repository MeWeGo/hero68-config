# HERO 68 Config

An open desktop configurator for the **AULA HERO 68 HE** (Hall-effect, wired) keyboard. It replaces the
WebHID site at hero.aulastar.com, which only runs in Chrome/Edge.

Built with Tauri v2 (WebView2 + Rust USB HID): no drivers, no browser needed.

> Unofficial project, not affiliated with or endorsed by AULA. Use at your own risk.

## Download

Grab the latest build from [Releases](https://github.com/MeWeGo/hero68-config/releases/latest):

- **HERO68-Config-Portable-x.y.z.exe**: just run it, nothing gets installed.
- **HERO68-Config-Setup-x.y.z.exe**: installer with a Start-menu shortcut.

The portable exe needs WebView2, which is preinstalled on current Windows.

Plug the keyboard in by USB and click **Connect** once. After that the app connects automatically.
Windows SmartScreen may warn because the exe isn't code-signed. Click *More info → Run anyway*.

## Build from source

Requires:

- Node 22+
- Rust (stable, via `rustup`)
- Visual Studio Build Tools with the **Desktop development with C++** workload
- WebView2 runtime (already on Windows 10/11)

```bash
npm install
npm start       # run in dev
npm run dist    # build into src-tauri/target/release (NSIS installer under bundle/nsis)
```

## Releasing

Releases are built by GitHub Actions only when a version tag is pushed. Normal commits don't trigger a build.

```bash
git tag v0.2.0
git push origin v0.2.0
```

The workflow sets the app version from the tag, builds both exes, and publishes them to a GitHub release
named after the tag.

## Features

| Tab | What it does |
| --- | --- |
| Performance | Per-key actuation point (0.10–4.00 mm), Rapid Trigger press/release sensitivity (0.01–4.00 mm), top/bottom dead zones (0–0.50 mm). Drag or Ctrl+click to multi-select. |
| Keymap | Remap any key on the Base / Fn1 / Fn2 layers, including media, mouse, shortcut combos, and the board's own functions (profiles, lighting controls). |
| Advanced keys | DKS (4 actions by press depth), mod-tap, toggle, SOCD / snap tap, multi-point (3 depths), release key. Per layer. |
| Macros | Record keyboard macros, add mouse clicks, edit delays, bind them as "run N times", "repeat while held" or "run until another key". |
| Lighting | Main RGB mode/colour/brightness/speed, side light, per-key colours (for the "Custom" mode). |
| Music rhythm | Keys react to whatever your PC is playing: Rock, spectrum bars, fire, beat ripple, center VU, circle VU, rainbow flow, sound wave, bass pulse, sparkle. Sensitivity, smoothing and palette, live preview on the on-screen board. |
| Settings | Polling rate (125 Hz – 8 kHz), Win-key lock, Mac mode, auto-calibration, debounce, guided switch calibration, profile export/import (JSON), device info. |
| Header | Switch between onboard profiles P1–P3. |

**Music rhythm** is built in. Unlike the AULA website, it needs no `HEROMusicServe.exe`. The Rust backend
captures system audio via WASAPI loopback (`cpal`), runs the FFT, and drives the 30 fps frame clock so
effects keep running while the window is minimised.

Macros are stored in the app (and in profile exports), because the keyboard has no command to read them back.
Upgrading from the old Electron build keeps them: on first start the app copies its saved macros and
music-rhythm settings over.
There's no sleep timer: the official configurator doesn't offer one for this wired magnetic board either.

## Protocol (reverse engineered)

Source: the `kb_by_v3_wired` controller in the official site's JS bundle. Every command below was
checked against a real board (firmware 3.20, UUID `0x110000000003`).

**Transport.** Vendor HID interface 2, usage page `0xFF60` / usage `0x61`. Output and input report id **9**,
63-byte payload:

```
[0] cmd  [1] sub/layer  [2] 0  [3] packet count  [4] packet index  [5] data len  [6..61] data  [62] checksum
checksum = 255 - (9 + sum(bytes[0..61])) % 256
```

Reads use `cmd | 0x80` and the reply echoes that byte. Writes are acked with an echo of the write `cmd`.
The `len` byte in a reply isn't always right (firmware reports 1 but carries 2 bytes), so read fixed offsets.

| Read | Write | Meaning | Data |
| --- | --- | --- | --- |
| `82 01` | – | UUID (model id) | 6 bytes BE |
| `82 02` | – | firmware | `lo, hi` (0x0320) |
| `82 06` / `82 08` | – | RT / distance precision | µm per unit (10 → 0.01 mm) |
| `84 01` | `04 01` | main lighting | `mode, rainbow?7:0, r, g, b, bright(0-20), speed(0-4)` |
| `84 06` | `04 06` | side light | same, bright 0-4. Write len = rainbow ? 4 : 7 |
| `84 11` | `04 11` | Mac mode | `0/1` |
| `84 15` | `04 15` | Win lock | `0/1` |
| `84 17` | `04 17` | polling level | 0=1k 1=500 2=250 3=125 4=8k 5=4k 6=2k. **The board re-enumerates on USB after a write.** |
| `90` | `10` | active profile | `0..2` |
| `83 <layer>` | `03 <layer>` | keymap | read: pos u16 list (≤9); entries `pos u16, keycode u32` |
| `93` | `13` | actuation | entries `pos u16, dist u16 (units), custom 0/1` (≤11/packet) |
| `99` | `19` | rapid trigger | entries `pos u16, enable, release u16, press u16, custom 0/1` (≤6/packet) |
| `86` | `06` | per-key RGB | entries `pos u16, r, g, b`. Writes are multi-packet using `[3]`/`[4]` |
| – | `11 <layer>` | reset layer | data `01` |
| `96` | `16` | dead zones | entries `pos u16, top u16, bottom u16, custom 0/1, enabled 0/1` (≤6/packet) |
| `84 18` | `04 18` | debounce | `0/1` |
| `84 19` | `04 19` | auto-calibration | `0/1` |
| `92 <layer>` | `12 <layer>` | advanced key | read per key: `02, pos u16`. `[2]` type: 1 TGL, 2 MT, 3 DKS, 4 SOCD, 5 MPT, 6 END (layouts in `src/protocol.js`). SOCD is stored on both keys of the pair |
| – | `05` | macro table | whole table, multi-packet. No read-back |
| `94 05` | `94 00` / `94 04` | calibration | `94 05` reads ranges, `94 00` starts (repeat every 1 s), `94 04` stops. Board streams `94 02` per-key depth while active |
| – | `08 02` | live colour, whole board | `r, g, b`. No ack |
| – | `08 01` | live colour, per key | groups `[r, g, b, n, pos × n]…`, unlisted keys dark, split across packets with `[3]`/`[4]`. No ack |

The `08` live stream was captured from AULA's music service with Frida (it isn't in the website's code).
It isn't saved to flash: the board falls back to its saved lighting about 3 s after the last frame.

**Keycodes** are 32-bit `TT MM KK LL`:
- `00 00 00 xx` is a HID usage. `00 mm kk 00` is a modifier combo (mm: 1=Ctrl 2=Shift 4=Alt 8=Win).
- `01` = mouse, `02 00 xx xx` = consumer/media, `03` = macro, `0d` = Fn.
- `07` = system (`0e` Win / `0f` Mac mode).
- `08 AA BB CC` = lighting control (AA 0 on/off, 2 mode, 3 bright, 4 speed. BB 1 up, 2 down. CC 0 main, 1 side).
- `09 00 00 nn` = switch to profile nn+1.

Key positions (`pos`) and on-screen geometry are in `src/data/layout68.js`.
