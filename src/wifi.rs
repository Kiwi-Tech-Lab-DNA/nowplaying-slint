// Settings screen WiFi (nowplaying-project/docs/offline-mode.md): nmcli for the Pi (np-slint runs as root, so no
// polkit); the caller then hands the credentials to bridge.py (POST /wifi) for Board 1. Every call blocks.
// NP_NMCLI points at a stand-in for the desktop (no WiFi radio there).
use std::process::Command;

pub struct Net {
    pub ssid: String,
    pub signal: i32,
    pub secure: bool,
    pub cur: bool,
    pub only5: bool, // no 2.4 GHz AP seen: the panel (ESP32) can't join it
}

fn nmcli(args: &[&str]) -> Result<String, String> {
    let bin = std::env::var("NP_NMCLI").unwrap_or_else(|_| "nmcli".into());
    let o = Command::new(bin).args(args).output().map_err(|e| e.to_string())?;
    if o.status.success() {
        Ok(String::from_utf8_lossy(&o.stdout).into())
    } else {
        Err(String::from_utf8_lossy(&o.stderr).trim().trim_start_matches("Error: ").into())
    }
}

// -t output: ':' separates fields, a ':' inside a value comes escaped as '\:'
fn fields(line: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut it = line.chars();
    while let Some(c) = it.next() {
        match c {
            '\\' => out.last_mut().unwrap().extend(it.next()),
            ':' => out.push(String::new()),
            c => out.last_mut().unwrap().push(c),
        }
    }
    out
}

/// one row per SSID (APs and bands merged), connected first, then by signal
pub fn scan() -> Result<Vec<Net>, String> {
    let s = nmcli(&["-t", "-f", "IN-USE,SSID,SIGNAL,SECURITY,FREQ", "dev", "wifi", "list", "--rescan", "yes"])?;
    Ok(parse(&s))
}

fn parse(s: &str) -> Vec<Net> {
    let mut nets: Vec<Net> = Vec::new();
    for f in s.lines().map(fields) {
        if f.len() < 5 || f[1].is_empty() {
            continue; // hidden network
        }
        let i = nets.iter().position(|n| n.ssid == f[1]).unwrap_or_else(|| {
            nets.push(Net { ssid: f[1].clone(), signal: 0, secure: false, cur: false, only5: true });
            nets.len() - 1
        });
        let n = &mut nets[i];
        n.signal = n.signal.max(f[2].parse().unwrap_or(0));
        n.secure |= !f[3].is_empty() && f[3] != "--";
        n.cur |= f[0] == "*";
        n.only5 &= !f[4].starts_with('2'); // "2437 MHz"
    }
    nets.sort_by(|a, b| b.cur.cmp(&a.cur).then(b.signal.cmp(&a.signal)));
    nets
}

pub fn connect(ssid: &str, psk: &str) -> Result<(), String> {
    // a saved profile makes `dev wifi connect` update it, which fails ("key-mgmt: property is missing"):
    // start clean with the password just typed
    let _ = nmcli(&["connection", "delete", "id", ssid]);
    // ponytail: the psk is on nmcli's argv for a moment (root-only box); `--ask` on stdin if that ever matters
    let mut a = vec!["-w", "40", "dev", "wifi", "connect", ssid];
    if !psk.is_empty() {
        a.extend(["password", psk]);
    }
    // a rejected password: nmcli wants to prompt for a new one and can't (no --ask), so it says that instead
    nmcli(&a).map(|_| ()).map_err(|e| {
        if e.contains("802-11-wireless-security.psk") || e.contains("Secrets were required") { "wrong password".into() } else { e }
    })
}

/// connected devices as [TYPE, STATE, CONNECTION]
fn up() -> Vec<Vec<String>> {
    let s = nmcli(&["-t", "-f", "TYPE,STATE,CONNECTION", "dev"]).unwrap_or_default();
    s.lines().map(fields).filter(|f| f.len() >= 3 && f[1] == "connected").collect()
}

/// this screen's link: "WiFi · kiwi-home", "Ethernet", "kiwi-home + Ethernet" or "Not connected"
pub fn status() -> String {
    let up = up();
    let wifi = up.iter().find(|f| f[0] == "wifi").map(|f| f[2].clone());
    let eth = up.iter().any(|f| f[0] == "ethernet");
    match (wifi, eth) {
        (Some(w), true) => format!("{w} + Ethernet"),
        (Some(w), false) => format!("WiFi · {w}"),
        (None, true) => "Ethernet".into(),
        (None, false) => "Not connected".into(),
    }
}

/// delete the connected wifi's profile (its name, not the SSID: they can differ)
pub fn forget() -> Result<(), String> {
    let name = up().into_iter().find(|f| f[0] == "wifi").map(|f| f[2].clone()).ok_or("not connected")?;
    nmcli(&["connection", "delete", "id", &name]).map(|_| ())
}

/// NM keeps the radio state under /var/lib, which overlayroot wipes on boot: settings.json is the truth
pub fn set_radio(on: bool) -> Result<(), String> {
    nmcli(&["radio", "wifi", if on { "on" } else { "off" }])?;
    // on: NM rejoins a saved network ~5 s later; wait for it so the status + list the caller shows aren't stale
    let saved = || nmcli(&["-t", "-f", "TYPE", "connection", "show"]).is_ok_and(|s| s.lines().any(|l| l == "802-11-wireless"));
    if on && saved() {
        for _ in 0..20 {
            if up().iter().any(|f| f[0] == "wifi") {
                break;
            }
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    }
    Ok(())
}

#[test]
fn parse_merges_bands_and_escapes() {
    let n = parse("*:kiwi-home:70:WPA2:5180 MHz\n :kiwi-home:82:WPA2:2437 MHz\n :fast\\:5g:90:WPA2:5745 MHz\n ::40:WPA2:2412 MHz\n :cafe:30::2462 MHz\n");
    assert_eq!(n.len(), 3);
    assert!(n[0].ssid == "kiwi-home" && n[0].cur && n[0].signal == 82 && !n[0].only5 && n[0].secure);
    assert!(n[1].ssid == "fast:5g" && n[1].only5);
    assert!(n[2].ssid == "cafe" && !n[2].secure);
}
