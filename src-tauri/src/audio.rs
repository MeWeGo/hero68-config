//! Music rhythm audio: WASAPI loopback capture + spectrum bands, and the 30 fps frame clock.
//!
//! Replaces Electron's getDisplayMedia loopback + Web Audio AnalyserNode. The analysis copies what
//! Chrome's AnalyserNode does for fftSize 2048 / smoothingTimeConstant 0.5 (Blackman window, |X|/N,
//! exponential smoothing per read), then the band split, tilt, silence gate and auto-gain that
//! src/audio.js used to do. Each tick emits "audio-frame" with 15 band levels (before the user's
//! gain), which also drives the rhythm engine, so it keeps running while the window is minimised.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, SizedSample};
use realfft::RealFftPlanner;
use tauri::{AppHandle, Emitter};

const FFT: usize = 2048;
const SMOOTHING: f32 = 0.5;
const BANDS: usize = 15;
const FPS: f64 = 30.0;
/// WASAPI loopback delivers nothing while the PC is silent; older samples than this count as silence.
const STALE: Duration = Duration::from_millis(200);

struct Ring {
    buf: Vec<f32>,
    pos: usize,
    last: Instant,
}

impl Ring {
    fn push_frames<T: Copy>(&mut self, data: &[T], channels: usize, to_f32: impl Fn(T) -> f32) {
        for frame in data.chunks(channels) {
            // down-mix to mono by averaging, as Web Audio does for an analyser input
            let v = frame.iter().map(|&s| to_f32(s)).sum::<f32>() / channels as f32;
            self.buf[self.pos] = v;
            self.pos = (self.pos + 1) % FFT;
        }
        self.last = Instant::now();
    }

    /// The latest FFT samples, oldest first (zeros if nothing has played recently).
    fn snapshot(&self, out: &mut [f32]) {
        if self.last.elapsed() > STALE {
            out.fill(0.0);
            return;
        }
        for (i, o) in out.iter_mut().enumerate() {
            *o = self.buf[(self.pos + i) % FFT];
        }
    }
}

struct Analyser {
    window: Vec<f32>,
    smoothed: Vec<f32>,
    peak: f32,
}

impl Analyser {
    fn new() -> Self {
        let n = FFT as f32;
        let window = (0..FFT)
            .map(|i| {
                let x = i as f32 / n;
                0.42 - 0.5 * (2.0 * std::f32::consts::PI * x).cos() + 0.08 * (4.0 * std::f32::consts::PI * x).cos()
            })
            .collect();
        Self { window, smoothed: vec![0.0; FFT / 2], peak: 0.05 }
    }

    /// n log-spaced bands between 40 Hz and 14 kHz, normalised by the auto-gain peak (not clamped;
    /// the page applies the user's gain and clamps to 1).
    fn bands(&mut self, mags: &[f32], rate: f32) -> Vec<f32> {
        for (s, &m) in self.smoothed.iter_mut().zip(mags) {
            *s = SMOOTHING * *s + (1.0 - SMOOTHING) * m;
        }
        let hz_per_bin = rate / FFT as f32;
        let (lo, hi) = (40f32.ln(), 14000f32.ln());
        let n = BANDS as f32;
        let mut out = Vec::with_capacity(BANDS);
        let mut max = 0f32;
        for i in 0..BANDS {
            let fi = i as f32;
            let a = ((lo + (hi - lo) * fi / n).exp() / hz_per_bin).floor().max(1.0) as usize;
            let b = ((lo + (hi - lo) * (fi + 1.0) / n).exp() / hz_per_bin).floor().max(a as f32 + 1.0) as usize;
            let sum: f32 = (a..b).take_while(|&k| k < self.smoothed.len()).map(|k| self.smoothed[k]).sum();
            let v = sum / (b - a) as f32 * (1.0 + fi * 0.35); // tilt up the highs, music is bass-heavy
            max = max.max(v);
            out.push(v);
        }
        if max < 1e-4 {
            return vec![0.0; BANDS]; // silence gate, so auto-gain doesn't blow up the noise floor
        }
        // auto-gain: follow loud passages quickly, quiet ones slowly
        self.peak = if max > self.peak { max } else { (self.peak * 0.995).max(0.002) };
        out.iter().map(|v| v / self.peak).collect()
    }
}

fn build_stream<T: SizedSample + Send + 'static>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    ring: Arc<Mutex<Ring>>,
    to_f32: fn(T) -> f32,
) -> Result<cpal::Stream, String> {
    let channels = config.channels as usize;
    device
        .build_input_stream(
            config,
            move |data: &[T], _| ring.lock().unwrap().push_frames(data, channels, to_f32),
            |e| eprintln!("audio stream error: {e}"),
            None,
        )
        .map_err(|e| e.to_string())
}

/// Opens loopback capture on the default playback device. On WASAPI, an input stream built on an
/// output device records what that device is playing.
fn open_loopback(ring: Arc<Mutex<Ring>>) -> Result<(cpal::Stream, f32), String> {
    let host = cpal::default_host();
    let device = host.default_output_device().ok_or("No audio output device")?;
    let supported = device.default_output_config().map_err(|e| e.to_string())?;
    let rate = supported.sample_rate().0 as f32;
    let config: cpal::StreamConfig = supported.config();
    let stream = match supported.sample_format() {
        SampleFormat::F32 => build_stream::<f32>(&device, &config, ring, |s| s),
        SampleFormat::I16 => build_stream::<i16>(&device, &config, ring, |s| s as f32 / 32768.0),
        SampleFormat::I32 => build_stream::<i32>(&device, &config, ring, |s| s as f32 / 2147483648.0),
        SampleFormat::U16 => build_stream::<u16>(&device, &config, ring, |s| (s as f32 - 32768.0) / 32768.0),
        f => Err(format!("Unsupported sample format {f}")),
    }?;
    stream.play().map_err(|e| e.to_string())?;
    Ok((stream, rate))
}

fn run(app: AppHandle, stop: Arc<AtomicBool>, ready: std::sync::mpsc::Sender<Result<(), String>>) {
    let ring = Arc::new(Mutex::new(Ring { buf: vec![0.0; FFT], pos: 0, last: Instant::now() - STALE }));
    // the stream must stay on this thread (cpal streams aren't Send) and lives until stop
    let (_stream, rate) = match open_loopback(ring.clone()) {
        Ok(v) => {
            let _ = ready.send(Ok(()));
            v
        }
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };

    let fft = RealFftPlanner::<f32>::new().plan_fft_forward(FFT);
    let mut input = fft.make_input_vec();
    let mut spectrum = fft.make_output_vec();
    let mut mags = vec![0f32; FFT / 2];
    let mut analyser = Analyser::new();
    let frame = Duration::from_secs_f64(1.0 / FPS);
    let mut next = Instant::now();

    while !stop.load(Ordering::SeqCst) {
        ring.lock().unwrap().snapshot(&mut input);
        for (x, w) in input.iter_mut().zip(&analyser.window) {
            *x *= w;
        }
        if fft.process(&mut input, &mut spectrum).is_ok() {
            for (m, c) in mags.iter_mut().zip(&spectrum) {
                *m = c.norm() / FFT as f32;
            }
        }
        let bands = analyser.bands(&mags, rate);
        let _ = app.emit("audio-frame", bands);

        next += frame;
        let now = Instant::now();
        if next > now {
            thread::sleep(next - now);
        } else {
            next = now; // fell behind (e.g. system sleep): don't burst to catch up
        }
    }
}

#[derive(Default)]
pub struct Audio {
    stop: Mutex<Option<Arc<AtomicBool>>>,
}

#[tauri::command]
pub async fn audio_start(app: AppHandle, audio: tauri::State<'_, Audio>) -> Result<(), String> {
    let mut slot = audio.stop.lock().unwrap();
    if slot.is_some() {
        return Ok(());
    }
    let stop = Arc::new(AtomicBool::new(false));
    let (tx, rx) = channel();
    let s = stop.clone();
    thread::spawn(move || run(app, s, tx));
    match rx.recv() {
        Ok(Ok(())) => {
            *slot = Some(stop);
            Ok(())
        }
        Ok(Err(e)) => Err(e),
        Err(_) => Err("Audio capture thread failed".into()),
    }
}

#[tauri::command]
pub fn audio_stop(audio: tauri::State<'_, Audio>) {
    if let Some(stop) = audio.stop.lock().unwrap().take() {
        stop.store(true, Ordering::SeqCst);
    }
}
