//! Mesures de l'ordinateur (processeur, carte graphique, mémoires, températures, réseau)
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
    /// Températures en °C ; `None` si Windows ne les donne pas sur ce PC.
    pub cpu_temp: Option<f32>,
    pub gpu_temp: Option<f32>,
    /// Réseau, en octets par seconde.
    pub recu: f64,
    pub envoye: f64,
    /// Une première mesure a été faite.
    pub pret: bool,
    /// Historique de la dernière minute, pour les petits graphiques.
    pub cpu_hist: VecDeque<f32>,
    pub gpu_hist: VecDeque<f32>,
    pub ram_hist: VecDeque<f32>,
    pub vram_hist: VecDeque<f32>,
    /// Réseau : reçu + envoyé, en octets par seconde.
    pub net_hist: VecDeque<f32>,
}

fn perf_cell() -> &'static Mutex<Perf> {
    static P: OnceLock<Mutex<Perf>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(Perf::default()))
}

pub fn perf() -> Perf {
    perf_cell().lock().map(|p| p.clone()).unwrap_or_default()
}

/// Remplace les mesures (images de démonstration).
#[cfg(test)]
pub fn simuler(p: Perf) {
    *perf_cell().lock().unwrap() = p;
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

/// Valeurs d'un compteur à plusieurs instances (ex. tous les moteurs 3D du GPU).
unsafe fn counter_values(counter: isize) -> Option<Vec<f64>> {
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
    let mut out = Vec::new();
    for i in 0..count as usize {
        let it = &*items.add(i);
        if it.FmtValue.CStatus == 0 {
            out.push(it.FmtValue.Anonymous.doubleValue);
        }
    }
    Some(out)
}

unsafe fn counter_sum(counter: isize) -> Option<f64> {
    counter_values(counter).map(|v| v.iter().sum())
}

/// Température du processeur : la plus chaude des « zones thermiques » de la carte mère.
/// (Le capteur dans la puce elle-même n'est lisible que par un pilote : voir capteurs.rs.) Dixièmes de kelvin.
unsafe fn zone_thermique(counter: isize) -> Option<f32> {
    let max = counter_values(counter)?.into_iter().fold(0.0, f64::max);
    Some((max / 10.0 - 273.15) as f32).filter(|t| (5.0..130.0).contains(t))
}

// Interface du noyau graphique utilisée par le Gestionnaire des tâches ; marche avec les
// cartes de toutes les marques, sans leurs logiciels.
#[repr(C)]
struct OuvrirCarte {
    luid: windows::Win32::Foundation::LUID,
    carte: u32,
}
#[repr(C)]
struct InterrogerCarte {
    carte: u32,
    question: i32,
    donnees: *mut std::ffi::c_void,
    taille: u32,
}
/// D3DKMT_ADAPTER_PERFDATA
#[repr(C)]
#[derive(Default)]
struct EtatCarte {
    indice: u32,
    frequence: u64,
    frequence_max: u64,
    frequence_max_oc: u64,
    debit_memoire: u64,
    debit_pcie: u64,
    ventilateur: u32,
    puissance: u32,
    /// Dixièmes de degré ; 0 si la carte ne la donne pas.
    temperature: u32,
    force: u8,
}
#[link(name = "gdi32")]
extern "system" {
    fn D3DKMTOpenAdapterFromLuid(p: *mut OuvrirCarte) -> i32;
    fn D3DKMTQueryAdapterInfo(p: *mut InterrogerCarte) -> i32;
}

/// La carte graphique principale.
struct Carte {
    poignee: Option<u32>,
    memoire: Option<u64>,
    /// Puce intégrée au processeur : elle emprunte la mémoire vive, sans mémoire à elle.
    integree: bool,
}

impl Carte {
    unsafe fn temperature(&self) -> Option<f32> {
        const ETAT: i32 = 62; // KMTQAITYPE_ADAPTERPERFDATA
        let mut e = EtatCarte::default();
        let mut q = InterrogerCarte { carte: self.poignee?, question: ETAT, donnees: &mut e as *mut _ as *mut _, taille: std::mem::size_of::<EtatCarte>() as u32 };
        (D3DKMTQueryAdapterInfo(&mut q) >= 0).then_some(e.temperature as f32 / 10.0).filter(|t| (5.0..130.0).contains(t))
    }
}

/// Octets reçus et envoyés depuis le démarrage, sur les vraies cartes réseau (sans compter
/// deux fois ce qui passe par un VPN ou une machine virtuelle).
unsafe fn octets_reseau() -> Option<(u64, u64)> {
    use windows::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_TABLE2};
    let mut t: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    if GetIfTable2(&mut t).0 != 0 || t.is_null() {
        return None;
    }
    let lignes = std::slice::from_raw_parts((*t).Table.as_ptr(), (*t).NumEntries as usize);
    // Bits : 1 = carte matérielle, 2 = filtre posé sur une autre carte (déjà comptée).
    let vraies = lignes.iter().filter(|l| l.InterfaceAndOperStatusFlags._bitfield & 3 == 1);
    let r = vraies.fold((0u64, 0u64), |a, l| (a.0.wrapping_add(l.InOctets), a.1.wrapping_add(l.OutOctets)));
    FreeMibTable(t as *const _);
    Some(r)
}

/// La carte avec le plus de mémoire à elle ; sinon la puce intégrée.
fn carte_principale() -> Carte {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
    unsafe {
        let rien = Carte { poignee: None, memoire: None, integree: false };
        let Ok(f) = CreateDXGIFactory1::<IDXGIFactory1>() else { return rien };
        let mut best: Option<windows::Win32::Graphics::Dxgi::DXGI_ADAPTER_DESC1> = None;
        let mut i = 0;
        while let Ok(a) = f.EnumAdapters1(i) {
            if let Ok(d) = a.GetDesc1() {
                // (Flags & 2 : carte simulée par logiciel.)
                if d.Flags & 2 == 0 && best.as_ref().is_none_or(|b| d.DedicatedVideoMemory > b.DedicatedVideoMemory) {
                    best = Some(d);
                }
            }
            i += 1;
        }
        let Some(d) = best else { return rien };
        let integree = d.DedicatedVideoMemory < 512 * 1024 * 1024;
        let memoire = if integree { d.SharedSystemMemory } else { d.DedicatedVideoMemory } as u64;
        let mut o = OuvrirCarte { luid: d.AdapterLuid, carte: 0 };
        let poignee = (D3DKMTOpenAdapterFromLuid(&mut o) >= 0).then_some(o.carte);
        Carte { poignee, memoire: (memoire > 0).then_some(memoire), integree }
    }
}

/// Lance le relevé (une fois par seconde, pour toujours).
pub fn start_perf() {
    static STARTED: OnceLock<()> = OnceLock::new();
    if STARTED.set(()).is_err() {
        return;
    }
    crate::capteurs::suivre();
    std::thread::spawn(|| unsafe {
        let carte = carte_principale();
        let vram_tot = carte.memoire;
        let mut query: isize = 0;
        let mut gpu_c: isize = 0;
        let mut vram_c: isize = 0;
        let pdh_ok = PdhOpenQueryW(windows::core::PCWSTR::null(), 0, &mut query) == 0;
        let gpu_ok = pdh_ok && PdhAddEnglishCounterW(query, w!("\\GPU Engine(*engtype_3D)\\Utilization Percentage"), 0, &mut gpu_c) == 0;
        let usage = if carte.integree { w!("\\GPU Adapter Memory(*)\\Shared Usage") } else { w!("\\GPU Adapter Memory(*)\\Dedicated Usage") };
        let vram_ok = pdh_ok && PdhAddEnglishCounterW(query, usage, 0, &mut vram_c) == 0;
        let mut temp_c: isize = 0;
        let temp_ok = pdh_ok && PdhAddEnglishCounterW(query, w!("\\Thermal Zone Information(*)\\High Precision Temperature"), 0, &mut temp_c) == 0;
        let mut reseau = (octets_reseau(), std::time::Instant::now());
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
            let (mut gpu, mut vram_used, mut cpu_temp) = (None, None, None);
            if pdh_ok && PdhCollectQueryData(query) == 0 {
                if gpu_ok {
                    gpu = counter_sum(gpu_c).map(|v| v.clamp(0.0, 100.0) as f32);
                }
                if vram_ok {
                    vram_used = counter_sum(vram_c).map(|v| (v / gb as f64) as f32);
                }
                if temp_ok {
                    cpu_temp = zone_thermique(temp_c);
                }
            }
            // Un logiciel de capteurs lit la puce elle-même : il passe avant la carte mère.
            let cpu_temp = crate::capteurs::cpu().map(|c| c.0).or(cpu_temp);
            let gpu_temp = carte.temperature();
            // Réseau : différence depuis le relevé précédent.
            let maintenant = (octets_reseau(), std::time::Instant::now());
            let secs = (maintenant.1 - reseau.1).as_secs_f64().max(0.1);
            let (recu, envoye) = match (reseau.0, maintenant.0) {
                (Some(a), Some(b)) => (b.0.saturating_sub(a.0) as f64 / secs, b.1.saturating_sub(a.1) as f64 / secs),
                _ => (0.0, 0.0),
            };
            reseau = maintenant;
            if let Ok(mut p) = perf_cell().lock() {
                p.pret = true;
                (p.cpu_temp, p.gpu_temp) = (cpu_temp, gpu_temp);
                (p.recu, p.envoye) = (recu, envoye);
                push(&mut p.net_hist, (recu + envoye) as f32);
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

#[cfg(test)]
mod tests {
    #[test]
    fn variantes_de_ville() {
        let v = super::variantes("St-Jerome");
        assert_eq!(v[0], "St-Jerome");
        assert!(v.contains(&"Saint-Jerome".to_string()));
        assert!(super::variantes("Trois-Rivières QC").contains(&"Trois-Rivières".to_string()));
        assert!(super::variantes("  Laval ,  Canada").contains(&"Laval".to_string()));
        assert!(super::variantes("   ").is_empty());
    }

    /// Recherche réelle, en ligne : `cargo test villes_reelles -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn villes_reelles() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        for n in ["Montréal", "montreal", "St-Jerome", "st jerome", "Trois-Rivières QC", "Laval, Québec", "St-Jérome", "Quebéc", "Paris", "New York"] {
            let v = super::chercher(n).expect("hors ligne");
            println!("{n} -> {:?}", v.iter().map(|v| &v.nom).collect::<Vec<_>>());
            assert!(!v.is_empty());
        }
        assert!(super::chercher("Zzqxville").unwrap().is_empty());
    }

    /// Affiche les vraies mesures de ce PC : `cargo test --release mesures_reelles -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn mesures_reelles() {
        super::start_perf();
        for _ in 0..6 {
            std::thread::sleep(std::time::Duration::from_secs(1));
            let p = super::perf();
            println!(
                "cpu {:.0} % {:?} | gpu {:?} {:?} | ram {:.1}/{:.1} | vram {:?}/{:?} | recu {:.0} envoye {:.0}",
                p.cpu, p.cpu_temp, p.gpu, p.gpu_temp, p.ram_used_gb, p.ram_total_gb, p.vram_used_gb, p.vram_total_gb, p.recu, p.envoye
            );
        }
        assert!(super::perf().pret);
    }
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

/// Une ville trouvée : nom complet (« Saint-Jérôme, Québec, Canada ») et position.
#[derive(Clone, Debug, PartialEq)]
pub struct Ville {
    pub nom: String,
    pub lat: f64,
    pub lon: f64,
}

/// Les villes trouvées par la dernière recherche, à choisir dans les réglages.
pub fn villes() -> &'static Mutex<Vec<Ville>> {
    static V: OnceLock<Mutex<Vec<Ville>>> = OnceLock::new();
    V.get_or_init(Default::default)
}

/// Façons d'écrire la ville, à essayer dans l'ordre : telle quelle, « St » en toutes
/// lettres, avec des traits d'union, sans ce qui suit une virgule ou une abréviation (QC).
fn variantes(saisie: &str) -> Vec<String> {
    let nom = saisie.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut v = vec![nom.clone()];
    let court = nom.split([',', '(']).next().unwrap_or("").trim().to_string();
    let mut mots: Vec<&str> = court.split([' ', '-']).filter(|m| !m.is_empty()).collect();
    let mut formes = vec![(court.clone(), mots.clone())];
    if mots.len() > 1 && mots.last().is_some_and(|m| m.chars().count() <= 2) {
        mots.pop();
        formes.push((mots.join(" "), mots));
    }
    for (texte, mots) in formes {
        let pleins: Vec<&str> = mots
            .iter()
            .map(|m| match m.to_lowercase().trim_end_matches('.') {
                "st" => "Saint",
                "ste" => "Sainte",
                _ => m,
            })
            .collect();
        v.extend([texte, pleins.join("-"), pleins.join(" ")]);
    }
    let mut vus = std::collections::HashSet::new();
    v.retain(|x| !x.is_empty() && vus.insert(x.to_lowercase()));
    v
}

/// Cherche une ville (géocodage Open-Meteo). `None` : pas de réponse du service.
fn chercher(saisie: &str) -> Option<Vec<Ville>> {
    let lang = tr("fr", "en");
    for nom in variantes(saisie) {
        let url = format!("https://geocoding-api.open-meteo.com/v1/search?name={}&count=5&language={lang}", url_encode(&nom));
        let v: serde_json::Value = serde_json::from_str(&crate::agenda::download(&url)?).ok()?;
        let mut trouvees: Vec<Ville> = v["results"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| {
                let mut nom: Vec<&str> = ["name", "admin1", "country"].iter().filter_map(|c| r[*c].as_str()).collect();
                nom.dedup();
                Some(Ville { nom: nom.join(", "), lat: r["latitude"].as_f64()?, lon: r["longitude"].as_f64()? })
            })
            .collect();
        let mut vues = std::collections::HashSet::new();
        trouvees.retain(|v| vues.insert(v.nom.clone()));
        if !trouvees.is_empty() {
            return Some(trouvees);
        }
    }
    Some(Vec::new())
}

fn dans_un_fil(notify: HWND, msg: u32, f: impl FnOnce(&dyn Fn()) + Send + 'static) {
    let h = notify.0 as isize;
    std::thread::spawn(move || {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let prevenir = || {
            unsafe {
                let _ = PostMessageW(HWND(h as *mut _), msg, WPARAM(0), LPARAM(0));
            }
            crate::media::prevenir();
        };
        f(&prevenir);
        prevenir();
    });
}

/// Cherche une ville et prend tout de suite la première trouvée ; les autres restent
/// proposées (`villes`), car beaucoup de villes portent le même nom.
pub fn set_city(saisie: String, notify: HWND, msg: u32) {
    set_status(tr("Recherche…", "Searching…"));
    dans_un_fil(notify, msg, move |prevenir| {
        let trouvees = chercher(&saisie);
        if let Ok(mut v) = villes().lock() {
            *v = trouvees.clone().unwrap_or_default();
        }
        match trouvees {
            None => set_status(tr("Le service météo ne répond pas (hors ligne ?).", "The weather service is not answering (offline?).")),
            Some(v) => match v.into_iter().next() {
                Some(v) => prendre(v, prevenir),
                None => set_status(tr("Ville introuvable. Essaie sans abréviation, ou une ville voisine.", "City not found. Try without abbreviations, or a nearby city.")),
            },
        }
    });
}

/// Prend une autre des villes trouvées.
pub fn choisir_ville(v: Ville, notify: HWND, msg: u32) {
    dans_un_fil(notify, msg, move |prevenir| prendre(v, prevenir));
}

fn prendre(v: Ville, prevenir: &dyn Fn()) {
    config::update(|c| (c.meteo_ville, c.meteo_lat, c.meteo_lon) = (v.nom, v.lat, v.lon));
    if let Ok(mut m) = meteo_cell().lock() {
        *m = None; // l'ancienne ville ne doit pas rester affichée
    }
    set_status(tr("Lecture de la météo…", "Reading the weather…"));
    prevenir();
    fetch_now();
}

/// Relève la météo de la ville choisie ; faux si ça n'a pas marché.
fn fetch_now() -> bool {
    let c = config::get();
    if c.meteo_ville.is_empty() {
        return false;
    }
    let url = format!(
        "https://api.open-meteo.com/v1/forecast?latitude={:.4}&longitude={:.4}&current=temperature_2m,weather_code,is_day&hourly=temperature_2m,weather_code&daily=weather_code,temperature_2m_max,temperature_2m_min&timezone=auto&forecast_days=6",
        c.meteo_lat, c.meteo_lon
    );
    let Some(v) = crate::agenda::download(&url).and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()) else {
        set_status(tr("Météo indisponible (hors ligne ?)", "Weather unavailable (offline?)"));
        return false;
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
    true
}

/// Une météo inventée, pour les rendus.
#[cfg(test)]
pub(crate) fn exemple_meteo() {
    let jour = crate::agenda::today().0;
    *meteo_cell().lock().unwrap() = Some(Meteo {
        place: "Montréal, Québec, Canada".into(),
        temp: -3.4,
        code: 71,
        day: true,
        hours: [(13, -3.0, 71), (14, -2.0, 3), (15, -2.0, 2), (16, -4.0, 0), (17, -6.0, 0), (18, -8.0, 45)].into(),
        days: [(0, 71, -2.0, -9.0), (1, 0, -10.0, -18.0), (2, 2, -4.0, -12.0), (3, 61, 3.0, -1.0), (4, 3, 1.0, -5.0), (5, 95, 5.0, 0.0)].map(|(j, c, a, b)| (jour + j, c, a, b)).into(),
    });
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
                let ok = fetch_now();
                crate::media::prevenir();
                // Hors ligne (PC à peine démarré…) : on réessaie vite.
                std::thread::sleep(Duration::from_secs(if ok { 20 * 60 } else { 60 }));
            } else {
                std::thread::sleep(Duration::from_secs(5));
            }
        }
    });
}
