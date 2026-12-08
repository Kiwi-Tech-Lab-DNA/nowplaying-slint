// Slint port of the nowplaying kiosk (~/Code/nowplaying-pi/index.html): every screen, the bridge's knob
// toasts / mic banner / RE-CHECK, and the BUILDER tab (bridge.py's presets API). One worker thread polls the cloud and does the image work; album, mode-name,
// bridge and RE-CHECK requests run on their own short threads. The UI thread only sets properties.
use image::{imageops, imageops::FilterType, DynamicImage, RgbaImage};
use serde::{de::DeserializeOwned, Deserialize};
use slint::{ComponentHandle, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, Timer, TimerMode, VecModel};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::io::BufRead;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

slint::include_modules!();
mod bars;
mod effects;
mod wifi;

type Buf = SharedPixelBuffer<Rgba8Pixel>;

#[derive(Deserialize)]
struct Config {
    base: String,
    token: String,
    #[serde(default = "poll_ms", alias = "pollMs")]
    poll_ms: u64,
    #[serde(default = "bridge")]
    bridge: String, // bridge.py (np-bridge): SSE knob/heartbeat events, RE-CHECK relay, the Builder's presets
    #[serde(default = "library")]
    library: String, // Board 1's library.json (panel|strip -> slot -> {n, audio}): the Builder's pickers
    #[serde(default = "catalog")]
    catalog: String, // the cloud's enabled subset of the library (+ labels), cached by sync(); preferred over `library`
    #[serde(default = "settings")]
    settings: String, // the app's own settings {effect, idle_effect}; docs/offline-mode.md in nowplaying-project
}
fn poll_ms() -> u64 {
    4000
}
fn bridge() -> String {
    "http://127.0.0.1:8081".into()
}
fn library() -> String {
    "/etc/nowplaying/library.json".into()
}
fn catalog() -> String {
    "/etc/nowplaying/catalog.json".into()
}
fn settings() -> String {
    "/etc/nowplaying/settings.json".into()
}

#[derive(Deserialize, Clone, Default)]
struct Np {
    #[serde(skip)]
    ended: bool, // ours: idle because the song's timer ran out (over()), not because the cloud says so
    state: String,
    track_id: Option<String>,
    title: Option<String>,
    artist: Option<String>,
    album: Option<String>,
    cover_url: Option<String>,
    duration_s: Option<f64>,
    position_s: Option<f64>,
    #[serde(default)]
    recent: Vec<Recent>,
}
#[derive(Deserialize, Clone, Default)]
struct Recent {
    id: Option<String>,
    cover_url: Option<String>,
}
#[derive(Deserialize, Clone, Default)]
struct Album {
    title: Option<String>,
    artist: Option<String>,
    cover_url: Option<String>,
    #[serde(default)]
    tracks: Vec<Track>,
}
#[derive(Deserialize, Clone)]
struct Track {
    number: Option<i64>,
    title: Option<String>,
    apple_id: Option<String>,
    #[serde(default)]
    heard: bool,
}
#[derive(Deserialize, Clone)]
struct Knob {
    name: String,
    level: i64,
}
// bridge.py GET /presets: the built presets and the mode knob's cycle (the toast labels, in order)
#[derive(Deserialize)]
struct Presets {
    cycle: Vec<i64>,
    presets: HashMap<String, PresetInfo>,
}
#[derive(Deserialize, Clone)]
struct PresetInfo {
    name: String,
    panel: i64,
    strip: i64,
}

const PER_PAGE: usize = 8;

#[derive(Clone)]
struct Api {
    agent: ureq::Agent,
    base: String,
    token: String,
}
impl Api {
    fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, String> {
        let s = self
            .agent
            .get(format!("{}{path}", self.base))
            .header("Authorization", format!("Bearer {}", self.token))
            .call()
            .and_then(|mut r| r.body_mut().read_to_string())
            .map_err(|e| e.to_string())?;
        serde_json::from_str(&s).map_err(|e| e.to_string())
    }
    fn put(&self, path: &str, body: &[u8]) -> Result<(), String> {
        self.agent
            .put(format!("{}{path}", self.base))
            .header("Authorization", format!("Bearer {}", self.token))
            .header("Content-Type", "application/json")
            .send(body)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
    fn post(&self, path: &str) -> Result<(), String> {
        self.agent
            .post(format!("{}{path}", self.base))
            .header("Authorization", format!("Bearer {}", self.token))
            .send_empty()
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
    fn image(&self, url: &str) -> Result<DynamicImage, String> {
        // Cloudinary f_auto picks the format from Accept; keep it to formats we decode
        let bytes = self.agent.get(url).header("Accept", "image/jpeg,image/png,image/webp").call()
            .and_then(|mut r| r.body_mut().read_to_vec()).map_err(|e| e.to_string())?;
        image::load_from_memory(&bytes).map_err(|e| e.to_string())
    }
}

fn now_ms() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis()
}

fn buf(img: &RgbaImage) -> Buf {
    Buf::clone_from_slice(img.as_raw(), img.width(), img.height())
}

fn fit(img: &DynamicImage, s: u32) -> Buf {
    buf(&img.resize_to_fill(s, s, FilterType::Lanczos3).to_rgba8())
}

/// CSS `.cover{background-size:cover}` on the 800x480 box, then
/// `filter:blur(64px) saturate(1.3); transform:scale(1.4)`, composited on #0a0b0e.
/// Done at 1/8 scale: a 64px gaussian has nothing left at higher frequencies.
fn backdrop(src: &DynamicImage) -> RgbaImage {
    const S: f32 = 8.0;
    let (w, h) = ((800.0 / S) as u32, (480.0 / S) as u32);
    let sigma = 64.0 / S;
    let pad = (3.0 * sigma).ceil() as u32;
    let mut canvas = RgbaImage::new(w + 2 * pad, h + 2 * pad); // transparent outside the element, like Chrome
    imageops::overlay(&mut canvas, &src.resize_to_fill(w, h, FilterType::Triangle).to_rgba8(), pad as i64, pad as i64);
    let mut b = imageops::blur(&canvas, sigma);
    // channels are blurred independently with rgb=0 outside, so rgb is premultiplied: saturate, then "over" the page bg
    let bg = [10.0, 11.0, 14.0];
    for p in b.pixels_mut() {
        let [r, g, bl, a] = p.0.map(|v| v as f32);
        let s = 1.3;
        // CSS saturate() matrix
        let m = [
            [0.213 + 0.787 * s, 0.715 - 0.715 * s, 0.072 - 0.072 * s],
            [0.213 - 0.213 * s, 0.715 + 0.285 * s, 0.072 - 0.072 * s],
            [0.213 - 0.213 * s, 0.715 - 0.715 * s, 0.072 + 0.928 * s],
        ];
        let c = [r, g, bl];
        for i in 0..3 {
            let v = m[i][0] * c[0] + m[i][1] * c[1] + m[i][2] * c[2];
            p.0[i] = (v.clamp(0.0, a) + bg[i] * (1.0 - a / 255.0)).round().clamp(0.0, 255.0) as u8;
        }
        p.0[3] = 255;
    }
    // scale(1.4) about the centre: the screen sees the middle 1/1.4 of the element
    let (vw, vh) = (w as f32 / 1.4, h as f32 / 1.4);
    let (x0, y0) = (pad as f32 + (w as f32 - vw) / 2.0, pad as f32 + (h as f32 - vh) / 2.0);
    let crop = imageops::crop_imm(&b, x0.round() as u32, y0.round() as u32, vw.round() as u32, vh.round() as u32).to_image();
    imageops::resize(&crop, 400, 240, FilterType::CatmullRom)
}

/// CSS box-shadow (blur `b`, i.e. sigma b/2) of a w x h rounded rect, as an image padded by `b` on every side.
/// Pre-rendered because femtovg's GPU blur filter (Slint's drop-shadow) misrenders on VC4.
fn shadow(w: f32, h: f32, r: f32, b: f32, [cr, cg, cb, ca]: [u8; 4]) -> RgbaImage {
    let s = if b > 20.0 { 0.25 } else { 1.0 }; // big blurs are smooth: work small, scale up
    let (pw, ph) = (((w + 2.0 * b) * s).ceil() as u32, ((h + 2.0 * b) * s).ceil() as u32);
    let mask = RgbaImage::from_fn(pw, ph, |x, y| {
        // signed distance to the rounded rect, 1px antialiased
        let (px, py) = ((x as f32 + 0.5) / s - b - w / 2.0, (y as f32 + 0.5) / s - b - h / 2.0);
        let (qx, qy) = (px.abs() - w / 2.0 + r, py.abs() - h / 2.0 + r);
        let d = (qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r) * s;
        image::Rgba([cr, cg, cb, ((0.5 - d).clamp(0.0, 1.0) * ca as f32) as u8])
    });
    let mut img = imageops::blur(&mask, b / 2.0 * s);
    for p in img.pixels_mut() {
        p.0[..3].copy_from_slice(&[cr, cg, cb]); // blur only the alpha; keep the colour flat
    }
    if s != 1.0 {
        img = imageops::resize(&img, (w + 2.0 * b).ceil() as u32, (h + 2.0 * b).ceil() as u32, FilterType::Triangle);
    }
    img
}

/// `radial-gradient(120% 90% at 50% cy, rgba(120,150,190,.10) 0%, transparent 60%)` over #0a0b0e,
/// at 1/4 scale (it's smooth; Slint scales it up)
fn glow(cy: f32) -> RgbaImage {
    RgbaImage::from_fn(200, 120, |x, y| {
        let (dx, dy) = (((x as f32 + 0.5) * 4.0 - 400.0) / 960.0, ((y as f32 + 0.5) * 4.0 - 480.0 * cy) / 432.0);
        let a = 0.10 * (1.0 - dx.hypot(dy) / 0.6).max(0.0);
        let mix = |bg: f32, c: f32| (bg + a * (c - bg)).round() as u8;
        image::Rgba([mix(10.0, 120.0), mix(11.0, 150.0), mix(14.0, 190.0), 255])
    })
}

// ---- backdrop-filter ----
// Chrome blurs only the backdrop inside the glass element's own box, with mirrored edges. So each glass
// element gets a "frost" image: the blurred region of a plate, a Rust composite of what that screen paints
// under it (images and fills; text under 86-94 % opaque glass blurs to nothing and is left out).
const BG: [u8; 4] = [10, 11, 14, 255];
const PILL: (u32, u32, u32, u32, f32) = (220, 417, 360, 37, 14.0); // RE-CHECK + STOP pills (fits RE-CHECKING…), blur(14px)
const TOAST: (u32, u32, u32, u32, f32) = (240, 351, 320, 99, 20.0); // knob toast (mode-sized), blur(20px)
const BANNER: (u32, u32, u32, u32, f32) = (0, 0, 800, 42, 10.0); // mic-offline banner, blur(10px)

fn frost(plate: &RgbaImage, (x, y, w, h, sigma): (u32, u32, u32, u32, f32)) -> Buf {
    let pad = (3.0 * sigma).ceil() as u32;
    let src = imageops::crop_imm(plate, x, y, w, h).to_image();
    let mirror = |v: i64, n: u32| (if v < 0 { -v - 1 } else if v >= n as i64 { 2 * n as i64 - v - 1 } else { v }).clamp(0, n as i64 - 1) as u32;
    let padded = RgbaImage::from_fn(w + 2 * pad, h + 2 * pad, |i, j| {
        *src.get_pixel(mirror(i as i64 - pad as i64, w), mirror(j as i64 - pad as i64, h))
    });
    buf(&imageops::crop_imm(&imageops::fast_blur(&padded, sigma), pad, pad, w, h).to_image())
}

/// source-over a flat colour onto a rect
fn fill(img: &mut RgbaImage, x0: u32, y0: u32, x1: u32, y1: u32, [r, g, b, a]: [u8; 4]) {
    let a = a as f32 / 255.0;
    for y in y0..y1.min(img.height()) {
        for x in x0..x1.min(img.width()) {
            let p = img.get_pixel_mut(x, y);
            for (i, c) in [r, g, b].into_iter().enumerate() {
                p.0[i] = (p.0[i] as f32 * (1.0 - a) + c as f32 * a).round() as u8;
            }
        }
    }
}

fn plate_from(bg: &RgbaImage) -> RgbaImage {
    imageops::resize(bg, 800, 480, FilterType::Triangle)
}

/// Now Playing under the glass: backdrop, the dark gradient, cover shadow and cover
fn now_plate(backdrop: Option<&RgbaImage>, cover: Option<&RgbaImage>, shadow: &RgbaImage) -> RgbaImage {
    let mut p = backdrop.map(plate_from).unwrap_or_else(|| RgbaImage::from_pixel(800, 480, image::Rgba(BG)));
    for y in 0..480 {
        // linear-gradient(180deg, rgba(10,11,14,.55), rgba(10,11,14,.82))
        fill(&mut p, 0, y, 800, y + 1, [10, 11, 14, ((0.55 + 0.27 * y as f32 / 479.0) * 255.0).round() as u8]);
    }
    imageops::overlay(&mut p, shadow, 40 + 24 - 70, 100 + 24 + 30 - 70);
    match cover {
        Some(c) => imageops::overlay(&mut p, c, 40, 100),
        None => fill(&mut p, 40, 100, 380, 440, [0x1a, 0x1c, 0x22, 255]),
    }
    p
}

/// Recently under the glass: the page's tiles and the strip
fn recently_plate(tiles: &[Option<RgbaImage>]) -> RgbaImage {
    let mut p = RgbaImage::from_pixel(800, 480, image::Rgba(BG));
    for (i, t) in tiles.iter().enumerate() {
        let (x, y) = (65 + (i as u32 % 4) * 172, 64 + (i as u32 / 4) * 172);
        match t {
            Some(t) => imageops::overlay(&mut p, t, x as i64, y as i64),
            None => fill(&mut p, x, y, x + 154, y + 154, [255, 255, 255, 8]),
        }
    }
    fill(&mut p, 0, 414, 800, 480, [13, 14, 18, 235]);
    fill(&mut p, 0, 414, 800, 415, [255, 255, 255, 20]);
    p
}

fn rgba(b: &Buf) -> RgbaImage {
    RgbaImage::from_raw(b.width(), b.height(), b.as_bytes().to_vec()).unwrap()
}

enum Msg {
    Np(Np),
    Cover(Option<(Buf, Buf, Buf)>), // 340 cover, backdrop, 44 thumb; None = no cover_url
    Page(Vec<(Option<Buf>, bool)>, Option<Buf>), // tiles, frost under the playing tile's EQ badge
    Frost(usize, Buf, Buf),                       // screen kind (F_*): toast frost, banner frost
    Pill(Buf),
    Album(String, Option<Album>, Option<Buf>),
    Presets(Vec<(i64, PresetInfo)>, Option<Knob>), // the cycle, in order; the knob event to re-render
    Looks([Vec<Look>; 2]),         // the pickers' rows (panel, strip), after a catalog sync
    Knob(Knob),
    Scroll(i64),                   // mode-knob detents while the Builder holds the grab
    Done(Result<String, String>), // a Builder save / delete: the status line to show
    Beat(Option<bool>),            // Board 1 heartbeat: is an /ingest POST in flight (None = old firmware)
    Live(i64),                     // Board 1 heartbeat: the live mode's preset slot (auto mode never repeats it)
    Bars,                          // auto mode's bar clock ran out (bars.rs): a new look, on the beat
    Tick,                          // bars.rs: a beat (BEATS mode's tempo dot)
    Nets(Result<Vec<wifi::Net>, String>),
    Net(String),                   // the link
    Joined(String),                // a Settings join finished: the status line
    Forgot,                        // the network was forgotten: offline until a poll gets through
}

// what the UI-side helpers need to start requests and post results back
struct Ctx {
    api: Api,
    bridge: String,
    bridge_agent: ureq::Agent, // 4xx/5xx are not errors: the body carries bridge.py's reason
    weak: slint::Weak<AppWindow>,
    page: Arc<AtomicUsize>,
    wake: mpsc::Sender<()>,
    settings: String,
}
static CTX: OnceLock<Ctx> = OnceLock::new();

fn post(m: Msg) {
    let _ = CTX.get().unwrap().weak.upgrade_in_event_loop(move |ui| apply(&ui, m));
}

/// One bridge.py request. Err is the bridge's `error` reason (502 "no ACK …", 409 last preset) or the transport error.
fn bridge_call(method: &str, path: &str, body: Option<serde_json::Value>) -> Result<serde_json::Value, String> {
    let c = CTX.get().unwrap();
    let url = format!("{}{path}", c.bridge);
    let r = match (method, body) {
        ("POST", Some(b)) => c.bridge_agent.post(&url).header("Content-Type", "application/json").send(b.to_string()),
        ("POST", None) => c.bridge_agent.post(&url).send_empty(),
        ("DELETE", _) => c.bridge_agent.delete(&url).call(),
        _ => c.bridge_agent.get(&url).call(),
    };
    let mut r = r.map_err(|e| e.to_string())?;
    let s = r.body_mut().read_to_string().map_err(|e| e.to_string())?;
    let v: serde_json::Value = serde_json::from_str(&s).unwrap_or(serde_json::Value::Null);
    if r.status().is_success() {
        Ok(v)
    } else {
        Err(v["error"].as_str().map(String::from).unwrap_or_else(|| format!("bridge: HTTP {}", r.status())))
    }
}

/// settings.json holds several keys: read-modify-write so one setting doesn't drop another
fn save_setting(key: &str, v: serde_json::Value) {
    let path = &CTX.get().unwrap().settings;
    let mut j = load_settings(path);
    j[key] = v;
    let tmp = format!("{path}.tmp");
    if let Err(e) = std::fs::write(&tmp, j.to_string()).and_then(|_| std::fs::rename(&tmp, path)) {
        eprintln!("{path}: {e}");
    }
}
fn load_settings(path: &str) -> serde_json::Value {
    std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok())
        .filter(serde_json::Value::is_object).unwrap_or_else(|| serde_json::json!({}))
}

/// Board 1 streams the mode knob instead of applying it while the Builder is open
fn grab(on: bool) {
    std::thread::spawn(move || {
        if let Err(e) = bridge_call("POST", "/grab", Some(serde_json::json!({ "on": on }))) {
            eprintln!("grab: {e}");
        }
    });
}

/// The two picker columns, audio-reactive first, then by name: catalog.json's segment where the cloud has
/// curated one (non-empty), else library.json's. A missing catalog is the never-synced case, not an error.
fn load_library(library: &str, catalog: &str) -> [Vec<Look>; 2] {
    let read = |path: &str, optional: bool| -> serde_json::Value {
        match std::fs::read_to_string(path) {
            Err(e) if optional && e.kind() == std::io::ErrorKind::NotFound => serde_json::Value::Null,
            r => r.map_err(|e| e.to_string()).and_then(|s| serde_json::from_str(&s).map_err(|e| e.to_string()))
                .unwrap_or_else(|e| { eprintln!("{path}: {e}"); serde_json::Value::Null }),
        }
    };
    let (lib, cat) = (read(library, false), read(catalog, true));
    ["panel", "strip"].map(|k| {
        let v = if cat[k].as_object().is_some_and(|o| !o.is_empty()) { &cat } else { &lib };
        let mut rows: Vec<Look> = v[k].as_object().into_iter().flatten()
            .filter_map(|(slot, e)| Some(Look { slot: slot.parse().ok()?, name: e["n"].as_str()?.into(), audio: e["audio"].as_bool().unwrap_or(false) }))
            .collect();
        rows.sort_by(|a, b| b.audio.cmp(&a.audio).then_with(|| a.name.as_str().cmp(b.name.as_str())));
        if k == "strip" {
            rows.insert(0, Look { slot: 0, name: "Match panel".into(), audio: false }); // strip 0: Board 1 copies the panel's look
        }
        rows
    })
}

/// Catalog sync (docs/builder.md §Cloud): report library.json, cache the cloud's curated subset as catalog.json
/// (atomically: the app may be reading it), refresh the pickers. Any failure keeps the last cache. Every 10 min.
fn sync(api: Api, library: String, catalog: String) {
    loop {
        let tmp = format!("{catalog}.tmp");
        let r = std::fs::read(&library).map_err(|e| format!("{library}: {e}"))
            .and_then(|b| api.put("/library", &b).map_err(|e| format!("PUT library: {e}")))
            .and_then(|_| api.get::<serde_json::Value>("/catalog").map_err(|e| format!("GET catalog: {e}")))
            .and_then(|v| if v["panel"].is_object() && v["strip"].is_object() { Ok(v) } else { Err("catalog: not {panel, strip}".into()) })
            .and_then(|v| std::fs::write(&tmp, v.to_string()).and_then(|_| std::fs::rename(&tmp, &catalog)).map_err(|e| format!("{catalog}: {e}")));
        match r {
            Ok(()) => post(Msg::Looks(load_library(&library, &catalog))),
            Err(e) => eprintln!("catalog sync: {e}"),
        }
        std::thread::sleep(Duration::from_secs(600));
    }
}

fn worker(api: Api, poll: u64, page: Arc<AtomicUsize>, wake: mpsc::Receiver<()>) {
    let mut np = Np::default();
    let mut cover_url: Option<String> = None;
    let mut tiles: HashMap<String, Buf> = HashMap::new(); // ponytail: unbounded, ~95 KB per tile, recent[] is capped server-side
    let mut sent_key = String::new();
    let mut next = Instant::now();
    let shadow = shadow(292.0, 292.0, 12.0, 70.0, [0, 0, 0, 217]);
    // static screens' plates: boot and idle glows, the album panel
    let mut album = RgbaImage::from_pixel(800, 480, image::Rgba(BG));
    fill(&mut album, 0, 0, 300, 480, [255, 255, 255, 4]);
    fill(&mut album, 299, 0, 300, 480, [255, 255, 255, 15]);
    for (k, p) in [(F_BOOT, plate_from(&glow(0.46))), (F_IDLE, plate_from(&glow(0.38))), (F_ALBUM, album)] {
        post(Msg::Frost(k, frost(&p, TOAST), frost(&p, BANNER)));
    }
    let now = |bd: Option<&RgbaImage>, c: Option<&RgbaImage>| {
        let p = now_plate(bd, c, &shadow);
        post(Msg::Pill(frost(&p, PILL)));
        post(Msg::Frost(F_NOW, frost(&p, TOAST), frost(&p, BANNER)));
    };
    now(None, None);
    loop {
        if Instant::now() >= next {
            next = Instant::now() + Duration::from_millis(poll);
            match api.get::<Np>("/nowplaying") {
                Ok(mut d) => {
                    if over(&d, 1.0) {
                        // the song ran out but the cloud still holds it (its throttle): idle. 1 s slack: a poll just after
                        // tick() ended it locally mustn't flip it back for a moment (and auto-switch twice)
                        d.state = "idle".into();
                        d.ended = true;
                    }
                    np = d;
                    post(Msg::Np(np.clone()));
                    if np.cover_url != cover_url && np.state == "playing" {
                        cover_url = np.cover_url.clone();
                        match cover_url.as_deref().map(|u| api.image(u)) {
                            Some(Ok(img)) => {
                                let (c, bd) = (img.resize_to_fill(340, 340, FilterType::Lanczos3).to_rgba8(), backdrop(&img));
                                post(Msg::Cover(Some((buf(&c), buf(&bd), fit(&img, 44)))));
                                now(Some(&bd), Some(&c));
                            }
                            Some(Err(e)) => eprintln!("cover: {e}"),
                            None => {
                                post(Msg::Cover(None));
                                now(None, None);
                            }
                        }
                    }
                }
                Err(e) => eprintln!("poll: {e}"), // keep the last frame on a blip, like the kiosk
            }
        }
        // tiles for the visible page, sent as each one lands
        let p = page.load(Ordering::Relaxed);
        let cur = if np.state == "playing" { np.track_id.clone() } else { None };
        let visible: Vec<Recent> = np.recent.iter().skip(p * PER_PAGE).take(PER_PAGE).cloned().collect();
        loop {
            let key = format!(
                "{p}|{cur:?}|{}",
                visible.iter().map(|t| format!("{}{}", t.id.as_deref().unwrap_or(""), tiles.contains_key(t.cover_url.as_deref().unwrap_or("")))).collect::<String>()
            );
            if key != sent_key {
                sent_key = key;
                let page: Vec<(Option<Buf>, bool)> = visible
                    .iter()
                    .map(|t| (t.cover_url.as_ref().and_then(|u| tiles.get(u)).cloned(), cur.is_some() && t.id == cur))
                    .collect();
                let imgs: Vec<Option<RgbaImage>> = page.iter().map(|(b, _)| b.as_ref().map(rgba)).collect();
                // EQ badge: top/right 8 on the tile, 20x19, blur(4px)
                let badge = page.iter().zip(&imgs).find(|((_, c), _)| *c).and_then(|(_, i)| i.as_ref()).map(|i| frost(i, (126, 8, 20, 19, 4.0)));
                let p = recently_plate(&imgs);
                post(Msg::Frost(F_RECENT, frost(&p, TOAST), frost(&p, BANNER)));
                post(Msg::Page(page, badge));
            }
            // visible page first, then every other page, so any swipe lands on loaded covers.
            // Fetched + resized PER_PAGE at a time in parallel: each fetch is ~0.2 s of latency.
            let mut seen = HashSet::new();
            let batch: Vec<String> = np.recent.iter().skip(p * PER_PAGE).chain(np.recent.iter().take(p * PER_PAGE))
                .filter_map(|t| t.cover_url.clone())
                .filter(|u| !tiles.contains_key(u) && seen.insert(u.clone()))
                .take(PER_PAGE)
                .collect();
            if batch.is_empty() {
                break;
            }
            let got: Vec<_> = std::thread::scope(|s| {
                let hs: Vec<_> = batch.iter().map(|u| s.spawn(|| api.image(u).map(|img| fit(&img, 154)))).collect();
                hs.into_iter().map(|h| h.join().unwrap()).collect()
            });
            let mut failed = false;
            for (u, r) in batch.into_iter().zip(got) {
                match r {
                    Ok(b) => { tiles.insert(u, b); }
                    Err(e) => { eprintln!("tile: {e}"); failed = true; }
                }
            }
            if failed || page.load(Ordering::Relaxed) != p { // a failure retries on the next poll
                break;
            }
        }
        // a wake (RE-CHECK done, STOP) polls now; without resetting `next` it only re-ran the loop and slept again
        if wake.recv_timeout(next.saturating_duration_since(Instant::now())).is_ok() {
            next = Instant::now();
        }
    }
}

/// bridge.py's SSE stream: knob events -> toast, heartbeats -> mic banner, audio -> the effect. Reconnects like EventSource.
fn bridge_events(url: String) {
    let agent: ureq::Agent = ureq::Agent::config_builder().build().into(); // no timeout: it's a stream
    loop {
        if let Ok(r) = agent.get(format!("{url}/events")).call() {
            for line in std::io::BufReader::new(r.into_body().into_reader()).lines() {
                let Ok(line) = line else { break };
                let Some(Ok(v)) = line.strip_prefix("data:").map(|d| serde_json::from_str::<serde_json::Value>(d.trim())) else { continue };
                match v["type"].as_str() {
                    Some("knob") => match v["delta"].as_i64() {
                        Some(d) => post(Msg::Scroll(d)), // grabbed: detents, not a level
                        None => { if let Ok(k) = serde_json::from_value(v) { post(Msg::Knob(k)); } }
                    },
                    Some("heartbeat") => {
                        if let Some(slot) = v["preset"].as_i64() { post(Msg::Live(slot)); }
                        post(Msg::Beat(v["ingest"].as_bool()))
                    }
                    Some("audio") => {
                        effects::feed(&v);
                        let (switch, tick) = bars::feed(&v);
                        if switch { post(Msg::Bars); }
                        if tick { post(Msg::Tick); }
                    }
                    _ => {}
                }
            }
        }
        std::thread::sleep(Duration::from_secs(3)); // EventSource's default retry
    }
}

// UI-thread state (the kiosk's globals)
struct App {
    np: Np,
    at: Instant, // when np landed: the progress anchor (position_s advances by wall clock)
    album_id: Option<String>,
    album: Option<Album>,
    busy: bool,
    recheck: Option<(Instant, u8, bool)>, // RE-CHECK spinner: tapped at, uploads left to finish (2 if one was mid-flight), any seen
    ingest: bool,                   // Board 1's last heartbeat: an upload in flight
    modes: Vec<String>,
    modes_at: Option<Instant>,
    mode: i64, // Board 1's mode index: its heartbeat's live preset (else the last knob level / our own auto step)
    toast: Timer,
    beat: Option<Instant>,
    forgot: bool, // offline at once after Forget; the next good poll (Ethernet, another network) clears it
    frosts: [(Image, Image); 5], // per screen kind (F_*): toast, banner
    // Builder: the library per segment (panel, strip), the highlighted row of each, the cycle,
    // and the PREVIEW debounce (slot per segment, sent 150 ms after the last change)
    looks: [Vec<Look>; 2],
    sel: [usize; 2],
    presets: Vec<(i64, PresetInfo)>,
    pending: [Option<i64>; 2],
    preview: Timer,
    status: Timer,
}
const F_NOW: usize = 0;
const F_IDLE: usize = 1;
const F_RECENT: usize = 2;
const F_ALBUM: usize = 3;
const F_BOOT: usize = 4;
thread_local! {
    static APP: RefCell<App> = RefCell::new(App {
        np: Np::default(),
        at: Instant::now(),
        album_id: None,
        album: None,
        busy: false,
        recheck: None,
        ingest: false,
        // fallback until /modes answers (the kiosk's seed list)
        modes: ["Mountain", "Blade", "Bruce", "Bumble", "Moonman", "Snoopy", "Zilla", "Lyrics"].map(String::from).to_vec(),
        modes_at: None,
        mode: 0,
        toast: Timer::default(),
        beat: None,
        forgot: false,
        frosts: Default::default(),
        looks: Default::default(),
        sel: [0, 0],
        presets: Vec::new(),
        pending: [None, None],
        preview: Timer::default(),
        status: Timer::default(),
    });
}

fn fmt(s: f64) -> String {
    let s = s.max(0.0) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

// SIGUSR1 -> snapshot to shots/<epoch ms>.png on the next tick (touch test / docs)
static SHOT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
extern "C" fn on_usr1(_: libc::c_int) {
    SHOT.store(true, Ordering::Relaxed);
}

// per-tick light update (kiosk tick(), every 250 ms): mic banner, progress
fn tick(ui: &AppWindow) {
    recheck_step(ui, None);
    if SHOT.swap(false, Ordering::Relaxed) {
        shot(ui, &format!("shots/{}.png", now_ms()));
    }
    let ended = APP.with(|a| {
        let a = a.borrow();
        // offline: 30 s since the last good poll (`at` starts at launch, so a boot gets the same 30 s for WiFi to
        // join: it lands ~10 s after the boot gate). Going offline shows the effect (NOW / RECENTLY -> screen 0);
        // the Builder and an open album stay put
        // the Settings WiFi toggle / Forget are offline on purpose: at once, not after 30 s
        let off = ui.get_have_np() && (!ui.get_wifi_on() || a.forgot || a.at.elapsed() > Duration::from_secs(30));
        if off && !ui.get_offline() {
            eprintln!("offline");
            std::thread::spawn(|| post(Msg::Net(wifi::status()))); 
            if ui.get_screen() <= 1 {
                ui.set_screen(0);
            }
        }
        ui.set_offline(off);
        // EAR_TIMEOUT_MS = 3000, matches Board 2 firmware; armed only once the ear has been heard
        let off = a.beat.is_some_and(|t| t.elapsed() > Duration::from_secs(3));
        if off && !ui.get_banner_on() {
            ui.invoke_banner_restart();
        }
        ui.set_banner_on(off);
        let k = match ui.get_screen() {
            _ if !ui.get_have_np() => F_BOOT,
            0 if ui.get_playing() => F_NOW,
            0 => F_IDLE,
            1 => F_RECENT,
            _ => F_ALBUM,
        };
        ui.set_toast_frost(a.frosts[k].0.clone());
        ui.set_banner_frost(a.frosts[k].1.clone());
        let np = &a.np;
        let mut e = np.position_s.unwrap_or(0.0) + a.at.elapsed().as_secs_f64(); // counts up even with no duration
        // the timer ran out but the cloud still says this song (its throttle holds it): auto mode's cue, once per track
        let ended = over(np, a.at.elapsed().as_secs_f64()).then(|| np.clone());
        if ui.get_screen() == 0 && np.state == "playing" {
            if let Some(d) = np.duration_s {
                e = e.min(d);
                ui.set_pct(if d > 0.0 { (e / d).min(1.0) as f32 } else { 0.0 });
            }
            ui.set_elapsed(fmt(e).into());
        }
        ended
    });
    if let Some(mut np) = ended {
        // the timer ran out: idle (the stop transition, and auto mode's look); the next poll agrees (over())
        np.state = "idle".into();
        np.ended = true;
        apply(ui, Msg::Np(np));
    }
}

fn go(ui: &AppWindow, s: i32) {
    let was = ui.get_screen();
    ui.set_screen(s);
    if s != 2 {
        APP.with(|a| a.borrow_mut().album_id = None);
    }
    if (was == 3) != (s == 3) {
        grab(s == 3); // entering / leaving the Builder (leaving: the board reloads its current preset)
    }
    if s == 3 {
        load_modes(true, None); // the presets column
    }
    if s == 4 && was != 4 {
        rescan(ui);
    }
    tick(ui);
}

// ---- Builder ----

/// Highlight row `i` of segment `seg` (0 panel, 1 strip) and preview it, debounced
fn pick(ui: &AppWindow, seg: usize, i: i64) {
    let i = APP.with(|a| {
        let mut a = a.borrow_mut();
        let n = a.looks[seg].len();
        if n == 0 {
            return None;
        }
        let i = i.clamp(0, n as i64 - 1) as usize;
        a.sel[seg] = i;
        a.pending[seg] = Some(a.looks[seg][i].slot as i64);
        if seg == 0 && a.looks[1].get(a.sel[1]).is_some_and(|l| l.slot == 0) {
            a.pending[1] = Some(0); // "Match panel" follows the new panel look
        }
        Some(i)
    });
    let Some(i) = i else { return };
    if seg == 0 { ui.set_panel_sel(i as i32) } else { ui.set_strip_sel(i as i32) }
    APP.with(|a| {
        a.borrow().preview.start(TimerMode::SingleShot, Duration::from_millis(150), || {
            let (pend, panel) = APP.with(|a| {
                let mut a = a.borrow_mut();
                (std::mem::take(&mut a.pending), a.looks[0].get(a.sel[0]).map(|l| l.slot as i64))
            });
            std::thread::spawn(move || {
                for (seg, slot) in pend.into_iter().enumerate() {
                    let slot = if slot == Some(0) { panel } else { slot }; // "Match panel": the panel's slot, on seg 1
                    if let Some(slot) = slot && let Err(e) = bridge_call("POST", "/preview", Some(serde_json::json!({ "seg": seg, "slot": slot }))) {
                        eprintln!("preview: {e}");
                    }
                }
            });
        })
    });
}

/// presets row -> both pickers (cheap "edit": preview, re-save as new)
fn load_preset(ui: &AppWindow, i: i32) {
    let Some((_, p)) = APP.with(|a| a.borrow().presets.get(i as usize).cloned()) else { return };
    for (seg, slot) in [(0, p.panel), (1, p.strip)] {
        if let Some(i) = APP.with(|a| a.borrow().looks[seg].iter().position(|l| l.slot as i64 == slot)) {
            pick(ui, seg, i as i64);
        }
    }
}

fn status(ui: &AppWindow, s: String) {
    ui.set_builder_status(s.into());
    let w = ui.as_weak();
    APP.with(|a| a.borrow().status.start(TimerMode::SingleShot, Duration::from_secs(4), move || w.unwrap().set_builder_status("".into())));
}

/// POST /preset with the two highlighted slots; DELETE /preset/N. One at a time: each waits for the board's ACK.
fn save(ui: &AppWindow, del: Option<i32>) {
    if ui.get_builder_busy() {
        return;
    }
    let req = APP.with(|a| {
        let a = a.borrow();
        match del {
            Some(i) => a.presets.get(i as usize).map(|(slot, _)| ("DELETE", format!("/preset/{slot}"), None, "Deleted".to_string())),
            None => Some(("POST", "/preset".to_string(), Some(serde_json::json!({ "panel": a.looks[0].get(a.sel[0])?.slot, "strip": a.looks[1].get(a.sel[1])?.slot })), "Saved: ".to_string())),
        }
    });
    let Some((method, path, body, ok)) = req else { return };
    ui.set_builder_busy(true);
    std::thread::spawn(move || {
        let r = bridge_call(method, &path, body)
            .map(|v| format!("{ok}{}", v["name"].as_str().unwrap_or("")))
            .map_err(|e| format!("{} failed: {e}", if del.is_some() { "Delete" } else { "Save" }));
        post(Msg::Done(r));
    });
}

// ---- Settings ----

fn rescan(ui: &AppWindow) {
    if !ui.get_wifi_on() {
        ui.set_nets(ModelRc::default());
        std::thread::spawn(|| post(Msg::Net(wifi::status())));
        return;
    }
    if ui.get_scanning() {
        return;
    }
    ui.set_scanning(true);
    std::thread::spawn(|| {
        post(Msg::Net(wifi::status()));
        post(Msg::Nets(wifi::scan()));
    });
}

/// join on this screen (nmcli), then hand the same credentials to Board 1 (bridge.py -> UART PROVISION)
fn join(ui: &AppWindow, ssid: String, psk: String) {
    ui.set_wifi_busy(true);
    ui.set_wifi_status(format!("Connecting to {ssid}…").into());
    std::thread::spawn(move || {
        let r = match wifi::connect(&ssid, &psk) {
            Err(e) => format!("Couldn't join {ssid}: {e}"),
            Ok(()) => board1(bridge_call("POST", "/wifi", Some(serde_json::json!({ "ssid": ssid, "psk": psk }))), &format!("Joined {ssid}.")),
        };
        eprintln!("wifi: {r}");
        post(Msg::Joined(r));
        post(Msg::Net(wifi::status()));
    });
}

/// WiFi off/on and forget: this screen (nmcli) first, then Board 1 (bridge.py -> UART WIFI / empty PROVISION)
fn wifi_change(ui: &AppWindow, doing: &str, f: impl FnOnce() -> Result<String, String> + Send + 'static) {
    ui.set_wifi_busy(true);
    ui.set_wifi_status(doing.into());
    std::thread::spawn(move || {
        let r = f().unwrap_or_else(|e| e);
        eprintln!("wifi: {r}");
        post(Msg::Joined(r));
    });
}

/// the owner sees one device: Board 1's half stays out of the status line (a miss is re-pushed on its next boot)
fn board1(r: Result<serde_json::Value, String>, done: &str) -> String {
    if let Err(e) = r {
        eprintln!("wifi: board 1 didn't take it ({e}); re-pushed when it restarts");
    }
    done.into()
}

fn open_album(ui: &AppWindow, id: String) {
    ui.set_screen(2);
    ui.set_album_state(0); // "Loading…" frame right away
    APP.with(|a| {
        let mut a = a.borrow_mut();
        a.album_id = Some(id.clone());
        a.album = None;
    });
    let api = CTX.get().unwrap().api.clone();
    std::thread::spawn(move || {
        // /album has no `ok` field: a miss is 200 {tracks:[]}; ok is derived from the tracklist in apply
        let al = api.get::<Album>(&format!("/album/{id}")).map_err(|e| eprintln!("album: {e}")).ok();
        let cover = al.as_ref().and_then(|a| a.cover_url.as_deref()).and_then(|u| api.image(u).ok()).map(|i| fit(&i, 248));
        post(Msg::Album(id, al, cover));
    });
}

fn album_rows(ui: &AppWindow) {
    APP.with(|a| {
        let a = a.borrow();
        let Some(al) = &a.album else { return };
        let cur = if a.np.state == "playing" { a.np.track_id.clone() } else { None };
        let rows: Vec<Row> = al.tracks.iter().map(|t| Row {
            num: t.number.map(|n| n.to_string()).unwrap_or_default().into(),
            title: t.title.clone().unwrap_or_default().into(),
            heard: t.heard,
            cur: cur.is_some() && t.apple_id == cur,
        }).collect();
        ui.set_album_rows(ModelRc::new(VecModel::from(rows)));
    });
}

fn recheck(ui: &AppWindow) {
    if APP.with(|a| std::mem::replace(&mut a.borrow_mut().busy, true)) {
        return;
    }
    ui.set_busy(true);
    // tapped mid-upload: that one finishes first, then Board 1 sends the RE-CHECK upload
    APP.with(|a| { let mut a = a.borrow_mut(); a.recheck = Some((Instant::now(), if a.ingest { 2 } else { 1 }, a.ingest)); });
    let url = format!("{}/recheck", CTX.get().unwrap().bridge);
    std::thread::spawn(move || {
        // relay the tap to the ear; it re-ingests (bridge: 204, even when the port is closed)
        match ureq::post(&url).send_empty() {
            Ok(r) => eprintln!("recheck: bridge {}", r.status()),
            Err(e) => eprintln!("recheck: {e}"),
        }
    });
}

/// The RE-CHECK spinner runs until Board 1's heartbeat says its upload is done (the cloud answered), then the
/// poll is kicked for the result. Give up after 4 s if no upload ever showed (old firmware, WiFi down), or 20 s.
/// Board 1's own uploads (cadence, onset) spin it too: any upload in flight is a re-check.
fn recheck_step(ui: &AppWindow, ingest: Option<bool>) {
    let (busy, done) = APP.with(|a| {
        let mut a = a.borrow_mut();
        let was = a.ingest;
        if let Some(i) = ingest { a.ingest = i; }
        let ended = was && !a.ingest; // an upload finished: the cloud answered
        let mut done = ended;
        if let Some((at, mut left, mut seen)) = a.recheck {
            seen |= a.ingest;
            if ended { left = left.saturating_sub(1); }
            let t = at.elapsed();
            let finish = left == 0 || (!seen && t > Duration::from_secs(4)) || t > Duration::from_secs(20);
            a.recheck = if finish { None } else { Some((at, left, seen)) };
            if finish { a.busy = false; }
            done |= finish;
        }
        (a.busy || a.ingest, done)
    });
    if ui.get_busy() != busy { ui.set_busy(busy); }
    if done {
        let _ = CTX.get().unwrap().wake.send(());
    }
}

/// STOP: the cloud folds this device to idle. Leave NOW at once (no waiting on the two cloud round trips);
/// the kicked poll confirms it, or brings the song back if the POST failed.
fn stop(ui: &AppWindow) {
    ui.set_playing(false);
    if ui.get_screen() == 0 {
        ui.set_screen(if ui.get_idle_effect() { 0 } else { 1 });
    }
    std::thread::spawn(|| {
        let c = CTX.get().unwrap();
        match c.api.post("/stop") {
            Ok(()) => { let _ = c.wake.send(()); }
            Err(e) => eprintln!("stop: {e}"),
        }
    });
}

/// Refresh the presets (toast labels + the Builder column) from the bridge (throttled to 4 s unless forced);
/// `ev` re-renders that toast if the names changed
fn load_modes(force: bool, ev: Option<Knob>) {
    let go = APP.with(|a| {
        let mut a = a.borrow_mut();
        if !force && a.modes_at.is_some_and(|t| t.elapsed() < Duration::from_secs(4)) {
            return false;
        }
        a.modes_at = Some(Instant::now());
        true
    });
    if go {
        std::thread::spawn(move || {
            // retry: at boot the bridge comes up after us, and an empty list leaves auto mode silently dead
            for tries in 1.. {
                match bridge_call("GET", "/presets", None).and_then(|v| serde_json::from_value::<Presets>(v).map_err(|e| e.to_string())) {
                    Ok(p) => return post(Msg::Presets(p.cycle.iter().filter_map(|s| p.presets.get(&s.to_string()).map(|i| (*s, i.clone()))).collect(), ev)),
                    Err(e) if tries >= 30 => return eprintln!("presets: {e}"), // ~1 min: keep the last-known names
                    Err(_) => std::thread::sleep(Duration::from_secs(2)),
                }
            }
        });
    }
}

/// auto mode's cross-fade on Board 1 (ms, max 2550): the outgoing frame blends into the new look
const FADE_MS: u32 = 800;

/// a playing song whose timer has reached its length (`since`: seconds past the poll). The cloud caps position_s at
/// the duration, so a held song reads exactly that; a replay is re-recognized at a fresh offset.
fn over(np: &Np, since: f64) -> bool {
    np.state == "playing" && np.duration_s.is_some_and(|d| d > 0.0 && np.position_s.unwrap_or(0.0) + since >= d)
}

/// clock nanos as the RNG. ponytail: plenty for picking a look or a bar count; a real RNG if anything needs one
fn rand() -> u32 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.subsec_nanos())
}

/// auto mode: a random other look from the knob's cycle, applied like a knob detent (not in the Builder: it holds the
/// grab). Song changes, the timer's end and the bar clock (bars.rs) all land here, silently (only knob turns toast). True if it switched.
fn auto_step(ui: &AppWindow) -> bool {
    if ui.get_auto_mode() == 0 || ui.get_screen() == 3 {
        return false;
    }
    let step = APP.with(|a| {
        let mut a = a.borrow_mut();
        let n = a.presets.len() as i64;
        (n > 1).then(|| {
            a.mode = (a.mode + 1 + rand() as i64 % (n - 1)).rem_euclid(n); // never the current one: skip ahead 1..n-1
            a.presets[a.mode as usize].0
        })
    });
    let Some(slot) = step else { return false };
    std::thread::spawn(move || {
        if let Err(e) = bridge_call("POST", "/preview", Some(serde_json::json!({ "seg": 0, "slot": slot, "fade": FADE_MS }))) {
            eprintln!("auto mode: {e}");
        }
    });
    true
}

fn show_toast(ui: &AppWindow, ev: Knob, fresh: bool) {
    let kind = match ev.name.as_str() { "bright" => 0, "gain" => 1, _ => 2 };
    let pct = (ev.level.clamp(0, 255) as f64 / 255.0 * 100.0).round();
    if kind == 2 && !fresh {
        // past the known looks means the cycle grew: bypass the throttle
        load_modes(APP.with(|a| ev.level >= a.borrow().modes.len() as i64), Some(ev.clone()));
    }
    APP.with(|a| {
        let a = a.borrow();
        let n = a.modes.len();
        ui.set_toast_kind(kind);
        ui.set_toast_pct((pct / 100.0) as f32);
        ui.set_toast_meta(if kind == 2 { format!("{} / {n}", ev.level + 1) } else { format!("{pct}%") }.into());
        let name = usize::try_from(ev.level).ok().and_then(|i| a.modes.get(i)).cloned();
        ui.set_toast_name(name.unwrap_or_else(|| format!("Look {}", ev.level + 1)).into());
        ui.set_toast_count(n as i32);
        ui.set_toast_index(ev.level as i32);
        ui.set_toast_on(true);
        ui.invoke_toast_restart();
        let w = ui.as_weak();
        a.toast.start(TimerMode::SingleShot, Duration::from_millis(1800), move || w.unwrap().set_toast_on(false));
    });
}

fn apply(ui: &AppWindow, m: Msg) {
    match m {
        Msg::Np(_) if !ui.get_wifi_on() => {} // WiFi switched off: a poll over Ethernet doesn't bring the song back
        Msg::Np(np) => {
            let (was, first) = (ui.get_playing(), APP.with(|a| a.borrow().np.state.is_empty())); // first poll ever (the boot gate may already be open)
            let playing = np.state == "playing";
            ui.set_have_np(true);
            ui.set_playing(playing);
            ui.set_np_title(np.title.clone().unwrap_or_default().into());
            ui.set_np_artist(np.artist.clone().unwrap_or_default().into());
            ui.set_np_album(np.album.clone().unwrap_or_default().into());
            ui.set_total(np.duration_s.map(fmt).unwrap_or_default().into());
            ui.set_pct(0.0);
            let pages = np.recent.len().div_ceil(PER_PAGE).max(1) as i32;
            ui.set_pages(pages);
            if ui.get_page() >= pages {
                set_page(ui, pages - 1);
            }
            // back online: playing -> NOW, idle -> the mosaic (or the effect, with idle_effect on)
            let back = ui.get_offline();
            ui.set_offline(false);
            let rest = if ui.get_idle_effect() { 0 } else { 1 };
            if back && ui.get_screen() <= 1 {
                eprintln!("online");
                ui.set_screen(if playing { 0 } else { rest });
            } else if ui.get_screen() == 0 && !playing && (was || first) {
                // idle -> mosaic, only on the stop transition / boot (a manual tap onto NOW isn't snapped back)
                ui.set_screen(rest);
            }
            if was && np.ended {
                auto_step(ui); // the song's timer ran out (whichever of tick / the poll saw it first)
            }
            let new_song = APP.with(|a| {
                let mut a = a.borrow_mut();
                let new_song = !first && playing && np.track_id.is_some() && np.track_id != a.np.track_id;
                a.np = np;
                a.at = Instant::now();
                a.forgot = false;
                new_song
            });
            if new_song && auto_step(ui) {
                bars::restart(); // count the bars from the song's own switch
            }
            album_rows(ui); // the playing track may have changed
            tick(ui);
        }
        Msg::Cover(c) => {
            let (c, b, t) = c.map(|(c, b, t)| (Image::from_rgba8(c), Image::from_rgba8(b), Image::from_rgba8(t))).unwrap_or_default();
            ui.set_cover(c);
            ui.set_backdrop(b);
            ui.set_thumb(t);
        }
        Msg::Page(v, badge) => {
            let tiles: Vec<Tile> =
                v.into_iter().map(|(b, cur)| Tile { img: b.map(Image::from_rgba8).unwrap_or_default(), cur }).collect();
            ui.set_tiles(ModelRc::new(VecModel::from(tiles)));
            ui.set_badge_frost(badge.map(Image::from_rgba8).unwrap_or_default());
        }
        Msg::Frost(k, t, b) => {
            APP.with(|a| a.borrow_mut().frosts[k] = (Image::from_rgba8(t), Image::from_rgba8(b)));
            tick(ui);
        }
        Msg::Pill(p) => ui.set_now_frost(Image::from_rgba8(p)),
        Msg::Album(id, al, cover) => {
            if ui.get_screen() != 2 || APP.with(|a| a.borrow().album_id.as_deref() != Some(&id)) {
                return; // navigated away (or to another album) meanwhile
            }
            let al = al.unwrap_or_default(); // fetch error -> {ok:false}
            ui.set_album_state(if al.tracks.is_empty() { 2 } else { 1 });
            ui.set_album_title(al.title.clone().unwrap_or_default().into());
            ui.set_album_artist(al.artist.clone().unwrap_or_default().into());
            ui.set_album_cover(cover.map(Image::from_rgba8).unwrap_or_default());
            APP.with(|a| a.borrow_mut().album = Some(al));
            album_rows(ui);
        }
        Msg::Presets(list, ev) => {
            let changed = APP.with(|a| {
                let mut a = a.borrow_mut();
                let m: Vec<String> = list.iter().map(|(_, p)| p.name.clone()).collect();
                let changed = !m.is_empty() && a.modes != m; // empty: keep the last-known names
                if changed {
                    a.modes = m;
                }
                a.presets = list;
                ui.set_presets(ModelRc::new(VecModel::from(a.presets.iter().map(|(s, p)| Preset { slot: *s as i32, name: p.name.clone().into() }).collect::<Vec<_>>())));
                changed
            });
            if let (true, Some(ev)) = (changed, ev) {
                show_toast(ui, ev, true);
            }
        }
        Msg::Looks(looks) => {
            ui.set_panel_looks(ModelRc::new(VecModel::from(looks[0].clone())));
            ui.set_strip_looks(ModelRc::new(VecModel::from(looks[1].clone())));
            // keep each column on the slot it was on (its row index may have moved); no PREVIEW: the look didn't change
            let sel = APP.with(|a| {
                let mut a = a.borrow_mut();
                for (seg, rows) in looks.into_iter().enumerate() {
                    let slot = a.looks[seg].get(a.sel[seg]).map(|l| l.slot);
                    a.sel[seg] = rows.iter().position(|l| Some(l.slot) == slot).unwrap_or(0);
                    a.looks[seg] = rows;
                }
                a.sel
            });
            ui.set_panel_sel(sel[0] as i32);
            ui.set_strip_sel(sel[1] as i32);
        }
        // in the Builder the mode knob scrolls (grabbed); a level event there means the grab didn't reach Board 1: no toast
        Msg::Knob(k) => {
            if !(k.name == "mode" && ui.get_screen() == 3) {
                if k.name == "mode" { APP.with(|a| a.borrow_mut().mode = k.level); }
                show_toast(ui, k, false)
            }
        }
        Msg::Scroll(d) => {
            if ui.get_screen() == 3 {
                let seg = ui.get_seg().clamp(0, 1) as usize;
                let i = APP.with(|a| a.borrow().sel[seg]) as i64 + d;
                pick(ui, seg, i);
            }
        }
        Msg::Done(r) => {
            ui.set_builder_busy(false);
            status(ui, r.unwrap_or_else(|e| e));
            load_modes(true, None); // the column follows the bridge's file, not our guess
        }
        Msg::Bars => { if ui.get_playing() && ui.get_auto_mode() == 2 { auto_step(ui); } }
        Msg::Tick => { if ui.get_auto_mode() == 2 { ui.invoke_beat_restart(); } }
        Msg::Live(slot) => APP.with(|a| {
            let mut a = a.borrow_mut();
            if let Some(i) = a.presets.iter().position(|(s, _)| *s == slot) { a.mode = i as i64; } // off-cycle (a Builder preview): keep the last
        }),
        Msg::Beat(ingest) => {
            APP.with(|a| a.borrow_mut().beat = Some(Instant::now()));
            recheck_step(ui, ingest);
        }
        Msg::Nets(r) => {
            ui.set_scanning(false);
            match r {
                Ok(v) => ui.set_nets(ModelRc::new(VecModel::from(v.into_iter().map(|n| Net {
                    ssid: n.ssid.into(), signal: n.signal, secure: n.secure, cur: n.cur, only5: n.only5,
                }).collect::<Vec<_>>()))),
                Err(e) => ui.set_wifi_status(format!("Scan failed: {e}").into()),
            }
        }
        Msg::Net(s) => ui.set_pi_status(s.into()),
        Msg::Forgot => APP.with(|a| a.borrow_mut().forgot = true),
        Msg::Joined(s) => {
            ui.set_wifi_busy(false);
            ui.set_wifi_status(s.into());
            rescan(ui);
        }
    }
}

fn set_page(ui: &AppWindow, p: i32) {
    ui.set_page(p);
    let c = CTX.get().unwrap();
    c.page.store(p as usize, Ordering::Relaxed);
    let _ = c.wake.send(());
}

fn shot(ui: &AppWindow, path: &str) {
    match ui.window().take_snapshot() {
        Ok(b) => image::save_buffer(path, b.as_bytes(), b.width(), b.height(), image::ColorType::Rgba8)
            .unwrap_or_else(|e| eprintln!("shot: {e}")),
        Err(e) => eprintln!("shot: {e}"),
    }
}

/// NP_DO (compare.sh): the same actions its Chrome hook runs, comma-separated; `wait:ms` delays the rest
fn act(ui: &AppWindow, actions: &str) {
    let mut parts = actions.split(',');
    while let Some(a) = parts.next() {
        let p: Vec<&str> = a.split(':').collect();
        match p[..] {
            ["wait", ms] => {
                let (w, rest) = (ui.as_weak(), parts.collect::<Vec<_>>().join(","));
                Timer::single_shot(Duration::from_millis(ms.parse().unwrap_or(0)), move || act(&w.unwrap(), &rest));
                return;
            }
            ["now"] => go(ui, 0),
            ["recently"] => go(ui, 1),
            ["builder"] => go(ui, 3),
            ["scroll", d] => apply(ui, Msg::Scroll(d.parse().unwrap_or(0))),
            ["focus", s] => ui.set_seg(s.parse().unwrap_or(0)),
            ["pick", s, i] => ui.invoke_pick(s.parse().unwrap_or(0), i.parse().unwrap_or(0)),
            ["load", i] => load_preset(ui, i.parse().unwrap_or(0)),
            ["del", i] => save(ui, Some(i.parse().unwrap_or(0))),
            ["save"] => save(ui, None),
            ["page", n] => set_page(ui, n.parse().unwrap_or(0)),
            ["album", id] => open_album(ui, id.into()),
            ["busy"] => recheck_step(ui, Some(true)), // as if Board 1 were mid-upload
            ["recheck"] => recheck(ui),
            ["stop"] => stop(ui),
            ["fx", d] => ui.global::<Fx>().invoke_step(d.parse().unwrap_or(1)),
            ["toast", name, level] => show_toast(ui, Knob { name: name.into(), level: level.parse().unwrap_or(0) }, false),
            ["settings"] => go(ui, 4),
            ["net", i] => ui.invoke_pick_net(i.parse().unwrap_or(0)),
            ["type", s] => ui.invoke_kb_type(s.into()),
            ["join"] => ui.invoke_kb_join(),
            ["banner"] => APP.with(|a| a.borrow_mut().beat = Some(Instant::now() - Duration::from_secs(10))),
            _ => {}
        }
    }
}

fn main() {
    let t0 = Instant::now();
    // config: --config PATH, else $NP_CONFIG, else ./config.json
    let args: Vec<String> = std::env::args().collect();
    let path = args.iter().position(|a| a == "--config").and_then(|i| args.get(i + 1).cloned())
        .or_else(|| std::env::var("NP_CONFIG").ok())
        .unwrap_or_else(|| "config.json".into());
    let cfg: Config = serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}")))
        .expect("config: {base, token, pollMs?, bridge?}");

    let ui = AppWindow::new().unwrap();
    eprintln!("window created: {} ms after main", t0.elapsed().as_millis());
    unsafe { libc::signal(libc::SIGUSR1, on_usr1 as *const () as libc::sighandler_t) };
    ui.global::<Img>().set_boot_bg(Image::from_rgba8(buf(&glow(0.46)))); // the first frame needs only this
    // the rest is ~0.1 s of CPU on the Pi: off the UI thread so the first frame isn't held up
    std::thread::spawn({
        let ui = ui.as_weak();
        move || {
            let b = [
                // box-shadow: 0 30px 70px -24px rgba(0,0,0,.85) on the 340 cover (spread -24 -> 292 box)
                shadow(292.0, 292.0, 12.0, 70.0, [0, 0, 0, 217]),
                shadow(204.0, 204.0, 0.0, 50.0, [0, 0, 0, 217]),
                shadow(280.0, 59.0, 0.0, 50.0, [0, 0, 0, 204]),
                shadow(13.0, 13.0, 6.5, 6.0, [0, 0, 0, 128]),
                shadow(7.0, 7.0, 3.5, 8.0, [0x76, 0xcf, 0x8a, 255]),
                glow(0.38),
            ]
            .map(|i| buf(&i));
            let _ = ui.upgrade_in_event_loop(move |ui| {
                let [cover, album, toast, knob, dot, idle] = b.map(Image::from_rgba8);
                let img = ui.global::<Img>();
                img.set_cover_shadow(cover);
                img.set_album_shadow(album);
                img.set_toast_shadow(toast);
                img.set_knob(knob);
                img.set_glow(dot);
                img.set_idle_bg(idle);
            });
        }
    });

    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(10))).build().into();
    let api = Api { agent, base: cfg.base, token: cfg.token };
    let page = Arc::new(AtomicUsize::new(0));
    let (wake_tx, wake_rx) = mpsc::channel();
    let bridge_agent: ureq::Agent = ureq::Agent::config_builder().http_status_as_error(false).timeout_global(Some(Duration::from_secs(10))).build().into();
    CTX.set(Ctx { api: api.clone(), bridge: cfg.bridge.clone(), bridge_agent, weak: ui.as_weak(), page: page.clone(), wake: wake_tx, settings: cfg.settings.clone() }).ok();
    let s = load_settings(&cfg.settings);
    ui.set_idle_effect(s["idle_effect"].as_bool().unwrap_or(false));
    // 0 off, 1 per song, 2 + bars; the old bool `true` was song + bars
    ui.set_auto_mode(s["auto_mode"].as_i64().unwrap_or(if s["auto_mode"].as_bool() == Some(true) { 2 } else { 0 }).clamp(0, 2) as i32);
    let wifi_off = s["wifi_off"].as_bool().unwrap_or(false);
    ui.set_wifi_on(!wifi_off);
    if wifi_off {
        std::thread::spawn(|| wifi::set_radio(false).map_err(|e| eprintln!("wifi off: {e}")));
    }
    ui.global::<Fx>().set_variant(s["effect"].as_i64().unwrap_or(0).rem_euclid(3) as i32);
    ui.global::<Fx>().on_step({
        let ui = ui.as_weak();
        move |d| {
            let fx = ui.unwrap();
            let fx = fx.global::<Fx>();
            let n = (fx.get_variant() + d).rem_euclid(3);
            fx.set_variant(n);
            save_setting("effect", n.into());
        }
    });
    std::thread::spawn(|| post(Msg::Net(wifi::status())));
    ui.on_settings({
        let ui = ui.as_weak();
        move || go(&ui.unwrap(), 4)
    });
    ui.on_rescan({
        let ui = ui.as_weak();
        move || rescan(&ui.unwrap())
    });
    ui.on_pick_net({
        let ui = ui.as_weak();
        move |i| {
            let ui = ui.unwrap();
            let Some(n) = ui.get_nets().row_data(i as usize) else { return };
            if n.secure {
                ui.set_kb_text("".into());
                ui.set_kb_ssid(n.ssid);
            } else {
                join(&ui, n.ssid.into(), String::new());
            }
        }
    });
    ui.on_kb_type({
        let ui = ui.as_weak();
        move |k| {
            let ui = ui.unwrap();
            ui.set_kb_text(format!("{}{k}", ui.get_kb_text()).into());
        }
    });
    ui.on_kb_back({
        let ui = ui.as_weak();
        move || {
            let ui = ui.unwrap();
            let mut s = ui.get_kb_text().to_string();
            s.pop();
            ui.set_kb_text(s.into());
        }
    });
    ui.on_kb_join({
        let ui = ui.as_weak();
        move || {
            let ui = ui.unwrap();
            let (ssid, psk) = (ui.get_kb_ssid().to_string(), ui.get_kb_text().to_string());
            ui.set_kb_ssid("".into());
            ui.set_kb_text("".into());
            join(&ui, ssid, psk);
        }
    });
    ui.on_kb_cancel({
        let ui = ui.as_weak();
        move || {
            let ui = ui.unwrap();
            ui.set_kb_ssid("".into());
            ui.set_kb_text("".into());
        }
    });
    ui.on_wifi_toggle({
        let ui = ui.as_weak();
        move || {
            let ui = ui.unwrap();
            let on = !ui.get_wifi_on();
            ui.set_wifi_on(on);
            save_setting("wifi_off", (!on).into());
            wifi_change(&ui, if on { "Turning WiFi on…" } else { "Turning WiFi off…" }, move || {
                wifi::set_radio(on)?;
                Ok(board1(bridge_call("POST", "/radio", Some(serde_json::json!({ "on": on }))),
                         if on { "WiFi is on." } else { "WiFi is off." }))
            });
        }
    });
    ui.on_forget({
        let ui = ui.as_weak();
        move || {
            let ui = ui.unwrap();
            wifi_change(&ui, "Forgetting…", || {
                wifi::forget().map_err(|e| format!("Couldn't forget: {e}"))?;
                post(Msg::Forgot); // after the link is gone, so a poll already in flight can't clear it
                Ok(board1(bridge_call("POST", "/wifi", Some(serde_json::json!({ "ssid": "", "psk": "" }))), "Forgotten."))
            });
        }
    });
    ui.on_auto_toggle({
        let ui = ui.as_weak();
        move || {
            let ui = ui.unwrap();
            let m = (ui.get_auto_mode() + 1) % 3; // off -> song -> beats -> off
            ui.set_auto_mode(m);
            save_setting("auto_mode", m.into());
        }
    });
    ui.on_idle_toggle({
        let ui = ui.as_weak();
        move || {
            let ui = ui.unwrap();
            let on = !ui.get_idle_effect();
            ui.set_idle_effect(on);
            save_setting("idle_effect", on.into());
        }
    });

    apply(&ui, Msg::Looks(load_library(&cfg.library, &cfg.catalog)));
    std::thread::spawn({
        let api = api.clone();
        move || sync(api, cfg.library, cfg.catalog)
    });
    grab(false); // a stale grab from a crashed session would leave the knob dead
    ui.on_focus_col({
        let ui = ui.as_weak();
        move |c| ui.unwrap().set_seg(c)
    });
    ui.on_pick({
        let ui = ui.as_weak();
        move |seg, i| {
            let ui = ui.unwrap();
            ui.set_seg(seg);
            pick(&ui, seg as usize, i as i64);
        }
    });
    ui.on_load_preset({
        let ui = ui.as_weak();
        move |i| load_preset(&ui.unwrap(), i)
    });
    ui.on_del_preset({
        let ui = ui.as_weak();
        move |i| save(&ui.unwrap(), Some(i))
    });
    ui.on_save({
        let ui = ui.as_weak();
        move || save(&ui.unwrap(), None)
    });

    ui.on_go({
        let ui = ui.as_weak();
        move |s| go(&ui.unwrap(), s)
    });
    ui.on_swipe({
        let ui = ui.as_weak();
        move |dx| {
            let ui = ui.unwrap();
            let (p, n) = (ui.get_page(), ui.get_pages());
            let p = if dx < -40.0 && p < n - 1 { p + 1 } else if dx > 40.0 && p > 0 { p - 1 } else { return };
            set_page(&ui, p);
        }
    });
    ui.on_open({
        let ui = ui.as_weak();
        move |i| {
            let ui = ui.unwrap();
            let id = APP.with(|a| a.borrow().np.recent.get(ui.get_page() as usize * PER_PAGE + i as usize).and_then(|t| t.id.clone()));
            if let Some(id) = id {
                open_album(&ui, id);
            }
        }
    });
    ui.on_power({
        let ui = ui.as_weak();
        move || {
            let ui = ui.unwrap();
            let on = ui.get_standby(); // tapped in standby -> back on
            ui.set_standby(!on);
            std::thread::spawn(move || {
                if let Err(e) = bridge_call("POST", "/power", Some(serde_json::json!({ "on": on }))) {
                    eprintln!("power: {e}");
                }
            });
        }
    });
    ui.on_recheck({
        let ui = ui.as_weak();
        move || recheck(&ui.unwrap())
    });
    ui.on_stop({
        let ui = ui.as_weak();
        move || stop(&ui.unwrap())
    });

    std::thread::spawn(move || worker(api, cfg.poll_ms, page, wake_rx));
    std::thread::spawn(move || bridge_events(cfg.bridge));
    load_modes(false, None);
    // boot gate: no /nowplaying answer in 10 s (cloud off) -> Listening with the tab bar, so the Builder works
    // offline; the poll keeps going and the first answer takes over as usual
    Timer::single_shot(Duration::from_secs(10), {
        let ui = ui.as_weak();
        move || ui.unwrap().set_have_np(true)
    });

    let _fx = effects::start(&ui);

    let timer = Timer::default();
    timer.start(TimerMode::Repeated, Duration::from_millis(250), {
        let ui = ui.as_weak();
        move || tick(&ui.unwrap())
    });

    // measurement: first frame, first frame with data, and optional fps (NP_FPS=1)
    let fps = std::env::var("NP_FPS").is_ok();
    let mut state = (false, false, 0u32, Instant::now());
    let weak = ui.as_weak();
    ui.window()
        .set_rendering_notifier(move |s, _| {
            if !matches!(s, slint::RenderingState::AfterRendering) {
                return;
            }
            if !state.0 {
                state.0 = true;
                eprintln!("first frame: {} ms after main (epoch {})", t0.elapsed().as_millis(), now_ms());
            }
            if !state.1 && weak.upgrade().is_some_and(|u| u.get_have_np()) {
                state.1 = true;
                eprintln!("first data frame: {} ms after main", t0.elapsed().as_millis());
            }
            state.2 += 1;
            if fps && state.3.elapsed() >= Duration::from_secs(1) {
                eprintln!("fps {:.1}", state.2 as f64 / state.3.elapsed().as_secs_f64());
                state.2 = 0;
                state.3 = Instant::now();
            }
        })
        .ok();

    if let Ok(dir) = std::env::var("NP_SHOT") {
        let ui = ui.as_weak();
        if let Ok(actions) = std::env::var("NP_DO") {
            // compare.sh: run the actions once the app is up, snapshot to <dir>/do.png 1 s later, quit
            let waits: u64 = actions.split(',').filter_map(|a| a.strip_prefix("wait:")?.parse::<u64>().ok()).sum();
            slint::Timer::single_shot(Duration::from_secs(6), move || {
                let u = ui.unwrap();
                act(&u, &actions);
                slint::Timer::single_shot(Duration::from_millis(1000 + waits), move || {
                    shot(&u, &format!("{dir}/do.png"));
                    slint::quit_event_loop().ok();
                });
            });
        } else {
            // snapshot both screens (now.png, recently.png), then keep running (pi/measure.sh)
            slint::Timer::single_shot(Duration::from_secs(8), move || {
                let u = ui.unwrap();
                u.set_screen(0);
                slint::Timer::single_shot(Duration::from_secs(1), move || {
                    shot(&u, &format!("{dir}/now.png"));
                    u.set_screen(1);
                    slint::Timer::single_shot(Duration::from_secs(4), move || shot(&u, &format!("{dir}/recently.png")));
                });
            });
        }
    }

    ui.run().unwrap();
}
