//! La recherche de la vue des applis, au-delà du menu Démarrer : fichiers, dossiers, et
//! programmes qui n'ont pas de raccourci dans le menu.
//!
//! Deux sources, lues hors du fil de l'interface :
//! - l'index de Windows, immédiat, qui connaît surtout le dossier de l'utilisateur ;
//! - un catalogue des noms que l'index ignore (raccourcis des enclos, Program Files, autres
//!   disques, lecteurs réseau). Il est fait à la première recherche, en mémoire seulement, et oublié peu après
//!   la fermeture de la vue.
//!
//! Seuls les noms sont lus, jamais le contenu des fichiers, et rien ne quitte le PC.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::c_void;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use windows::core::{w, Interface, BSTR, GUID, PCWSTR, VARIANT};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::*;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::applis::{self, simplifier};
use crate::i18n::tr;
use crate::render::Image;
use crate::{config, journal, stash};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Genre {
    Programme,
    Dossier,
    Fichier,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Trouve {
    pub chemin: String,
    /// Tel qu'on le montre (sans « .lnk »).
    pub nom: String,
    pub genre: Genre,
    /// Proximité avec la recherche (voir `applis::Critere`), 0 = la meilleure.
    rang: u8,
    /// Dernière modification, en minutes.
    date: u32,
}

/// Combien on en montre.
pub const PROGRAMMES: usize = 8;
pub const FICHIERS: usize = 40;
/// Combien de noms on retient au plus (une vingtaine de Mo).
const MAX_NOMS: usize = 500_000;
/// Et par lecteur réseau, pour laisser de la place aux disques du PC.
const MAX_RESEAU: usize = 150_000;

#[derive(Default)]
struct Etat {
    trouves: Arc<Vec<Trouve>>,
    en_cours: bool,
    icones: HashMap<String, Option<Arc<Image>>>,
    /// Les icônes communes aux fichiers d'un même genre.
    genres: HashMap<i32, Option<Arc<Image>>>,
}

fn etat() -> &'static Mutex<Etat> {
    static E: OnceLock<Mutex<Etat>> = OnceLock::new();
    E.get_or_init(Default::default)
}

/// Le numéro de la recherche en cours : une autre lettre tapée arrête la précédente.
static RECHERCHE: AtomicU32 = AtomicU32::new(0);
/// Change quand le catalogue est oublié : ses lectures en cours s'arrêtent.
static SESSION: AtomicU32 = AtomicU32::new(0);
/// Change à chaque recherche et à chaque fermeture de la vue.
static USAGE: AtomicU32 = AtomicU32::new(0);

/// Ce qui a été trouvé jusqu'ici, et si on cherche encore.
pub fn resultats() -> (Arc<Vec<Trouve>>, bool) {
    etat().lock().map(|e| (e.trouves.clone(), e.en_cours)).unwrap_or_default()
}

pub fn icone(chemin: &str) -> Option<Arc<Image>> {
    etat().lock().ok()?.icones.get(chemin).cloned().flatten()
}

/// Arrête la recherche en cours et oublie ses résultats.
pub fn arreter() {
    RECHERCHE.fetch_add(1, Ordering::Relaxed);
    if let Ok(mut e) = etat().lock() {
        *e = Etat::default();
    }
}

/// La vue se ferme. Les noms sont gardés un moment, si on la rouvre aussitôt ; une lecture
/// pas encore finie (un lecteur réseau lent) continue jusque-là.
pub fn oublier() {
    arreter();
    let n = USAGE.fetch_add(1, Ordering::Relaxed) + 1;
    if catalogue().lock().is_ok_and(|c| !c.fait) {
        return;
    }
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(120));
        if USAGE.load(Ordering::Relaxed) == n {
            vider();
        }
    });
}

fn vider() {
    if let Ok(mut c) = catalogue().lock() {
        SESSION.fetch_add(1, Ordering::Relaxed);
        *c = Catalogue::default();
    }
}

/// Cherche `texte`. `fenetre` reçoit `msg` à chaque nouveauté. `connues` : les applis du menu
/// Démarrer déjà montrées, qu'on ne répète pas.
pub fn chercher(texte: &str, connues: Vec<applis::Appli>, fenetre: HWND, msg: u32) {
    let n = RECHERCHE.fetch_add(1, Ordering::Relaxed) + 1;
    USAGE.fetch_add(1, Ordering::Relaxed);
    let Some(critere) = applis::Critere::nouveau(texte) else { return arreter() };
    if let Ok(mut e) = etat().lock() {
        // En attendant : ce qui répond encore, parmi les résultats d'avant.
        let l = e.trouves.iter().filter_map(|t| Some(Trouve { rang: rang(&critere, &t.nom)?, ..t.clone() })).collect();
        e.trouves = Arc::new(trier(l));
        e.en_cours = true;
    }
    let (h, texte) = (fenetre.0 as isize, texte.trim().to_string());
    std::thread::spawn(move || {
        let actuelle = || RECHERCHE.load(Ordering::Relaxed) == n;
        std::thread::sleep(Duration::from_millis(140)); // le temps de finir le mot
        if !actuelle() {
            return;
        }
        let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok() };
        let prevenir = || unsafe {
            if h != 0 && actuelle() {
                let _ = PostMessageW(HWND(h as *mut c_void), msg, WPARAM(0), LPARAM(0));
            }
        };
        let noms: HashSet<String> = connues.iter().map(|a| a.cle.clone()).collect();
        let programmes: HashSet<String> = connues.iter().filter_map(|a| applis::programme(&a.id)).map(|p| p.to_lowercase()).collect();
        let nouveau = |t: &Trouve| {
            let raccourci = Path::new(&t.chemin).extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk"));
            !(raccourci && noms.contains(&simplifier(&t.nom)) || programmes.contains(&t.chemin.to_lowercase()))
        };
        // Publie, puis charge les icônes de ce qui se voit.
        let publier = |l: &[Trouve], fini: bool| {
            if let Ok(mut e) = etat().lock() {
                if !actuelle() {
                    return;
                }
                (e.trouves, e.en_cours) = (Arc::new(l.to_vec()), !fini);
            }
            prevenir();
            charger_icones(l, &actuelle, &prevenir);
        };
        // L'index répond parfois en une seconde : il a son fil, et on montre le reste sans l'attendre.
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || unsafe {
            let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
            let _ = tx.send(dans_l_index(&texte));
            if com {
                CoUninitialize();
            }
        });
        commencer_catalogue();
        if config::get().lanceur_reseau {
            lire_reseau();
        }
        let mut attente = Some(rx);
        let (mut l, mut vus, mut premiere): (Vec<Trouve>, usize, bool) = (Vec::new(), 0, true);
        while actuelle() {
            let avant = l.len();
            // (Un premier coup d'œil au catalogue, sans attendre l'index.)
            let patience = Duration::from_millis(if premiere { 30 } else { 250 });
            match attente.as_ref().map(|rx| rx.recv_timeout(patience)) {
                Some(Ok(index)) => {
                    attente = None;
                    match index {
                        Ok(i) => l.extend(i.iter().filter_map(|p| du_disque(p, &critere)).filter(&nouveau)),
                        Err(e) => {
                            journal::log(&format!("Recherche : index de Windows indisponible ({:#x}), lecture du dossier personnel", e.code().0));
                            lire_profil();
                        }
                    }
                }
                Some(Err(std::sync::mpsc::RecvTimeoutError::Disconnected)) => attente = None,
                Some(Err(_)) => {}
                None => std::thread::sleep(patience),
            }
            let (neufs, lu) = match catalogue().lock() {
                Ok(c) => {
                    let r = c.trouver(&critere, vus);
                    vus = c.entrees.len();
                    (r, c.en_cours == 0)
                }
                Err(_) => (Vec::new(), true),
            };
            let fini = lu && attente.is_none();
            l.extend(neufs.into_iter().filter(&nouveau));
            if premiere || fini || l.len() != avant {
                l = trier(l);
                publier(&l, fini);
            }
            premiere = false;
            if fini {
                break;
            }
        }
        if com {
            unsafe { CoUninitialize() };
        }
    });
}

/// Les meilleurs d'abord, sans doublon.
fn trier(mut l: Vec<Trouve>) -> Vec<Trouve> {
    // Un programme : le plus près de la racine. Un fichier : le plus récent.
    let cle = |t: &Trouve| (t.genre != Genre::Programme, t.rang, if t.genre == Genre::Programme { t.chemin.len() as u32 } else { u32::MAX - t.date });
    l.sort_by_key(cle);
    let mut vus = HashSet::new();
    l.retain(|t| vus.insert(t.chemin.to_lowercase()));
    let (mut p, mut f) = (0, 0);
    l.retain(|t| {
        let n = if t.genre == Genre::Programme { &mut p } else { &mut f };
        *n += 1;
        *n <= 200
    });
    l
}

/// Un nom de fichier qui répond à la recherche. (Pas par ses initiales : trop de hasards.)
fn rang(c: &applis::Critere, nom: &str) -> Option<u8> {
    c.rang(&simplifier(nom)).filter(|r| *r < 3)
}

fn extension(nom: &str) -> String {
    nom.rsplit_once('.').map(|x| x.1.to_lowercase()).unwrap_or_default()
}

fn genre(nom: &str, dossier: bool) -> Genre {
    match extension(nom).as_str() {
        _ if dossier => Genre::Dossier,
        "exe" | "msc" | "lnk" | "url" | "appref-ms" => Genre::Programme,
        _ => Genre::Fichier,
    }
}

fn nom_montre(nom: &str) -> &str {
    let l = nom.len().saturating_sub(4);
    match nom.get(l..) {
        Some(e) if e.eq_ignore_ascii_case(".lnk") || e.eq_ignore_ascii_case(".url") => &nom[..l],
        _ => nom,
    }
}

/// Des morceaux de programmes, que personne ne cherche.
fn rouage(nom: &str) -> bool {
    const PIECES: [&str; 20] = ["dll", "sys", "mui", "pdb", "obj", "o", "rlib", "rmeta", "lib", "d", "cat", "manifest", "pyc", "pyd", "tmp", "pak", "nls", "winmd", "ax", "timestamp"];
    let n = nom.to_lowercase();
    PIECES.contains(&extension(&n).as_str()) || n == "desktop.ini" || n == "thumbs.db" || (n.ends_with(".exe") && (n.starts_with("unins") || n.contains("uninstall")))
}

/// Des dossiers qui ne contiennent que ça.
fn dossier_ignore(nom: &str) -> bool {
    ["node_modules", "__pycache__", "$recycle.bin", "system volume information", "windowsapps", "windows.old", "incremental", "deps", "site-packages"].iter().any(|d| nom.eq_ignore_ascii_case(d)) || nom.starts_with('.')
}

fn minutes(date: u64) -> u32 {
    (date / 600_000_000) as u32
}

/// Un résultat de l'index, s'il existe encore et mérite d'être montré.
fn du_disque(chemin: &str, c: &applis::Critere) -> Option<Trouve> {
    let (parent, nom) = chemin.rsplit_once('\\')?;
    if rouage(nom) || parent.split('\\').any(|d| dossier_ignore(d) || d.eq_ignore_ascii_case("AppData") || d.eq_ignore_ascii_case("Start Menu")) {
        return None;
    }
    let montre = nom_montre(nom);
    let rang = rang(c, montre)?;
    let m = std::fs::symlink_metadata(chemin).ok()?;
    Some(Trouve { chemin: chemin.into(), nom: montre.into(), genre: genre(nom, m.is_dir()), rang, date: minutes(m.last_write_time()) })
}

/// Où se trouve un résultat, en clair.
pub fn emplacement(chemin: &str) -> String {
    let parent = chemin.rsplit_once('\\').map_or("", |x| x.0);
    let sous = |base: &str| parent.get(..base.len()).filter(|d| !base.is_empty() && d.eq_ignore_ascii_case(base)).map(|_| parent[base.len()..].trim_start_matches('\\').to_string());
    if sous(&stash::app_dir().join("Enclos").to_string_lossy()).is_some() {
        return tr("Bureau, dans un enclos", "Desktop, in a pen").into();
    }
    match sous(&std::env::var("USERPROFILE").unwrap_or_default()) {
        Some(t) if t.is_empty() => tr("Ton dossier personnel", "Your home folder").into(),
        Some(t) => t,
        None if parent.len() == 2 => format!("{parent}\\"),
        None => parent.into(),
    }
}

/// Les icônes des résultats qu'on montre.
fn charger_icones(l: &[Trouve], actuelle: &dyn Fn() -> bool, prevenir: &dyn Fn()) {
    let programmes = l.iter().filter(|t| t.genre == Genre::Programme).take(PROGRAMMES);
    let fichiers = l.iter().filter(|t| t.genre != Genre::Programme).take(FICHIERS);
    let mut neuves = 0;
    for t in programmes.chain(fichiers) {
        if !actuelle() {
            return;
        }
        if etat().lock().is_ok_and(|e| e.icones.contains_key(&t.chemin)) {
            continue;
        }
        let p = Path::new(&t.chemin);
        // Sur le réseau, l'icône du genre : lire le fichier peut bloquer si le serveur s'éteint.
        let commune = if stash::sur_le_reseau(p) {
            stash::index_commun(&extension(&t.nom), t.genre == Genre::Dossier)
        } else if t.genre == Genre::Fichier {
            stash::index_genre(&extension(&t.chemin))
        } else {
            None
        };
        let Some(i) = commune.or_else(|| stash::index_icone(p)) else { continue };
        let deja = etat().lock().ok().and_then(|e| e.genres.get(&i).cloned());
        let im = deja.unwrap_or_else(|| stash::icone_index(i).map(Arc::new));
        if let Ok(mut e) = etat().lock() {
            if !actuelle() {
                return;
            }
            e.genres.insert(i, im.clone());
            e.icones.insert(t.chemin.clone(), im);
        }
        neuves += 1;
        if neuves % 12 == 0 {
            prevenir();
        }
    }
    if neuves > 0 {
        prevenir();
    }
}

// ---------------------------------------------------------------------------
// L'index de Windows

/// La condition sur le nom. L'index distingue « e » de « é » : à la place des lettres qui
/// peuvent avoir un accent, n'importe laquelle. (`rang` refait le tri ensuite.)
fn condition(texte: &str) -> String {
    let mot = |m: &str| {
        let m: String = simplifier(m)
            .chars()
            .map(|c| match c {
                'a' | 'c' | 'e' | 'i' | 'n' | 'o' | 'u' | '\'' | '"' => "_".into(),
                '%' | '_' | '[' => format!("[{c}]"),
                c if c.is_control() => String::new(),
                c => c.to_string(),
            })
            .collect();
        format!("System.FileName LIKE '%{m}%'")
    };
    texte.split_whitespace().map(mot).collect::<Vec<_>>().join(" AND ")
}

unsafe fn appeler(d: &IDispatch, nom: PCWSTR, genre: DISPATCH_FLAGS, args: &[VARIANT]) -> windows::core::Result<VARIANT> {
    let mut id = 0;
    d.GetIDsOfNames(&GUID::zeroed(), &nom, 1, 0, &mut id)?;
    let mut a: Vec<VARIANT> = args.iter().rev().cloned().collect(); // (à l'envers, c'est la règle)
    let p = DISPPARAMS { rgvarg: a.as_mut_ptr(), cArgs: a.len() as u32, ..Default::default() };
    let mut r = VARIANT::default();
    d.Invoke(id, &GUID::zeroed(), 0, genre, &p, Some(&mut r), None, None)?;
    Ok(r)
}

/// L'objet rendu par un appel. (La conversion toute faite refuse VT_DISPATCH, or c'est ce
/// qu'ADO renvoie.)
unsafe fn objet(v: &VARIANT) -> windows::core::Result<IDispatch> {
    const VT_DISPATCH: u16 = 9;
    let brut = &v.as_raw().Anonymous.Anonymous;
    if brut.vt != VT_DISPATCH {
        return windows::core::IUnknown::try_from(v)?.cast();
    }
    let p = brut.Anonymous.pdispVal;
    IDispatch::from_raw_borrowed(&p).cloned().ok_or_else(|| windows::Win32::Foundation::E_POINTER.into())
}

/// Les chemins dont le nom répond, les plus récents d'abord.
unsafe fn dans_l_index(texte: &str) -> windows::core::Result<Vec<String>> {
    let sql = format!("SELECT TOP 1000 System.ItemUrl FROM SystemIndex WHERE scope='file:' AND {} ORDER BY System.DateModified DESC", condition(texte));
    let cx: IDispatch = CoCreateInstance(&CLSIDFromProgID(w!("ADODB.Connection"))?, None, CLSCTX_INPROC_SERVER)?;
    appeler(&cx, w!("Open"), DISPATCH_METHOD, &["Provider=Search.CollatorDSO;Extended Properties='Application=Windows';".into()])?;
    let r = objet(&appeler(&cx, w!("Execute"), DISPATCH_METHOD, &[sql.as_str().into()])?)?;
    let mut out = Vec::new();
    if !bool::try_from(&appeler(&r, w!("EOF"), DISPATCH_PROPERTYGET, &[])?)? {
        // 2 : en texte ; -1 : tout.
        let t = appeler(&r, w!("GetString"), DISPATCH_METHOD, &[2i32.into(), (-1i32).into(), "\t".into(), "\n".into(), "".into()])?;
        // « file:C:/dossier/fichier »
        out = BSTR::try_from(&t)?.to_string().lines().filter_map(|l| l.trim_end().strip_prefix("file:")).map(|l| l.replace('/', "\\")).collect();
    }
    let _ = appeler(&cx, w!("Close"), DISPATCH_METHOD, &[]);
    Ok(out)
}

// ---------------------------------------------------------------------------
// Le catalogue de ce que l'index ne connaît pas

#[derive(Default)]
struct Catalogue {
    dossiers: Vec<Box<str>>,
    /// Tous les noms, bout à bout.
    noms: String,
    /// Dossier, début du nom, date, et si c'est un dossier.
    entrees: Vec<(u32, u32, u32, bool)>,
    /// Combien de disques sont encore en lecture.
    en_cours: usize,
    fait: bool,
    /// Le dossier de l'utilisateur aussi.
    profil: bool,
    /// Les lecteurs réseau aussi.
    reseau: bool,
}

fn catalogue() -> &'static Mutex<Catalogue> {
    static C: OnceLock<Mutex<Catalogue>> = OnceLock::new();
    C.get_or_init(Default::default)
}

impl Catalogue {
    fn ajouter(&mut self, dossier: &str, l: &[(String, u32, bool)]) {
        if l.is_empty() {
            return;
        }
        self.dossiers.push(dossier.into());
        let d = self.dossiers.len() as u32 - 1;
        for (nom, date, est_dossier) in l {
            self.entrees.push((d, self.noms.len() as u32, *date, *est_dossier));
            self.noms.push_str(nom);
        }
    }

    /// Ce qui répond, à partir de cette entrée.
    fn trouver(&self, c: &applis::Critere, depuis: usize) -> Vec<Trouve> {
        let mut out = Vec::new();
        for i in depuis..self.entrees.len() {
            let (d, debut, date, est_dossier) = self.entrees[i];
            let fin = self.entrees.get(i + 1).map_or(self.noms.len(), |e| e.1 as usize);
            let nom = &self.noms[debut as usize..fin];
            let montre = nom_montre(nom);
            if let Some(rang) = rang(c, montre) {
                let chemin = format!("{}\\{nom}", self.dossiers[d as usize].trim_end_matches('\\'));
                out.push(Trouve { chemin, nom: montre.into(), genre: genre(nom, est_dossier), rang, date });
            }
        }
        out
    }
}

/// Un dossier à parcourir.
struct Racine {
    dossier: PathBuf,
    /// Seulement les programmes.
    programmes: bool,
    /// Combien d'étages en dessous.
    fond: u32,
    /// Sous-dossiers déjà couverts autrement.
    sauf: &'static [&'static str],
}

fn racines() -> Vec<Racine> {
    let var = |n: &str| std::env::var(n).ok().filter(|v| !v.is_empty()).map(PathBuf::from);
    let r = |dossier, programmes, fond| Racine { dossier, programmes, fond, sauf: &[] };
    // Les raccourcis rangés dans les enclos.
    let mut l = vec![r(stash::app_dir().join("Enclos"), false, 12)];
    for p in [var("ProgramFiles"), var("ProgramFiles(x86)"), var("LOCALAPPDATA").map(|p| p.join("Programs"))].into_iter().flatten() {
        l.push(r(p, true, 6));
    }
    // Les outils de Windows (regedit, services.msc…).
    let windows = var("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    l.push(r(windows.clone(), true, 0));
    l.push(r(windows.join("System32"), true, 0));
    // Les disques internes. (Pas ce qui est branché en USB.)
    let systeme = windows.to_string_lossy().chars().next().unwrap_or('C').to_ascii_uppercase();
    for d in lecteurs(FIXE) {
        let sauf: &[&str] = if d.starts_with(systeme) { &["Windows", "Users", "Program Files", "Program Files (x86)", "ProgramData"] } else { &[] };
        l.push(Racine { sauf, ..r(d.into(), false, 12) });
    }
    l
}

const FIXE: u32 = 3; // DRIVE_FIXED
const RESEAU: u32 = 4; // DRIVE_REMOTE

/// Les lecteurs de cette sorte (« D:\\ »…).
fn lecteurs(sorte: u32) -> Vec<String> {
    use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
    let lettres = unsafe { GetLogicalDrives() };
    let est = |d: &String| {
        let w: Vec<u16> = d.encode_utf16().chain([0]).collect();
        unsafe { GetDriveTypeW(PCWSTR(w.as_ptr())) == sorte }
    };
    ('A'..='Z').enumerate().filter(|(i, _)| lettres >> i & 1 != 0).map(|(_, c)| format!("{c}:\\")).filter(est).collect()
}

/// Lit les noms, si ce n'est pas déjà fait : un fil par disque, pour qu'un disque lent ne
/// retarde pas les autres.
fn commencer_catalogue() {
    let mut disques: HashMap<String, Vec<Racine>> = HashMap::new();
    for r in racines() {
        disques.entry(r.dossier.to_string_lossy().chars().take(2).collect::<String>().to_uppercase()).or_default().push(r);
    }
    lire(disques.into_values().collect(), MAX_NOMS, |c| std::mem::replace(&mut c.fait, true));
}

/// Les lecteurs réseau. Un serveur éteint ne répond qu'au bout de plusieurs secondes : seul
/// son fil attend.
fn lire_reseau() {
    let l = lecteurs(RESEAU).into_iter().map(|d| vec![Racine { dossier: d.into(), programmes: false, fond: 12, sauf: &[] }]).collect();
    lire(l, MAX_RESEAU, |c| std::mem::replace(&mut c.reseau, true));
}

/// Sans l'index, le dossier de l'utilisateur se lit comme le reste.
fn lire_profil() {
    let Some(p) = std::env::var_os("USERPROFILE") else { return };
    let r = Racine { dossier: p.into(), programmes: false, fond: 12, sauf: &["AppData"] };
    lire(vec![vec![r]], MAX_NOMS, |c| std::mem::replace(&mut c.profil, true));
}

/// `max` : combien de noms par disque.
fn lire(disques: Vec<Vec<Racine>>, max: usize, deja: impl Fn(&mut Catalogue) -> bool) {
    {
        let Ok(mut c) = catalogue().lock() else { return };
        if deja(&mut c) {
            return;
        }
        c.en_cours += disques.len();
    }
    let session = SESSION.load(Ordering::Relaxed);
    for l in disques {
        std::thread::spawn(move || {
            use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
            unsafe {
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
            }
            let continuer = || SESSION.load(Ordering::Relaxed) == session;
            let lus = std::cell::Cell::new(0);
            parcourir(l, &continuer, &|d, l| {
                lus.set(lus.get() + l.len());
                let Ok(mut c) = catalogue().lock() else { return false };
                if continuer() {
                    c.ajouter(d, l);
                }
                if c.entrees.len() >= MAX_NOMS || lus.get() >= max {
                    static DIT: AtomicBool = AtomicBool::new(false);
                    if !DIT.swap(true, Ordering::Relaxed) {
                        journal::log("Recherche : trop de fichiers, les dossiers les plus profonds sont laissés de côté");
                    }
                    return false;
                }
                true
            });
            if let Ok(mut c) = catalogue().lock() {
                if continuer() {
                    c.en_cours -= 1;
                }
            }
        });
    }
}

/// Lit ces dossiers étage par étage : ce qui est près de la racine arrive d'abord.
fn parcourir(racines: Vec<Racine>, continuer: &dyn Fn() -> bool, ajouter: &dyn Fn(&str, &[(String, u32, bool)]) -> bool) {
    const CACHE_OU_SYSTEME: u32 = 0x2 | 0x4;
    const RENVOI: u32 = 0x400; // un lien vers un autre dossier : on tournerait en rond
    let mut file: VecDeque<(PathBuf, u32, usize)> = racines.iter().enumerate().map(|(i, r)| (r.dossier.clone(), 0, i)).collect();
    while let Some((dossier, etage, i)) = file.pop_front() {
        if !continuer() {
            return;
        }
        let Ok(lus) = std::fs::read_dir(&dossier) else { continue };
        let r = &racines[i];
        let mut l = Vec::new();
        for e in lus.flatten() {
            // (Déjà lu avec le dossier : aucun accès de plus au disque.)
            let Ok(m) = e.metadata() else { continue };
            let nom = e.file_name().to_string_lossy().into_owned();
            let a = m.file_attributes();
            if a & CACHE_OU_SYSTEME != 0 {
                continue;
            }
            if m.is_dir() {
                if dossier_ignore(&nom) || (etage == 0 && r.sauf.iter().any(|s| nom.eq_ignore_ascii_case(s))) {
                    continue;
                }
                if etage < r.fond && a & RENVOI == 0 {
                    file.push_back((e.path(), etage + 1, i));
                }
                if r.programmes {
                    continue;
                }
            } else if rouage(&nom) || (r.programmes && genre(&nom, false) != Genre::Programme) {
                continue;
            }
            l.push((nom, minutes(m.last_write_time()), m.is_dir()));
        }
        if !ajouter(&dossier.to_string_lossy(), &l) {
            return;
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Des résultats inventés, pour les rendus.
    pub(crate) fn invente(chemin: &str, genre: Genre) -> Trouve {
        Trouve { chemin: chemin.into(), nom: chemin.rsplit('\\').next().unwrap().into(), genre, rang: 0, date: 0 }
    }

    pub(crate) fn exemples() -> Arc<Vec<Trouve>> {
        let t = |chemin: &str, genre| Trouve { chemin: chemin.into(), nom: nom_montre(chemin.rsplit('\\').next().unwrap()).into(), genre, rang: 0, date: 0 };
        Arc::new(vec![
            t("C:\\Program Files\\Tabula\\tabula.exe", Genre::Programme),
            t("D:\\Outils\\TabletTest\\tablettest.exe", Genre::Programme),
            t("D:\\Projets\\Tableaux", Genre::Dossier),
            t("D:\\Projets\\2026\\Budget\\Tableau de bord du budget de l'année avec un nom vraiment très long.xlsx", Genre::Fichier),
            t("D:\\Photos\\Tableau du salon.jpg", Genre::Fichier),
            t("D:\\Notes\\table des matières.md", Genre::Fichier),
            t("D:\\Musique\\Tablatures\\tablature guitare.pdf", Genre::Fichier),
        ])
    }

    #[test]
    fn tri_et_filtres() {
        let c = applis::Critere::nouveau("regl").unwrap();
        assert_eq!(rang(&c, "Réglages.json"), Some(0));
        assert_eq!(rang(&c, "mes réglages.json"), Some(1));
        assert_eq!(rang(&c, "budget.xlsx"), None);
        assert!(rouage("Kernel32.DLL") && rouage("unins000.exe") && !rouage("notes.txt") && !rouage("dossier"));
        assert!(dossier_ignore("Node_Modules") && dossier_ignore(".git") && !dossier_ignore("Documents"));
        assert_eq!((nom_montre("Orbit.LNK"), nom_montre("é.md"), nom_montre("né")), ("Orbit", "é.md", "né"));
        assert_eq!((genre("a.exe", false), genre("a.exe", true), genre("a.pdf", false)), (Genre::Programme, Genre::Dossier, Genre::Fichier));
        assert_eq!(condition("Été d'or"), "System.FileName LIKE '%_t_%' AND System.FileName LIKE '%d__r%'");
        assert_eq!(condition("50%"), "System.FileName LIKE '%50[%]%'");
        let t = |chemin: &str, genre, rang, date| Trouve { chemin: chemin.into(), nom: String::new(), genre, rang, date };
        let l = trier(vec![t("a", Genre::Fichier, 1, 9), t("b", Genre::Fichier, 0, 1), t("c", Genre::Dossier, 0, 5), t("C", Genre::Dossier, 0, 5), t("dd", Genre::Programme, 0, 0), t("e", Genre::Programme, 0, 0)]);
        assert_eq!(l.iter().map(|t| t.chemin.as_str()).collect::<String>(), "eddcba");
        assert_eq!(emplacement("D:\\film.mkv"), "D:\\");
        assert_eq!(emplacement("D:\\a\\film.mkv"), "D:\\a");
    }

    #[test]
    fn catalogue_d_un_dossier() {
        let base = std::env::temp_dir().join(format!("ferrisdesk-recherche-{}", std::process::id()));
        for d in ["a\\b\\c", "node_modules", "Programmes\\Orbit"] {
            std::fs::create_dir_all(base.join(d)).unwrap();
        }
        for f in ["été.txt", "a\\été 2.txt", "a\\b\\c\\ete 3.txt", "node_modules\\ete.txt", "Programmes\\Orbit\\ete.exe", "Programmes\\Orbit\\ete.txt", "Programmes\\Orbit\\ete.dll"] {
            std::fs::write(base.join(f), "").unwrap();
        }
        let lire = |fond, programmes| {
            let c = Mutex::new(Catalogue::default());
            parcourir(vec![Racine { dossier: base.clone(), programmes, fond, sauf: &[] }], &|| true, &|d, l| {
                c.lock().unwrap().ajouter(d, l);
                true
            });
            let mut l: Vec<String> = c.into_inner().unwrap().trouver(&applis::Critere::nouveau("ete").unwrap(), 0).into_iter().map(|t| {
                assert!(Path::new(&t.chemin).exists(), "{}", t.chemin);
                t.nom
            }).collect();
            l.sort();
            l
        };
        assert_eq!(lire(12, false), ["ete 3.txt", "ete.exe", "ete.txt", "été 2.txt", "été.txt"]);
        assert_eq!(lire(1, false), ["été 2.txt", "été.txt"]);
        assert_eq!(lire(12, true), ["ete.exe"]);
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// Une vraie recherche sur ce PC, en nombres seulement :
    /// `cargo test --release recherche_reelle -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn recherche_reelle() {
        let attendre = |t: std::time::Instant, max: u64| {
            let mut premier = None;
            loop {
                let (l, cherche) = resultats();
                if premier.is_none() && !l.is_empty() {
                    premier = Some(t.elapsed());
                }
                if !cherche || t.elapsed().as_secs() > max {
                    return (l, premier, !cherche);
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            for texte in ["readme", "zzqqxx", "l'e", "50% [a]"] {
                let t = std::time::Instant::now();
                let l = dans_l_index(texte).expect("index");
                println!("index {texte} : {} en {:?}", l.len(), t.elapsed());
                assert!(l.iter().take(20).all(|p| Path::new(p).is_absolute()));
                assert!(texte != "readme" || l.iter().any(|p| Path::new(p).exists()));
            }
        }
        for texte in ["regedit", "reglages", "a", "zzqqxx", "readme"] {
            let t = std::time::Instant::now();
            chercher(texte, Vec::new(), HWND::default(), 0);
            let (l, premier, fini) = attendre(t, 45);
            let n = |g| l.iter().filter(|t| t.genre == g).count();
            println!("{texte} : {} programmes, {} dossiers, {} fichiers ; premiers en {premier:?}, fini {fini} en {:?}, {} icônes", n(Genre::Programme), n(Genre::Dossier), n(Genre::Fichier), t.elapsed(), {
                std::thread::sleep(Duration::from_millis(600));
                l.iter().filter(|t| icone(&t.chemin).is_some()).count()
            });
            if texte == "regedit" {
                assert!(l.iter().any(|t| t.chemin.eq_ignore_ascii_case("C:\\Windows\\regedit.exe")));
            }
            assert_eq!(texte == "zzqqxx", l.is_empty());
        }
        let c = catalogue().lock().unwrap();
        assert!(!c.profil, "l'index a échoué");
        println!("{} noms, {} dossiers, {:.1} Mo", c.entrees.len(), c.dossiers.len(), (c.noms.capacity() + c.entrees.capacity() * 16 + c.dossiers.iter().map(|d| d.len() + 16).sum::<usize>()) as f32 / 1e6);
        drop(c);
        oublier();
        assert!(resultats().0.is_empty());
        // Les lecteurs réseau seuls.
        vider();
        let t = std::time::Instant::now();
        lire_reseau();
        while catalogue().lock().unwrap().en_cours > 0 && t.elapsed().as_secs() < 30 {
            std::thread::sleep(Duration::from_millis(50));
        }
        let c = catalogue().lock().unwrap();
        println!("{} lecteur(s) réseau : {} noms, {} dossiers en {:?}, fini {}", lecteurs(RESEAU).len(), c.entrees.len(), c.dossiers.len(), t.elapsed(), c.en_cours == 0);
        assert!(c.dossiers.iter().all(|d| stash::sur_le_reseau(Path::new(&**d))));
    }
}
