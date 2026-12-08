// Auto mode's bar clock: a tempo estimate from Board 1's GEQ bins (bridge.py SSE `audio`, ~25 Hz) and a countdown
// of 4, 8, 12 or 16 bars (4 beats each), fired on the next strong onset once it runs out. Mic-only: no downbeat, so a
// switch lands on a beat, not necessarily the "one". Runs on the SSE thread; main.rs does the switching.
use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::Instant;

const WIN: usize = 200; // onset frames kept: 8 s at 25 Hz
const BARS: [f32; 4] = [4.0, 8.0, 12.0, 16.0];
const MAX_S: f32 = 24.0; // longest gap between switches: only the bar counts that fit at this tempo
const WAIT: f32 = 1.25; // beats to wait for a strong onset once the count runs out

pub struct Bars {
    flux: VecDeque<(f64, f32)>, // (seconds, onset strength: rise in total energy)
    prev: f32,
    bpm: Option<f32>,
    since_est: usize,
    beats_left: Option<f32>, // None: pick a bar count once the tempo is known
    last: Option<f64>,
    phase: f32, // beats since the last tick (the tempo dot)
}

static BARS_CLOCK: Mutex<Option<Bars>> = Mutex::new(None);

/// an SSE `audio` frame: (switch now, a beat tick for the tempo dot)
pub fn feed(v: &serde_json::Value) -> (bool, bool) {
    let Some(b) = v["bins"].as_array() else { return (false, false) };
    let e: f32 = b.iter().map(|x| x.as_f64().unwrap_or(0.0) as f32).sum();
    static T0: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    let t = T0.get_or_init(Instant::now).elapsed().as_secs_f64();
    BARS_CLOCK.lock().unwrap().get_or_insert_with(Bars::new).step(t, e)
}

/// a song-change switch just happened: count the bars from here
pub fn restart() {
    if let Some(b) = BARS_CLOCK.lock().unwrap().as_mut() {
        b.beats_left = None;
    }
}

impl Bars {
    fn new() -> Self {
        Bars { flux: VecDeque::new(), prev: 0.0, bpm: None, since_est: 0, beats_left: None, last: None, phase: 0.0 }
    }
}

/// beats until the next switch: a random bar count whose gap (+ the onset wait) fits MAX_S at `bpm`; 4 bars at worst
fn pick(bpm: f32) -> f32 {
    let fits: Vec<f32> = BARS.into_iter().filter(|n| (4.0 * n + WAIT) * 60.0 / bpm <= MAX_S).collect();
    4.0 * fits.get(crate::rand() as usize % fits.len().max(1)).copied().unwrap_or(BARS[0])
}

impl Bars {

    fn step(&mut self, t: f64, e: f32) -> (bool, bool) {
        let f = (e - self.prev).max(0.0);
        self.prev = e;
        let dt = self.last.map_or(0.0, |l| (t - l).min(0.5)) as f32; // a stalled stream doesn't count bars
        self.last = Some(t);
        self.flux.push_back((t, f));
        if self.flux.len() > WIN {
            self.flux.pop_front();
        }
        self.since_est += 1;
        if self.flux.len() == WIN && self.since_est >= 50 {
            self.since_est = 0;
            self.bpm = estimate(&self.flux);
        }
        let Some(bpm) = self.bpm else { return (false, false) };
        let mean = self.flux.iter().map(|x| x.1).sum::<f32>() / self.flux.len() as f32;
        let sd = (self.flux.iter().map(|x| (x.1 - mean).powi(2)).sum::<f32>() / self.flux.len() as f32).sqrt();
        let strong = f > mean + 1.5 * sd; // a strong onset (top of the window)
        // tempo dot: free-runs at bpm, a strong onset in the back half of a beat pulls the tick in (and re-phases it),
        // one just after a tick re-phases without a second tick
        self.phase += dt * bpm / 60.0;
        let tick = self.phase >= 1.0 || (strong && self.phase > 0.5);
        if tick || (strong && self.phase < 0.25) { self.phase = if strong { 0.0 } else { self.phase.fract() }; }
        let left = self.beats_left.get_or_insert_with(|| pick(bpm));
        *left -= dt * bpm / 60.0;
        if *left > 0.0 {
            return (false, tick);
        }
        // due: wait for a strong onset — the next beat is up to one beat away — or give up after WAIT
        if strong || *left < -WAIT {
            self.beats_left = None;
            return (true, tick);
        }
        (false, tick)
    }
}

/// beats per minute from the onset autocorrelation, 60..180; None while the room is quiet.
/// ponytail: octave correction only halves the lag (60 -> 120), never doubles it (a 160 BPM guess for an 80 BPM song stays).
fn estimate(flux: &VecDeque<(f64, f32)>) -> Option<f32> {
    let n = flux.len();
    let fps = (n - 1) as f64 / (flux[n - 1].0 - flux[0].0);
    let mean = flux.iter().map(|x| x.1).sum::<f32>() / n as f32;
    let x: Vec<f32> = flux.iter().map(|v| v.1 - mean).collect();
    let ac = |lag: usize| x.iter().zip(&x[lag..]).map(|(a, b)| a * b).sum::<f32>();
    let a0 = ac(0);
    if a0 <= 1e-3 {
        return None;
    }
    let (lo, hi) = ((fps * 60.0 / 180.0).floor() as usize, (fps * 60.0 / 60.0).ceil() as usize);
    let (mut lag, mut peak) = (lo.max(1)..=hi.min(n - 2)).map(|l| (l, ac(l))).max_by(|a, b| a.1.total_cmp(&b.1))?;
    if peak < 0.1 * a0 {
        return None; // no beat to speak of
    }
    // octave: a beat that lands on alternate 12/13-frame gaps (120 BPM at 25 Hz) correlates best at 2 beats; take the
    // half lag when it's nearly as strong
    if let Some((l, p)) = [lag / 2, lag.div_ceil(2)].into_iter().filter(|&l| l >= lo.max(2)).map(|l| (l, ac(l))).max_by(|a, b| a.1.total_cmp(&b.1)) {
        if p > 0.5 * peak { (lag, peak) = (l, p); }
    }
    // parabolic interpolation: 25 Hz frames are coarse (79 BPM sits between lags 18 and 19)
    let (l, c, r) = (ac(lag - 1), peak, ac(lag + 1));
    let d = if l - 2.0 * c + r != 0.0 { 0.5 * (l - r) / (l - 2.0 * c + r) } else { 0.0 };
    Some((60.0 * fps / (lag as f64 + d.clamp(-0.5, 0.5) as f64)) as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    // a kick every beat at `bpm`, 25 Hz frames
    fn run(bpm: f32, secs: f64) -> (Option<f32>, Vec<f64>) {
        let mut b = Bars::new();
        let mut fired = Vec::new();
        for i in 0..(secs * 25.0) as usize {
            let t = i as f64 / 25.0;
            let n = |i: usize| (i as f64 * bpm as f64 / 1500.0).floor(); // beats elapsed at frame i (25 Hz); integer-exact
            let kick = i > 0 && n(i) != n(i - 1);
            let e = if kick { 1000.0 } else { 100.0 };
            if b.step(t, e).0 {
                assert!(kick, "{bpm}: switched off the beat at {t:.2} s");
                fired.push(t);
            }
        }
        (b.bpm, fired)
    }

    #[test]
    fn tempo_and_bars() {
        for bpm in [79.0, 100.0, 128.0, 150.0] {
            let (est, fired) = run(bpm, 240.0);
            let est = est.unwrap();
            assert!((est - bpm).abs() / bpm < 0.03, "{bpm}: estimated {est}");
            // every gap is 4/8/12/16 bars (± half a bar: 25 Hz frames leave the tempo ~1-2 % off), and switches land on a kick
            let bar = 4.0 * 60.0 / bpm as f64;
            for w in fired.windows(2) {
                let bars = (w[1] - w[0]) / bar;
                assert!(BARS.iter().any(|&n| (bars - n as f64).abs() < 0.5), "{bpm}: gap of {bars:.2} bars");
                assert!(w[1] - w[0] <= MAX_S as f64 + 0.05, "{bpm}: gap of {:.1} s", w[1] - w[0]);
            }
            assert!(fired.len() >= 2, "{bpm}: only {} switches", fired.len());
        }
    }

    // once the tempo locks, the dot ticks on the kicks, once per beat
    #[test]
    fn dot_ticks_on_the_beat() {
        let bpm = 120.0;
        let mut b = Bars::new();
        let (mut ticks, mut on) = (0, 0);
        for i in 0..(60.0 * 25.0) as usize {
            let kick = i > 0 && (i * 2) / 25 != ((i - 1) * 2) / 25; // 2 beats/s at 25 Hz
            let (_, tick) = b.step(i as f64 / 25.0, if kick { 1000.0 } else { 100.0 });
            if i >= 25 * 30 && tick { ticks += 1; on += kick as usize; }
        }
        assert!((58..=62).contains(&ticks), "{ticks} ticks in 30 s at {bpm} (est {:?})", b.bpm);
        assert!(on * 10 >= ticks * 9, "only {on}/{ticks} ticks on a kick");
    }

    #[test]
    fn max_bars_per_tempo() {
        let longest = |bpm: f32| (0..200).map(|_| pick(bpm)).fold(0.0, f32::max) / 4.0;
        assert_eq!(longest(79.0), 4.0); // 8 bars = 24.3 s
        assert_eq!(longest(105.0), 8.0);
        assert_eq!(longest(150.0), 12.0);
        assert_eq!(longest(175.0), 16.0);
        assert_eq!(longest(30.0), 4.0); // nothing fits: 4 bars anyway
    }

    #[test]
    fn quiet_room_never_fires() {
        let mut b = Bars::new();
        assert!((0..2500).all(|i| b.step(i as f64 / 25.0, 50.0) == (false, false)));
    }

    // the real capture (Tool, "Pneuma", 40 s off viz): steady near 79 BPM at the start
    #[test]
    fn pneuma_capture() {
        let Ok(txt) = std::fs::read_to_string("fixtures/bins-pneuma.txt") else { return };
        let mut b = Bars::new();
        let mut first = None;
        for l in txt.lines() {
            let v: Vec<f64> = l.split_whitespace().map(|x| x.parse().unwrap()).collect();
            b.step(v[0], v[1..17].iter().sum::<f64>() as f32);
            if first.is_none() && b.bpm.is_some() {
                first = b.bpm;
            }
        }
        let bpm = first.unwrap();
        assert!((bpm - 79.0).abs() < 3.0, "first estimate {bpm}");
    }
}
