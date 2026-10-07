// Slint port of the nowplaying kiosk (Now Playing + Recently Played).
// One worker thread does all network + image work; the UI thread only sets properties.
use image::{imageops, imageops::FilterType, DynamicImage, RgbaImage};
use serde::Deserialize;
use slint::{ComponentHandle, Image, ModelRc, Rgba8Pixel, SharedPixelBuffer, VecModel};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

slint::include_modules!();

type Buf = SharedPixelBuffer<Rgba8Pixel>;

#[derive(Deserialize)]
struct Config {
    base: String,
    token: String,
    #[serde(default = "poll_ms")]
    poll_ms: u64,
}
fn poll_ms() -> u64 {
    4000
}

#[derive(Deserialize, Clone, Default)]
struct Np {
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

const PER_PAGE: usize = 8;

fn now_ms() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis()
}

fn fetch_image(agent: &ureq::Agent, url: &str) -> Result<DynamicImage, Box<dyn std::error::Error>> {
    // Cloudinary f_auto picks the format from Accept; keep it to formats we decode
    let bytes = agent.get(url).header("Accept", "image/jpeg,image/png,image/webp").call()?.body_mut().read_to_vec()?;
    Ok(image::load_from_memory(&bytes)?)
}

fn buf(img: &RgbaImage) -> Buf {
    Buf::clone_from_slice(img.as_raw(), img.width(), img.height())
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
fn shadow(w: f32, h: f32, r: f32, b: f32, [cr, cg, cb, ca]: [u8; 4]) -> Buf {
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
    buf(&img)
}

enum Msg {
    Np(Np),
    Cover(Buf, Buf, Buf), // 340 cover, backdrop, 44 thumb
    Page(Vec<(Option<Buf>, bool)>),
}

fn worker(cfg: Config, page: Arc<AtomicUsize>, wake: mpsc::Receiver<()>, send: impl Fn(Msg)) {
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(10))).build().into();
    let mut np = Np::default();
    let mut cover_url: Option<String> = None;
    let mut tiles: HashMap<String, Buf> = HashMap::new(); // ponytail: unbounded, ~95 KB per tile, recent[] is capped server-side
    let mut sent_key = String::new();
    let mut next = Instant::now();
    loop {
        if Instant::now() >= next {
            next = Instant::now() + Duration::from_millis(cfg.poll_ms);
            let r = agent
                .get(format!("{}/nowplaying", cfg.base))
                .header("Authorization", format!("Bearer {}", cfg.token))
                .call()
                .and_then(|mut r| r.body_mut().read_to_string())
                .map_err(|e| e.to_string())
                .and_then(|s| serde_json::from_str::<Np>(&s).map_err(|e| e.to_string()));
            match r {
                Ok(d) => {
                    np = d;
                    send(Msg::Np(np.clone()));
                    if np.cover_url != cover_url && np.state == "playing" {
                        cover_url = np.cover_url.clone();
                        if let Some(u) = &cover_url {
                            match fetch_image(&agent, u) {
                                Ok(img) => send(Msg::Cover(
                                    buf(&img.resize_to_fill(340, 340, FilterType::Lanczos3).to_rgba8()),
                                    buf(&backdrop(&img)),
                                    buf(&img.resize_to_fill(44, 44, FilterType::Lanczos3).to_rgba8()),
                                )),
                                Err(e) => eprintln!("cover: {e}"),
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
                send(Msg::Page(
                    visible
                        .iter()
                        .map(|t| (t.cover_url.as_ref().and_then(|u| tiles.get(u)).cloned(), cur.is_some() && t.id == cur))
                        .collect(),
                ));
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
                let hs: Vec<_> = batch.iter().map(|u| s.spawn(|| {
                    fetch_image(&agent, u).map(|img| buf(&img.resize_to_fill(154, 154, FilterType::Lanczos3).to_rgba8())).map_err(|e| e.to_string())
                })).collect();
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
        let _ = wake.recv_timeout(next.saturating_duration_since(Instant::now()));
    }
}

thread_local! {
    // last snapshot + when it landed: the progress anchor (np.position_s advances by wall clock)
    static LIVE: RefCell<(Np, Instant)> = RefCell::new((Np::default(), Instant::now()));
}

fn fmt(s: f64) -> String {
    let s = s.max(0.0) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

fn clock() -> String {
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        let h = tm.tm_hour % 12;
        format!("{}:{:02}", if h == 0 { 12 } else { h }, tm.tm_min)
    }
}

// SIGUSR1 -> snapshot to shots/<epoch ms>.png on the next tick (touch test / docs)
static SHOT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
extern "C" fn on_usr1(_: libc::c_int) {
    SHOT.store(true, Ordering::Relaxed);
}

// per-tick light update: progress + clock only (kiosk tick(), every 250 ms)
fn tick(ui: &AppWindow) {
    if SHOT.swap(false, Ordering::Relaxed) {
        shot(ui, &format!("shots/{}.png", now_ms()));
    }
    ui.set_clock(clock().into());
    LIVE.with(|l| {
        let (np, at) = &*l.borrow();
        if np.state != "playing" {
            return;
        }
        let mut e = np.position_s.unwrap_or(0.0) + at.elapsed().as_secs_f64();
        if let Some(d) = np.duration_s {
            e = e.min(d);
            ui.set_pct(if d > 0.0 { (e / d) as f32 } else { 0.0 });
        }
        ui.set_elapsed(fmt(e).into());
    });
}

fn apply(ui: &AppWindow, m: Msg) {
    match m {
        Msg::Np(np) => {
            let (was, first) = (ui.get_playing(), !ui.get_have_np());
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
                ui.set_page(pages - 1);
            }
            // idle -> mosaic, only on the stop transition / boot (a manual tap onto NOW isn't snapped back)
            if ui.get_screen() == 0 && !playing && (was || first) {
                ui.set_screen(1);
            }
            LIVE.with(|l| *l.borrow_mut() = (np, Instant::now()));
            tick(ui);
        }
        Msg::Cover(c, b, t) => {
            ui.set_cover(Image::from_rgba8(c));
            ui.set_backdrop(Image::from_rgba8(b));
            ui.set_thumb(Image::from_rgba8(t));
        }
        Msg::Page(v) => {
            let tiles: Vec<Tile> =
                v.into_iter().map(|(b, cur)| Tile { img: b.map(Image::from_rgba8).unwrap_or_default(), cur }).collect();
            ui.set_tiles(ModelRc::new(VecModel::from(tiles)));
        }
    }
}

fn shot(ui: &AppWindow, path: &str) {
    match ui.window().take_snapshot() {
        Ok(b) => image::save_buffer(path, b.as_bytes(), b.width(), b.height(), image::ColorType::Rgba8)
            .unwrap_or_else(|e| eprintln!("shot: {e}")),
        Err(e) => eprintln!("shot: {e}"),
    }
}

fn main() {
    let t0 = Instant::now();
    let path = std::env::var("NP_CONFIG").unwrap_or_else(|_| "config.json".into());
    let cfg: Config = serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}")))
        .expect("config.json: {base, token}");

    let ui = AppWindow::new().unwrap();
    eprintln!("window created: {} ms after main", t0.elapsed().as_millis());
    unsafe { libc::signal(libc::SIGUSR1, on_usr1 as *const () as libc::sighandler_t) };
    // box-shadow: 0 30px 70px -24px rgba(0,0,0,.85) on the 340 cover (spread -24 -> 292 box)
    ui.global::<Shadows>().set_cover(Image::from_rgba8(shadow(292.0, 292.0, 12.0, 70.0, [0, 0, 0, 217])));
    ui.global::<Shadows>().set_knob(Image::from_rgba8(shadow(13.0, 13.0, 6.5, 6.0, [0, 0, 0, 128])));
    ui.global::<Shadows>().set_glow(Image::from_rgba8(shadow(7.0, 7.0, 3.5, 8.0, [0x76, 0xcf, 0x8a, 255])));
    let page = Arc::new(AtomicUsize::new(0));
    let (wake_tx, wake_rx) = mpsc::channel();

    ui.on_go({
        let ui = ui.as_weak();
        move |s| ui.unwrap().set_screen(s)
    });
    ui.on_swipe({
        let (ui, page, wake) = (ui.as_weak(), page.clone(), wake_tx.clone());
        move |dx| {
            let ui = ui.unwrap();
            let (p, n) = (ui.get_page(), ui.get_pages());
            let p = if dx < -40.0 && p < n - 1 { p + 1 } else if dx > 40.0 && p > 0 { p - 1 } else { return };
            ui.set_page(p);
            page.store(p as usize, Ordering::Relaxed);
            let _ = wake.send(());
        }
    });

    let weak = ui.as_weak();
    std::thread::spawn(move || {
        worker(cfg, page, wake_rx, move |m| {
            let _ = weak.upgrade_in_event_loop(move |ui| apply(&ui, m));
        })
    });

    let timer = slint::Timer::default();
    timer.start(slint::TimerMode::Repeated, Duration::from_millis(250), {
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

    // NP_SHOT=dir: snapshot both screens (now.png, recently.png) for the side-by-side, then keep running
    if let Ok(dir) = std::env::var("NP_SHOT") {
        let ui = ui.as_weak();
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

    ui.run().unwrap();
}
