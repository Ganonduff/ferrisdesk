//! Quelles applis se servent du micro ou de la caméra en ce moment.
//!
//! Windows le note dans le registre, là où Paramètres → Confidentialité le lit : une heure de fin
//! à zéro veut dire « en cours ». Ferrisdesk n'ouvre ni le micro ni la caméra. Il dort jusqu'à ce
//! que Windows change ces notes.

use std::collections::HashSet;
use std::ffi::c_void;
use std::sync::{Arc, Mutex, Once, OnceLock};

use windows::core::{w, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::*;

use crate::media;

const NOTES: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\CapabilityAccessManager\\ConsentStore";

/// Les noms des applis, sans doublon.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Usage {
    pub micro: Vec<String>,
    pub camera: Vec<String>,
}

impl Usage {
    pub fn rien(&self) -> bool {
        self.micro.is_empty() && self.camera.is_empty()
    }
}

#[derive(Clone, PartialEq, Debug)]
enum Appli {
    /// Le chemin d'un programme.
    Programme(String),
    /// La famille d'une appli du Store.
    Store(String),
}

fn etat() -> &'static Mutex<Arc<Usage>> {
    static E: OnceLock<Mutex<Arc<Usage>>> = OnceLock::new();
    E.get_or_init(Default::default)
}

pub fn usage() -> Arc<Usage> {
    etat().lock().map(|e| e.clone()).unwrap_or_default()
}

#[cfg(test)]
pub(crate) fn inventer(u: Usage) {
    *etat().lock().unwrap() = Arc::new(u);
}

/// Suit les changements, une seule fois par lancement.
pub fn suivre() {
    static FAIT: Once = Once::new();
    FAIT.call_once(|| {
        std::thread::spawn(|| unsafe {
            veiller(NOTES, |u| {
                if let Ok(mut e) = etat().lock() {
                    *e = Arc::new(u);
                }
                media::prevenir(); // tous les îlots se redessinent
                true
            })
        });
    });
}

/// Appelle `change` à chaque nouvel usage, tant qu'il répond vrai.
unsafe fn veiller(racine: &str, mut change: impl FnMut(Usage) -> bool) {
    let mut cles = Vec::new();
    for genre in ["microphone", "webcam"] {
        let mut k = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, &HSTRING::from(format!("{racine}\\{genre}")), 0, KEY_READ | KEY_NOTIFY, &mut k).is_ok() {
            if let Ok(e) = CreateEventW(None, false, true, PCWSTR::null()) {
                cles.push((k, e));
            }
        }
    }
    let signaux: Vec<HANDLE> = cles.iter().map(|c| c.1).collect();
    if signaux.is_empty() {
        return;
    }
    let mut vu = Usage::default();
    loop {
        // Une appli qui plante ne note pas sa fin : tant qu'il y en a une, on regarde si elle vit.
        let attente = if vu.rien() { INFINITE } else { 5000 };
        let r = WaitForMultipleObjects(&signaux, false, attente).0;
        // On se réabonne avant de lire, pour ne rien manquer. (Au premier tour, tout est signalé.)
        if let Some((k, e)) = cles.get(r as usize) {
            let quoi = REG_NOTIFY_CHANGE_NAME | REG_NOTIFY_CHANGE_LAST_SET;
            if RegNotifyChangeKeyValue(*k, true, quoi, *e, true).is_err() {
                break;
            }
        } else if r != WAIT_TIMEOUT.0 {
            break;
        }
        let neuf = Usage { micro: noms(racine, "microphone"), camera: noms(racine, "webcam") };
        if neuf != vu {
            vu = neuf.clone();
            if !change(neuf) {
                break;
            }
        }
    }
    for (k, e) in cles {
        let _ = RegCloseKey(k);
        let _ = CloseHandle(e);
    }
}

fn noms(racine: &str, genre: &str) -> Vec<String> {
    let l = en_cours(racine, genre);
    if l.is_empty() {
        return Vec::new();
    }
    let (programmes, familles) = vivants();
    let mut v: Vec<String> = Vec::new();
    for a in l {
        let nom = match &a {
            Appli::Programme(p) if programmes.contains(&fichier(p)) => nom_programme(p),
            Appli::Store(f) if familles.contains(&f.to_lowercase()) => nom_store(f),
            _ => continue,
        };
        if !v.contains(&nom) {
            v.push(nom);
        }
    }
    v
}

/// Les applis dont l'usage n'a pas de fin.
fn en_cours(racine: &str, genre: &str) -> Vec<Appli> {
    let cle = format!("{racine}\\{genre}");
    let mut v = Vec::new();
    for n in sous_cles(&cle) {
        if n == "NonPackaged" {
            let cle = format!("{cle}\\{n}");
            // Le chemin du programme, où « # » remplace « \ ».
            v.extend(sous_cles(&cle).into_iter().filter(|p| ouvert(&format!("{cle}\\{p}"))).map(|p| Appli::Programme(p.replace('#', "\\"))));
        } else if ouvert(&format!("{cle}\\{n}")) {
            v.push(Appli::Store(n));
        }
    }
    v
}

fn ouvert(cle: &str) -> bool {
    let lire = |nom: PCWSTR| unsafe {
        let (mut v, mut n) = (0u64, 8u32);
        RegGetValueW(HKEY_CURRENT_USER, &HSTRING::from(cle), nom, RRF_RT_REG_QWORD, None, Some(&mut v as *mut u64 as *mut c_void), Some(&mut n)).is_ok().then_some(v)
    };
    lire(w!("LastUsedTimeStart")).is_some_and(|d| d != 0) && lire(w!("LastUsedTimeStop")) == Some(0)
}

fn sous_cles(cle: &str) -> Vec<String> {
    let mut v = Vec::new();
    unsafe {
        let mut k = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, &HSTRING::from(cle), 0, KEY_READ, &mut k).is_err() {
            return v;
        }
        for i in 0.. {
            let mut b = [0u16; 300];
            let mut n = b.len() as u32;
            if RegEnumKeyExW(k, i, PWSTR(b.as_mut_ptr()), &mut n, None, PWSTR::null(), None, None).is_err() {
                break;
            }
            v.push(String::from_utf16_lossy(&b[..n as usize]));
        }
        let _ = RegCloseKey(k);
    }
    v
}

fn fichier(chemin: &str) -> String {
    chemin.rsplit('\\').next().unwrap_or(chemin).to_lowercase()
}

/// Les programmes ouverts (nom du fichier), et les familles des applis du Store.
fn vivants() -> (HashSet<String>, HashSet<String>) {
    use windows::Win32::Storage::Packaging::Appx::GetPackageFamilyName;
    use windows::Win32::System::Diagnostics::ToolHelp::*;
    let (mut programmes, mut familles) = (HashSet::new(), HashSet::new());
    unsafe {
        let Ok(l) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return (programmes, familles) };
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut suite = Process32FirstW(l, &mut e).is_ok();
        while suite {
            let n = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(0);
            programmes.insert(String::from_utf16_lossy(&e.szExeFile[..n]).to_lowercase());
            if let Ok(p) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, e.th32ProcessID) {
                let mut b = [0u16; 256];
                let mut n = b.len() as u32;
                if GetPackageFamilyName(p, &mut n, PWSTR(b.as_mut_ptr())).is_ok() && n > 1 {
                    familles.insert(String::from_utf16_lossy(&b[..n as usize - 1]).to_lowercase());
                }
                let _ = CloseHandle(p);
            }
            suite = Process32NextW(l, &mut e).is_ok();
        }
        let _ = CloseHandle(l);
    }
    (programmes, familles)
}

/// Le nom qu'un programme se donne (« Google Chrome »), ou celui de son fichier.
fn nom_programme(chemin: &str) -> String {
    description(chemin).unwrap_or_else(|| {
        let f = chemin.rsplit('\\').next().unwrap_or(chemin);
        f.strip_suffix(".exe").unwrap_or(f).to_string()
    })
}

fn description(chemin: &str) -> Option<String> {
    use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
    unsafe {
        let f = HSTRING::from(chemin);
        let n = GetFileVersionInfoSizeW(&f, None);
        if n == 0 {
            return None;
        }
        let mut b = vec![0u8; n as usize];
        GetFileVersionInfoW(&f, 0, n, b.as_mut_ptr() as *mut c_void).ok()?;
        let lire = |quoi: &str| {
            let (mut p, mut l) = (std::ptr::null_mut::<c_void>(), 0u32);
            (VerQueryValueW(b.as_ptr() as *const c_void, &HSTRING::from(quoi), &mut p, &mut l).as_bool() && !p.is_null() && l > 0).then_some((p as *const u16, l as usize))
        };
        // La première langue du fichier. (Deux mots de 16 bits, longueur en octets.)
        let (langues, l) = lire("\\VarFileInfo\\Translation")?;
        if l < 4 {
            return None;
        }
        let (a, c) = (langues.read_unaligned(), langues.add(1).read_unaligned());
        let (t, l) = lire(&format!("\\StringFileInfo\\{a:04x}{c:04x}\\FileDescription"))?;
        let t = String::from_utf16_lossy(std::slice::from_raw_parts(t, l));
        let t = t.trim_end_matches('\0').trim();
        (!t.is_empty()).then(|| t.to_string())
    }
}

fn nom_store(famille: &str) -> String {
    let debut = format!("{}!", famille.to_lowercase());
    let nom = crate::applis::liste().0.iter().find(|a| a.id.to_lowercase().starts_with(&debut)).map(|a| a.nom.clone());
    // « Editeur.NomAppli_8wekyb3d8bbwe » : au moins « NomAppli ».
    nom.unwrap_or_else(|| famille.split('_').next().unwrap_or(famille).rsplit('.').next().unwrap_or(famille).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn noms_des_applis() {
        assert_eq!(fichier(r"C:\Program Files\Appli\Voix.EXE"), "voix.exe");
        assert_eq!(nom_programme(r"C:\absent\voix.exe"), "voix");
        assert_eq!(nom_store("Editeur.Dictaphone_8wekyb3d8bbwe"), "Dictaphone");
        assert!(description(r"C:\Windows\explorer.exe").is_some_and(|d| d.len() > 3));
        assert!(vivants().0.contains("explorer.exe"));
        assert!(en_cours("Software\\FerrisdeskAbsent", "microphone").is_empty());
    }

    /// Une fausse clé du registre (à nous, effacée à la fin) : un usage commence, finit, ou reste
    /// noté alors que l'appli n'est plus là.
    #[test]
    #[ignore]
    fn suivi_reel() {
        const ESSAI: &str = "Software\\FerrisdeskEssai";
        let poser = |cle: &str, nom: PCWSTR, v: u64| unsafe {
            let mut k = HKEY::default();
            let cle = HSTRING::from(format!("{ESSAI}\\{cle}"));
            RegCreateKeyExW(HKEY_CURRENT_USER, &cle, 0, PCWSTR::null(), REG_OPTION_VOLATILE, KEY_ALL_ACCESS, None, &mut k, None).ok().unwrap();
            RegSetValueExW(k, nom, 0, REG_QWORD, Some(&v.to_le_bytes())).ok().unwrap();
            let _ = RegCloseKey(k);
        };
        let noter = |cle: &str, fin: u64| {
            poser(cle, w!("LastUsedTimeStart"), 5);
            poser(cle, w!("LastUsedTimeStop"), fin);
        };
        let ici = std::env::current_exe().unwrap().display().to_string();
        let moi = format!("microphone\\NonPackaged\\{}", ici.replace('\\', "#"));
        noter(&moi, 9);
        noter(r"microphone\NonPackaged\C:#absent#plante.exe", 0);
        noter("webcam\\Editeur.Absente_123", 0);
        let (tx, rx) = std::sync::mpsc::channel();
        let fil = std::thread::spawn(move || unsafe {
            let mut n = 0;
            veiller(ESSAI, |u| {
                n += 1;
                tx.send(u).unwrap();
                n < 2
            })
        });
        assert!(rx.recv_timeout(Duration::from_millis(600)).is_err(), "rien au départ");
        noter(&moi, 0);
        let u = rx.recv_timeout(Duration::from_secs(3)).expect("début");
        assert_eq!((u.micro, u.camera.len()), (vec![nom_programme(&ici)], 0));
        noter(&moi, 9);
        assert!(rx.recv_timeout(Duration::from_secs(3)).expect("fin").rien());
        fil.join().unwrap();
        unsafe {
            RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(ESSAI)).ok().unwrap();
        }
    }
}
