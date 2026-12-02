// System-audio spectrum, computed in Rust (src-tauri/src/audio.rs: WASAPI loopback + FFT).
// The backend emits "audio-frame" 30 times a second with 15 auto-levelled bands; that event is also
// the rhythm engine's clock, so effects keep running while the window is minimised.

import { invoke, listen } from "./tauri.js";

export class AudioAnalyser {
  constructor() {
    this.latest = null;
    this.onFrame = null; // called on every backend frame
    this._unlisten = null;
  }

  get running() {
    return !!this._unlisten;
  }

  async start() {
    if (this.running) return;
    this._unlisten = await listen("audio-frame", (e) => {
      this.latest = e.payload;
      this.onFrame?.();
    });
    try {
      await invoke("audio_start");
    } catch (err) {
      this._unlisten();
      this._unlisten = null;
      throw new Error(String(err));
    }
  }

  stop() {
    invoke("audio_stop").catch(() => {});
    this._unlisten?.();
    this._unlisten = null;
    this.latest = null;
  }

  // n bands (the backend sends 15), each 0..1 after the user's gain.
  bands(n, gain = 1) {
    if (!this.latest) return new Array(n).fill(0);
    return this.latest.slice(0, n).map((v) => Math.min(1, v * gain));
  }
}
