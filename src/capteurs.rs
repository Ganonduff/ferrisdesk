//! Température du processeur lue chez un logiciel de capteurs déjà lancé.
//!
//! Le capteur est dans la puce : seul un pilote peut le lire. Windows ne relaie que celui
//! de la carte mère, et seulement si elle le déclare (beaucoup de PC de bureau ne le font
//! pas). Plutôt que d'installer un pilote, Ferrisdesk demande la valeur aux logiciels qui
//! la partagent sur ce PC :
//!
//! - LibreHardwareMonitor, par son serveur web local (port 8085) ;
//! - Core Temp, HWiNFO et MSI Afterburner, par leur mémoire partagée.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::core::PCWSTR;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Memory::{MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, VirtualQuery, FILE_MAP_READ, MEMORY_BASIC_INFORMATION};

/// Page de téléchargement de LibreHardwareMonitor (gratuit, code ouvert).
pub const PAGE_LHM: &str = "https://github.com/LibreHardwareMonitor/LibreHardwareMonitor/releases/latest";

static VALEUR: Mutex<Option<(f32, &'static str)>> = Mutex::new(None);

/// Dernière température du processeur, et le logiciel qui la donne.
pub fn cpu() -> Option<(f32, &'static str)> {
    VALEUR.lock().ok().and_then(|v| *v)
}

/// Lance le relevé, dans son propre fil (une seule fois).
pub fn suivre() {
    static STARTED: OnceLock<()> = OnceLock::new();
    if STARTED.set(()).is_err() {
        return;
    }
    std::thread::spawn(|| {
        let mut essai_lhm: Option<Instant> = None;
        loop {
            let mut v = partage("CoreTempMappingObjectEx", core_temp).map(|t| (t, "Core Temp"));
            v = v.or_else(|| partage("Global\\HWiNFO_SENS_SM2", hwinfo).map(|t| (t, "HWiNFO")));
            v = v.or_else(|| partage("MAHMSharedMemory", afterburner).map(|t| (t, "MSI Afterburner")));
            // Absent la dernière fois : on ne frappe à sa porte que toutes les 10 secondes.
            if v.is_none() && essai_lhm.is_none_or(|t| t.elapsed() > Duration::from_secs(10)) {
                v = lhm().map(|t| (t, "LibreHardwareMonitor"));
                essai_lhm = v.is_none().then(Instant::now);
            }
            if let Ok(mut g) = VALEUR.lock() {
                *g = v;
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    });
}

fn plausible(t: f32) -> Option<f32> {
    (5.0..130.0).contains(&t).then_some(t)
}

/// Copie la mémoire partagée `nom` si elle existe, et la fait lire par `f`.
fn partage(nom: &str, f: fn(&[u8]) -> Option<f32>) -> Option<f32> {
    let w: Vec<u16> = nom.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let h = OpenFileMappingW(FILE_MAP_READ.0, false, PCWSTR(w.as_ptr())).ok()?;
        let vue = MapViewOfFile(h, FILE_MAP_READ, 0, 0, 0);
        let mut r = None;
        if !vue.Value.is_null() {
            let mut info = MEMORY_BASIC_INFORMATION::default();
            VirtualQuery(Some(vue.Value), &mut info, std::mem::size_of::<MEMORY_BASIC_INFORMATION>());
            // Bornée : HWiNFO, le plus gros, tient dans moins d'un mégaoctet.
            let n = info.RegionSize.min(8 << 20);
            let mut copie = vec![0u8; n];
            std::ptr::copy_nonoverlapping(vue.Value as *const u8, copie.as_mut_ptr(), n);
            let _ = UnmapViewOfFile(vue);
            r = f(&copie);
        }
        let _ = CloseHandle(h);
        r.and_then(plausible)
    }
}

fn u32_a(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(i..i.checked_add(4)?)?.try_into().ok()?))
}

fn f32_a(b: &[u8], i: usize) -> Option<f32> {
    u32_a(b, i).map(f32::from_bits)
}

fn texte_a(b: &[u8], i: usize, max: usize) -> Option<String> {
    let s = b.get(i..i.checked_add(max)?)?;
    Some(String::from_utf8_lossy(s.split(|c| *c == 0).next().unwrap_or(&[])).to_lowercase())
}

fn celsius(f: f32) -> f32 {
    (f - 32.0) / 1.8
}

/// CORE_TEMP_SHARED_DATA_EX : le cœur le plus chaud.
fn core_temp(b: &[u8]) -> Option<f32> {
    let coeurs = u32_a(b, 1536)?.checked_mul(u32_a(b, 1540)?)?.min(256) as usize;
    let (fahrenheit, distance) = (*b.get(2684)? != 0, *b.get(2685)? != 0);
    let tj = u32_a(b, 1024)? as f32;
    (0..coeurs)
        .filter_map(|i| f32_a(b, 1544 + i * 4))
        .map(|t| if distance { tj - t } else { t })
        .map(|t| if fahrenheit { celsius(t) } else { t })
        .reduce(f32::max)
}

/// Note d'un nom de capteur : la température d'ensemble de la puce d'abord.
fn note(nom: &str) -> Option<u8> {
    let n = nom.to_lowercase();
    if n.contains("distance") || n.contains("gpu") || n.contains("vrm") || n.contains("socket") {
        None
    } else if n.contains("tctl") || n.contains("tdie") {
        Some(4)
    } else if n.contains("cpu package") {
        Some(3)
    } else if n == "cpu" || n.starts_with("cpu (") || n.contains("core max") {
        Some(2)
    } else if n.contains("core") {
        Some(1)
    } else {
        None
    }
}

/// Le meilleur capteur d'une liste (nom, °C) ; à note égale, le plus chaud.
fn meilleur(v: impl Iterator<Item = (String, f32)>) -> Option<f32> {
    v.filter_map(|(n, t)| Some((note(&n)?, plausible(t)?))).max_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1))).map(|x| x.1)
}

/// HWiNFO_SENSORS_SHARED_MEM2 (en-tête et lignes sans alignement).
fn hwinfo(b: &[u8]) -> Option<f32> {
    if b.get(..4)? != b"HWiS" {
        return None;
    }
    let (debut, taille, nombre) = (u32_a(b, 32)? as usize, u32_a(b, 36)? as usize, u32_a(b, 40)? as usize);
    meilleur((0..nombre.min(20_000)).filter_map(|i| {
        let l = debut.checked_add(i.checked_mul(taille)?)?;
        // Type 1 = température.
        if u32_a(b, l)? != 1 {
            return None;
        }
        let unite = texte_a(b, l + 268, 16)?;
        let v = f64::from_le_bytes(b.get(l + 284..l + 292)?.try_into().ok()?) as f32;
        Some((texte_a(b, l + 12, 128)?, if unite.ends_with('f') { celsius(v) } else { v }))
    }))
}

/// MAHM_SHARED_MEMORY_HEADER : la ligne « CPU temperature ».
fn afterburner(b: &[u8]) -> Option<f32> {
    if u32_a(b, 0)? != u32::from_be_bytes(*b"MAHM") {
        return None;
    }
    let (debut, nombre, taille) = (u32_a(b, 8)? as usize, u32_a(b, 12)? as usize, u32_a(b, 16)? as usize);
    (0..nombre.min(2000)).find_map(|i| {
        let l = debut.checked_add(i.checked_mul(taille)?)?;
        if texte_a(b, l, 260)? != "cpu temperature" {
            return None;
        }
        let v = f32_a(b, l + 1300)?;
        Some(if texte_a(b, l + 260, 260)?.ends_with('f') { celsius(v) } else { v })
    })
}

/// LibreHardwareMonitor : http://127.0.0.1:8085/data.json (rien ne sort du PC).
fn lhm() -> Option<f32> {
    let adresse = SocketAddr::from((Ipv4Addr::LOCALHOST, 8085));
    let mut s = TcpStream::connect_timeout(&adresse, Duration::from_millis(400)).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    s.set_write_timeout(Some(Duration::from_secs(1))).ok()?;
    // HTTP 1.0 : la réponse arrive d'un bloc, puis la connexion se ferme.
    s.write_all(b"GET /data.json HTTP/1.0\r\nHost: localhost:8085\r\n\r\n").ok()?;
    let mut r = Vec::new();
    s.take(4 << 20).read_to_end(&mut r).ok()?;
    let t = String::from_utf8_lossy(&r);
    lhm_json(t.split_once("\r\n\r\n")?.1)
}

fn lhm_json(json: &str) -> Option<f32> {
    fn parcourir(n: &serde_json::Value, out: &mut Vec<(String, f32)>) {
        let id = n["SensorId"].as_str().unwrap_or("");
        if (id.starts_with("/amdcpu/") || id.starts_with("/intelcpu/")) && id.contains("/temperature/") {
            // « 45,3 °C » ou « 113.5 °F », selon la langue et les réglages.
            let v = n["Value"].as_str().unwrap_or("").replace(',', ".");
            let nombre: String = v.trim().chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
            if let Ok(x) = nombre.parse::<f32>() {
                out.push((n["Text"].as_str().unwrap_or("").to_string(), if v.ends_with('F') { celsius(x) } else { x }));
            }
        }
        for e in n["Children"].as_array().into_iter().flatten() {
            parcourir(e, out);
        }
    }
    let mut v = Vec::new();
    parcourir(&serde_json::from_str(json.trim()).ok()?, &mut v);
    meilleur(v.into_iter())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ecrire(b: &mut [u8], i: usize, v: &[u8]) {
        b[i..i + v.len()].copy_from_slice(v);
    }

    #[test]
    fn lit_libre_hardware_monitor() {
        let j = r#"{"Text":"Sensor","Children":[{"Text":"PC","Children":[
            {"Text":"AMD Ryzen 7 3700X","Children":[{"Text":"Temperatures","Children":[
                {"Text":"CCD1 (Tdie)","SensorId":"/amdcpu/0/temperature/3","Value":"48,0 °C","Children":[]},
                {"Text":"Core (Tctl/Tdie)","SensorId":"/amdcpu/0/temperature/2","Value":"52,4 °C","Children":[]}]}]},
            {"Text":"RTX","Children":[{"Text":"GPU Core","SensorId":"/gpu-nvidia/0/temperature/0","Value":"81,0 °C"}]}]}]}"#;
        assert_eq!(lhm_json(j), Some(52.4));
        assert_eq!(lhm_json(&j.replace("52,4 °C", "140.0 °F")), Some(60.0));
        assert_eq!(lhm_json("pas du json"), None);
        assert_eq!(lhm_json("{}"), None);
    }

    #[test]
    fn lit_core_temp() {
        let mut b = vec![0u8; 2700];
        ecrire(&mut b, 1024, &95u32.to_le_bytes());
        ecrire(&mut b, 1536, &2u32.to_le_bytes());
        ecrire(&mut b, 1540, &1u32.to_le_bytes());
        ecrire(&mut b, 1544, &41.0f32.to_le_bytes());
        ecrire(&mut b, 1548, &44.0f32.to_le_bytes());
        assert_eq!(core_temp(&b), Some(44.0));
        b[2685] = 1; // donné comme distance au maximum
        assert_eq!(core_temp(&b), Some(54.0));
        assert_eq!(core_temp(&b[..100]), None);
    }

    #[test]
    fn lit_hwinfo_et_afterburner() {
        let mut b = vec![0u8; 44 + 3 * 316];
        ecrire(&mut b, 0, b"HWiS");
        for (i, v) in [(32, 44u32), (36, 316), (40, 3)] {
            ecrire(&mut b, i, &v.to_le_bytes());
        }
        for (i, (nom, t)) in [("CPU (Tctl/Tdie)", 50.5f64), ("GPU Temperature", 80.0), ("CPU Package Power", 70.0)].iter().enumerate() {
            let l = 44 + i * 316;
            ecrire(&mut b, l, &(if i == 2 { 5u32 } else { 1 }).to_le_bytes());
            ecrire(&mut b, l + 12, nom.as_bytes());
            ecrire(&mut b, l + 284, &t.to_le_bytes());
        }
        assert_eq!(hwinfo(&b), Some(50.5));
        // Un nombre de lignes faux ne doit pas faire lire hors de la mémoire.
        ecrire(&mut b, 40, &u32::MAX.to_le_bytes());
        assert_eq!(hwinfo(&b), Some(50.5));

        let mut b = vec![0u8; 32 + 1324];
        ecrire(&mut b, 0, &u32::from_be_bytes(*b"MAHM").to_le_bytes());
        for (i, v) in [(8, 32u32), (12, 1), (16, 1324)] {
            ecrire(&mut b, i, &v.to_le_bytes());
        }
        ecrire(&mut b, 32, b"CPU temperature");
        ecrire(&mut b, 32 + 1300, &47.0f32.to_le_bytes());
        assert_eq!(afterburner(&b), Some(47.0));
    }
}
