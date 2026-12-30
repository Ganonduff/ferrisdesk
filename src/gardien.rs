//! Remettre Windows comme avant quand Ferrisdesk s'arrête, même s'il plante.
//!
//! Les fichiers d'un enclos « groupe » vivent dans le dossier de données : sans Ferrisdesk,
//! on ne les verrait plus. Quand il se ferme, ils sont donc **remis sur le bureau**, avec la
//! barre des tâches et les icônes ; au lancement suivant, ils reprennent leur place. La
//! liste `sorties.json` retient d'où vient chaque fichier. Elle est écrite avant chaque
//! déplacement : un arrêt en plein milieu ne perd rien.
//!
//! Un programme qui plante ne peut rien ranger. Un deuxième Ferrisdesk, sans fenêtre
//! (`--gardien`), attend donc la fin du premier et remet tout à sa place.

use std::collections::BTreeMap;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_COPY_ALLOWED};
use windows::Win32::System::JobObjects::IsProcessInJob;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::{SHChangeNotify, SHCNE_UPDATEDIR, SHCNF_PATHW};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, GetSystemMetrics, SM_SHUTTINGDOWN};

use crate::{bureau, config, corbeille, demarrer, dock, enclos, journal, stash};

/// Code de sortie d'un Ferrisdesk qui se relance aussitôt (mise à jour).
pub const CODE_RELANCE: i32 = 77;
pub const INSTANCE: PCWSTR = w!("Local\\Ferrisdesk.Instance");

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
struct Sortie {
    enclos: String,
    /// Nom dans l'enclos, et chemin sur le bureau (renommé si le nom était pris).
    nom: String,
    bureau: PathBuf,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Registre {
    sorties: Vec<Sortie>,
    /// La Corbeille, cachée du bureau par Ferrisdesk, a été remontrée.
    corbeille: bool,
}

fn lire(liste: &Path) -> Registre {
    std::fs::read_to_string(liste).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn ecrire(liste: &Path, r: &Registre) -> bool {
    // Écrit à côté puis renommé : la liste n'est jamais à moitié écrite.
    let tmp = liste.with_extension("tmp");
    serde_json::to_string_pretty(r).is_ok_and(|t| std::fs::write(&tmp, t).is_ok() && std::fs::rename(&tmp, liste).is_ok())
}

/// Déplace sans jamais écraser.
fn deplacer(de: &Path, vers: &Path) -> bool {
    let w = |p: &Path| -> Vec<u16> { p.as_os_str().to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect() };
    let (a, b) = (w(de), w(vers));
    unsafe { MoveFileExW(PCWSTR(a.as_ptr()), PCWSTR(b.as_ptr()), MOVEFILE_COPY_ALLOWED).is_ok() }
}

/// Comme `deplacer`, mais insiste 2 s si le fichier est occupé : l'Explorateur (ou l'antivirus)
/// ouvre un instant chaque fichier qui vient d'arriver sur le bureau.
fn deplacer_patiemment(de: &Path, vers: &Path) -> bool {
    let debut = Instant::now();
    loop {
        if deplacer(de, vers) {
            return true;
        }
        let occupe = std::io::Error::last_os_error().raw_os_error().is_some_and(|e| matches!(e, 5 | 32 | 33));
        if !occupe || debut.elapsed() > Duration::from_secs(2) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// `nom` dans `dossier`, ou « nom (2) » s'il est déjà pris.
fn libre(dossier: &Path, nom: &str) -> PathBuf {
    let p = dossier.join(nom);
    if !p.exists() {
        return p;
    }
    let tige = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = p.extension().map(|s| format!(".{}", s.to_string_lossy())).unwrap_or_default();
    (2..).map(|i| dossier.join(format!("{tige} ({i}){ext}"))).find(|p| !p.exists()).unwrap_or(p)
}

/// Sort les fichiers de tous les enclos « groupe ». Renvoie (sortis, échecs).
fn sortir(enclos: &Path, bureau: &Path, liste: &Path) -> (usize, usize) {
    let mut reg = lire(liste);
    let (mut faits, mut rates) = (0, 0);
    // On parcourt les dossiers, pas enclos.json : même si celui-ci est illisible, rien ne reste caché.
    for d in std::fs::read_dir(enclos).into_iter().flatten().flatten().filter(|d| d.path().is_dir()) {
        for f in stash::list_dir(&d.path()) {
            let Some(nom) = f.file_name().map(|n| n.to_string_lossy().into_owned()) else { continue };
            let cible = libre(bureau, &nom);
            reg.sorties.retain(|s| s.bureau != cible);
            reg.sorties.push(Sortie { enclos: d.file_name().to_string_lossy().into_owned(), nom, bureau: cible.clone() });
            if ecrire(liste, &reg) && deplacer_patiemment(&f, &cible) {
                faits += 1;
            } else {
                reg.sorties.pop();
                rates += 1;
            }
        }
    }
    if rates > 0 {
        ecrire(liste, &reg);
    }
    (faits, rates)
}

/// Remet dans leur enclos les fichiers sortis. Ceux que l'utilisateur a déplacés ou supprimés
/// entre-temps, ou dont l'enclos n'existe plus (`connus`), restent où ils sont.
pub(crate) fn rentrer(enclos: &Path, liste: &Path, connus: &[String]) -> (usize, usize) {
    let mut reg = lire(liste);
    let (mut faits, mut rates) = (0, 0);
    reg.sorties.retain(|s| {
        if !s.bureau.exists() || !connus.contains(&s.enclos) {
            return false;
        }
        let dir = enclos.join(&s.enclos);
        let _ = std::fs::create_dir_all(&dir);
        let ok = deplacer_patiemment(&s.bureau, &libre(&dir, &s.nom));
        if ok {
            faits += 1;
        } else {
            rates += 1; // encore ouvert : on réessaiera au prochain lancement
        }
        !ok
    });
    if reg.sorties.is_empty() && !reg.corbeille {
        let _ = std::fs::remove_file(liste);
    } else {
        ecrire(liste, &reg);
    }
    (faits, rates)
}

/// Restauration d'une sauvegarde : tout passe par le bureau, `changer` remplace les enclos,
/// puis chaque fichier est promis à l'enclos où il était (`reprendre` l'y mettra).
pub fn redistribuer(app: &Path, bureau: &Path, contenu: &BTreeMap<String, Vec<String>>, memes: &[String], changer: impl FnOnce()) -> (usize, usize) {
    let _v = Verrou::prendre();
    let liste = app.join("sorties.json");
    let (_, rates) = sortir(&app.join("Enclos"), bureau, &liste);
    changer();
    (attribuer(bureau, &liste, contenu, memes), rates)
}

/// Choisit l'enclos de chaque fichier du bureau. `contenu` : les noms que chaque enclos avait ;
/// `memes` : les enclos qui n'ont pas changé, où les fichiers arrivés depuis peuvent rester.
fn attribuer(bureau: &Path, liste: &Path, contenu: &BTreeMap<String, Vec<String>>, memes: &[String]) -> usize {
    let pareil = |a: &str, b: &str| a.to_lowercase() == b.to_lowercase();
    let mut reg = lire(liste);
    let mut sortis = std::mem::take(&mut reg.sorties);
    let mut voulus: Vec<(&String, &String)> = contenu.iter().flat_map(|(e, noms)| noms.iter().map(move |n| (e, n))).collect();
    // D'abord ceux qui étaient déjà au bon endroit, puis ceux qui ont changé d'enclos.
    for meme_enclos in [true, false] {
        voulus.retain(|(e, n)| {
            let i = sortis.iter().position(|s| (!meme_enclos || s.enclos == **e) && pareil(&s.nom, n));
            i.map(|i| reg.sorties.push(Sortie { enclos: e.to_string(), ..sortis.swap_remove(i) })).is_none()
        });
    }
    // Puis ceux qui sont simplement sur le bureau (autre PC, réinstallation).
    let connus = |p: &PathBuf| sortis.iter().chain(&reg.sorties).any(|s| s.bureau == *p);
    let mut autres: Vec<PathBuf> = stash::list_dir(bureau).into_iter().filter(|p| !connus(p)).collect();
    let nom = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    for (e, n) in voulus {
        if let Some(i) = autres.iter().position(|p| pareil(&nom(p), n)) {
            let p = autres.swap_remove(i);
            reg.sorties.push(Sortie { enclos: e.clone(), nom: nom(&p), bureau: p });
        }
    }
    reg.sorties.extend(sortis.into_iter().filter(|s| memes.contains(&s.enclos)));
    ecrire(liste, &reg);
    reg.sorties.len()
}

fn liste() -> PathBuf {
    stash::app_dir().join("sorties.json")
}

fn dossier_enclos() -> PathBuf {
    stash::app_dir().join("Enclos")
}

fn prevenir_bureau() {
    let w: Vec<u16> = stash::desktop_dir().as_os_str().to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect();
    unsafe { SHChangeNotify(SHCNE_UPDATEDIR, SHCNF_PATHW, Some(w.as_ptr() as *const _), None) };
}

/// Un seul programme à la fois touche au bureau (le gardien, ou un Ferrisdesk qui démarre).
struct Verrou(HANDLE);
impl Verrou {
    fn prendre() -> Option<Self> {
        unsafe {
            let h = CreateMutexW(None, false, w!("Local\\Ferrisdesk.Bureau")).ok()?;
            WaitForSingleObject(h, 30_000);
            Some(Self(h))
        }
    }
}
impl Drop for Verrou {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseMutex(self.0);
            let _ = CloseHandle(self.0);
        }
    }
}

/// Fermeture : tout revient sur le bureau. Peut être appelé deux fois sans danger.
pub fn tout_remettre() {
    let _v = Verrou::prendre();
    remettre();
}

fn remettre() {
    enclos::show_desktop_icons(true);
    let (n, rates) = sortir(&dossier_enclos(), &stash::desktop_dir(), &liste());
    if n + rates > 0 {
        journal::log(&format!("Enclos : {n} élément(s) remis sur le bureau, {rates} échec(s)"));
        prevenir_bureau();
    }
    if config::get().corbeille_cachee && corbeille::icone_bureau_cachee() {
        let mut r = lire(&liste());
        r.corbeille = true;
        if ecrire(&liste(), &r) {
            corbeille::cacher_icone_bureau(false);
        }
    }
    if config::get().barre_etat_origine != 0 {
        dock::set_taskbar_hidden(false);
    }
    demarrer::rendre();
}

/// Démarrage : les enclos reprennent leurs fichiers (avant d'ouvrir leurs fenêtres).
pub fn reprendre() {
    let _v = Verrou::prendre();
    if !liste().exists() {
        return;
    }
    let mut r = lire(&liste());
    if std::mem::take(&mut r.corbeille) {
        corbeille::cacher_icone_bureau(true);
        ecrire(&liste(), &r);
    }
    let (n, rates) = rentrer(&dossier_enclos(), &liste(), &enclos::groupes());
    journal::log(&format!("Enclos : {n} élément(s) repris du bureau, {rates} échec(s)"));
    prevenir_bureau();
}

/// Fin de session Windows. Si Ferrisdesk se relance tout seul à la prochaine, inutile de
/// tout sortir pour tout rentrer ; sinon, le bureau doit être complet au prochain démarrage.
pub fn fin_de_session() {
    if !stash::autostart_actif() {
        tout_remettre();
    }
}

// ---------------------------------------------------------------------------
// Le gardien

fn lancer_gardien(etape: &str, pid: u32) {
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    let Ok(exe) = std::env::current_exe() else { return };
    if let Err(e) = std::process::Command::new(exe).arg(etape).arg(pid.to_string()).creation_flags(DETACHED_PROCESS).spawn() {
        journal::log(&format!("Gardien non lancé : {e}"));
    }
}

/// Lance le gardien de ce programme. Il passe par un intermédiaire qui s'arrête aussitôt :
/// sans lien de parenté, « Fin de tâche » sur Ferrisdesk n'emporte pas aussi son gardien.
pub fn lancer() {
    lancer_gardien("--lancer-gardien", std::process::id());
}

/// Déjà relancé par l'Explorateur : ne pas recommencer.
const DETACHE: &str = "--detache";

/// Un programme lancé depuis un autre peut être enfermé avec lui dans un « job » : Windows
/// ferme alors les deux ensemble, gardien compris (par exemple quand une appli du Store se
/// met à jour). Dans ce cas, Ferrisdesk se fait relancer par l'Explorateur, hors de ce job.
/// Vrai si un autre Ferrisdesk prend la suite. (COM n'a pas besoin d'être initialisé avant.)
pub fn se_detacher(args: &[String]) -> bool {
    // En administrateur, l'Explorateur nous relancerait sans ces droits ; et, venu du Store,
    // hors de son paquet.
    if crate::magasin::oui() || args.iter().any(|a| a == DETACHE) || !dans_un_job() || parent_explorateur() || instance_ouverte() || administrateur() {
        return false;
    }
    let Ok(exe) = std::env::current_exe() else { return false };
    let suite: String = args.iter().skip(1).map(|a| format!("{a} ")).collect::<String>() + DETACHE;
    let r = unsafe {
        let com = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED).is_ok();
        let r = bureau::lancer_par_explorateur(&exe, &suite);
        if com {
            windows::Win32::System::Com::CoUninitialize();
        }
        r
    };
    match r {
        Ok(()) => journal::log("Lancé par un programme qui pourrait nous fermer avec lui : relance par l'Explorateur"),
        Err(ref e) => journal::log(&format!("Toujours lié au programme qui nous a lancés ({e})")),
    }
    r.is_ok()
}

fn dans_un_job() -> bool {
    let mut r = windows::Win32::Foundation::BOOL(0);
    unsafe { IsProcessInJob(GetCurrentProcess(), HANDLE::default(), &mut r).is_ok() && r.as_bool() }
}

/// Lancé par l'Explorateur (double-clic, démarrage de Windows) : son job ne nous ferme pas.
fn parent_explorateur() -> bool {
    use windows::Win32::System::Diagnostics::ToolHelp::*;
    unsafe {
        let Ok(h) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return false };
        let mut tous = Vec::new();
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut ok = Process32FirstW(h, &mut e).is_ok();
        while ok {
            let n = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
            tous.push((e.th32ProcessID, e.th32ParentProcessID, String::from_utf16_lossy(&e.szExeFile[..n])));
            ok = Process32NextW(h, &mut e).is_ok();
        }
        let _ = CloseHandle(h);
        let moi = std::process::id();
        let parent = tous.iter().find(|p| p.0 == moi).map(|p| p.1);
        tous.iter().any(|p| Some(p.0) == parent && p.2.eq_ignore_ascii_case("explorer.exe"))
    }
}

fn administrateur() -> bool {
    unsafe { windows::Win32::UI::Shell::IsUserAnAdmin().as_bool() }
}

/// Fin du programme, une fois tout rendu. Direct : la sortie habituelle passe par les pilotes de
/// la carte graphique, qui peuvent la bloquer pour toujours (aperçus des bureaux), et par des
/// fenêtres dont les données n'existent déjà plus.
pub fn quitter(code: i32) -> ! {
    unsafe {
        let _ = windows::Win32::System::Threading::TerminateProcess(GetCurrentProcess(), code as u32);
    }
    std::process::exit(code)
}

pub fn instance_ouverte() -> bool {
    unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, INSTANCE).map(|h| CloseHandle(h)).is_ok() }
}

/// Un autre Ferrisdesk a-t-il pris la suite ? Le verrou ne suffit pas : un ancien, resté bloqué
/// en quittant, le garde ouvert sans rien ranger. Un vrai montre sa fenêtre, mais il peut
/// d'abord attendre 8 s que l'ancien réponde (voir `main`).
fn suite_prise() -> bool {
    let debut = Instant::now();
    while instance_ouverte() && debut.elapsed() < Duration::from_secs(15) {
        if fenetre_ouverte() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

fn fenetre_ouverte() -> bool {
    unsafe { FindWindowW(w!("FerrisdeskWindow"), PCWSTR::null()).is_ok() }
}

/// À appeler tout au début de `main` : vrai si ce processus était un gardien (et a fini).
pub fn role(args: &[String]) -> bool {
    let pid = args.get(2).and_then(|p| p.parse::<u32>().ok());
    match (args.get(1).map(String::as_str), pid) {
        (Some("--lancer-gardien"), Some(pid)) => lancer_gardien("--gardien", pid),
        (Some("--gardien"), Some(pid)) => garder(pid),
        _ => return false,
    }
    true
}

fn garder(pid: u32) {
    unsafe {
        let mut code = 0u32;
        // (S'il n'existe déjà plus, il a planté dès le départ : on range quand même.)
        if let Ok(h) = OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            WaitForSingleObject(h, INFINITE);
            let _ = GetExitCodeProcess(h, &mut code);
            let _ = CloseHandle(h);
        }
        // Windows s'éteint : `fin_de_session` a déjà décidé.
        if GetSystemMetrics(SM_SHUTTINGDOWN) != 0 {
            return;
        }
        // Mise à jour : le nouveau Ferrisdesk arrive et prend la suite.
        let debut = Instant::now();
        while code == CODE_RELANCE as u32 && !instance_ouverte() && debut.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = windows::Win32::System::Ole::OleInitialize(None);
        // Relancé entre-temps : c'est lui qui s'occupe du bureau.
        if suite_prise() {
            return;
        }
        let _v = Verrou::prendre();
        if fenetre_ouverte() {
            return;
        }
        if code != 0 {
            journal::log(&format!("Gardien : Ferrisdesk [{pid}] s'est arrêté sans prévenir (code {code:#x}), Windows est remis comme avant"));
        }
        remettre();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn essai(nom: &str) -> (PathBuf, PathBuf, PathBuf) {
        let d = std::env::temp_dir().join(format!("ferrisdesk-gardien-{nom}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let (e, b) = (d.join("Enclos"), d.join("Bureau"));
        fs::create_dir_all(e.join("1")).unwrap();
        fs::create_dir_all(e.join("2").join("Dossier")).unwrap();
        fs::create_dir_all(&b).unwrap();
        fs::write(e.join("1/a.txt"), "a1").unwrap();
        fs::write(e.join("2/a.txt"), "a2").unwrap();
        fs::write(e.join("2/Dossier/x"), "x").unwrap();
        fs::write(b.join("a.txt"), "bureau").unwrap();
        (e, b, d.join("sorties.json"))
    }
    fn lu(p: PathBuf) -> String {
        fs::read_to_string(p).unwrap()
    }

    #[test]
    fn aller_retour_sans_rien_ecraser() {
        let (e, b, l) = essai("aller");
        assert_eq!(sortir(&e, &b, &l), (3, 0));
        assert_eq!(lu(b.join("a.txt")), "bureau"); // le fichier déjà là n'a pas bougé
        assert!(b.join("a (2).txt").exists() && b.join("a (3).txt").exists() && b.join("Dossier/x").exists());
        assert_eq!(sortir(&e, &b, &l), (0, 0)); // deuxième passage (le gardien) : rien à faire
        assert_eq!(rentrer(&e, &l, &["1".into(), "2".into()]), (3, 0));
        assert_eq!((lu(e.join("1/a.txt")), lu(e.join("2/a.txt")), lu(e.join("2/Dossier/x"))), ("a1".into(), "a2".into(), "x".into()));
        assert_eq!(fs::read_dir(&b).unwrap().count(), 1);
        assert!(!l.exists());
    }

    #[test]
    fn respecte_ce_que_l_utilisateur_a_fait_entre_temps() {
        let (e, b, l) = essai("entre");
        sortir(&e, &b, &l);
        fs::remove_dir_all(b.join("Dossier")).unwrap();
        // L'enclos 2 n'existe plus : son fichier reste sur le bureau.
        assert_eq!(rentrer(&e, &l, &["1".into()]), (1, 0));
        assert_eq!(lu(e.join("1/a.txt")), "a1");
        assert_eq!(fs::read_dir(&b).unwrap().count(), 2);
    }

    #[test]
    fn fichier_occupe_un_instant() {
        use std::os::windows::fs::OpenOptionsExt;
        let (e, b, l) = essai("occupe");
        sortir(&e, &b, &l);
        let tenu = fs::OpenOptions::new().read(true).share_mode(1).open(b.join("Dossier/x")).unwrap();
        let tenu2 = fs::OpenOptions::new().read(true).share_mode(1).open(b.join("a (2).txt")).unwrap();
        let fil = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(400));
            drop((tenu, tenu2));
        });
        assert_eq!(rentrer(&e, &l, &["1".into(), "2".into()]), (3, 0));
        fil.join().unwrap();
    }

    #[test]
    fn arret_en_plein_milieu() {
        let (e, b, l) = essai("milieu");
        // Noté mais pas encore déplacé : le fichier de l'enclos ne doit pas bouger.
        ecrire(&l, &Registre { sorties: vec![Sortie { enclos: "1".into(), nom: "a.txt".into(), bureau: b.join("a (2).txt") }], corbeille: false });
        assert_eq!(rentrer(&e, &l, &["1".into()]), (0, 0));
        assert_eq!(lu(e.join("1/a.txt")), "a1");
    }
}
