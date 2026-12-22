//! Mises à jour des applis installées (winget) et de Windows, pour l'onglet de l'îlot.
//!
//! La recherche se fait à l'ouverture de l'onglet, ou régulièrement si les mises à jour sont
//! épinglées dans l'îlot. Les applis se mettent à jour une par une dans un terminal visible
//! (`terminal`, un deuxième `ferrisdesk.exe`) : celle qui échoue, ou qu'on passe, n'empêche
//! pas les suivantes. Windows Update, lui, reste dans les Paramètres.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::process::{ChildStdin, ChildStdout, Command, Stdio};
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
use crate::{config, journal};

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
    /// Applis à mettre à jour, sans celles que l'utilisateur a masquées.
    pub fn visibles(&self) -> Vec<Appli> {
        let masquees = config::get().maj_masquees.clone();
        self.applis.iter().filter(|a| !masquees.contains(&a.id)).cloned().collect()
    }

    /// Applis que « Tout mettre à jour » prendrait : ni masquées, ni déjà en file, ni en échec
    /// (celles-là se réessaient une par une).
    pub fn a_faire(&self) -> usize {
        self.visibles().iter().filter(|a| !self.statuts.contains_key(&a.id)).count()
    }

    /// Nombre affiché dans l'îlot : applis et mises à jour de Windows.
    pub fn compte(&self) -> usize {
        self.visibles().len() + self.windows.as_ref().map_or(0, |w| w.len()).max(self.redemarrage as usize)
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

/// Recherche régulière, pour l'icône épinglée dans l'îlot : pas pendant le démarrage du PC.
pub fn veiller() {
    static DEBUT: OnceLock<Instant> = OnceLock::new();
    if DEBUT.get_or_init(Instant::now).elapsed() > Duration::from_secs(120) {
        chercher(false);
    }
}

fn id_de(cle: u32) -> Option<String> {
    etat().applis.into_iter().find(|a| a.cle() == cle).map(|a| a.id)
}

/// Ne plus proposer cette appli (ni la compter, ni la mettre à jour avec les autres).
pub fn masquer(cle: u32) {
    if let Some(id) = id_de(cle) {
        config::update(|c| {
            if !c.maj_masquees.contains(&id) {
                c.maj_masquees.push(id.clone());
            }
        });
        changer(|e| {
            if e.statuts.get(&id) != Some(&Statut::EnCours) {
                e.statuts.remove(&id); // retirée de la file aussi
            }
        });
    }
}

/// Les applis masquées : (repère, nom).
pub fn masquees() -> Vec<(u32, String)> {
    let e = etat();
    let nom = |id: &String| e.applis.iter().find(|a| a.id == *id).map(|a| a.nom.clone()).unwrap_or_else(|| id.clone());
    config::get().maj_masquees.iter().map(|id| (Appli { id: id.clone(), ..Default::default() }.cle(), nom(id))).collect()
}

pub fn remettre(cle: u32) {
    config::update(|c| c.maj_masquees.retain(|id| Appli { id: id.clone(), ..Default::default() }.cle() != cle));
    changer(|_| ());
}

/// Abandonne l'appli en cours d'installation et passe à la suivante.
pub fn passer() {
    if let Ok(mut s) = ordres().lock() {
        if let Some(s) = s.as_mut() {
            let _ = s.write_all(b"passer\n");
        }
    }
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
    let masquees = config::get().maj_masquees.clone();
    let choisies = changer(|e| {
        let v: Vec<Appli> = e.applis.iter().filter(|a| match cle {
            Some(c) => a.cle() == c && !matches!(e.statuts.get(&a.id), Some(Statut::EnFile | Statut::EnCours)),
            None => !e.statuts.contains_key(&a.id) && !masquees.contains(&a.id),
        }).cloned().collect();
        for a in &v {
            e.statuts.insert(a.id.clone(), Statut::EnFile);
        }
        v
    });
    for a in choisies.into_iter().flatten() {
        let _ = canal().send(Cmd::Installer(a));
    }
}

fn relever() {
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

fn travailler(rx: Receiver<Cmd>) {
    let mut suivante = None;
    while let Some(c) = suivante.take().or_else(|| rx.recv().ok()) {
        match c {
            Cmd::Chercher => relever(),
            Cmd::Installer(a) => suivante = installer_file(a, &rx),
        }
    }
}

/// Met à jour cette appli et toutes celles qui attendent, dans un seul terminal. Renvoie
/// la première commande d'une autre sorte.
fn installer_file(premiere: Appli, rx: &Receiver<Cmd>) -> Option<Cmd> {
    let mut reussies: Vec<Appli> = Vec::new();
    let mut reste = None;
    let mut terminal: Option<BufReader<ChildStdout>> = None;
    let mut prochaine = Some(premiere);
    while let Some(a) = prochaine.take() {
        // Masquée ou annulée pendant qu'elle attendait ?
        let voulue = changer(|e| {
            let v = e.statuts.get(&a.id) == Some(&Statut::EnFile);
            if v {
                e.statuts.insert(a.id.clone(), Statut::EnCours);
            }
            v
        }) == Some(true);
        if voulue {
            if terminal.is_none() {
                terminal = ouvrir_terminal();
            }
            let r = match terminal.as_mut().map(|t| demander(t, &a)) {
                Some(Some(r)) => r,
                Some(None) => {
                    // Fenêtre fermée : on arrête tout.
                    journal::log("winget : terminal fermé, mises à jour arrêtées");
                    changer(|e| {
                        e.statuts.insert(a.id.clone(), Statut::Echec(tr("Terminal fermé", "Terminal closed").into()));
                        e.statuts.retain(|_, s| *s != Statut::EnFile);
                    });
                    terminal = None;
                    Err(String::new())
                }
                None => Err(tr("Impossible d'ouvrir le terminal", "Could not open the terminal").into()),
            };
            journal::log(&format!("winget : {} {} -> {} : {}", a.id, a.version, a.disponible, r.as_ref().err().map(String::as_str).unwrap_or("ok")));
            match r {
                Ok(()) => {
                    changer(|e| {
                        e.applis.retain(|x| x.id != a.id);
                        e.statuts.remove(&a.id);
                    });
                    reussies.push(a);
                }
                Err(m) if m.is_empty() => {}
                Err(m) => {
                    changer(|e| e.statuts.insert(a.id.clone(), Statut::Echec(m)));
                }
            }
        }
        match rx.try_recv() {
            Ok(Cmd::Installer(b)) => prochaine = Some(b),
            Ok(c) => reste = Some(c),
            Err(_) => {}
        }
        if reste.is_some() {
            break;
        }
    }
    // Plus rien à envoyer : le terminal écrit son bilan.
    if let Ok(mut o) = ordres().lock() {
        *o = None;
    }
    if !reussies.is_empty() {
        // Certaines applis reviennent aussitôt dans la liste, parce qu'elles n'annoncent pas
        // leur vraie version à Windows : on le dit, au lieu de les réinstaller sans fin.
        changer(|e| e.cherche_applis = true);
        relever();
        changer(|e| {
            for a in reussies.iter().filter(|a| e.applis.iter().any(|x| x.id == a.id && x.disponible == a.disponible)) {
                let m = tr("Installée, mais winget la propose encore : tu peux la masquer", "Installed, but winget still offers it: you can hide it");
                e.statuts.insert(a.id.clone(), Statut::Echec(m.into()));
            }
        });
    }
    reste
}

// ---------------------------------------------------------------------------
// Le terminal. Ferrisdesk lui donne une appli à la fois (« identifiant<tab>nom ») et reçoit
// le code de fin de winget ; « passer » abandonne celle en cours.

pub const OPTION_TERMINAL: &str = "--maj-terminal";
const PASSEE: &str = "passee";

fn ordres() -> &'static Mutex<Option<ChildStdin>> {
    static O: OnceLock<Mutex<Option<ChildStdin>>> = OnceLock::new();
    O.get_or_init(Default::default)
}

fn ouvrir_terminal() -> Option<BufReader<ChildStdout>> {
    // (Dans les tests, l'exécutable en cours n'est pas Ferrisdesk.)
    let exe = std::env::var_os("FERRISDESK_EXE").map(Into::into).or_else(|| std::env::current_exe().ok())?;
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(windows::Win32::UI::WindowsAndMessaging::ASFW_ANY);
    }
    let mut p = Command::new(exe).arg(OPTION_TERMINAL).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().ok()?;
    *ordres().lock().ok()? = p.stdin.take();
    p.stdout.take().map(BufReader::new)
}

/// Fait mettre à jour une appli. None : le terminal n'est plus là.
fn demander(t: &mut BufReader<ChildStdout>, a: &Appli) -> Option<Result<(), String>> {
    ordres().lock().ok()?.as_mut()?.write_all(format!("{}\t{}\n", a.id, a.nom.replace(['\t', '\n'], " ")).as_bytes()).ok()?;
    let mut r = String::new();
    if t.read_line(&mut r).ok()? == 0 {
        return None;
    }
    Some(match r.trim() {
        "0" => Ok(()),
        PASSEE => Err(tr("Passée", "Skipped").into()),
        code => Err(expliquer(code.parse().unwrap_or(u32::MAX))),
    })
}

/// La phrase de winget pour ce code d'erreur, dans la langue de Windows.
fn expliquer(code: u32) -> String {
    let hexa = format!("{code:#x}");
    let phrase = winget(&["error", &hexa]).ok().filter(|r| r.0 == 0).and_then(|r| derniere_ligne(&r.1)).filter(|l| !l.contains("APPINSTALLER"));
    phrase.unwrap_or_else(|| format!("{} {hexa}", tr("Erreur", "Error")))
}

fn arguments(id: &str) -> Vec<&str> {
    let mut args = vec!["upgrade", "--source", "winget", "--silent", "--accept-package-agreements", "--accept-source-agreements", "--disable-interactivity", "--id"];
    // Un identifiant trop long est coupé par « … » dans la liste : on cherche alors son début.
    let debut = id.trim_end_matches('…');
    args.push(debut);
    if debut.len() == id.len() {
        args.push("--exact");
    }
    args
}

unsafe extern "system" fn touche_arret(quoi: u32) -> windows::Win32::Foundation::BOOL {
    use windows::Win32::System::Console::{CTRL_BREAK_EVENT, CTRL_C_EVENT};
    // Ctrl+C arrête winget, pas la file.
    (quoi == CTRL_C_EVENT || quoi == CTRL_BREAK_EVENT).into()
}

/// Rôle « terminal » de ce programme : ouvre une console et y lance winget, appli par appli.
pub fn terminal() {
    use windows::Win32::System::Console::*;
    unsafe {
        let _ = AllocConsole();
        let _ = SetConsoleOutputCP(65001);
        let _ = SetConsoleTitleW(windows::core::PCWSTR(tr("Mises à jour des applis", "App updates").encode_utf16().chain([0]).collect::<Vec<u16>>().as_ptr()));
        let _ = SetConsoleCtrlHandler(Some(touche_arret), true);
    }
    let console = |n: &str| std::fs::OpenOptions::new().read(true).write(true).open(n);
    let (Ok(mut ecran), Ok(clavier)) = (console("CONOUT$"), console("CONIN$")) else { return };
    unsafe {
        use std::os::windows::io::AsRawHandle;
        let h = windows::Win32::Foundation::HANDLE(ecran.as_raw_handle());
        let mut m = CONSOLE_MODE::default();
        let _ = GetConsoleMode(h, &mut m);
        let _ = SetConsoleMode(h, m | ENABLE_VIRTUAL_TERMINAL_PROCESSING);
    }
    let (tx, rx) = channel::<String>();
    std::thread::spawn(move || {
        for l in std::io::stdin().lock().lines().map_while(Result::ok) {
            if tx.send(l).is_err() {
                break;
            }
        }
    });
    let _ = writeln!(ecran, "\x1b[1mFerrisdesk\x1b[0m : {}\r", tr("mises à jour des applis (winget)", "app updates (winget)"));
    let _ = writeln!(ecran, "\x1b[90m{}\x1b[0m\r", tr("Ctrl+C : passer à la suivante. Fermer la fenêtre : tout arrêter.", "Ctrl+C: skip to the next one. Close the window: stop everything."));
    let programme = std::env::var("FERRISDESK_WINGET").unwrap_or_else(|_| "winget.exe".into());
    let alias = std::env::var("LOCALAPPDATA").map(|d| format!("{d}\\Microsoft\\WindowsApps\\winget.exe")).unwrap_or_default();
    let mut bilan: Vec<(String, bool)> = Vec::new();
    while let Ok(l) = rx.recv() {
        let Some((id, nom)) = l.split_once('\t') else { continue }; // un « passer » en retard
        let _ = writeln!(ecran, "\r\n\x1b[1;36m[{}] {nom}\x1b[0m\r", bilan.len() + 1);
        let lancer = |p: &str| {
            let (Ok(e), Ok(s), Ok(x)) = (clavier.try_clone(), ecran.try_clone(), ecran.try_clone()) else { return Err(std::io::ErrorKind::Other.into()) };
            Command::new(p).args(arguments(id)).stdin(e).stdout(s).stderr(x).spawn()
        };
        let mut passee: Option<Instant> = None;
        let code = match lancer(&programme).or_else(|_| lancer(&alias)) {
            Ok(mut p) => loop {
                if let Ok(Some(s)) = p.try_wait() {
                    break s.code().unwrap_or(-1) as u32;
                }
                if passee.is_none() && rx.try_recv().is_ok_and(|l| l == "passer") {
                    passee = Some(Instant::now());
                    unsafe {
                        let _ = GenerateConsoleCtrlEvent(CTRL_C_EVENT, 0);
                    }
                }
                // Il n'a pas voulu s'arrêter.
                if passee.is_some_and(|t| t.elapsed() > Duration::from_secs(4)) {
                    let _ = p.kill();
                }
                std::thread::sleep(Duration::from_millis(100));
            },
            Err(e) => e.raw_os_error().unwrap_or(-1) as u32,
        };
        let ok = code == 0 && passee.is_none();
        let (couleur, mot) = match (ok, passee.is_some()) {
            (true, _) => (32, tr("Terminé", "Done").to_string()),
            (_, true) => (33, tr("Passée", "Skipped").to_string()),
            _ => (31, format!("{} ({code:#x})", tr("Échec, on continue", "Failed, moving on"))),
        };
        let _ = writeln!(ecran, "\x1b[{couleur}m{mot}\x1b[0m\r");
        bilan.push((nom.to_string(), ok));
        let reponse = if passee.is_some() { PASSEE.to_string() } else { code.to_string() };
        let mut sortie = std::io::stdout();
        let _ = writeln!(sortie, "{reponse}").and_then(|_| sortie.flush());
    }
    let rates: Vec<&str> = bilan.iter().filter(|b| !b.1).map(|b| b.0.as_str()).collect();
    let _ = writeln!(ecran, "\r\n\x1b[1m{} : {} / {}\x1b[0m\r", tr("Réussies", "Succeeded"), bilan.len() - rates.len(), bilan.len());
    if rates.is_empty() {
        let _ = writeln!(ecran, "{}\r", tr("Cette fenêtre se ferme dans 6 secondes.", "This window closes in 6 seconds."));
        std::thread::sleep(Duration::from_secs(6));
    } else {
        let _ = writeln!(ecran, "{} {}\r\n{}\r", tr("Pas mises à jour :", "Not updated:"), rates.join(", "), tr("Appuie sur Entrée pour fermer.", "Press Enter to close."));
        let _ = BufReader::new(clavier).read_line(&mut String::new());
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

    /// Parcours complet avec un faux winget (rien n'est installé), dans le vrai terminal, qui
    /// s'affiche quelques secondes. FERRISDESK_EXE = le ferrisdesk.exe compilé ; LOCALAPPDATA =
    /// dossier d'essai. `cargo test --release faux_winget -- --ignored`
    #[test]
    #[ignore]
    fn faux_winget() {
        assert!(std::env::var("LOCALAPPDATA").unwrap().contains("ferrisdesk-essai"));
        config::update(|c| *c = config::Config::default());
        let d = std::env::temp_dir().join(format!("ferrisdesk-winget-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let tableau = TABLEAU.replace("3 mises", "Lent Demais                   Lent.Demais                     1.0            2.0            winget\r\nTetu Revient                  Tetu.Revient                    1.0            2.0            winget\r\n5 mises");
        std::fs::write(d.join("liste.txt"), &tableau).unwrap();
        // « Mega » échoue, « Lent » ne finit jamais, les autres réussissent. Les appels sont notés.
        let bat = "@echo off\r\necho %*>>\"%~dp0appels.txt\"\r\nif \"%1\"==\"error\" (echo %2 : APPINSTALLER_CLI_ERROR& echo Le programme d'installation a refuse& exit /b 0)\r\necho %*| findstr /c:\"--id\" >nul || (type \"%~dp0liste.txt\" & exit /b 0)\r\necho %*| findstr /c:\"MegaPack\" >nul && exit /b 5\r\necho %*| findstr /c:\"Lent\" >nul && (ping -n 60 127.0.0.1 >nul& exit /b 1)\r\nexit /b 0\r\n";
        std::fs::write(d.join("winget.cmd"), bat).unwrap();
        std::env::set_var("FERRISDESK_WINGET", d.join("winget.cmd"));
        chercher(true);
        let e = attendre(|e| !e.cherche_applis && !e.applis.is_empty());
        assert_eq!((e.applis.len(), e.a_faire()), (5, 5));
        // Masquée : ni comptée, ni mise à jour avec les autres.
        masquer(e.applis[2].cle());
        assert_eq!((etat().visibles().len(), etat().a_faire(), masquees().len()), (4, 4, 1));
        // Après la mise à jour, la liste ne propose plus Orbit ; Tetu revient, comme Epic.
        let apres: String = tableau.lines().filter(|l| !l.contains("Orbit")).map(|l| format!("{l}\r\n")).collect();
        std::fs::write(d.join("liste.txt"), apres).unwrap();
        installer(None);
        installer(None); // déjà en file : pas de doublon
        attendre(|e| e.statuts.get("Lent.Demais") == Some(&Statut::EnCours));
        assert_eq!(etat().statuts["CodecMaker.MegaPack"], Statut::Echec("Le programme d'installation a refuse".into()));
        assert_eq!(etat().statuts["Tetu.Revient"], Statut::EnFile);
        passer();
        let e = attendre(|e| !e.cherche_applis && matches!(e.statuts.get("Tetu.Revient"), Some(Statut::Echec(_))));
        assert_eq!(e.statuts["Lent.Demais"], Statut::Echec(tr("Passée", "Skipped").into()));
        assert!(!e.applis.iter().any(|a| a.id == "Orbit.Studio.EXE"));
        // Tout ce qui reste est en échec : « Tout mettre à jour » ne les relance pas.
        assert_eq!(e.a_faire(), 0);
        let appels = std::fs::read_to_string(d.join("appels.txt")).unwrap();
        let maj: Vec<&str> = appels.lines().filter(|l| l.contains("--id")).collect();
        assert_eq!(maj.len(), 4, "{appels}");
        assert!(maj.iter().all(|l| l.contains("--exact") && l.contains("--silent") && !l.contains("Kana")));
        // Une seule, à la demande.
        let c = e.applis.iter().find(|a| a.id == "Tetu.Revient").unwrap().cle();
        installer(Some(c));
        attendre(|e| e.cherche_applis);
        attendre(|e| !e.cherche_applis);
        remettre(masquees()[0].0);
        assert_eq!(etat().visibles().len(), 4);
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
