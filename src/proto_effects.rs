// PROTOTYPE — offline effect screen variants (nowplaying-project/docs/offline-mode.md, build step 1).
// NP_EFFECT=A|B|C turns it on (idle screen -> effect, ←/→ or the yellow pill switch). Audio: the desktop mic via
// pw-record -> 16 log bands, standing in for Board 1's GEQ bins over UART; NP_FAKE=1 (or no pw-record) = synthetic
// 120 BPM. Throwaway: delete the losers + the switcher once Doug picks one.
use crate::{AppWindow, Fx, Ridge};
use slint::{ComponentHandle, Image, ModelRc, Rgba8Pixel, SharedPixelBuffer, Timer, TimerMode, VecModel};
use std::collections::VecDeque;
use std::f32::consts::PI;
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const NB: usize = 16;
type Bins = Arc<Mutex<([f32; NB], f32)>>; // bands 0..1, volume 0..1

pub fn start(ui: &AppWindow, settings: String) -> Option<Timer> {
    let v = std::env::var("NP_EFFECT").ok()?;
    let fx = ui.global::<Fx>();
    fx.set_on(true);
    // the last look swiped to wins over NP_EFFECT's
    let saved = std::fs::read_to_string(&settings).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
    let start = match v.as_str() { "B" | "b" => 1, "C" | "c" => 2, _ => 0 };
    fx.set_variant(saved.as_ref().and_then(|j| j["effect"].as_i64()).map_or(start, |e| e.rem_euclid(3) as i32));
    fx.on_step({
        let ui = ui.as_weak();
        move |d| {
            let fx = ui.unwrap();
            let fx = fx.global::<Fx>();
            let n = (fx.get_variant() + d).rem_euclid(3);
            fx.set_variant(n);
            // ponytail: rewrites the whole file — only key so far (idle_effect joins it in build step 4)
            let tmp = format!("{settings}.tmp");
            if let Err(e) = std::fs::write(&tmp, format!("{{\"effect\": {n}}}")).and_then(|_| std::fs::rename(&tmp, &settings)) {
                eprintln!("{settings}: {e}");
            }
        }
    });
    let bins: Bins = Arc::default();
    let src = if std::env::var("NP_FAKE").is_err() && mic(bins.clone()) { "mic" } else { "synth" };

    let mut st = State::default();
    let t0 = Instant::now();
    let timer = Timer::default();
    timer.start(TimerMode::Repeated, Duration::from_millis(16), {
        let ui = ui.as_weak();
        move || {
            let ui = ui.unwrap();
            let fx = ui.global::<Fx>();
            let t = t0.elapsed().as_secs_f32();
            let (raw, vol) = if src == "mic" { *bins.lock().unwrap() } else { synth(t) };
            let w = Instant::now();
            st.update(&raw, vol, t);
            match fx.get_variant() {
                0 => st.halo(&fx, t),
                1 => st.lava(&fx),
                _ => st.ridges(&fx),
            }
            st.ms = st.ms * 0.95 + w.elapsed().as_secs_f32() * 1000.0 * 0.05;
            fx.set_info(format!("{src} · {:.1} ms", st.ms).into());
        }
    });
    Some(timer)
}

#[derive(Default)]
struct State {
    s: [f32; NB],       // smoothed bands: fast attack, slow decay
    bass_avg: f32,
    beat: f32,          // 1 on a beat, decays
    hue: f32,
    phase: f32,         // lava motion, speeds up with volume
    last: f32,
    hist: VecDeque<Vec<f32>>,
    jitter: u32,
    tick: u32,
    ms: f32,
}

impl State {
    fn update(&mut self, raw: &[f32; NB], vol: f32, t: f32) {
        let dt = (t - self.last).clamp(0.0, 0.1);
        self.last = t;
        for (s, r) in self.s.iter_mut().zip(raw) {
            *s = if *r > *s { *r } else { *s * 0.88 + r * 0.12 };
        }
        let bass = (raw[0] + raw[1] + raw[2]) / 3.0;
        self.beat *= 0.86;
        if bass > self.bass_avg * 1.35 && bass > 0.35 && self.beat < 0.3 {
            self.beat = 1.0;
        }
        self.bass_avg = self.bass_avg * 0.97 + bass * 0.03;
        self.hue = (self.hue + dt * 6.0 + self.beat * 0.8) % 360.0;
        self.phase += dt * (0.25 + vol * 1.6);
    }

    fn band(&self, f: f32) -> f32 {
        let f = f.clamp(0.0, (NB - 1) as f32);
        let (i, k) = (f.floor() as usize, f.fract());
        self.s[i] * (1.0 - k) + self.s[(i + 1).min(NB - 1)] * k
    }

    // A: 96 spokes around a pulsing core, bass at the top mirrored down both sides, slow spin
    fn halo(&self, fx: &Fx, t: f32) {
        let n = 96;
        let mut p = String::with_capacity(n * 32);
        for k in 0..n {
            let u = k as f32 / n as f32;
            let m = 1.0 - (2.0 * u - 1.0).abs(); // 0 at the top, 1 at the bottom
            let v = self.band(m * (NB - 1) as f32);
            let a = u * 2.0 * PI - PI / 2.0 + t * 0.05;
            let r0 = 70.0 + 18.0 * self.beat;
            let r1 = r0 + 6.0 + 170.0 * v.powf(1.4);
            let (c, s) = (a.cos(), a.sin());
            p += &format!("M{:.1} {:.1}L{:.1} {:.1}", 400.0 + c * r0, 250.0 + s * r0, 400.0 + c * r1, 250.0 + s * r1);
        }
        fx.set_spokes(p.into());
        fx.set_core(((self.s[0] + self.s[1]) / 2.0).max(self.beat));
        fx.set_hue(self.hue);
    }

    // B: metaballs on a 160x96 field, upscaled smooth; each blob's size follows a band group
    fn lava(&self, fx: &Fx) {
        const W: usize = 160;
        const H: usize = 96;
        let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(W as u32, H as u32);
        let ph = self.phase;
        let blobs: Vec<(f32, f32, f32)> = (0..6)
            .map(|i| {
                let fi = i as f32;
                let g = self.s[i * 2..i * 2 + 3].iter().sum::<f32>() / 3.0;
                let x = 80.0 + 58.0 * (ph * (0.31 + fi * 0.07) + fi * 1.7).cos();
                let y = 48.0 + 34.0 * (ph * (0.23 + fi * 0.05) + fi * 2.9).sin();
                (x, y, 8.0 + 16.0 * g + 4.0 * self.beat)
            })
            .collect();
        for (j, px) in buf.make_mut_slice().iter_mut().enumerate() {
            let (x, y) = ((j % W) as f32, (j / W) as f32);
            let f: f32 = blobs.iter().map(|(bx, by, r)| r * r / ((x - bx).powi(2) + (y - by).powi(2) + 1.0)).sum();
            let v = smooth(0.45, 1.0, f) * (0.55 + 0.45 * smooth(1.0, 4.0, f));
            let h = self.hue - 40.0 + 80.0 * smooth(0.5, 4.0, f);
            let s = 0.85 - 0.45 * smooth(2.5, 6.0, f);
            let [r, g, b] = hsv(h, s, v * (0.75 + 0.25 * self.beat));
            *px = Rgba8Pixel { r, g, b, a: 255 };
        }
        fx.set_field(Image::from_rgba8(buf));
    }

    // C: stacked spectrum lines scrolling back ("Unknown Pleasures"), bass in the middle
    fn ridges(&mut self, fx: &Fx) {
        const N: usize = 20;
        const PTS: usize = 64;
        self.jitter = self.jitter.wrapping_mul(1664525).wrapping_add(1013904223);
        let mut seed = self.jitter;
        let prof: Vec<f32> = (0..PTS)
            .map(|i| {
                let x = i as f32 / (PTS - 1) as f32;
                let d = (x - 0.5).abs() * 2.0;
                let win = (-((x - 0.5) / 0.22).powi(2)).exp();
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let noise = (seed >> 16) as f32 / 65536.0;
                win * (self.band(d * (NB - 1) as f32) * 125.0 + noise * 6.0) + noise * 1.5
            })
            .collect();
        // scroll at 20 Hz; the front line follows every frame
        self.tick = self.tick.wrapping_add(1);
        if self.tick % 3 == 0 || self.hist.is_empty() {
            self.hist.push_back(prof);
        } else {
            *self.hist.back_mut().unwrap() = prof;
        }
        while self.hist.len() > N {
            self.hist.pop_front();
        }
        let (x0, x1) = (150.0, 650.0);
        let rows: Vec<Ridge> = self
            .hist
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let base = 185.0 + (i + N - self.hist.len()) as f32 * 13.5;
                let mut line = String::new();
                for (k, h) in p.iter().enumerate() {
                    let x = x0 + (x1 - x0) * k as f32 / (PTS - 1) as f32;
                    line += &format!("{}{:.1} {:.1}", if k == 0 { "M" } else { "L" }, x, base - h);
                }
                let fill = format!("{line}L{x1} 480L{x0} 480Z");
                Ridge { fill: fill.into(), line: line.into() }
            })
            .collect();
        fx.set_ridges(ModelRc::new(VecModel::from(rows)));
    }
}

fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn hsv(h: f32, s: f32, v: f32) -> [u8; 3] {
    let h = h.rem_euclid(360.0) / 60.0;
    let c = v * s;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let (r, g, b) = match h as u32 { 0 => (c, x, 0.0), 1 => (x, c, 0.0), 2 => (0.0, c, x), 3 => (0.0, x, c), 4 => (x, 0.0, c), _ => (c, 0.0, x) };
    let m = v - c;
    [((r + m) * 255.0) as u8, ((g + m) * 255.0) as u8, ((b + m) * 255.0) as u8]
}

// 120 BPM kick + wandering mids + hats
fn synth(t: f32) -> ([f32; NB], f32) {
    let kick = (-(t * 2.0).fract() * 9.0).exp();
    let hat = (-((t * 4.0 + 0.5).fract()) * 18.0).exp();
    let mut b = [0f32; NB];
    for (i, v) in b.iter_mut().enumerate() {
        let f = i as f32 / (NB - 1) as f32;
        let mid = 0.45 + 0.3 * (t * 0.7 + f * 5.0).sin() * (t * 0.31 + f * 2.0).cos();
        *v = (kick * (1.0 - f).powi(2) + mid * (1.0 - (f - 0.5).abs() * 1.4).max(0.0) * 0.7 + hat * f.powi(3)).clamp(0.0, 1.0);
    }
    (b, 0.5 + 0.4 * kick)
}

// desktop mic -> 16 log bands (50 Hz..8 kHz), Goertzel on a Hann window, auto-gain
fn mic(out: Bins) -> bool {
    const SR: f32 = 22050.0;
    const N: usize = 1024;
    let Ok(mut child) = Command::new("pw-record")
        .args(["--rate", "22050", "--channels", "1", "--format", "s16", "-"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    let mut pipe = child.stdout.take().unwrap();
    std::thread::spawn(move || {
        let _child = child;
        let win: Vec<f32> = (0..N).map(|i| 0.5 - 0.5 * (2.0 * PI * i as f32 / N as f32).cos()).collect();
        // 4 probe frequencies per band
        let probes: Vec<Vec<f32>> = (0..NB)
            .map(|b| (0..4).map(|k| 50.0 * (160f32).powf((b as f32 + (k as f32 + 0.5) / 4.0) / NB as f32)).collect())
            .collect();
        let mut ring = vec![0f32; N];
        let mut raw = [0u8; 1024]; // 512 samples
        let mut peak = 1e-3f32;
        loop {
            if pipe.read_exact(&mut raw).is_err() {
                return;
            }
            ring.drain(..512);
            ring.extend(raw.chunks(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0));
            let xs: Vec<f32> = ring.iter().zip(&win).map(|(x, w)| x * w).collect();
            let mut bands = [0f32; NB];
            for (b, fs) in bands.iter_mut().zip(&probes) {
                let p: f32 = fs
                    .iter()
                    .map(|f| {
                        let c = 2.0 * (2.0 * PI * f / SR).cos();
                        let (mut s1, mut s2) = (0f32, 0f32);
                        for x in &xs {
                            let s0 = x + c * s1 - s2;
                            s2 = s1;
                            s1 = s0;
                        }
                        s1 * s1 + s2 * s2 - c * s1 * s2
                    })
                    .sum();
                *b = (1.0 + p * 50.0).ln();
            }
            let mx = bands.iter().cloned().fold(0.0, f32::max);
            peak = (peak * 0.998).max(mx).max(0.5);
            let rms = (ring.iter().map(|x| x * x).sum::<f32>() / N as f32).sqrt();
            for b in bands.iter_mut() {
                *b = (*b / peak - 0.15).max(0.0) / 0.85;
            }
            *out.lock().unwrap() = (bands, (rms * 8.0).min(1.0));
        }
    });
    true
}
