//! Mesures de l'ordinateur (processeur, carte graphique, mémoire, mémoire vidéo)
//! et météo (Open-Meteo, gratuit, sans compte).
//!
//! Tout est relevé dans des fils à part : l'interface lit seulement les
//! dernières valeurs.

use std::collections::VecDeque;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use windows::core::w;
use windows::Win32::Foundation::{FILETIME, HWND, LPARAM, WPARAM};
use windows::Win32::System::Performance::*;
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::GetSystemTimes;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::config;
use crate::i18n::tr;

// ---------------------------------------------------------------------------
// Performances

const HIST: usize = 60;

#[derive(Clone, Default)]
pub struct Perf {
    /// Pourcentages (0 à 100) ; `None` si la mesure n'existe pas sur ce PC.
    pub cpu: f32,
    pub gpu: Option<f32>,
    pub ram: f32,
    pub ram_used_gb: f32,
    pub ram_total_gb: f32,
    pub vram_used_gb: Option<f32>,
    pub vram_total_gb: Option<f32>,
    /// Historique de la dernière minute, pour les petits graphiques.
    pub cpu_hist: VecDeque<f32>,
    pub gpu_hist: VecDeque<f32>,
    pub ram_hist: VecDeque<f32>,
    pub vram_hist: VecDeque<f32>,
}

fn perf_cell() -> &'static Mutex<Perf> {
    static P: OnceLock<Mutex<Perf>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(Perf::default()))
}

pub fn perf() -> Perf {
    perf_cell().lock().map(|p| p.clone()).unwrap_or_default()
}

fn ft(f: FILETIME) -> u64 {
    (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64
}

fn push(h: &mut VecDeque<f32>, v: f32) {
    h.push_back(v);
    while h.len() > HIST {
        h.pop_front();
    }
}

/// Somme d'un compteur à plusieurs instances (ex. tous les moteurs 3D du GPU).
unsafe fn counter_sum(counter: isize) -> Option<f64> {
    let mut size = 0u32;
    let mut count = 0u32;
    let _ = PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut size, &mut count, None);
    if size == 0 {
        return None;
    }
    let mut buf = vec![0u8; size as usize];
    let items = buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
    if PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut size, &mut count, Some(items)) != 0 {
        return None;
    }
    let mut sum = 0.0;
    for i in 0..count as usize {
        let it = &*items.add(i);
        if it.FmtValue.CStatus == 0 {
            sum += it.FmtValue.Anonymous.doubleValue;
        }
    }
    Some(sum)
}

/// Mémoire vidéo dédiée de la plus grosse carte graphique, en octets.
fn vram_total() -> Option<u64> {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
    unsafe {
        let f: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let mut best = 0u64;
        let mut i = 0;
        while let Ok(a) = f.EnumAdapters1(i) {
            if let Ok(d) = a.GetDesc1() {
                best = best.max(d.DedicatedVideoMemory as u64);
            }
            i += 1;
        }
        (best > 0).then_some(best)
    }
}

/// Lance le relevé (une fois par seconde, pour toujours).
pub fn start_perf() {
    static STARTED: OnceLock<()> = OnceLock::new();
    if STARTED.set(()).is_err() {
        return;
    }
    std::thread::spawn(|| unsafe {
        let vram_tot = vram_total();
        let mut query: isize = 0;
        let mut gpu_c: isize = 0;
        let mut vram_c: isize = 0;
        let pdh_ok = PdhOpenQueryW(windows::core::PCWSTR::null(), 0, &mut query) == 0;
        let gpu_ok = pdh_ok && PdhAddEnglishCounterW(query, w!("\\GPU Engine(*engtype_3D)\\Utilization Percentage"), 0, &mut gpu_c) == 0;
        let vram_ok = pdh_ok && PdhAddEnglishCounterW(query, w!("\\GPU Adapter Memory(*)\\Dedicated Usage"), 0, &mut vram_c) == 0;
        if pdh_ok {
            let _ = PdhCollectQueryData(query);
        }
        let (mut pi, mut pk, mut pu) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
        let _ = GetSystemTimes(Some(&mut pi), Some(&mut pk), Some(&mut pu));
        loop {
            std::thread::sleep(Duration::from_secs(1));
            // Processeur : part du temps qui n'est pas « inactif ».
            let (mut i, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
            let _ = GetSystemTimes(Some(&mut i), Some(&mut k), Some(&mut u));
            let idle = ft(i).saturating_sub(ft(pi)) as f64;
            let total = (ft(k).saturating_sub(ft(pk)) + ft(u).saturating_sub(ft(pu))) as f64;
            let cpu = if total > 0.0 { ((1.0 - idle / total) * 100.0).clamp(0.0, 100.0) as f32 } else { 0.0 };
            (pi, pk, pu) = (i, k, u);
            // Mémoire
            let mut ms = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
            let _ = GlobalMemoryStatusEx(&mut ms);
            let gb = 1024.0 * 1024.0 * 1024.0;
            let ram_total = ms.ullTotalPhys as f32 / gb;
            let ram_used = (ms.ullTotalPhys - ms.ullAvailPhys) as f32 / gb;
            // Carte graphique
            let (mut gpu, mut vram_used) = (None, None);
            if pdh_ok && PdhCollectQueryData(query) == 0 {
                if gpu_ok {
                    gpu = counter_sum(gpu_c).map(|v| v.clamp(0.0, 100.0) as f32);
                }
                if vram_ok {
                    vram_used = counter_sum(vram_c).map(|v| (v / gb as f64) as f32);
                }
            }
            if let Ok(mut p) = perf_cell().lock() {
                p.cpu = cpu;
                p.gpu = gpu;
                p.ram = ms.dwMemoryLoad as f32;
                p.ram_used_gb = ram_used;
                p.ram_total_gb = ram_total;
                p.vram_used_gb = vram_used;
                p.vram_total_gb = vram_tot.map(|v| v as f32 / gb);
                push(&mut p.cpu_hist, cpu);
                let ram = p.ram;
                push(&mut p.ram_hist, ram);
                if let Some(g) = gpu {
                    push(&mut p.gpu_hist, g);
                }
                if let (Some(u), Some(t)) = (vram_used, p.vram_total_gb) {
                    push(&mut p.vram_hist, (u / t * 100.0).min(100.0));
                }
            }
        }
    });
}

// ---------------------------------------------------------------------------
// Météo

#[derive(Clone, Default, Debug)]
pub struct Meteo {
    pub place: String,
    pub temp: f32,
    pub code: u32,
    pub day: bool,
    /// Prochaines heures : (heure, température, code).
    pub hours: Vec<(u32, f32, u32)>,
    /// Prochains jours : (jour depuis 1970, code, max, min).
    pub days: Vec<(i64, u32, f32, f32)>,
}

fn meteo_cell() -> &'static Mutex<Option<Meteo>> {
    static M: OnceLock<Mutex<Option<Meteo>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(None))
}

pub fn meteo() -> Option<Meteo> {
    meteo_cell().lock().ok().and_then(|m| m.clone())
}

pub fn meteo_status() -> &'static Mutex<String> {
    static S: OnceLock<Mutex<String>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(String::new()))
}

fn set_status(s: &str) {
    if let Ok(mut m) = meteo_status().lock() {
        *m = s.to_string();
    }
}

/// Description d'un code météo (WMO), en français ou en anglais.
pub fn describe(code: u32) -> &'static str {
    match code {
        0 => tr("Ciel dégagé", "Clear sky"),
        1 => tr("Plutôt dégagé", "Mainly clear"),
        2 => tr("Partiellement nuageux", "Partly cloudy"),
        3 => tr("Couvert", "Overcast"),
        45 | 48 => tr("Brouillard", "Fog"),
        51..=57 => tr("Bruine", "Drizzle"),
        61..=67 => tr("Pluie", "Rain"),
        71..=77 => tr("Neige", "Snow"),
        80..=82 => tr("Averses", "Showers"),
        85 | 86 => tr("Averses de neige", "Snow showers"),
        95..=99 => tr("Orage", "Thunderstorm"),
        _ => "",
    }
}

fn url_encode(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b == b'-' || b == b'.' || b == b'_' { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

/// Cherche une ville (géocodage Open-Meteo) et l'enregistre dans les réglages.
pub fn set_city(name: String, notify: HWND, msg: u32) {
    let h = notify.0 as isize;
    set_status(tr("Recherche…", "Searching…"));
    std::thread::spawn(move || {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let lang = if crate::i18n::langue() == config::Langue::Fr { "fr" } else { "en" };
        let url = format!("https://geocoding-api.open-meteo.com/v1/search?name={}&count=1&language={lang}", url_encode(name.trim()));
        let found = crate::agenda::download(&url).and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()).and_then(|v| {
            let r = v.get("results")?.get(0)?;
            let lat = r.get("latitude")?.as_f64()?;
            let lon = r.get("longitude")?.as_f64()?;
            let nom = r.get("name")?.as_str()?.to_string();
            let pays = r.get("country").and_then(|c| c.as_str()).unwrap_or("").to_string();
            Some((lat, lon, if pays.is_empty() { nom } else { format!("{nom}, {pays}") }))
        });
        match found {
            Some((lat, lon, nom)) => {
                config::update(|c| {
                    c.meteo_lat = lat;
                    c.meteo_lon = lon;
                    c.meteo_ville = nom;
                });
                set_status("");
                fetch_now();
            }
            None => set_status(tr("Ville introuvable.", "City not found.")),
        }
        unsafe {
            let _ = PostMessageW(HWND(h as *mut _), msg, WPARAM(0), LPARAM(0));
        }
    });
}

fn fetch_now() {
    let c = config::get();
    if c.meteo_ville.is_empty() {
        return;
    }
    let url = format!(
        "https://api.open-meteo.com/v1/forecast?latitude={:.4}&longitude={:.4}&current=temperature_2m,weather_code,is_day&hourly=temperature_2m,weather_code&daily=weather_code,temperature_2m_max,temperature_2m_min&timezone=auto&forecast_days=6",
        c.meteo_lat, c.meteo_lon
    );
    let Some(v) = crate::agenda::download(&url).and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()) else {
        set_status(tr("Météo indisponible (hors ligne ?)", "Weather unavailable (offline?)"));
        return;
    };
    let f = |x: &serde_json::Value| x.as_f64().unwrap_or(0.0) as f32;
    let cur = &v["current"];
    let mut m = Meteo { place: c.meteo_ville.clone(), temp: f(&cur["temperature_2m"]), code: cur["weather_code"].as_u64().unwrap_or(0) as u32, day: cur["is_day"].as_u64() != Some(0), ..Default::default() };
    // Heures à venir : à partir de l'heure actuelle du lieu.
    let now = cur["time"].as_str().unwrap_or("").get(0..13).unwrap_or("").to_string();
    if let (Some(times), Some(temps), Some(codes)) = (v["hourly"]["time"].as_array(), v["hourly"]["temperature_2m"].as_array(), v["hourly"]["weather_code"].as_array()) {
        let start = times.iter().position(|t| t.as_str().is_some_and(|t| t.get(0..13) == Some(now.as_str()))).unwrap_or(0);
        for i in start..(start + 6).min(times.len()) {
            let hh = times[i].as_str().and_then(|t| t.get(11..13)).and_then(|h| h.parse().ok()).unwrap_or(0);
            m.hours.push((hh, f(&temps[i]), codes[i].as_u64().unwrap_or(0) as u32));
        }
    }
    if let (Some(days), Some(codes), Some(maxs), Some(mins)) =
        (v["daily"]["time"].as_array(), v["daily"]["weather_code"].as_array(), v["daily"]["temperature_2m_max"].as_array(), v["daily"]["temperature_2m_min"].as_array())
    {
        for i in 0..days.len() {
            let d = days[i].as_str().unwrap_or("");
            let parse = |a: usize, b: usize| d.get(a..b).and_then(|x| x.parse::<u32>().ok());
            if let (Some(y), Some(mo), Some(da)) = (parse(0, 4), parse(5, 7), parse(8, 10)) {
                m.days.push((crate::agenda::days_from_civil(y as i32, mo, da), codes[i].as_u64().unwrap_or(0) as u32, f(&maxs[i]), f(&mins[i])));
            }
        }
    }
    if let Ok(mut cell) = meteo_cell().lock() {
        *cell = Some(m);
    }
    set_status("");
}

/// Relève la météo toutes les 20 minutes (seulement si une ville est choisie).
pub fn start_meteo() {
    static STARTED: OnceLock<()> = OnceLock::new();
    if STARTED.set(()).is_err() {
        return;
    }
    std::thread::spawn(|| {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        loop {
            let c = config::get();
            if c.ilot_meteo && !c.meteo_ville.is_empty() {
                fetch_now();
                crate::media::prevenir();
                std::thread::sleep(Duration::from_secs(20 * 60));
            } else {
                std::thread::sleep(Duration::from_secs(5));
            }
        }
    });
}
