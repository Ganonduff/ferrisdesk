//! Mises à jour des applis installées (winget) et de Windows, pour l'onglet de l'îlot.
//!
//! La recherche se fait à l'ouverture de l'onglet, jamais en cachette. Les applis se mettent
//! à jour une par une, dans l'ordre demandé ; Windows Update, lui, reste dans les Paramètres.

use std::collections::HashMap;
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::core::BSTR;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
use windows::Win32::System::UpdateAgent::{ISystemInformation, IUpdateSession, SystemInformation, UpdateSession};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::i18n::tr;
use crate::journal;

/// Une recherche plus vieille que ça est refaite à l'ouverture de l'onglet.
const FRAICHEUR: Duration = Duration::from_secs(3 * 3600);
const SANS_FENETRE: u32 = 0x0800_0000; // CREATE_NO_WINDOW
/// winget : aucune mise à jour ne s'applique.
const RIEN_A_FAIRE: u32 = 0x8A15_002B;

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Appli {
    pub nom: String,
    pub id: String,
    pub version: String,
    pub disponible: String,
}

impl Appli {
    /// Repère stable pour les boutons : la liste peut changer entre le dessin et le clic.
    pub fn cle(&self) -> u32 {
        self.id.bytes().fold(0x811C_9DC5, |h, b| (h ^ b as u32).wrapping_mul(0x0100_0193))
    }
}

#[derive(Clone, PartialEq, Debug)]
pub enum Statut {
    EnFile,
    EnCours,
    Echec(String),
}

#[derive(Clone, Default)]
pub struct Etat {
    pub applis: Vec<Appli>,
    pub statuts: HashMap<String, Statut>,
    pub cherche_applis: bool,
    pub erreur_applis: Option<String>,
    /// Titres des mises à jour de Windows en attente ; None tant qu'on ne sait pas.
    pub windows: Option<Vec<String>>,
    pub cherche_windows: bool,
    pub erreur_windows: bool,
    pub redemarrage: bool,
    releve: Option<Instant>,
}

impl Etat {
    /// Applis qu'on peut encore demander de mettre à jour.
    pub fn a_faire(&self) -> usize {
        self.applis.iter().filter(|a| !matches!(self.statuts.get(&a.id), Some(Statut::EnFile | Statut::EnCours))).count()
    }
}

enum Cmd {
    Chercher,
    Installer(Appli),
}

static FENETRE: AtomicIsize = AtomicIsize::new(0);
static MESSAGE: AtomicU32 = AtomicU32::new(0);

fn cellule() -> &'static Mutex<Etat> {
    static E: OnceLock<Mutex<Etat>> = OnceLock::new();
    E.get_or_init(Default::default)
}

pub fn etat() -> Etat {
    cellule().lock().map(|e| e.clone()).unwrap_or_default()
}

/// Change l'état et prévient l'îlot.
fn changer<R>(f: impl FnOnce(&mut Etat) -> R) -> Option<R> {
    let r = cellule().lock().ok().map(|mut e| f(&mut e));
    let h = FENETRE.load(Ordering::Relaxed);
    if h != 0 {
        unsafe {
            let _ = PostMessageW(HWND(h as *mut _), MESSAGE.load(Ordering::Relaxed), WPARAM(0), LPARAM(0));
        }
    }
    r
}

/// Fenêtre à prévenir quand quelque chose change.
pub fn ecouter(fenetre: HWND, message: u32) {
    FENETRE.store(fenetre.0 as isize, Ordering::Relaxed);
    MESSAGE.store(message, Ordering::Relaxed);
}

fn canal() -> &'static Sender<Cmd> {
    static C: OnceLock<Sender<Cmd>> = OnceLock::new();
    C.get_or_init(|| {
        let (tx, rx) = channel();
        std::thread::spawn(move || travailler(rx));
        tx
    })
}

/// Cherche les mises à jour ; sans `forcer`, seulement si la dernière recherche a vieilli.
pub fn chercher(forcer: bool) {
    let e = etat();
    if !forcer && e.releve.is_some_and(|t| t.elapsed() < FRAICHEUR) {
        return;
    }
    if !e.cherche_applis {
        changer(|e| {
            e.cherche_applis = true;
            e.releve = Some(Instant::now());
        });
        let _ = canal().send(Cmd::Chercher);
    }
    static OCCUPE: AtomicBool = AtomicBool::new(false);
    if !OCCUPE.swap(true, Ordering::SeqCst) {
        changer(|e| e.cherche_windows = true);
        // À part : Windows Update peut mettre une demi-minute à répondre.
        std::thread::spawn(|| {
            let r = unsafe { chercher_windows() };
            changer(|e| {
                e.cherche_windows = false;
                e.erreur_windows = r.is_err();
                if let Ok((titres, redemarrage)) = &r {
                    (e.windows, e.redemarrage) = (Some(titres.clone()), *redemarrage);
                }
            });
            if let Err(e) = r {
                journal::log(&format!("Windows Update : recherche impossible ({e})"));
            }
            OCCUPE.store(false, Ordering::SeqCst);
        });
    }
}

/// Met à jour ces applis (toutes si `cle` est None), l'une après l'autre.
pub fn installer(cle: Option<u32>) {
    let choisies = changer(|e| {
        let v: Vec<Appli> = e.applis.iter().filter(|a| cle.is_none_or(|c| a.cle() == c)).filter(|a| !matches!(e.statuts.get(&a.id), Some(Statut::EnFile | Statut::EnCours))).cloned().collect();
        for a in &v {
            e.statuts.insert(a.id.clone(), Statut::EnFile);
        }
        v
    });
    for a in choisies.into_iter().flatten() {
        let _ = canal().send(Cmd::Installer(a));
    }
}

fn travailler(rx: Receiver<Cmd>) {
    while let Ok(c) = rx.recv() {
        match c {
            Cmd::Chercher => {
                let r = lister();
                changer(|e| {
                    e.cherche_applis = false;
                    match r {
                        Ok(l) => {
                            // Un échec reste affiché tant que l'appli est à mettre à jour.
                            e.statuts.retain(|id, _| l.iter().any(|a| a.id == *id));
                            (e.applis, e.erreur_applis) = (l, None);
                        }
                        Err(m) => e.erreur_applis = Some(m),
                    }
                });
            }
            Cmd::Installer(a) => {
                changer(|e| e.statuts.insert(a.id.clone(), Statut::EnCours));
                let r = mettre_a_jour(&a);
                journal::log(&format!("winget : {} {} -> {} : {}", a.id, a.version, a.disponible, r.as_ref().err().map(String::as_str).unwrap_or("ok")));
                changer(|e| match r {
                    Ok(()) => {
                        e.applis.retain(|x| x.id != a.id);
                        e.statuts.remove(&a.id);
                    }
                    Err(m) => {
                        e.statuts.insert(a.id.clone(), Statut::Echec(m));
                    }
                });
            }
        }
    }
}

// ---------------------------------------------------------------------------
// winget

fn winget(args: &[&str]) -> Result<(u32, String), String> {
    let absent = || tr("winget est introuvable : installe « Programme d'installation d'application » depuis le Microsoft Store.", "winget was not found: install “App Installer” from the Microsoft Store.").to_string();
    let essai = std::env::var("FERRISDESK_WINGET").ok(); // pour les tests
    let alias = std::env::var("LOCALAPPDATA").map(|d| format!("{d}\\Microsoft\\WindowsApps\\winget.exe")).unwrap_or_default();
    let lancer = |p: &str| Command::new(p).args(args).creation_flags(SANS_FENETRE).output();
    let sortie = match essai {
        Some(p) => lancer(&p),
        None => lancer("winget.exe").or_else(|_| lancer(&alias)),
    }
    .map_err(|_| absent())?;
    Ok((sortie.status.code().unwrap_or(-1) as u32, String::from_utf8_lossy(&sortie.stdout).into_owned()))
}

fn lister() -> Result<Vec<Appli>, String> {
    // La source « winget » seulement : les applis du Store se mettent à jour toutes seules, et
    // leur source demande d'accepter des conditions.
    let (code, texte) = winget(&["upgrade", "--source", "winget", "--disable-interactivity"])?;
    match analyser(&texte) {
        Some(l) => Ok(l),
        None if code == 0 || code == RIEN_A_FAIRE => Ok(Vec::new()),
        None => Err(derniere_ligne(&texte).unwrap_or_else(|| format!("winget : {code:#x}"))),
    }
}

fn mettre_a_jour(a: &Appli) -> Result<(), String> {
    let mut args = vec!["upgrade", "--source", "winget", "--silent", "--accept-package-agreements", "--disable-interactivity", "--id"];
    // Un identifiant trop long est coupé par « … » dans la liste : on cherche alors son début.
    let debut = a.id.trim_end_matches('…');
    args.push(debut);
    if debut.len() == a.id.len() {
        args.push("--exact");
    }
    let (code, texte) = winget(&args)?;
    if code == 0 {
        return Ok(());
    }
    Err(derniere_ligne(&texte).unwrap_or_else(|| format!("{} {code:#x}", tr("Erreur", "Error"))))
}

/// Dernière phrase écrite par winget (sans les barres de progression) : elle dit ce qui ne va pas.
fn derniere_ligne(t: &str) -> Option<String> {
    lignes(t).filter(|l| l.chars().filter(|c| c.is_alphabetic()).count() > 5 && !l.contains(['█', '▒'])).last().map(|l| l.trim().chars().take(160).collect())
}

/// Les lignes telles qu'on les verrait : un retour chariot efface ce qui précède.
fn lignes(t: &str) -> impl Iterator<Item = &str> {
    t.lines().map(|l| l.trim_end_matches('\r').rsplit('\r').next().unwrap_or("").trim_end())
}

/// Colonnes occupées à l'écran par un caractère (2 pour l'écriture chinoise, japonaise…).
fn largeur(c: char) -> usize {
    if matches!(c as u32, 0x1100..=0x115F | 0x2E80..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFF60 | 0x1F300..=0x1FAFF) { 2 } else { 1 }
}

/// Lit le tableau de `winget upgrade`. Les titres sont traduits, mais les colonnes sont
/// toujours dans le même ordre : nom, identifiant, version, version disponible.
fn analyser(t: &str) -> Option<Vec<Appli>> {
    let l: Vec<&str> = lignes(t).collect();
    let trait_ = l.iter().position(|x| x.len() > 20 && x.bytes().all(|b| b == b'-'))?;
    let titres = l[..trait_].iter().rev().find(|x| !x.trim().is_empty())?;
    // Début de chaque colonne.
    let (mut debuts, mut col, mut blanc) = (Vec::new(), 0, true);
    for c in titres.chars() {
        if blanc && c != ' ' {
            debuts.push(col);
        }
        blanc = c == ' ';
        col += largeur(c);
    }
    if debuts.len() < 4 {
        return None;
    }
    let case = |ligne: &str, n: usize| {
        let (a, b) = (debuts[n], debuts.get(n + 1).copied().unwrap_or(usize::MAX));
        let mut col = 0;
        let mut s = String::new();
        for c in ligne.chars() {
            if col >= a && col < b {
                s.push(c);
            }
            col += largeur(c);
        }
        s.trim().to_string()
    };
    let mut out = Vec::new();
    for x in &l[trait_ + 1..] {
        let a = Appli { nom: case(x, 0), id: case(x, 1), version: case(x, 2), disponible: case(x, 3) };
        // Le tableau est fini : ligne vide, ou phrase « 5 mises à niveau disponibles ».
        if a.id.is_empty() || a.disponible.is_empty() || a.id.contains(' ') {
            break;
        }
        out.push(a);
    }
    Some(out)
}

// ---------------------------------------------------------------------------
// Windows Update

unsafe fn chercher_windows() -> windows::core::Result<(Vec<String>, bool)> {
    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    let session: IUpdateSession = CoCreateInstance(&UpdateSession, None, CLSCTX_INPROC_SERVER)?;
    let r = session.CreateUpdateSearcher()?.Search(&BSTR::from("IsInstalled=0 and IsHidden=0"))?;
    let liste = r.Updates()?;
    let titres = (0..liste.Count()?).filter_map(|i| liste.get_Item(i).and_then(|u| u.Title()).ok()).map(|t| t.to_string()).collect();
    let redemarrage = CoCreateInstance::<_, ISystemInformation>(&SystemInformation, None, CLSCTX_INPROC_SERVER).and_then(|s| s.RebootRequired()).is_ok_and(|b| b.as_bool());
    Ok((titres, redemarrage))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const TABLEAU: &str = "\r   - \r   \\ \rNom                           ID                              Version        Disponible     Source\r\n--------------------------------------------------------------------------------------------------\r\nOrbit Studio                  Orbit.Studio.EXE                159.0.8154.112 159.0.8154.113 winget\r\nMega Codec Pack 20.2.0        CodecMaker.MegaPack             20.2.0         20.3.0         winget\r\n日本語エディタ                Kana.Editor                     1.0            1.1            winget\r\n3 mises à niveau disponibles.\r\n";

    #[test]
    fn tableau_de_winget() {
        let l = analyser(TABLEAU).unwrap();
        assert_eq!(l.len(), 3);
        assert_eq!(l[0], Appli { nom: "Orbit Studio".into(), id: "Orbit.Studio.EXE".into(), version: "159.0.8154.112".into(), disponible: "159.0.8154.113".into() });
        assert_eq!((l[1].nom.as_str(), l[1].version.as_str()), ("Mega Codec Pack 20.2.0", "20.2.0"));
        assert_eq!((l[2].id.as_str(), l[2].disponible.as_str()), ("Kana.Editor", "1.1"));
        assert_ne!(l[0].cle(), l[1].cle());
        // Sans colonne « Source », et dans une autre langue.
        let en = "Name   Id         Version Available\n-----------------------------------\nHarbor Dev.Harbor 1.0     2.0\n1 upgrades available.\n";
        assert_eq!(analyser(en).unwrap()[0].id, "Dev.Harbor");
        assert_eq!(analyser("Aucun package installé ne correspond.\n"), None);
        assert_eq!(derniere_ligne("Échec du téléchargement\r\n  ██████▒▒▒ 12 MB\r\n\r\n").as_deref(), Some("Échec du téléchargement"));
    }

    /// Remplit l'état avec des applis inventées (rendus hors écran).
    pub(crate) fn exemples() {
        let a = |nom: &str, v: &str, d: &str| Appli { nom: nom.into(), id: format!("Demo.{}", nom.replace(' ', "")), version: v.into(), disponible: d.into() };
        let mut e = cellule().lock().unwrap();
        *e = Etat {
            applis: vec![a("Orbit Studio", "159.0.8154.112", "159.0.8154.113"), a("Harbor", "1.25.3131.0", "1.25.3521.0"), a("Chirp Messenger Desktop Edition", "2.20.1", "2.21.0"), a("Vinyl", "20.2.0", "20.3.0"), a("Lattice", "4.1", "4.2")],
            windows: Some(vec!["Mise à jour cumulative".into(), "Mise à jour de sécurité".into()]),
            releve: Some(Instant::now()),
            ..Default::default()
        };
        e.statuts.insert("Demo.OrbitStudio".into(), Statut::EnCours);
        e.statuts.insert("Demo.Harbor".into(), Statut::EnFile);
        e.statuts.insert("Demo.Vinyl".into(), Statut::Echec("L'installation a été annulée".into()));
    }

    fn attendre(f: impl Fn(&Etat) -> bool) -> Etat {
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(60) {
            let e = etat();
            if f(&e) {
                return e;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("trop long");
    }

    /// Parcours complet avec un faux winget (rien n'est installé) :
    /// `cargo test --release faux_winget -- --ignored`
    #[test]
    #[ignore]
    fn faux_winget() {
        let d = std::env::temp_dir().join(format!("ferrisdesk-winget-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("liste.txt"), TABLEAU).unwrap();
        // « Mega » échoue, les autres réussissent. Les appels sont notés.
        std::fs::write(d.join("winget.cmd"), "@echo off\r\necho %*>>\"%~dp0appels.txt\"\r\necho %*| findstr /c:\"--id\" >nul || (type \"%~dp0liste.txt\" & exit /b 0)\r\necho %*| findstr /c:\"MegaPack\" >nul && (echo Le programme d'installation a refuse & exit /b 5)\r\nexit /b 0\r\n").unwrap();
        std::env::set_var("FERRISDESK_WINGET", d.join("winget.cmd"));
        chercher(true);
        let e = attendre(|e| !e.cherche_applis && !e.applis.is_empty());
        assert_eq!((e.applis.len(), e.a_faire()), (3, 3));
        // Une seule, puis toutes.
        installer(Some(e.applis[0].cle()));
        assert_eq!(attendre(|e| e.applis.len() == 2).applis[0].id, "CodecMaker.MegaPack");
        installer(None);
        installer(None); // déjà en file : pas de doublon
        let e = attendre(|e| e.applis.len() == 1 && matches!(e.statuts.get("CodecMaker.MegaPack"), Some(Statut::Echec(_))));
        assert_eq!(e.statuts["CodecMaker.MegaPack"], Statut::Echec("Le programme d'installation a refuse".into()));
        let appels = std::fs::read_to_string(d.join("appels.txt")).unwrap();
        assert_eq!(appels.lines().filter(|l| l.contains("--id")).count(), 3, "{appels}");
        assert!(appels.lines().filter(|l| l.contains("--id")).all(|l| l.contains("--exact") && l.contains("--silent")));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Ce que ce PC a vraiment à mettre à jour (lecture seule) :
    /// `cargo test --release mises_a_jour_reelles -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn mises_a_jour_reelles() {
        chercher(true);
        let e = attendre(|e| !e.cherche_applis && !e.cherche_windows);
        println!("applis {:#?}\nerreur {:?}\nwindows {:?} (erreur {}) redémarrage {}", e.applis, e.erreur_applis, e.windows, e.erreur_windows, e.redemarrage);
        assert!(e.erreur_applis.is_none() && e.windows.is_some());
    }
}
