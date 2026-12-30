//! La vue des applis, à la place du menu Démarrer de Windows : un grand panneau avec une
//! recherche, les applis épinglées en haut, toutes les applis en dessous, et l'alimentation.
//!
//! Parmi les applis, il y a des groupes, comme les dossiers d'un téléphone : une appli mise
//! dans un groupe quitte la liste. On en crée un en posant une appli sur une autre. Un clic
//! l'agrandit sur place, et les applis voisines s'écartent. Une appli
//! épinglée, elle, reste aussi à sa place, comme dans Windows.
//!
//! Elle s'ouvre sur l'écran où est le dock, et laisse tout autour l'épaisseur du dock : lui et
//! l'îlot restent visibles et utilisables. Son
//! fond (couleur, effet, opacité) se règle comme celui des enclos. Une option la remplace par
//! le menu de Windows ; une autre lui donne la touche Windows (voir `touche_windows`).

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};

use serde::{Deserialize, Serialize};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::applis::{self, Appli};
use crate::config::{self, Config, Effet, MoteurWeb, TailleIcones};
use crate::enclos::{self, Entry};
use crate::i18n::{langue, tr};
use crate::render::{Canvas, Text};
use crate::recherche::{self, Genre, Trouve};
use crate::{bureau, dock, ecrans, extras, ilot, journal, reglages, stash, Surface};

type R4 = (f32, f32, f32, f32);

/// Des applis ou des icônes viennent d'arriver.
const WM_APPLIS: u32 = WM_APP + 1;
/// Agir hors du message en cours (menus), voir `plus_tard`.
const WM_DIFFERE: u32 = WM_APP + 2;
/// Des fichiers viennent d'être trouvés (voir recherche.rs).
const WM_TROUVES: u32 = WM_APP + 3;
const ANIM: usize = 1;
const CLASSE: PCWSTR = w!("FerrisdeskApplis");
const WM_MOUSELEAVE_: u32 = 0x02A3;
/// Durée de l'ouverture d'un groupe.
const GLISSEMENT: f32 = 0.17;

/// Un groupe d'applis, rangé parmi les autres applis.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
#[serde(default)]
pub struct Groupe {
    pub nom: String,
    /// Identifiants des applis (voir applis.rs).
    pub applis: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Act {
    /// Rang dans `Vue::tuiles`.
    Tuile(usize),
    NouveauGroupe,
    Recherche,
    Effacer,
    /// Continuer la recherche dans l'Explorateur.
    Fichiers,
    /// Et sur le web, dans le navigateur.
    Web,
    Dossiers,
    Parametres,
    Personnaliser,
    Alimentation,
    /// Le groupe ouvert : son nom, son menu, le refermer, et le reste de son cadre.
    Nom,
    MenuGroupe,
    Replier,
    Cadre,
}

/// D'où vient une appli dessinée.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Lieu {
    Liste,
    /// Rang parmi les épinglées.
    Epinglee(usize),
    /// Groupe, et rang dedans.
    Groupe(usize, usize),
    /// Un fichier, un dossier ou un programme trouvé par la recherche : `Tuile::id` est son chemin.
    Trouve,
    /// Le résultat d'un calcul : `Tuile::id` est ce qui sera copié.
    Calcul,
}

/// Une appli dessinée, ou un groupe.
#[derive(Clone, Debug)]
struct Tuile {
    /// Vide pour un groupe.
    id: String,
    nom: String,
    lieu: Lieu,
    groupe: Option<usize>,
    /// Dans le contenu, avant défilement.
    r: R4,
    /// Dans le cadre du groupe ouvert.
    cadre: bool,
}

/// Où l'appli déplacée va se poser.
#[derive(Clone, PartialEq, Debug)]
enum Cible {
    Epinglees(usize),
    /// À cette place du groupe ouvert.
    Place(usize, usize),
    /// Sur un groupe de la liste.
    Groupe(usize),
    /// Sur une autre appli : un groupe avec les deux.
    Avec(String),
    /// Dans la liste, hors de tout groupe.
    Liste,
}

#[derive(Clone)]
struct Glisse {
    id: String,
    de: Lieu,
    vers: Cible,
    x: f32,
    y: f32,
}

struct Vue {
    hwnd: HWND,
    ecran: String,
    s: f32,
    /// Toute la fenêtre.
    libre: R4,
    canvas: Canvas,
    /// Ce qui défile, dessiné à part pour s'arrêter net sous la recherche.
    contenu: Canvas,
    surface: Surface,
    text: Text,
    bold: Text,
    icons: Text,
    recherche: String,
    /// Ce que la recherche a trouvé hors du menu, et si elle continue.
    trouves: std::sync::Arc<Vec<Trouve>>,
    cherche_encore: bool,
    /// Les titres au-dessus de ces résultats (dans le contenu).
    titres: Vec<(f32, f32, &'static str)>,
    zones: Vec<(R4, Act)>,
    tuiles: Vec<Tuile>,
    /// Le cadre des épinglées (dans le contenu).
    epinglees: R4,
    /// Le groupe ouvert, et son cadre (dans le contenu).
    groupe: Option<usize>,
    cadre: R4,
    /// Un groupe vient de s'ouvrir ou de se refermer : où était chaque chose, et depuis quand.
    mouvement: Option<(std::time::Instant, HashMap<String, R4>)>,
    survol: Option<Act>,
    /// L'appli choisie au clavier.
    choisie: Option<usize>,
    defil: f32,
    vise: f32,
    total: f32,
    appui: Option<(Act, f32, f32)>,
    glisse: Option<Glisse>,
    /// Nouveau nom du groupe ouvert, pendant qu'on le tape.
    renomme: Option<String>,
    minuterie: bool,
}

thread_local! {
    static V: RefCell<Option<Vue>> = const { RefCell::new(None) };
    static A_FAIRE: std::cell::Cell<Option<(Act, bool)>> = const { std::cell::Cell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut Vue) -> R) -> Option<R> {
    V.with(|v| v.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

pub fn ouvert() -> bool {
    V.with(|v| v.try_borrow().map(|v| v.is_some()).unwrap_or(true))
}

/// Au démarrage : la liste est lue un peu plus tard, pour que la première ouverture soit
/// immédiate sans ralentir l'arrivée sur le bureau.
pub fn init() {
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(12));
        if config::get().lanceur {
            applis::relever(taille_icone(&config::get(), 1.0) as i32, HWND::default(), 0);
        }
    });
}

/// Les réglages ont changé.
pub fn config_changed() {
    touche_windows::appliquer();
    let ouverte = with(|v| v.hwnd);
    if !config::get().lanceur {
        fermer();
    } else if let Some(h) = ouverte {
        unsafe { habiller(h) };
        with(|v| {
            applis::relever(taille_icone(&config::get(), v.s) as i32, v.hwnd, WM_APPLIS);
            v.dessiner();
        });
    }
}

pub fn fermer() {
    if ouvert() {
        recherche::oublier();
    }
    if let Some(h) = V.with(|v| v.try_borrow_mut().ok().and_then(|mut v| v.take().map(|v| v.hwnd))) {
        unsafe {
            let _ = DestroyWindow(h);
        }
    }
}

/// Ouvre la vue sur cet écran, ou la referme.
pub fn basculer(ecran: HMONITOR) {
    if ouvert() {
        return fermer();
    }
    let Some(e) = ecrans::tous().into_iter().find(|e| e.hmon == ecran).or_else(|| ecrans::tous().into_iter().next()) else { return };
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        RegisterClassExW(&WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, style: CS_DBLCLKS, lpfnWndProc: Some(proc_), hInstance: hinst, hCursor: LoadCursorW(HINSTANCE::default(), IDC_ARROW).unwrap_or_default(), lpszClassName: CLASSE, ..Default::default() });
        let (r, ex) = (contour(&e), WS_EX_TOOLWINDOW | WS_EX_TOPMOST);
        let Ok(hwnd) = CreateWindowExW(ex, CLASSE, w!("Ferrisdesk"), WS_POPUP | WS_THICKFRAME, r.left, r.top, r.right - r.left, r.bottom - r.top, HWND::default(), HMENU::default(), hinst, None) else { return };
        // Grande, mais pas en plein écran : le dock et l'îlot restent là.
        let _ = SetPropW(hwnd, w!("NonRudeHWND"), HANDLE(1 as *mut c_void));
        habiller(hwnd);
        let _ = SetWindowPos(hwnd, HWND_TOPMOST, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOACTIVATE | SWP_FRAMECHANGED);
        let mut v = Vue::nouvelle(hwnd, &e);
        v.dessiner();
        let px = taille_icone(&config::get(), v.s) as i32;
        V.with(|x| *x.borrow_mut() = Some(v));
        let _ = ShowWindow(hwnd, SW_SHOW);
        with(|v| v.presenter());
        dock::activate(hwnd);
        dock::remonter();
        ilot::remonter();
        applis::relever(px, hwnd, WM_APPLIS);
    }
}

/// L'écran de la souris, pour la touche Windows et les raccourcis.
pub fn basculer_ici() {
    let mut p = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut p);
        basculer(MonitorFromPoint(p, MONITOR_DEFAULTTOPRIMARY));
    }
}

unsafe fn habiller(hwnd: HWND) {
    let c = config::get();
    enclos::apply_glass(hwnd, c.lanceur_couleur, c.lanceur_effet, c.lanceur_transparence);
}

/// La place de la vue : l'écran, moins l'épaisseur du dock tout autour. En haut, l'îlot aussi
/// doit tenir dans cette marge.
fn contour(e: &ecrans::Ecran) -> RECT {
    let c = config::get();
    let (_, pris) = dock::place_prise(&e.cle);
    // Dock masqué, ou désactivé : une marge de la même allure.
    let m = if pris > 0 { pris } else { (72.0 * e.echelle) as i32 };
    let ilot = if c.ilot && (c.ilot_tous_ecrans || e.principal) { (e.echelle * c.ilot_taille as f32 / 100.0 * 44.0) as i32 } else { 0 };
    RECT { left: e.rect.left + m, top: e.rect.top + m.max(ilot), right: e.rect.right - m, bottom: e.rect.bottom - m }
}

fn taille_icone(c: &Config, s: f32) -> f32 {
    (match c.lanceur_taille {
        TailleIcones::Petite => 40.0,
        TailleIcones::Moyenne => 52.0,
        TailleIcones::Grande => 68.0,
    } * s)
        .round()
}

/// Largeur et hauteur de la case d'une appli.
fn case(c: &Config, s: f32) -> (f32, f32) {
    let i = taille_icone(c, s);
    (i + 62.0 * s, i + 58.0 * s)
}

// ---------------------------------------------------------------------------
// Les épinglées et les groupes (dans les réglages)

/// Met cet élément à ce rang d'une liste où il n'est qu'une fois.
fn placer(l: &mut Vec<String>, id: &str, rang: usize) {
    let avant = l.iter().take(rang).filter(|a| *a == id).count();
    l.retain(|a| a != id);
    l.insert((rang - avant.min(rang)).min(l.len()), id.to_string());
}

/// Une appli n'est que dans un groupe à la fois : elle quitte l'autre.
fn grouper(g: &mut [Groupe], id: &str, n: usize, rang: usize) {
    for (i, x) in g.iter_mut().enumerate() {
        if i != n {
            x.applis.retain(|a| a != id);
        }
    }
    if let Some(x) = g.get_mut(n) {
        placer(&mut x.applis, id, rang);
    }
}

/// Dépose une appli déplacée à la souris. Renvoie le groupe qui vient d'être créé.
/// `nom` : celui d'un nouveau groupe.
fn deposer(c: &mut Config, id: &str, de: Lieu, vers: &Cible, nom: String) -> Option<usize> {
    let sortir = |c: &mut Config| c.lanceur_groupes.iter_mut().for_each(|g| g.applis.retain(|a| a != id));
    match vers {
        Cible::Epinglees(rang) => placer(&mut c.lanceur_epingles, id, *rang),
        Cible::Place(g, rang) => grouper(&mut c.lanceur_groupes, id, *g, *rang),
        Cible::Groupe(g) => grouper(&mut c.lanceur_groupes, id, *g, usize::MAX),
        Cible::Avec(autre) if autre != id => {
            sortir(c);
            c.lanceur_groupes.push(Groupe { nom, applis: vec![autre.clone(), id.to_string()] });
            return Some(c.lanceur_groupes.len() - 1);
        }
        // Sortie de sa place : plus épinglée, ou hors de son groupe.
        Cible::Avec(_) | Cible::Liste => match de {
            Lieu::Epinglee(_) => c.lanceur_epingles.retain(|a| a != id),
            Lieu::Groupe(..) => sortir(c),
            Lieu::Liste | Lieu::Trouve | Lieu::Calcul => {}
        },
    }
    None
}

/// Le nom d'un nouveau groupe, en attendant mieux.
fn nom_provisoire(c: &Config) -> String {
    let base = tr("Groupe", "Group");
    (1..).map(|n| if n == 1 { base.to_string() } else { format!("{base} {n}") }).find(|n| !c.lanceur_groupes.iter().any(|g| g.nom == *n)).unwrap_or_default()
}

/// Range des éléments larges d'une ou deux cases sur `n` colonnes, chacun à la première place
/// libre. `ouvert` (rang, colonnes, lignes) : cet élément grandit à partir de la place qu'il
/// aurait fermé, sans sortir de la page, et les autres se rangent autour. Renvoie la colonne
/// et la ligne de chacun, et le nombre de lignes.
fn disposer(larges: &[usize], n: usize, ouvert: Option<(usize, usize, usize)>) -> (Vec<(usize, usize)>, usize) {
    let essai = |reserve: Option<(usize, (usize, usize), usize, usize)>| {
        let mut pris: Vec<Vec<bool>> = Vec::new();
        let occuper = |pris: &mut Vec<Vec<bool>>, (c, l): (usize, usize), w: usize, h: usize| {
            while pris.len() < l + h {
                pris.push(vec![false; n]);
            }
            pris[l..l + h].iter_mut().for_each(|x| x[c..c + w].fill(true));
        };
        if let Some((_, p, w, h)) = reserve {
            occuper(&mut pris, p, w, h);
        }
        let mut places = Vec::with_capacity(larges.len());
        let mut debut = 0; // les lignes d'avant sont pleines
        for (i, w) in larges.iter().enumerate() {
            if let Some((_, p, ..)) = reserve.filter(|r| r.0 == i) {
                places.push(p);
                continue;
            }
            let w = (*w).min(n);
            let mut l = debut;
            let p = loop {
                match pris.get(l) {
                    Some(x) => match (0..=n - w).find(|c| !x[*c..c + w].contains(&true)) {
                        Some(c) => break (c, l),
                        None => l += 1,
                    },
                    None => break (0, l),
                }
            };
            occuper(&mut pris, p, w, 1);
            places.push(p);
            while pris.get(debut).is_some_and(|x| !x.contains(&false)) {
                debut += 1;
            }
        }
        (places, pris.len())
    };
    match ouvert {
        None => essai(None),
        Some((i, w, h)) => {
            let (c, l) = essai(None).0[i];
            essai(Some((i, (c.min(n - w), l), w, h)))
        }
    }
}

fn cle_groupe(g: usize) -> String {
    format!("groupe {g}")
}

/// Ce qui reconnaît une chose d'une image à l'autre.
fn cle(t: &Tuile) -> String {
    t.groupe.map(cle_groupe).unwrap_or_else(|| t.id.clone())
}

// ---------------------------------------------------------------------------
// La vue

impl Vue {
    fn nouvelle(hwnd: HWND, e: &ecrans::Ecran) -> Self {
        let (r, s) = (contour(e), e.echelle);
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        Self {
            hwnd,
            ecran: e.cle.clone(),
            s,
            libre: (0.0, 0.0, w as f32, h as f32),
            canvas: Canvas::new(w, h),
            contenu: Canvas::new(1, 1),
            surface: unsafe { Surface::new(w, h) },
            text: Text::new(),
            bold: Text::with_fonts(&["seguisb.ttf", "segoeui.ttf"]),
            icons: Text::with_fonts(&["SegoeIcons.ttf", "segmdl2.ttf"]),
            recherche: String::new(),
            trouves: Default::default(),
            cherche_encore: false,
            titres: Vec::new(),
            zones: Vec::new(),
            tuiles: Vec::new(),
            epinglees: Default::default(),
            groupe: None,
            cadre: Default::default(),
            mouvement: None,
            survol: None,
            choisie: None,
            defil: 0.0,
            vise: 0.0,
            total: 0.0,
            appui: None,
            glisse: None,
            renomme: None,
            minuterie: false,
        }
    }

    fn cherche(&self) -> bool {
        !self.recherche.trim().is_empty()
    }

    /// Haut de la partie qui défile, et sa hauteur.
    fn zone_contenu(&self) -> (f32, f32) {
        let haut = self.libre.1 + 92.0 * self.s;
        (haut, (self.libre.1 + self.libre.3 - haut).max(1.0))
    }

    /// Calcule la place de chaque appli. Renvoie la hauteur du titre de la liste, ou du bas
    /// des résultats d'une recherche.
    fn ranger(&mut self, c: &Config) -> f32 {
        let s = self.s;
        let (cw, ch) = case(c, s);
        let large = (self.libre.2 - 96.0 * s).min(1560.0 * s);
        let n = ((large / cw) as usize).max(3);
        let x0 = self.libre.0 + (self.libre.2 - n as f32 * cw) / 2.0;
        let (liste, lue) = applis::liste();
        self.tuiles.clear();
        let place = |x0: f32, y: f32, n: usize, i: usize| (x0 + (i % n) as f32 * cw, y + (i / n) as f32 * ch, cw, ch);
        if self.cherche() {
            // Toutes les applis, même celles des groupes. Peu de résultats : au milieu.
            let mut y = 10.0 * s;
            if let Some(r) = crate::calcul::calculer(&self.recherche, langue()) {
                let w = (440.0 * s).min(large);
                self.tuiles.push(Tuile { id: r.copie, nom: r.montre, lieu: Lieu::Calcul, groupe: None, r: (self.libre.0 + (self.libre.2 - w) / 2.0, y, w, 72.0 * s), cadre: false });
                y += 84.0 * s;
            }
            let l = applis::chercher(&liste, &self.recherche);
            let x = x0 + n.saturating_sub(l.len()) as f32 * cw / 2.0;
            self.tuiles.extend(l.iter().enumerate().map(|(i, a)| Tuile { id: a.id.clone(), nom: a.nom.clone(), lieu: Lieu::Liste, groupe: None, r: place(x, y, n, i), cadre: false }));
            let bas = self.ranger_trouves(x0, n as f32 * cw, y + l.len().div_ceil(n) as f32 * ch);
            self.total = bas + 70.0 * s;
            return bas;
        }
        // Celles d'une liste d'identifiants, avec leur rang. (Désinstallées : sautées.)
        let trouver = |ids: &[String]| -> Vec<(usize, Appli)> {
            let une = |(i, id): (usize, &String)| match liste.iter().find(|a| a.id == *id) {
                Some(a) => Some((i, a.clone())),
                None => (!lue).then(|| (i, Appli { id: id.clone(), ..Default::default() })),
            };
            ids.iter().enumerate().filter_map(une).collect()
        };
        // --- Épinglées ---
        let (pad, tete, y) = (12.0 * s, 40.0 * s, 10.0 * s);
        let l = trouver(&c.lanceur_epingles);
        self.epinglees = (x0 - pad, y, n as f32 * cw + 2.0 * pad, tete + l.len().div_ceil(n).max(1) as f32 * ch + pad * 0.5);
        self.tuiles.extend(l.into_iter().enumerate().map(|(k, (i, a))| Tuile { id: a.id, nom: a.nom, lieu: Lieu::Epinglee(i), groupe: None, r: place(x0, y + tete, n, k), cadre: false }));
        // --- Applis et groupes, par ordre alphabétique ---
        if self.groupe.is_some_and(|g| g >= c.lanceur_groupes.len()) {
            self.groupe = None;
        }
        let titre = self.epinglees.1 + self.epinglees.3 + 26.0 * s;
        let debut = titre + 40.0 * s;
        let rangees: std::collections::HashSet<&String> = c.lanceur_groupes.iter().flat_map(|g| &g.applis).chain(&c.lanceur_masquees).collect();
        let mut tout: Vec<(String, Tuile)> = c
            .lanceur_groupes
            .iter()
            .enumerate()
            .map(|(g, x)| (applis::simplifier(&x.nom), Tuile { id: String::new(), nom: x.nom.clone(), lieu: Lieu::Liste, groupe: Some(g), r: Default::default(), cadre: false }))
            .chain(liste.iter().filter(|a| !rangees.contains(&a.id)).map(|a| (a.cle.clone(), Tuile { id: a.id.clone(), nom: a.nom.clone(), lieu: Lieu::Liste, groupe: None, r: Default::default(), cadre: false })))
            .collect();
        tout.sort_by(|a, b| a.0.cmp(&b.0));
        // Un groupe fermé prend deux cases. Ouvert, il s'agrandit à partir de sa place.
        let larges: Vec<usize> = tout.iter().map(|(_, t)| if t.groupe.is_some() { 2 } else { 1 }).collect();
        let ouvert = self.groupe.and_then(|g| tout.iter().position(|(_, t)| t.groupe == Some(g)).map(|i| (g, i)));
        let siennes = ouvert.map(|(g, _)| trouver(&c.lanceur_groupes[g].applis)).unwrap_or_default();
        let cols = match siennes.len() {
            0..=5 => siennes.len().max(3),
            k => ((k as f32 * 2.4).sqrt().ceil() as usize).max(5),
        }
        .min(n);
        let lignes = siennes.len().div_ceil(cols).max(1);
        // Une ligne de plus pour son nom.
        let (cases, rangs) = disposer(&larges, n, ouvert.map(|(_, i)| (i, cols, lignes + 1)));
        self.total = debut + rangs as f32 * ch + 30.0 * s;
        for (i, (_, t)) in tout.into_iter().enumerate() {
            let (col, rang) = cases[i];
            let (x, y) = (x0 + col as f32 * cw, debut + rang as f32 * ch);
            if ouvert.is_none_or(|(_, o)| o != i) {
                self.tuiles.push(Tuile { r: (x, y, larges[i] as f32 * cw, ch), ..t });
                continue;
            }
            let g = t.groupe.unwrap_or(0);
            self.cadre = (x + 4.0 * s, y + 2.0 * s, cols as f32 * cw - 8.0 * s, (lignes + 1) as f32 * ch - 6.0 * s);
            // Ses applis, réparties sous son nom.
            let (tete, bas) = (56.0 * s, 10.0 * s);
            let pas = (self.cadre.3 - tete - bas) / lignes as f32;
            for (k, (r, a)) in siennes.iter().enumerate() {
                let y = self.cadre.1 + tete + (k / cols) as f32 * pas + (pas - ch) / 2.0;
                self.tuiles.push(Tuile { id: a.id.clone(), nom: a.nom.clone(), lieu: Lieu::Groupe(g, *r), groupe: None, r: (x + (k % cols) as f32 * cw, y, cw, ch), cadre: true });
            }
        }
        self.glisser_en_place(cw, ch);
        titre
    }

    /// Sous les applis : les programmes, puis les fichiers, en lignes. Renvoie le bas.
    fn ranger_trouves(&mut self, x0: f32, large: f32, mut y: f32) -> f32 {
        let s = self.s;
        self.titres.clear();
        let n = if large > 860.0 * s { 2 } else { 1 };
        let (w, h) = (large / n as f32, 52.0 * s);
        let trouves = self.trouves.clone();
        for (titre, programmes, max) in [(tr("Programmes", "Programs"), true, recherche::PROGRAMMES), (tr("Fichiers et dossiers", "Files and folders"), false, recherche::FICHIERS)] {
            let l: Vec<&Trouve> = trouves.iter().filter(|t| (t.genre == Genre::Programme) == programmes).take(max).collect();
            if l.is_empty() {
                continue;
            }
            self.titres.push((x0 + 12.0 * s, y + 12.0 * s, titre));
            y += 44.0 * s;
            self.tuiles.extend(l.iter().enumerate().map(|(i, t)| Tuile { id: t.chemin.clone(), nom: t.nom.clone(), lieu: Lieu::Trouve, groupe: None, r: (x0 + (i % n) as f32 * w, y + (i / n) as f32 * h, w, h), cadre: false }));
            y += l.len().div_ceil(n) as f32 * h + 6.0 * s;
        }
        y
    }

    /// Lance la recherche des fichiers, après une lettre tapée.
    fn chercher_fichiers(&mut self) {
        if self.hwnd.is_invalid() {
            return; // (essais sans fenêtre)
        }
        if self.cherche() && config::get().lanceur_fichiers {
            recherche::chercher(&self.recherche, applis::chercher(&applis::liste().0, &self.recherche), self.hwnd, WM_TROUVES);
        } else {
            recherche::arreter();
        }
        (self.trouves, self.cherche_encore) = recherche::resultats();
    }

    fn effacer_recherche(&mut self) {
        self.recherche.clear();
        (self.choisie, self.defil, self.vise) = (None, 0.0, 0.0);
        self.chercher_fichiers();
    }

    /// Ceux qui sont arrivés pendant un clic.
    fn recevoir_en_retard(&mut self) {
        if self.cherche() && !std::sync::Arc::ptr_eq(&self.trouves, &recherche::resultats().0) {
            self.recevoir_trouves();
        }
    }

    /// Des résultats arrivent. Pas pendant un clic : on ouvrirait celui qui vient de prendre la place.
    fn recevoir_trouves(&mut self) {
        if self.appui.is_some() || self.glisse.is_some() || A_FAIRE.with(|f| f.get().is_some()) {
            return;
        }
        // La ligne choisie au clavier le reste, même si elle se déplace.
        let choisie = self.choisie.and_then(|i| self.tuiles.get(i)).map(|t| t.id.clone());
        (self.trouves, self.cherche_encore) = recherche::resultats();
        self.ranger(&config::get());
        self.choisie = choisie.and_then(|id| self.tuiles.iter().position(|t| t.id == id));
        self.dessiner();
    }

    /// Pendant qu'un groupe s'ouvre ou se referme, chaque chose est entre son ancienne place
    /// et la nouvelle.
    fn glisser_en_place(&mut self, cw: f32, ch: f32) {
        let Some((t, avant)) = &self.mouvement else { return };
        let p = t.elapsed().as_secs_f32() / GLISSEMENT;
        if p >= 1.0 {
            self.mouvement = None;
            return;
        }
        let p = 1.0 - (1.0 - p).powi(3);
        let entre = |a: R4, b: R4| (a.0 + (b.0 - a.0) * p, a.1 + (b.1 - a.1) * p, a.2 + (b.2 - a.2) * p, a.3 + (b.3 - a.3) * p);
        let depart = self.groupe.and_then(|g| avant.get(&cle_groupe(g))).copied();
        for t in self.tuiles.iter_mut().filter(|t| !matches!(t.lieu, Lieu::Epinglee(_))) {
            if let Some(a) = avant.get(&cle(t)) {
                t.r = entre(*a, t.r);
            } else if let (true, Some(d)) = (t.cadre, depart) {
                // Les applis du groupe sortent de ses petites icônes.
                t.r = entre((d.0 + (d.2 - cw) / 2.0, d.1, cw, ch), t.r);
            }
        }
        if let Some(d) = depart {
            self.cadre = entre(d, self.cadre);
        }
    }

    fn places(&self) -> HashMap<String, R4> {
        let mut m: HashMap<String, R4> = self.tuiles.iter().filter(|t| !matches!(t.lieu, Lieu::Epinglee(_))).map(|t| (cle(t), t.r)).collect();
        if let Some(g) = self.groupe {
            m.insert(cle_groupe(g), self.cadre);
        }
        m
    }

    /// À appeler juste avant d'ouvrir ou de refermer un groupe.
    fn retenir_places(&mut self) {
        if self.hwnd.is_invalid() {
            return; // (essais sans fenêtre)
        }
        self.mouvement = Some((std::time::Instant::now(), self.places()));
        self.animer();
    }

    fn glyphe(icons: &mut Text, c: &mut Canvas, ch: char, cx: f32, cy: f32, t: f32, rgb: [u8; 3], op: f32) {
        let (g, a) = (ch.to_string(), icons.ascent(t));
        let w = icons.measure(&g, t);
        icons.draw(c, cx - w / 2.0, cy - a + t / 2.0, &g, t, rgb, op, &|_, _| true);
    }

    fn dessiner(&mut self) {
        let c = config::get();
        let s = self.s;
        let fg = c.lanceur_couleur.texte();
        let (haut, vue_h) = self.zone_contenu();
        let repere = self.ranger(&c);
        let max = (self.total - vue_h).max(0.0);
        (self.vise, self.defil) = (self.vise.clamp(0.0, max), self.defil.clamp(0.0, max));
        if self.choisie.is_some_and(|i| i >= self.tuiles.len()) {
            self.choisie = None;
        }
        if self.contenu.h != vue_h as i32 {
            self.contenu = Canvas::new(self.canvas.w, vue_h as i32);
        }
        self.contenu.px.fill(0);
        self.zones.clear();
        let tout = |_: i32, _: i32| true;
        let d = self.defil;
        let visible = |r: R4| r.1 + r.3 - d > 0.0 && r.1 - d < vue_h;
        // Une zone du contenu, telle que la souris la voit.
        let zone = |r: R4| {
            let (y0, y1) = ((r.1 - d + haut).max(haut), (r.1 + r.3 - d + haut).min(haut + vue_h));
            (r.0, y0, r.2, (y1 - y0).max(0.0))
        };
        let droite = self.epinglees.0 + self.epinglees.2;

        if self.cherche() {
            for (x, y, t) in self.titres.clone() {
                self.bold.draw(&mut self.contenu, x, y - d, t, 15.0 * s, fg, 0.9, &tout);
            }
            // Sous les résultats : la même recherche dans l'Explorateur.
            let t = tr("Continuer dans l'Explorateur", "Continue in File Explorer").to_string();
            let (tw, mut y) = (self.text.measure(&t, 13.5 * s) + 58.0 * s, repere + 14.0 * s);
            let web = moteur(c.lanceur_web).map(|(nom, _)| format!("{} {nom}", tr("Chercher avec", "Search with")));
            let ww = web.as_ref().map_or(0.0, |t| self.text.measure(t, 13.5 * s) + 58.0 * s);
            let ecart = if web.is_some() { 10.0 * s } else { 0.0 };
            if self.tuiles.is_empty() {
                let t = if self.cherche_encore { tr("Recherche…", "Searching…") } else { tr("Aucun résultat", "No results") };
                let tw = self.text.measure(t, 15.0 * s);
                self.text.draw(&mut self.contenu, self.libre.0 + (self.libre.2 - tw) / 2.0, y - d + 30.0 * s, t, 15.0 * s, fg, 0.7, &tout);
                y += 74.0 * s;
            }
            let mut r = (self.libre.0 + (self.libre.2 - tw - ww - ecart) / 2.0, y, tw, 38.0 * s);
            self.pastille(zone(r), (r.0, r.1 - d, r.2, r.3), Act::Fichiers, '\u{E8B7}', &t, fg);
            if let Some(t) = web {
                r = (r.0 + tw + ecart, y, ww, r.3);
                self.pastille(zone(r), (r.0, r.1 - d, r.2, r.3), Act::Web, '\u{E774}', &t, fg);
            }
            if self.cherche_encore && !self.tuiles.is_empty() {
                self.text.draw(&mut self.contenu, r.0 + r.2 + 16.0 * s, r.1 - d + 10.0 * s, tr("Recherche…", "Searching…"), 13.0 * s, fg, 0.55, &tout);
            }
        } else {
            // --- Épinglées ---
            let r = self.epinglees;
            if visible(r) {
                let vise = matches!(self.glisse.as_ref().map(|g| &g.vers), Some(Cible::Epinglees(_)));
                self.contenu.fill_round_rect(r.0, r.1 - d, r.2, r.3, 16.0 * s, fg, if vise { 0.15 } else { 0.07 });
                self.bold.draw(&mut self.contenu, r.0 + 24.0 * s, r.1 - d + 11.0 * s, tr("Épinglées", "Pinned"), 15.0 * s, fg, 0.95, &tout);
                if c.lanceur_epingles.is_empty() {
                    let t = tr("Fais glisser des applis ici pour les avoir sous la main", "Drag apps here to keep them at hand");
                    let tw = self.text.measure(t, 13.0 * s);
                    self.text.draw(&mut self.contenu, r.0 + (r.2 - tw) / 2.0, r.1 - d + r.3 / 2.0 + 4.0 * s, t, 13.0 * s, fg, 0.5, &tout);
                }
            }
            // --- Titre de la liste ---
            let x = r.0 + 24.0 * s;
            self.bold.draw(&mut self.contenu, x, repere - d + 2.0 * s, tr("Toutes les applis", "All apps"), 17.0 * s, fg, 0.95, &tout);
            let b = (droite - 168.0 * s, repere - 4.0 * s, 160.0 * s, 34.0 * s);
            self.pastille(zone(b), (b.0, b.1 - d, b.2, b.3), Act::NouveauGroupe, '\u{E8F4}', tr("Nouveau groupe", "New group"), fg);
            if applis::liste().0.is_empty() {
                let t = if applis::liste().1 { tr("Aucune appli", "No apps") } else { tr("Lecture des applis…", "Reading the apps…") };
                self.text.draw(&mut self.contenu, x, repere - d + 46.0 * s, t, 14.0 * s, fg, 0.6, &tout);
            }
        }
        // --- Applis et groupes ---
        if let Some(g) = self.groupe.filter(|_| !self.cherche()) {
            if visible(self.cadre) {
                self.groupe_ouvert(&c, g, d, &zone);
            }
        }
        for i in 0..self.tuiles.len() {
            let r = self.tuiles[i].r;
            if visible(r) {
                self.tuile(&c, i, d);
                self.zones.push((zone(r), Act::Tuile(i)));
            }
        }
        // Entre deux applis : où celle qu'on déplace va se poser.
        let depot = match self.glisse.as_ref().map(|g| g.vers.clone()) {
            Some(Cible::Epinglees(rang)) => self.repere_depot(false, |l| matches!(l, Lieu::Epinglee(i) if i >= rang)),
            Some(Cible::Place(_, rang)) => self.repere_depot(true, |l| matches!(l, Lieu::Groupe(_, i) if i >= rang)),
            _ => None,
        };
        if let Some((x, y)) = depot {
            if y - d > -100.0 * s {
                self.contenu.fill_round_rect(x - 1.5 * s, y - d + 12.0 * s, 3.0 * s, taille_icone(&c, s), 1.5 * s, reglages::accent(), 1.0);
            }
        }
        // Où on en est dans la page.
        if max > 0.0 {
            let b = (vue_h * vue_h / self.total).max(40.0 * s);
            let y = (vue_h - b) * d / max;
            self.contenu.fill_round_rect(self.libre.0 + self.libre.2 - 10.0 * s, y + 4.0 * s, 4.0 * s, b - 8.0 * s, 2.0 * s, fg, 0.28);
        }

        // --- Fond, puis le contenu, en fondu sous la recherche ---
        let a = c.lanceur_effet.voile(c.lanceur_opacite) * config::reste(c.lanceur_transparence);
        let v = c.lanceur_couleur.rgb().map(|v| (v as f32 * a) as u32);
        self.canvas.px.fill(((a * 255.0) as u32) << 24 | v[0] << 16 | v[1] << 8 | v[2]);
        if c.lanceur_effet == Effet::VerreTransparent && c.lanceur_transparence < 100 {
            self.canvas.reflets(s);
        }
        let (y0, bord) = (haut as i32, 14.0 * s);
        for y in 0..self.contenu.h {
            let op = if d > 0.5 { ((y as f32 + 1.0) / bord).min(1.0) } else { 1.0 };
            let ligne = (y * self.contenu.w) as usize;
            for x in 0..self.contenu.w {
                let p = self.contenu.px[ligne + x as usize];
                if p != 0 {
                    self.canvas.blend_premul(x, y0 + y, p, op);
                }
            }
        }
        self.entete(fg);
        if let Some(g) = self.glisse.clone() {
            let ti = taille_icone(&c, s);
            if let Some(im) = applis::icone(&g.id) {
                self.canvas.draw_image(&im, (g.x - ti / 2.0) as i32, (g.y - ti / 2.0) as i32, ti as i32, 0.95, &tout);
            }
        }
        self.presenter();
    }

    /// Un bouton arrondi avec un signe, dans le contenu.
    fn pastille(&mut self, zone: R4, r: R4, act: Act, ch: char, t: &str, fg: [u8; 3]) {
        let s = self.s;
        let hot = self.survol == Some(act);
        self.contenu.fill_round_rect(r.0, r.1, r.2, r.3, r.3 / 2.0, fg, if hot { 0.18 } else { 0.09 });
        Self::glyphe(&mut self.icons, &mut self.contenu, ch, r.0 + 21.0 * s, r.1 + r.3 / 2.0, 14.0 * s, fg, 0.9);
        let a = self.text.ascent(13.5 * s);
        self.text.draw(&mut self.contenu, r.0 + 40.0 * s, r.1 + r.3 / 2.0 - a * 0.64, t, 13.5 * s, fg, 0.95, &|_, _| true);
        self.zones.push((zone, act));
    }

    /// Le bord gauche de la première appli qui répond à `f`, ou la fin des siennes.
    fn repere_depot(&self, cadre: bool, f: impl Fn(Lieu) -> bool) -> Option<(f32, f32)> {
        let siennes = || self.tuiles.iter().filter(|t| t.cadre == cadre && if cadre { true } else { matches!(t.lieu, Lieu::Epinglee(_)) });
        let suivante = siennes().find(|t| f(t.lieu)).map(|t| (t.r.0, t.r.1));
        suivante.or_else(|| siennes().last().map(|t| (t.r.0 + t.r.2, t.r.1)))
    }

    /// Dessine une appli ou un groupe fermé.
    fn tuile(&mut self, c: &Config, i: usize, defil: f32) {
        let s = self.s;
        let fg = c.lanceur_couleur.texte();
        let tout = |_: i32, _: i32| true;
        let ti = taille_icone(c, s);
        let t = self.tuiles[i].clone();
        let cherche = self.cherche();
        let y = t.r.1 - defil;
        let survol = self.survol == Some(Act::Tuile(i));
        let choisie = self.choisie == Some(i) || (self.choisie.is_none() && i == 0 && cherche);
        // Une appli va s'y ajouter, ou former un groupe avec celle-ci.
        let vise = t.lieu == Lieu::Liste && self.glisse.as_ref().is_some_and(|g| match &g.vers {
            Cible::Groupe(n) => t.groupe == Some(*n),
            Cible::Avec(id) => t.groupe.is_none() && *id == t.id,
            _ => false,
        });
        if t.lieu == Lieu::Trouve {
            return self.ligne(&t, y, survol, choisie, fg);
        }
        if t.lieu == Lieu::Calcul {
            let r = (t.r.0, y, t.r.2, t.r.3);
            self.contenu.fill_round_rect(r.0, r.1, r.2, r.3, 14.0 * s, fg, if choisie || survol { 0.18 } else { 0.10 });
            Self::glyphe(&mut self.icons, &mut self.contenu, '\u{E8EF}', r.0 + 30.0 * s, r.1 + r.3 / 2.0, 20.0 * s, fg, 0.8);
            let (tx, max) = (r.0 + 58.0 * s, r.2 - 74.0 * s);
            let nom = raccourcir(&mut self.bold, &format!("= {}", t.nom), 24.0 * s, max);
            self.bold.draw(&mut self.contenu, tx, r.1 + 9.0 * s, &nom, 24.0 * s, fg, 1.0, &tout);
            let aide = if choisie { tr("Entrée ou clic : copier le résultat", "Enter or click: copy the result") } else { tr("Clic : copier le résultat", "Click: copy the result") };
            self.text.draw(&mut self.contenu, tx, r.1 + 45.0 * s, aide, 12.0 * s, fg, 0.6, &tout);
            return;
        }
        let k = &mut self.contenu;
        if let Some(g) = t.groupe {
            // Un cadre de deux cases : ses premières applis bien visibles, et son nom en gras.
            let r = (t.r.0 + 4.0 * s, y + 2.0 * s, t.r.2 - 8.0 * s, t.r.3 - 6.0 * s);
            let (coul, a) = if vise { (reglages::accent(), 0.55) } else { (fg, if survol || choisie { 0.20 } else { 0.11 }) };
            k.fill_round_rect(r.0, r.1, r.2, r.3, 16.0 * s, coul, a);
            let ids = &c.lanceur_groupes[g].applis;
            let (p, places) = ((ti * 0.78).round(), 4);
            let montrees = if ids.len() > places { places - 1 } else { ids.len() };
            let e = (r.2 - 20.0 * s - places as f32 * p) / (places - 1) as f32;
            let e = e.min(12.0 * s);
            let n = if ids.len() > places { places } else { montrees } as f32;
            let x0 = r.0 + (r.2 - n * p - (n - 1.0).max(0.0) * e) / 2.0;
            let iy = r.1 + 13.0 * s;
            for (j, id) in ids.iter().take(montrees).enumerate() {
                let x = x0 + j as f32 * (p + e);
                match applis::icone(id) {
                    Some(im) => k.draw_image(&im, x.round() as i32, iy.round() as i32, p as i32, 1.0, &tout),
                    None => k.fill_round_rect(x, iy, p, p, p * 0.22, fg, 0.12),
                }
            }
            if ids.len() > places {
                // Combien d'autres.
                let x = x0 + montrees as f32 * (p + e);
                k.fill_round_rect(x, iy, p, p, p * 0.24, fg, 0.14);
                let (n, px) = (format!("+{}", ids.len() - montrees), 14.0 * s);
                let (tw, a) = (self.bold.measure(&n, px), self.bold.ascent(px));
                self.bold.draw(k, x + (p - tw) / 2.0, iy + p / 2.0 - a * 0.64, &n, px, fg, 0.9, &tout);
            }
            if ids.is_empty() {
                Self::glyphe(&mut self.icons, k, '\u{E8B7}', r.0 + r.2 / 2.0, iy + p / 2.0, p * 0.7, fg, 0.4);
            }
            let px = 14.5 * s;
            let nom = raccourcir(&mut self.bold, &t.nom, px, r.2 - 24.0 * s);
            let tw = self.bold.measure(&nom, px);
            self.bold.draw(k, r.0 + (r.2 - tw) / 2.0, iy + p + (r.1 + r.3 - iy - p - px * 1.33) / 2.0, &nom, px, fg, 1.0, &tout);
            return;
        }
        let prise = self.glisse.as_ref().is_some_and(|g| g.id == t.id && g.de == t.lieu);
        let op = if prise { 0.3 } else { 1.0 };
        if survol || choisie {
            k.fill_round_rect(t.r.0 + 4.0 * s, y + 2.0 * s, t.r.2 - 8.0 * s, t.r.3 - 4.0 * s, 12.0 * s, fg, if choisie { 0.18 } else { 0.11 });
        }
        let (ix, iy) = (t.r.0 + (t.r.2 - ti) / 2.0, y + 10.0 * s);
        if vise {
            let m = 7.0 * s;
            k.fill_round_rect(ix - m, iy - m, ti + 2.0 * m, ti + 2.0 * m, ti * 0.3, reglages::accent(), 0.55);
        }
        match applis::icone(&t.id) {
            Some(im) => k.draw_image(&im, ix as i32, iy as i32, ti as i32, op, &tout),
            None => k.fill_round_rect(ix, iy, ti, ti, ti * 0.22, fg, 0.10 * op),
        }
        for (j, l) in self.text.wrap2(&t.nom, 12.5 * s, t.r.2 - 14.0 * s).iter().enumerate() {
            let lw = self.text.measure(l, 12.5 * s);
            self.text.draw(k, t.r.0 + (t.r.2 - lw) / 2.0, iy + ti + (7.0 + j as f32 * 16.0) * s, l, 12.5 * s, fg, 0.95 * op, &tout);
        }
    }

    /// Un fichier trouvé : son icône, son nom, et où il est.
    fn ligne(&mut self, t: &Tuile, y: f32, survol: bool, choisie: bool, fg: [u8; 3]) {
        let s = self.s;
        let tout = |_: i32, _: i32| true;
        let (x, w, h) = (t.r.0, t.r.2, t.r.3);
        if survol || choisie {
            self.contenu.fill_round_rect(x + 3.0 * s, y + 2.0 * s, w - 6.0 * s, h - 4.0 * s, 10.0 * s, fg, if choisie { 0.18 } else { 0.11 });
        }
        let ti = (32.0 * s).round();
        let (ix, iy) = (x + 12.0 * s, y + (h - ti) / 2.0);
        match recherche::icone(&t.id) {
            Some(im) => self.contenu.draw_image(&im, ix as i32, iy as i32, ti as i32, 1.0, &tout),
            None => self.contenu.fill_round_rect(ix, iy, ti, ti, 7.0 * s, fg, 0.10),
        }
        let (tx, max) = (ix + ti + 12.0 * s, w - ti - 40.0 * s);
        let nom = raccourcir(&mut self.text, &t.nom, 14.0 * s, max);
        self.text.draw(&mut self.contenu, tx, y + 6.5 * s, &nom, 14.0 * s, fg, 1.0, &tout);
        let lieu = raccourcir(&mut self.text, &recherche::emplacement(&t.id), 12.0 * s, max);
        self.text.draw(&mut self.contenu, tx, y + 27.0 * s, &lieu, 12.0 * s, fg, 0.6, &tout);
    }

    /// Le cadre du groupe ouvert, parmi les applis : son nom, son menu, et de quoi le refermer.
    fn groupe_ouvert(&mut self, c: &Config, g: usize, d: f32, zone: &dyn Fn(R4) -> R4) {
        let s = self.s;
        let fg = c.lanceur_couleur.texte();
        let tout = |_: i32, _: i32| true;
        let r = self.cadre;
        let vise = matches!(self.glisse.as_ref().map(|g| &g.vers), Some(Cible::Place(..)));
        self.contenu.fill_round_rect(r.0, r.1 - d, r.2, r.3, 16.0 * s, fg, if vise { 0.19 } else { 0.11 });
        self.zones.push((zone(r), Act::Cadre));
        // Le nom : un clic pour le changer.
        let (nr, px) = ((r.0 + 10.0 * s, r.1 + 10.0 * s, r.2 - 92.0 * s, 36.0 * s), 17.0 * s);
        let ty = nr.1 - d + 6.5 * s;
        if let Some(t) = &self.renomme {
            self.contenu.fill_round_rect(nr.0, nr.1 - d, nr.2, nr.3, 9.0 * s, fg, 0.12);
            let vide = t.is_empty();
            let montre = if vide { tr("Nom du groupe", "Group name") } else { t };
            self.bold.draw(&mut self.contenu, nr.0 + 12.0 * s, ty, montre, px, fg, if vide { 0.45 } else { 1.0 }, &tout);
            let x = nr.0 + 13.0 * s + if vide { 0.0 } else { self.bold.measure(t, px) };
            self.contenu.fill_round_rect(x, ty + 2.0 * s, 1.5 * s, 20.0 * s, 0.0, fg, 0.9);
        } else {
            if self.survol == Some(Act::Nom) {
                self.contenu.fill_round_rect(nr.0, nr.1 - d, nr.2, nr.3, 9.0 * s, fg, 0.08);
            }
            let t = raccourcir(&mut self.bold, &c.lanceur_groupes[g].nom, px, nr.2 - 24.0 * s);
            self.bold.draw(&mut self.contenu, nr.0 + 12.0 * s, ty, &t, px, fg, 1.0, &tout);
        }
        self.zones.push((zone(nr), Act::Nom));
        for (i, (act, ch)) in [(Act::Replier, '\u{E70E}'), (Act::MenuGroupe, '\u{E712}')].into_iter().enumerate() {
            let m = (r.0 + r.2 - (42.0 + i as f32 * 36.0) * s, r.1 + 12.0 * s, 32.0 * s, 32.0 * s);
            if self.survol == Some(act) {
                self.contenu.fill_round_rect(m.0, m.1 - d, m.2, m.3, 9.0 * s, fg, 0.14);
            }
            Self::glyphe(&mut self.icons, &mut self.contenu, ch, m.0 + m.2 / 2.0, m.1 - d + m.3 / 2.0, 14.0 * s, fg, 0.8);
            self.zones.push((zone(m), act));
        }
        if c.lanceur_groupes[g].applis.is_empty() {
            let t = tr("Fais glisser des applis ici", "Drag apps here");
            let tw = self.text.measure(t, 13.5 * s);
            self.text.draw(&mut self.contenu, r.0 + (r.2 - tw) / 2.0, r.1 - d + r.3 / 2.0 + 14.0 * s, t, 13.5 * s, fg, 0.55, &tout);
        }
    }

    /// La recherche au milieu, les raccourcis du PC à droite.
    fn entete(&mut self, fg: [u8; 3]) {
        let s = self.s;
        let tout = |_: i32, _: i32| true;
        let (lx, ly, lw, _) = self.libre;
        let w = (440.0 * s).min(lw - 460.0 * s).max(220.0 * s);
        let r = (lx + (lw - w) / 2.0, ly + 28.0 * s, w, 44.0 * s);
        let cy = r.1 + r.3 / 2.0;
        self.canvas.fill_round_rect(r.0, r.1, r.2, r.3, r.3 / 2.0, fg, 0.12);
        Self::glyphe(&mut self.icons, &mut self.canvas, '\u{E721}', r.0 + 24.0 * s, cy, 15.0 * s, fg, 0.75);
        self.zones.push((r, Act::Recherche));
        let (tx, px) = (r.0 + 44.0 * s, 15.0 * s);
        let vide = self.recherche.is_empty();
        let mut t: String = if vide { if config::get().lanceur_fichiers { tr("Chercher une appli ou un fichier", "Search for an app or a file") } else { tr("Tape pour chercher une appli", "Type to search for an app") }.into() } else { self.recherche.clone() };
        while !vide && t.chars().count() > 1 && self.text.measure(&t, px) > r.2 - 92.0 * s {
            t.remove(0); // on garde la fin, là où on écrit
        }
        self.text.draw(&mut self.canvas, tx, r.1 + 11.5 * s, &t, px, fg, if vide { 0.55 } else { 1.0 }, &tout);
        if self.renomme.is_none() {
            let x = tx + if vide { -2.0 * s } else { self.text.measure(&t, px) + 1.0 * s };
            self.canvas.fill_round_rect(x, r.1 + 12.0 * s, 1.5 * s, 20.0 * s, 0.0, fg, 0.8);
        }
        if !vide {
            let b = (r.0 + r.2 - 40.0 * s, r.1 + 6.0 * s, 32.0 * s, 32.0 * s);
            if self.survol == Some(Act::Effacer) {
                self.canvas.fill_round_rect(b.0, b.1, b.2, b.3, b.3 / 2.0, fg, 0.14);
            }
            Self::glyphe(&mut self.icons, &mut self.canvas, '\u{E711}', b.0 + b.2 / 2.0, cy, 11.0 * s, fg, 0.8);
            self.zones.push((b, Act::Effacer));
        }
        let boutons = [
            (Act::Dossiers, '\u{EC50}', tr("Explorateur", "File Explorer")),
            (Act::Parametres, '\u{E713}', tr("Paramètres de Windows", "Windows settings")),
            (Act::Personnaliser, '\u{E771}', tr("Personnaliser cette vue", "Customize this view")),
            (Act::Alimentation, '\u{E7E8}', tr("Alimentation", "Power")),
        ];
        let (d, pas) = (44.0 * s, 52.0 * s);
        for (i, (act, ch, nom)) in boutons.into_iter().enumerate() {
            let b = (lx + lw - 36.0 * s - d - (3 - i) as f32 * pas, r.1, d, d);
            let hot = self.survol == Some(act);
            self.canvas.fill_round_rect(b.0, b.1, d, d, d / 2.0, fg, if hot { 0.22 } else { 0.10 });
            Self::glyphe(&mut self.icons, &mut self.canvas, ch, b.0 + d / 2.0, cy, 17.0 * s, fg, 0.95);
            self.zones.push((b, act));
            if hot {
                let tw = self.text.measure(nom, 12.5 * s);
                let x = (b.0 + (d - tw) / 2.0).min(lx + lw - 20.0 * s - tw);
                self.text.draw(&mut self.canvas, x, b.1 + d + 3.0 * s, nom, 12.5 * s, fg, 0.9, &tout);
            }
        }
    }

    fn presenter(&self) {
        let (w, h) = (self.canvas.w, self.canvas.h);
        unsafe {
            if self.surface.bits.is_null() || self.hwnd.is_invalid() {
                return;
            }
            std::ptr::copy_nonoverlapping(self.canvas.px.as_ptr(), self.surface.bits, (w * h) as usize);
            let dc = GetDC(self.hwnd);
            let _ = BitBlt(dc, 0, 0, w, h, self.surface.dc, 0, 0, SRCCOPY);
            ReleaseDC(self.hwnd, dc);
        }
    }

    fn sous(&self, x: f32, y: f32) -> Option<Act> {
        self.zones.iter().rev().find(|(r, _)| dans(*r, x, y)).map(|z| z.1)
    }

    fn defiler(&mut self, dy: f32) {
        let max = (self.total - self.zone_contenu().1).max(0.0);
        self.vise = (self.vise + dy).clamp(0.0, max);
        self.animer();
    }

    fn animer(&mut self) {
        if !std::mem::replace(&mut self.minuterie, true) {
            unsafe { SetTimer(self.hwnd, ANIM, 15, None) };
        }
    }

    fn tick(&mut self) {
        // Près d'un bord avec une appli à la souris : la page défile.
        let (haut, h) = self.zone_contenu();
        let bord = 70.0 * self.s;
        let pousse = self.glisse.as_ref().map_or(0.0, |g| if g.y < haut + bord { -1.0 } else if g.y > haut + h - bord { 1.0 } else { 0.0 });
        if pousse != 0.0 {
            let max = (self.total - h).max(0.0);
            self.vise = (self.vise + pousse * 16.0 * self.s).clamp(0.0, max);
        }
        let ecart = self.vise - self.defil;
        self.defil = if ecart.abs() < 0.6 { self.vise } else { self.defil + ecart * 0.28 };
        if pousse != 0.0 {
            self.viser();
        }
        self.dessiner(); // (peut finir un mouvement)
        if ecart.abs() < 0.6 && self.glisse.is_none() && self.mouvement.is_none() {
            self.minuterie = false;
            unsafe {
                let _ = KillTimer(self.hwnd, ANIM);
            }
        }
    }

    /// Ce qu'il y a sous l'appli déplacée.
    fn viser(&mut self) {
        let (haut, _) = self.zone_contenu();
        let Some(g) = &self.glisse else { return };
        let (x, y) = (g.x, g.y);
        // Le rang avant la première appli dont on n'a pas dépassé le milieu, dans l'ordre de lecture.
        let rang = |l: &mut dyn Iterator<Item = (&Tuile, usize)>, y: f32| {
            let mut fin = 0;
            for (t, i) in l {
                if y < t.r.1 || (y < t.r.1 + t.r.3 && x < t.r.0 + t.r.2 / 2.0) {
                    return i;
                }
                fin = i + 1;
            }
            fin
        };
        let y = y - haut + self.defil;
        let vers = if let Some(n) = self.groupe.filter(|_| dans(self.cadre, x, y)) {
            let mut l = self.tuiles.iter().filter_map(|t| match t.lieu {
                Lieu::Groupe(_, i) if t.cadre => Some((t, i)),
                _ => None,
            });
            Cible::Place(n, rang(&mut l, y))
        } else if dans(self.epinglees, x, y) {
            let mut l = self.tuiles.iter().filter_map(|t| match t.lieu {
                Lieu::Epinglee(i) => Some((t, i)),
                _ => None,
            });
            Cible::Epinglees(rang(&mut l, y))
        } else {
            // Sur un groupe, ou sur l'icône d'une appli (pas juste à côté).
            let sur = |t: &&Tuile| {
                let m = if t.groupe.is_some() { 0.04 } else { 0.2 };
                t.lieu == Lieu::Liste && x > t.r.0 + t.r.2 * m && x < t.r.0 + t.r.2 * (1.0 - m) && y > t.r.1 && y < t.r.1 + t.r.3 * 0.9
            };
            match self.tuiles.iter().find(sur) {
                Some(Tuile { groupe: Some(n), .. }) => Cible::Groupe(*n),
                Some(t) if t.id != g.id => Cible::Avec(t.id.clone()),
                _ => Cible::Liste,
            }
        };
        if let Some(g) = &mut self.glisse {
            g.vers = vers;
        }
    }

    /// Passe à l'appli voisine dans cette direction.
    fn voisine(&mut self, dx: i32, dy: i32) {
        // Dans l'ordre de lecture ; les applis du groupe ouvert se suivent, à la place de son cadre.
        let coin = |i: usize| if self.tuiles[i].cadre { self.cadre } else { self.tuiles[i].r };
        let mut miennes: Vec<usize> = (0..self.tuiles.len()).collect();
        miennes.sort_by(|&a, &b| {
            let (a, b) = (coin(a), coin(b));
            // (le cadre commence un peu plus bas que sa case)
            if (a.1 - b.1).abs() > 5.0 * self.s { a.1.total_cmp(&b.1) } else { a.0.total_cmp(&b.0) }
        });
        // On commence par le groupe qu'on vient d'ouvrir.
        let Some(&premiere) = miennes.iter().find(|i| self.tuiles[**i].cadre).or(miennes.first()) else { return };
        let cherche = self.cherche();
        let Some(i) = self.choisie.filter(|i| miennes.contains(i)).or(cherche.then_some(premiere)) else {
            self.choisie = Some(premiere);
            return self.montrer(premiere);
        };
        let centre = |t: &Tuile| (t.r.0 + t.r.2 / 2.0, t.r.1 + t.r.3 / 2.0);
        let (x, y) = centre(&self.tuiles[i]);
        let mieux = miennes
            .iter()
            .filter_map(|&j| {
                let (tx, ty) = centre(&self.tuiles[j]);
                let (ex, ey) = (tx - x, ty - y);
                let (avance, cote) = (ey * dy as f32, ex.abs());
                (avance > 1.0).then_some((avance + cote, j))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0));
        let rang = miennes.iter().position(|j| *j == i).unwrap_or(0);
        let j = match mieux {
            _ if dx > 0 => miennes[(rang + 1).min(miennes.len() - 1)],
            _ if dx < 0 => miennes[rang.saturating_sub(1)],
            Some((_, j)) => j,
            None => i,
        };
        self.choisie = Some(j);
        self.montrer(j);
    }

    fn montrer(&mut self, i: usize) {
        let (r, h) = (self.tuiles[i].r, self.zone_contenu().1);
        let marge = 50.0 * self.s;
        self.vise = self.vise.max(r.1 + r.3 + 12.0 * self.s - h).min((r.1 - marge).max(0.0));
        self.animer();
    }

    fn ouvrir_groupe(&mut self, g: usize, renommer: bool) {
        self.retenir_places();
        self.finir_renommer(true);
        (self.groupe, self.choisie, self.survol) = (Some(g), None, None);
        self.recherche.clear();
        self.chercher_fichiers();
        self.renomme = renommer.then(String::new);
        self.dessiner();
        // En entier à l'écran, son nom d'abord. (Sa taille finale, pas celle du mouvement.)
        let mouvement = self.mouvement.take();
        self.ranger(&config::get());
        let (r, h, m) = (self.cadre, self.zone_contenu().1, 14.0 * self.s);
        self.mouvement = mouvement;
        self.vise = self.vise.max(r.1 + r.3 + m - h).min((r.1 - m).max(0.0));
        self.dessiner();
        if self.vise != self.defil {
            self.animer();
        }
    }

    fn fermer_groupe(&mut self) {
        self.retenir_places();
        self.finir_renommer(true);
        let (g, clavier) = (self.groupe, self.choisie.is_some());
        (self.groupe, self.choisie, self.survol) = (None, None, None);
        self.dessiner();
        if clavier {
            // Au clavier, on continue depuis ce groupe.
            self.choisie = self.tuiles.iter().position(|t| t.groupe.is_some() && t.groupe == g);
            self.dessiner();
        }
    }

    /// Le nom tapé est gardé ; vide, le groupe garde l'ancien.
    fn finir_renommer(&mut self, garder: bool) {
        let (Some(t), Some(g)) = (self.renomme.take(), self.groupe) else { return };
        let t = t.trim().to_string();
        if garder && !t.is_empty() {
            config::update(|c| {
                if let Some(x) = c.lanceur_groupes.get_mut(g) {
                    x.nom = t;
                }
            });
        }
    }

    /// Pose l'appli déplacée. Un nouveau groupe s'ouvre, prêt à être nommé.
    fn lacher(&mut self) {
        let Some(g) = self.glisse.take() else { return };
        let mut neuf = None;
        config::update(|c| {
            let nom = nom_provisoire(c);
            neuf = deposer(c, &g.id, g.de, &g.vers, nom);
        });
        match neuf {
            Some(n) => self.ouvrir_groupe(n, true),
            None => self.dessiner(),
        }
    }
}

fn dans(r: R4, x: f32, y: f32) -> bool {
    x >= r.0 && x < r.0 + r.2 && y >= r.1 && y < r.1 + r.3
}

fn raccourcir(t: &mut Text, s: &str, px: f32, max: f32) -> String {
    if t.measure(s, px) <= max {
        return s.to_string();
    }
    let mut c: Vec<char> = s.chars().collect();
    while c.len() > 1 {
        c.pop();
        let essai = format!("{}…", c.iter().collect::<String>().trim_end());
        if t.measure(&essai, px) <= max {
            return essai;
        }
    }
    "…".into()
}

// ---------------------------------------------------------------------------
// Actions

fn lancer(id: &str) {
    fermer();
    bureau::ouvrir(&format!("shell:AppsFolder\\{id}"), "");
}

fn lancer_admin(id: &str) {
    admin(format!("shell:AppsFolder\\{id}"));
}

/// Avec les droits d'administrateur : Windows pose la question.
fn admin(cible: String) {
    use windows::Win32::UI::Shell::ShellExecuteW;
    let p: Vec<u16> = cible.encode_utf16().chain([0]).collect();
    fermer();
    std::thread::spawn(move || unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
        ShellExecuteW(HWND::default(), w!("runas"), PCWSTR(p.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
        windows::Win32::System::Com::CoUninitialize();
    });
}

/// Crée un groupe, avec cette appli dedans, et l'ouvre pour taper son nom.
fn nouveau_groupe(appli: Option<&str>) {
    config::update(|c| {
        let nom = nom_provisoire(c);
        c.lanceur_groupes.push(Groupe { nom, applis: Vec::new() });
        if let Some(a) = appli {
            let n = c.lanceur_groupes.len() - 1;
            grouper(&mut c.lanceur_groupes, a, n, 0);
        }
    });
    let n = config::get().lanceur_groupes.len() - 1;
    with(|v| v.ouvrir_groupe(n, true));
}

fn redessiner() {
    with(|v| v.dessiner());
}

fn point_souris() -> POINT {
    let mut p = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    p
}

fn agir(a: Act) {
    match a {
        Act::Tuile(i) => match with(|v| v.tuiles.get(i).cloned()).flatten() {
            Some(Tuile { groupe: Some(g), .. }) => {
                with(|v| v.ouvrir_groupe(g, false));
            }
            Some(t) if t.lieu == Lieu::Trouve => {
                fermer();
                stash::open(Path::new(&t.id));
            }
            Some(t) if t.lieu == Lieu::Calcul => {
                if let Some(h) = with(|v| v.hwnd) {
                    extras::copier(h, t.id);
                }
                fermer();
            }
            Some(t) => lancer(&t.id),
            None => {}
        },
        Act::NouveauGroupe => nouveau_groupe(None),
        Act::Recherche | Act::Cadre => {}
        Act::Replier => {
            with(|v| v.fermer_groupe());
        }
        Act::Nom => {
            with(|v| {
                if v.renomme.is_none() {
                    v.renomme = v.groupe.and_then(|g| config::get().lanceur_groupes.get(g).map(|x| x.nom.clone()));
                    v.dessiner();
                }
            });
        }
        Act::MenuGroupe => {
            if let Some(g) = with(|v| v.groupe).flatten() {
                menu_groupe(g);
            }
        }
        Act::Effacer => {
            with(|v| {
                v.effacer_recherche();
                v.dessiner();
            });
        }
        Act::Fichiers => {
            let t = with(|v| v.recherche.trim().to_string()).unwrap_or_default();
            fermer();
            bureau::ouvrir(&adresse_recherche(&t), "");
        }
        Act::Web => {
            let t = with(|v| v.recherche.trim().to_string()).unwrap_or_default();
            if let Some((_, adresse)) = moteur(config::get().lanceur_web).filter(|_| !t.is_empty()) {
                fermer();
                bureau::ouvrir(&format!("{adresse}{}", coder(&t)), "");
            }
        }
        Act::Dossiers => {
            fermer();
            extras::run("explorer.exe");
        }
        Act::Parametres => {
            fermer();
            extras::open_uri(w!("ms-settings:"));
        }
        Act::Personnaliser => {
            fermer();
            reglages::open_tab(reglages::onglet::APPLIS);
        }
        Act::Alimentation => menu_alimentation(),
    }
}

/// La recherche de fichiers de l'Explorateur.
fn adresse_recherche(t: &str) -> String {
    format!("search-ms:query={}", coder(t))
}

fn coder(t: &str) -> String {
    t.bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// Son nom, et l'adresse à compléter par ce qu'on cherche.
fn moteur(m: MoteurWeb) -> Option<(&'static str, &'static str)> {
    match m {
        MoteurWeb::Aucun => None,
        MoteurWeb::Google => Some(("Google", "https://www.google.com/search?q=")),
        MoteurWeb::Bing => Some(("Bing", "https://www.bing.com/search?q=")),
        MoteurWeb::DuckDuckGo => Some(("DuckDuckGo", "https://duckduckgo.com/?q=")),
        MoteurWeb::Qwant => Some(("Qwant", "https://www.qwant.com/?q=")),
    }
}

fn menu_appli(i: usize) {
    let Some((h, t, ecran)) = with(|v| v.tuiles.get(i).cloned().map(|t| (v.hwnd, t, v.ecran.clone()))).flatten() else { return };
    if let Some(g) = t.groupe {
        return menu_groupe(g);
    }
    if t.lieu == Lieu::Trouve {
        return menu_trouve(h, &t, &ecran);
    }
    if t.lieu == Lieu::Calcul {
        return;
    }
    let c = config::get();
    let sien = c.lanceur_groupes.iter().position(|g| g.applis.contains(&t.id));
    let mut groupes: Vec<Entry> = c.lanceur_groupes.iter().enumerate().map(|(n, g)| Entry::Item(100 + n as u32, &g.nom, sien == Some(n))).collect();
    if !groupes.is_empty() {
        groupes.push(Entry::Sep);
    }
    groupes.push(Entry::Item(99, tr("Nouveau groupe…", "New group…"), false));
    let epinglee = c.lanceur_epingles.contains(&t.id);
    let programme = applis::programme(&t.id);
    let mut e = vec![Entry::Item(1, tr("Ouvrir", "Open"), false)];
    if programme.is_some() {
        e.push(Entry::Item(2, tr("Exécuter en tant qu'administrateur", "Run as administrator"), false));
        e.push(Entry::Item(3, tr("Ouvrir l'emplacement du fichier", "Open file location"), false));
    }
    e.push(Entry::Sep);
    e.push(Entry::Item(4, if epinglee { tr("Désépingler", "Unpin") } else { tr("Épingler en haut", "Pin at the top") }, false));
    e.push(Entry::Sub(tr("Mettre dans un groupe", "Put in a group"), groupes));
    if sien.is_some() {
        e.push(Entry::Item(8, tr("Sortir du groupe", "Take out of the group"), false));
    }
    e.push(Entry::Item(5, tr("Garder dans le dock", "Keep in the dock"), false));
    // (L'îlot ne fait que la lancer : son identifiant suffit, avec son vrai nom et son icône.)
    let sur_ilot = dock::epingle_store(&t.id);
    if c.ilot {
        e.push(Entry::Sub(tr("Épingler sur l'îlot", "Pin to the island"), ilot::menu_epingler(&sur_ilot, 20)));
    }
    e.push(Entry::Sep);
    e.push(Entry::Item(6, tr("Masquer de la liste", "Hide from the list"), false));
    e.push(Entry::Item(7, tr("Désinstaller…", "Uninstall…"), false));
    match enclos::show_menu(h, &e) {
        1 => return lancer(&t.id),
        2 => return lancer_admin(&t.id),
        3 => {
            fermer();
            return stash::reveal(Path::new(&programme.unwrap_or_default()));
        }
        4 => config::update(|c| if epinglee { c.lanceur_epingles.retain(|a| *a != t.id) } else { placer(&mut c.lanceur_epingles, &t.id, usize::MAX) }),
        5 => return dock::garder_appli(&ecran, &t.id, programme),
        n @ 20..=22 => return ilot::epingler(&sur_ilot, n as usize - 20),
        6 => {
            config::update(|c| {
                c.lanceur_groupes.iter_mut().for_each(|g| g.applis.retain(|a| *a != t.id));
                c.lanceur_epingles.retain(|a| *a != t.id);
                c.lanceur_masquees.push(t.id.clone());
            });
            reglages::refresh();
        }
        7 => {
            fermer();
            return extras::open_uri(w!("ms-settings:appsfeatures"));
        }
        8 => config::update(|c| c.lanceur_groupes.iter_mut().for_each(|g| g.applis.retain(|a| *a != t.id))),
        99 => return nouveau_groupe(Some(&t.id)),
        n if n >= 100 => config::update(|c| grouper(&mut c.lanceur_groupes, &t.id, n as usize - 100, usize::MAX)),
        _ => return,
    }
    redessiner();
}

fn menu_trouve(h: HWND, t: &Tuile, ecran: &str) {
    let p = Path::new(&t.id);
    let est = |l: &[&str]| p.extension().is_some_and(|x| l.iter().any(|e| x.eq_ignore_ascii_case(e)));
    let mut e = vec![Entry::Item(1, tr("Ouvrir", "Open"), false)];
    if est(&["exe", "msc"]) {
        e.push(Entry::Item(2, tr("Exécuter en tant qu'administrateur", "Run as administrator"), false));
    }
    e.push(Entry::Item(3, tr("Ouvrir l'emplacement du fichier", "Open file location"), false));
    e.push(Entry::Sep);
    e.push(Entry::Item(4, tr("Copier le chemin", "Copy the path"), false));
    if est(&["exe", "lnk", "url"]) {
        e.push(Entry::Item(5, tr("Garder dans le dock", "Keep in the dock"), false));
        if config::get().ilot {
            e.push(Entry::Sub(tr("Épingler sur l'îlot", "Pin to the island"), ilot::menu_epingler(&t.id, 20)));
        }
    }
    match enclos::show_menu(h, &e) {
        1 => {
            fermer();
            stash::open(p);
        }
        2 => admin(t.id.clone()),
        3 => {
            fermer();
            stash::reveal(p);
        }
        4 => extras::copier(h, t.id.clone()),
        5 => dock::garder_appli(ecran, "", Some(t.id.clone())),
        n @ 20..=22 => ilot::epingler(&t.id, n as usize - 20),
        _ => {}
    }
}

fn menu_groupe(g: usize) {
    let Some(h) = with(|v| v.hwnd) else { return };
    let e = [
        Entry::Item(1, tr("Renommer", "Rename"), false),
        Entry::Sep,
        Entry::Item(2, tr("Supprimer le groupe", "Delete the group"), false),
        Entry::Off(tr("Ses applis retournent dans la liste.", "Its apps go back to the list.")),
    ];
    match enclos::show_menu(h, &e) {
        1 => {
            if with(|v| v.groupe) != Some(Some(g)) {
                with(|v| v.ouvrir_groupe(g, false));
            }
            agir(Act::Nom);
        }
        2 => {
            config::update(|c| {
                if g < c.lanceur_groupes.len() {
                    c.lanceur_groupes.remove(g);
                }
            });
            with(|v| {
                v.retenir_places();
                (v.renomme, v.groupe) = (None, None);
                v.dessiner();
            });
        }
        _ => {}
    }
}

fn menu_fond() {
    let Some(h) = with(|v| v.hwnd) else { return };
    let masquees = config::get().lanceur_masquees.len();
    let remontrer = format!("{} ({masquees})", tr("Remontrer les applis masquées", "Show hidden apps again"));
    let mut e = vec![Entry::Item(1, tr("Nouveau groupe…", "New group…"), false)];
    if masquees > 0 {
        e.push(Entry::Item(2, &remontrer, false));
    }
    e.push(Entry::Sep);
    e.push(Entry::Item(3, tr("Réglages de cette vue…", "Settings of this view…"), false));
    e.push(Entry::Item(4, tr("Reprendre le menu Démarrer de Windows", "Go back to the Windows Start menu"), false));
    match enclos::show_menu(h, &e) {
        1 => nouveau_groupe(None),
        2 => {
            config::update(|c| c.lanceur_masquees.clear());
            redessiner();
            reglages::refresh();
        }
        3 => agir(Act::Personnaliser),
        4 => {
            config::update(|c| c.lanceur = false);
            config_changed();
            reglages::refresh();
        }
        _ => {}
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Courant {
    Verrouiller,
    Veille,
    Deconnecter,
    Redemarrer,
    Arreter,
}

impl Courant {
    /// Les options de shutdown.exe. Jamais `/f` : Windows laisse chaque appli demander
    /// d'enregistrer. `/hybrid` : l'arrêt normal du menu Démarrer (démarrage rapide).
    fn options(self) -> Option<&'static [&'static str]> {
        match self {
            Courant::Deconnecter => Some(&["/l"]),
            Courant::Redemarrer => Some(&["/r", "/t", "0"]),
            Courant::Arreter => Some(&["/s", "/hybrid", "/t", "0"]),
            _ => None,
        }
    }

    fn faire(self) {
        journal::log(&format!("Alimentation : {self:?}"));
        match self {
            Courant::Verrouiller => extras::lock_pc(),
            Courant::Veille => {
                // (Hors de ce fil : l'appel ne revient qu'au réveil.)
                std::thread::spawn(|| unsafe {
                    let _ = windows::Win32::System::Power::SetSuspendState(false, false, false);
                });
            }
            _ => {
                use std::os::windows::process::CommandExt;
                if let Err(e) = std::process::Command::new("shutdown.exe").args(self.options().unwrap_or(&[])).creation_flags(0x0800_0000).spawn() {
                    journal::log(&format!("Alimentation : refusé ({e})"));
                }
            }
        }
    }
}

fn menu_alimentation() {
    let Some(h) = with(|v| v.hwnd) else { return };
    let e = [
        Entry::Item(1, tr("Verrouiller", "Lock"), false),
        Entry::Item(2, tr("Mettre en veille", "Sleep"), false),
        Entry::Item(3, tr("Se déconnecter", "Sign out"), false),
        Entry::Sep,
        Entry::Item(4, tr("Redémarrer", "Restart"), false),
        Entry::Item(5, tr("Arrêter", "Shut down"), false),
    ];
    let quoi = match enclos::show_menu_en(h, &e, (point_souris(), TPM_LEFTALIGN)) {
        1 => Courant::Verrouiller,
        2 => Courant::Veille,
        3 => Courant::Deconnecter,
        4 => Courant::Redemarrer,
        5 => Courant::Arreter,
        _ => return,
    };
    fermer();
    quoi.faire();
}

// ---------------------------------------------------------------------------
// Fenêtre

fn pt(lp: LPARAM) -> (f32, f32) {
    ((lp.0 & 0xFFFF) as i16 as f32, ((lp.0 >> 16) & 0xFFFF) as i16 as f32)
}

/// Les menus et ce qui ferme la vue se font après le message en cours.
fn plus_tard(hwnd: HWND, a: Act, droit: bool) {
    A_FAIRE.with(|f| f.set(Some((a, droit))));
    unsafe {
        let _ = PostMessageW(hwnd, WM_DIFFERE, WPARAM(0), LPARAM(0));
    }
}

fn touche(hwnd: HWND, k: VIRTUAL_KEY) -> bool {
    let renomme = with(|v| v.renomme.is_some()).unwrap_or(false);
    match k {
        VK_ESCAPE => {
            let fini = with(|v| {
                if v.glisse.take().is_some() {
                    v.appui = None;
                } else if v.renomme.is_some() {
                    v.finir_renommer(false);
                } else if v.groupe.is_some() {
                    v.fermer_groupe();
                } else if !v.recherche.is_empty() {
                    v.effacer_recherche();
                } else {
                    return true;
                }
                v.dessiner();
                false
            });
            if fini == Some(true) {
                fermer();
            }
        }
        VK_RETURN if renomme => {
            with(|v| {
                v.finir_renommer(true);
                v.dessiner();
            });
        }
        // Ctrl + Entrée : sur le web.
        VK_RETURN if unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0 => {
            if with(|v| v.cherche()) == Some(true) {
                plus_tard(hwnd, Act::Web, false);
            }
        }
        VK_RETURN => {
            let i = with(|v| v.choisie.or((v.cherche() && !v.tuiles.is_empty()).then_some(0))).flatten();
            match i {
                Some(i) => plus_tard(hwnd, Act::Tuile(i), false),
                None if with(|v| v.cherche()) == Some(true) => plus_tard(hwnd, Act::Fichiers, false),
                None => {}
            }
        }
        VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN | VK_TAB if !renomme => {
            with(|v| match k {
                VK_LEFT => v.voisine(-1, 0),
                VK_UP => v.voisine(0, -1),
                VK_DOWN => v.voisine(0, 1),
                _ => v.voisine(1, 0),
            });
        }
        VK_PRIOR | VK_NEXT => {
            with(|v| {
                let h = v.zone_contenu().1 * 0.85;
                v.defiler(if k == VK_PRIOR { -h } else { h });
            });
        }
        VK_APPS => {
            if let Some(i) = with(|v| v.choisie).flatten() {
                plus_tard(hwnd, Act::Tuile(i), true);
            }
        }
        _ => return false,
    }
    true
}

fn taper(hwnd: HWND, c: u32) {
    let presse = if c == 22 { extras::clipboard_text(hwnd) } else { None };
    with(|v| {
        let t = match &mut v.renomme {
            Some(t) => t,
            None => &mut v.recherche,
        };
        let avant = t.clone();
        match c {
            8 => {
                t.pop();
            }
            127 => t.truncate(t.trim_end().rfind(' ').map_or(0, |i| i + 1)), // Ctrl + Retour arrière
            22 => t.extend(presse.unwrap_or_default().chars().filter(|c| !c.is_control()).take(60)),
            _ if t.chars().count() < 60 => t.extend(char::from_u32(c).filter(|c| !c.is_control())),
            _ => {}
        }
        if *t != avant {
            if v.renomme.is_none() {
                // Taper cherche parmi toutes les applis : le groupe ouvert se referme.
                (v.choisie, v.defil, v.vise, v.groupe) = (None, 0.0, 0.0, None);
                v.chercher_fichiers();
            }
            v.dessiner();
        }
    });
}

extern "system" fn proc_(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_NCCALCSIZE if wp.0 != 0 => LRESULT(0),
            WM_WINDOWPOSCHANGED => {
                crate::verre::suivre(hwnd);
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_DESTROY => {
                crate::verre::retirer(hwnd);
                LRESULT(0)
            }
            WM_NCACTIVATE => DefWindowProcW(hwnd, msg, WPARAM(1), LPARAM(-1)), // garde le verre
            WM_NCPAINT => LRESULT(0),
            WM_ERASEBKGND => LRESULT(1),
            WM_NCHITTEST => LRESULT(HTCLIENT as isize), // pas de bords à tirer
            WM_PAINT => {
                let _ = ValidateRect(hwnd, None);
                with(|v| v.presenter());
                LRESULT(0)
            }
            WM_ACTIVATE if (wp.0 & 0xFFFF) as u32 == WA_INACTIVE => {
                let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                LRESULT(0)
            }
            WM_CLOSE => {
                if with(|v| v.hwnd) == Some(hwnd) {
                    with(|v| v.finir_renommer(true));
                    fermer();
                }
                LRESULT(0)
            }
            WM_DISPLAYCHANGE | WM_DPICHANGED => {
                let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                LRESULT(0)
            }
            WM_APPLIS => {
                // (Les rangs changent quand la liste arrive.)
                with(|v| {
                    if v.glisse.is_none() {
                        v.dessiner();
                    }
                });
                LRESULT(0)
            }
            WM_TROUVES => {
                with(|v| v.recevoir_trouves());
                LRESULT(0)
            }
            WM_TIMER => {
                with(|v| v.tick());
                LRESULT(0)
            }
            WM_DIFFERE => {
                match A_FAIRE.with(|f| f.take()) {
                    Some((Act::Tuile(i), true)) => menu_appli(i),
                    Some((Act::Nom | Act::MenuGroupe | Act::Replier | Act::Cadre, true)) => agir(Act::MenuGroupe),
                    Some((_, true)) => menu_fond(),
                    Some((a, false)) => agir(a),
                    None => {}
                }
                with(|v| v.recevoir_en_retard());
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let (x, y) = pt(lp);
                with(|v| {
                    if let Some((Act::Tuile(i), x0, y0)) = v.appui {
                        if v.glisse.is_none() && wp.0 & 1 != 0 && (x - x0).abs().max((y - y0).abs()) > 7.0 * v.s {
                            // On emporte l'appli ; on revient à la page si on cherchait.
                            if let Some(t) = v.tuiles.get(i).cloned().filter(|t| t.groupe.is_none() && !matches!(t.lieu, Lieu::Trouve | Lieu::Calcul)) {
                                v.finir_renommer(true);
                                let vers = match t.lieu {
                                    Lieu::Groupe(g, i) if t.cadre => Cible::Place(g, i),
                                    _ => Cible::Liste,
                                };
                                v.glisse = Some(Glisse { id: t.id, de: t.lieu, vers, x, y });
                                if !v.recherche.is_empty() {
                                    v.effacer_recherche();
                                    v.dessiner();
                                }
                                v.animer();
                            }
                        }
                    }
                    if let Some(g) = &mut v.glisse {
                        (g.x, g.y) = (x, y);
                        v.viser();
                        return;
                    }
                    let a = v.sous(x, y);
                    if a != v.survol {
                        v.survol = a;
                        v.dessiner();
                    }
                    let mut tme = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                    let _ = TrackMouseEvent(&mut tme);
                });
                LRESULT(0)
            }
            WM_MOUSELEAVE_ => {
                with(|v| {
                    if v.survol.take().is_some() {
                        v.dessiner();
                    }
                });
                LRESULT(0)
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                let (x, y) = pt(lp);
                with(|v| {
                    let a = v.sous(x, y);
                    // Un clic ailleurs que sur le nom qu'on tape le valide.
                    if v.renomme.is_some() && a != Some(Act::Nom) {
                        v.finir_renommer(true);
                        v.dessiner();
                    }
                    v.appui = Some((a.unwrap_or(Act::Recherche), x, y));
                    if a.is_none() {
                        v.appui = None;
                    }
                });
                SetCapture(hwnd);
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let (x, y) = pt(lp);
                enum Fin {
                    Rien,
                    Fermer,
                    Agir(Act),
                }
                let fin = with(|v| {
                    let appui = v.appui.take();
                    if v.glisse.is_some() {
                        v.lacher();
                        return Fin::Rien;
                    }
                    if appui.is_none() && v.groupe.is_some() && v.sous(x, y).is_none() {
                        v.fermer_groupe(); // un clic à côté referme d'abord le groupe
                        return Fin::Rien;
                    }
                    match (appui, v.sous(x, y)) {
                        (Some((a, ..)), Some(b)) if a == b => Fin::Agir(a),
                        (None, None) if v.renomme.is_none() => Fin::Fermer, // clic dans le vide
                        _ => Fin::Rien,
                    }
                });
                let _ = ReleaseCapture();
                match fin {
                    Some(Fin::Agir(a)) => plus_tard(hwnd, a, false),
                    Some(Fin::Fermer) => fermer(),
                    _ => {
                        with(|v| v.recevoir_en_retard());
                    }
                }
                LRESULT(0)
            }
            WM_CAPTURECHANGED => {
                with(|v| {
                    v.appui = None;
                    if v.glisse.take().is_some() {
                        v.dessiner();
                    }
                });
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                let (x, y) = pt(lp);
                if let Some(a) = with(|v| v.sous(x, y)) {
                    plus_tard(hwnd, a.unwrap_or(Act::Recherche), true);
                }
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                let cran = ((wp.0 >> 16) & 0xFFFF) as i16 as f32 / 120.0;
                with(|v| v.defiler(-cran * 130.0 * v.s));
                LRESULT(0)
            }
            WM_KEYDOWN if touche(hwnd, VIRTUAL_KEY(wp.0 as u16)) => LRESULT(0),
            WM_CHAR => {
                if !matches!(wp.0, 9 | 13 | 27) {
                    taper(hwnd, wp.0 as u32);
                }
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

// ---------------------------------------------------------------------------
// La touche Windows

/// La touche Windows, appuyée seule, ouvre la vue au lieu du menu Démarrer (en option).
///
/// Windows ne la prête pas comme les autres raccourcis : il faut un crochet clavier. Il ne
/// retient rien et ne regarde qu'une chose : si une autre touche a servi pendant que Windows
/// était enfoncée (Win + E, Win + L…), auquel cas il laisse tout passer.
pub mod touche_windows {
    use super::*;

    /// Reçu par la fenêtre principale.
    pub const WM_TOUCHE_WINDOWS: u32 = WM_APP + 95;
    static MAIN: AtomicIsize = AtomicIsize::new(0);
    static FIL: AtomicU32 = AtomicU32::new(0);
    static SEULE: AtomicBool = AtomicBool::new(false);
    /// Une touche qui n'existe sur aucun clavier.
    const VIDE: VIRTUAL_KEY = VIRTUAL_KEY(0xE8);
    /// Marque les touches que nous envoyons.
    const NOTRE: usize = 0x4665_7272;

    pub fn init(main: HWND) {
        MAIN.store(main.0 as isize, Ordering::Relaxed);
        appliquer();
    }

    /// Pose ou retire le crochet, selon les réglages. Il a son propre fil : l'interface, même
    /// occupée, ne ralentit jamais le clavier.
    pub fn appliquer() {
        let c = config::get();
        let (voulu, fil) = (c.lanceur && c.lanceur_touche, FIL.load(Ordering::Relaxed));
        if voulu && fil == 0 {
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || unsafe {
                let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
                let h = SetWindowsHookExW(WH_KEYBOARD_LL, Some(crochet), hinst, 0);
                let _ = tx.send(if h.is_ok() { windows::Win32::System::Threading::GetCurrentThreadId() } else { 0 });
                let Ok(h) = h else { return journal::log("Touche Windows : crochet refusé") };
                let mut m = MSG::default();
                while GetMessageW(&mut m, HWND::default(), 0, 0).as_bool() {}
                let _ = UnhookWindowsHookEx(h);
            });
            FIL.store(rx.recv().unwrap_or(0), Ordering::Relaxed);
        } else if !voulu && fil != 0 {
            FIL.store(0, Ordering::Relaxed);
            unsafe {
                let _ = PostThreadMessageW(fil, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
    }

    unsafe extern "system" fn crochet(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32 {
            let k = &*(lp.0 as *const KBDLLHOOKSTRUCT);
            let bas = matches!(wp.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
            // (Pas celles qu'on envoie juste en dessous.)
            if k.dwExtraInfo != NOTRE && prendre(VIRTUAL_KEY(k.vkCode as u16), bas) {
                // La touche vide fait croire à Win + quelque chose : son menu ne s'ouvre pas.
                let t = |vk, f| INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, dwFlags: f, dwExtraInfo: NOTRE, ..Default::default() } } };
                let etendue = KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP;
                SendInput(&[t(VIDE, KEYBD_EVENT_FLAGS(0)), t(VIDE, KEYEVENTF_KEYUP), t(VIRTUAL_KEY(k.vkCode as u16), etendue)], std::mem::size_of::<INPUT>() as i32);
                let _ = PostMessageW(HWND(MAIN.load(Ordering::Relaxed) as *mut c_void), WM_TOUCHE_WINDOWS, WPARAM(0), LPARAM(0));
                return LRESULT(1);
            }
        }
        CallNextHookEx(HHOOK::default(), code, wp, lp)
    }

    /// Vrai quand la touche Windows est relâchée sans qu'aucune autre n'ait servi.
    fn prendre(k: VIRTUAL_KEY, bas: bool) -> bool {
        let win = k == VK_LWIN || k == VK_RWIN;
        match (win, bas) {
            // (Restée enfoncée, elle se répète : ça ne change rien.)
            (true, true) => {
                let deja = unsafe { [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LBUTTON, VK_RBUTTON].iter().any(|k| GetAsyncKeyState(k.0 as i32) < 0) };
                if deja {
                    SEULE.store(false, Ordering::Relaxed);
                } else if unsafe { GetAsyncKeyState(k.0 as i32) } >= 0 {
                    SEULE.store(true, Ordering::Relaxed);
                }
                false
            }
            (false, true) => {
                SEULE.store(false, Ordering::Relaxed);
                false
            }
            (true, false) => SEULE.swap(false, Ordering::Relaxed),
            _ => false,
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn seule_ou_non() {
            let (win, e) = (VK_LWIN, VIRTUAL_KEY(0x45));
            assert!(!prendre(win, true) && prendre(win, false));
            assert!(!prendre(win, false), "déjà prise");
            // Win + E : à Windows.
            assert!(!prendre(win, true) && !prendre(e, true) && !prendre(e, false) && !prendre(win, false));
            assert!(!prendre(e, true) && !prendre(e, false));
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::config::Couleur;

    fn cfg(epingles: &[&str], groupes: &[&[&str]]) -> Config {
        let v = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        Config { lanceur_epingles: v(epingles), lanceur_groupes: groupes.iter().enumerate().map(|(i, l)| Groupe { nom: format!("G{i}"), applis: v(l) }).collect(), ..Default::default() }
    }

    #[test]
    fn deposer_une_appli() {
        let essai = |id: &str, de: Lieu, vers: Cible| {
            let mut c = cfg(&["a", "b", "c"], &[&["d", "e", "f"], &["g"]]);
            let n = deposer(&mut c, id, de, &vers, "Neuf".into());
            (c.lanceur_epingles.concat(), c.lanceur_groupes.iter().map(|g| g.applis.concat()).collect::<Vec<_>>(), n)
        };
        let e = |a: &str, g: &[&str], n| (a.to_string(), g.iter().map(|s| s.to_string()).collect::<Vec<_>>(), n);
        // Épingler n'ôte rien ailleurs ; déplacer parmi les épinglées, dans les deux sens.
        assert_eq!(essai("d", Lieu::Groupe(0, 0), Cible::Epinglees(1)), e("adbc", &["def", "g"], None));
        assert_eq!(essai("a", Lieu::Epinglee(0), Cible::Epinglees(2)), e("bac", &["def", "g"], None));
        assert_eq!(essai("c", Lieu::Epinglee(2), Cible::Epinglees(0)), e("cab", &["def", "g"], None));
        assert_eq!(essai("b", Lieu::Epinglee(1), Cible::Liste), e("ac", &["def", "g"], None));
        // Sur un groupe : elle quitte l'autre.
        assert_eq!(essai("z", Lieu::Liste, Cible::Groupe(1)), e("abc", &["def", "gz"], None));
        assert_eq!(essai("d", Lieu::Groupe(0, 0), Cible::Groupe(1)), e("abc", &["ef", "gd"], None));
        assert_eq!(essai("d", Lieu::Groupe(0, 0), Cible::Place(0, 2)), e("abc", &["edf", "g"], None));
        assert_eq!(essai("f", Lieu::Groupe(0, 2), Cible::Place(0, 0)), e("abc", &["fde", "g"], None));
        // Dehors : de retour dans la liste.
        assert_eq!(essai("e", Lieu::Groupe(0, 1), Cible::Liste), e("abc", &["df", "g"], None));
        // Sur une autre appli : un groupe avec les deux.
        assert_eq!(essai("z", Lieu::Liste, Cible::Avec("y".into())), e("abc", &["def", "g", "yz"], Some(2)));
        assert_eq!(essai("g", Lieu::Groupe(1, 0), Cible::Avec("y".into())), e("abc", &["def", "", "yg"], Some(2)));
        assert_eq!(essai("z", Lieu::Liste, Cible::Avec("z".into())), e("abc", &["def", "g"], None));
        assert_eq!(essai("z", Lieu::Liste, Cible::Liste), e("abc", &["def", "g"], None));
    }

    #[test]
    fn disposition() {
        // Quatre colonnes ; le deuxième élément est un groupe, large de deux cases.
        let l = [1, 2, 1, 1, 2, 1];
        assert_eq!(disposer(&l, 4, None), (vec![(0, 0), (1, 0), (3, 0), (0, 1), (1, 1), (3, 1)], 2));
        // Un groupe qui ne tient pas passe à la ligne ; l'appli suivante bouche le trou.
        assert_eq!(disposer(&[1, 1, 1, 2, 1], 4, None), (vec![(0, 0), (1, 0), (2, 0), (0, 1), (3, 0)], 2));
        // Ouvert (3 colonnes, 2 lignes), il grandit depuis sa place, les autres s'écartent.
        assert_eq!(disposer(&l, 4, Some((1, 3, 2))), (vec![(0, 0), (1, 0), (0, 1), (0, 2), (1, 2), (3, 2)], 3));
        // Près du bord droit, il se décale vers la gauche.
        let (p, h) = disposer(&l, 4, Some((4, 4, 2)));
        assert_eq!((p[4], h), ((0, 1), 4));
        // Jamais deux choses au même endroit, ni hors de la page.
        for n in 3..9 {
            for k in 0..40usize {
                let l: Vec<usize> = (0..k).map(|i| if (i * 7 + n) % 5 == 0 { 2 } else { 1 }).collect();
                for o in (0..k).filter(|i| l[*i] == 2).map(Some).chain([None]) {
                    let (w, h) = (n.min(3 + k % 4), 2 + k % 3);
                    let (p, rangs) = disposer(&l, n, o.map(|o| (o, w, h)));
                    let mut vu = std::collections::HashSet::new();
                    for (i, (c, r)) in p.iter().enumerate() {
                        let (w, h) = if o == Some(i) { (w, h) } else { (l[i], 1) };
                        assert!(c + w <= n && r + h <= rangs);
                        assert!((0..w * h).all(|j| vu.insert((c + j % w, r + j / w))));
                    }
                }
            }
        }
    }

    #[test]
    fn recherche_de_fichiers() {
        assert_eq!(moteur(MoteurWeb::Qwant).unwrap().1.to_string() + &coder("a&b=é"), "https://www.qwant.com/?q=a%26b%3D%C3%A9");
        assert_eq!(adresse_recherche("été & co"), "search-ms:query=%C3%A9t%C3%A9%20%26%20co");
    }

    /// La même marge des quatre côtés, celle du dock.
    #[test]
    fn marge_du_dock() {
        let mut e = ecrans::tous()[0].clone();
        (e.cle, e.rect, e.echelle) = ("essai".into(), RECT { left: 100, top: 50, right: 2020, bottom: 1130 }, 1.0);
        let r = contour(&e); // (pas de dock ici : la marge de rechange)
        assert_eq!((r.left - 100, r.top - 50, 2020 - r.right, 1130 - r.bottom), (72, 72, 72, 72));
    }

    /// L'arrêt et le redémarrage laissent les applis demander d'enregistrer. (Rien n'est lancé.)
    #[test]
    fn alimentation() {
        for a in [Courant::Deconnecter, Courant::Redemarrer, Courant::Arreter] {
            let o = a.options().unwrap();
            assert!(!o.iter().any(|x| x.eq_ignore_ascii_case("/f")), "{a:?}");
            // Un délai non nul forcerait la fermeture des applis.
            assert!(o.contains(&"/l") || o.ends_with(&["/t", "0"]));
        }
        assert!(Courant::Verrouiller.options().is_none() && Courant::Veille.options().is_none());
    }

    fn vue(l: i32, h: i32) -> Vue {
        let mut e = ecrans::tous()[0].clone();
        (e.rect, e.echelle) = (RECT { left: 0, top: 0, right: l, bottom: h }, 1.0);
        let mut v = Vue::nouvelle(HWND::default(), &e);
        v.minuterie = true; // pas de vraie minuterie ici
        v
    }

    fn preparer() -> Vec<Appli> {
        assert!(std::env::var("LOCALAPPDATA").unwrap().contains("ferrisdesk-essai"));
        let l = applis::tests::exemples();
        let ids = |v: &[usize]| v.iter().map(|i| l[*i].id.clone()).collect::<Vec<_>>();
        config::update(|c| {
            *c = Config::default();
            c.lanceur_epingles = ids(&[20, 7, 25, 19, 3]);
            c.lanceur_groupes = vec![Groupe { nom: "Travail".into(), applis: ids(&[28, 30, 24, 9, 0, 11]) }, Groupe { nom: "Création".into(), applis: ids(&[1, 8, 22]) }];
        });
        l
    }

    /// La vue pour les images et les vidéos de présentation, avec des applis inventées déjà
    /// dans les réglages : ouverte, un groupe qui grandit, puis une recherche.
    pub(crate) fn vitrine(ecran: (i32, i32), echelle: f32, tape: &str, trouves: Vec<recherche::Trouve>, sortie: &dyn Fn(&str, &Canvas, (i32, i32))) {
        let mut e = ecrans::tous()[0].clone();
        (e.rect, e.echelle) = (RECT { left: 0, top: 0, right: ecran.0, bottom: ecran.1 }, echelle);
        let r = contour(&e);
        let mut v = Vue::nouvelle(HWND::default(), &e);
        v.minuterie = true;
        let coin = (r.left, r.top);
        v.dessiner();
        let (gx, gy) = centre(&v, |t| t.groupe == Some(0));
        println!("groupe à {},{}", gx as i32 + coin.0, gy as i32 + coin.1);
        sortie("vue", &v.canvas, coin);
        let avant = v.places();
        v.groupe = Some(0);
        for i in 0..=12u64 {
            v.ranger(&config::get());
            v.mouvement = Some((std::time::Instant::now() - std::time::Duration::from_millis(i * 15), avant.clone()));
            v.dessiner();
            sortie(&format!("groupe{i:02}"), &v.canvas, coin);
        }
        (v.groupe, v.mouvement) = (None, None);
        for n in 1..=tape.chars().count() {
            v.recherche = tape.chars().take(n).collect();
            v.trouves = if n == tape.chars().count() { std::sync::Arc::new(trouves.clone()) } else { Default::default() };
            v.dessiner();
            sortie(&format!("cherche{n}"), &v.canvas, coin);
        }
    }

    /// Le centre d'une appli ou d'un groupe, tel que la souris le voit.
    fn centre(v: &Vue, f: impl Fn(&Tuile) -> bool) -> (f32, f32) {
        let t = v.tuiles.iter().find(|t| f(t)).expect("absente");
        let dy = v.zone_contenu().0 - v.defil;
        (t.r.0 + t.r.2 / 2.0, t.r.1 + t.r.3 * 0.4 + dy)
    }

    fn prendre(v: &mut Vue, f: impl Fn(&Tuile) -> bool) {
        let t = v.tuiles.iter().find(|t| f(t)).expect("absente").clone();
        let vers = match t.lieu {
            Lieu::Groupe(g, i) if t.cadre => Cible::Place(g, i),
            _ => Cible::Liste,
        };
        v.glisse = Some(Glisse { id: t.id, de: t.lieu, vers, x: 0.0, y: 0.0 });
    }

    fn mener(v: &mut Vue, (x, y): (f32, f32)) -> Cible {
        if let Some(g) = &mut v.glisse {
            (g.x, g.y) = (x, y);
        }
        v.viser();
        v.glisse.as_ref().unwrap().vers.clone()
    }

    /// La vue dans ses différents états, hors écran, et le coût d'une image :
    /// `FERRISDESK_RENDU=dossier cargo test --release rendu_lanceur -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn rendu_lanceur() {
        let l = preparer();
        let photo = |v: &mut Vue, nom: &str| {
            v.dessiner();
            crate::render::enregistrer(&v.canvas, nom);
        };
        let mut v = vue(1920, 1080);
        photo(&mut v, "lanceur");
        // Rangées dans un groupe : plus dans la liste. Épinglées : aux deux endroits.
        let liste = |v: &Vue| v.tuiles.iter().filter(|t| t.lieu == Lieu::Liste && t.groupe.is_none()).map(|t| t.id.clone()).collect::<Vec<_>>();
        assert_eq!(liste(&v).len(), l.len() - 9);
        assert!(!liste(&v).contains(&l[28].id) && liste(&v).contains(&l[20].id));
        assert_eq!(v.tuiles.iter().filter(|t| t.groupe.is_some()).count(), 2);
        // Par ordre alphabétique, groupes compris.
        let noms: Vec<String> = v.tuiles.iter().filter(|t| t.lieu == Lieu::Liste).map(|t| applis::simplifier(&t.nom)).collect();
        assert!(noms.windows(2).all(|p| p[0] <= p[1]));
        let t = std::time::Instant::now();
        (0..10).for_each(|_| v.dessiner());
        println!("une image 1920 x 1080 : {:?}", t.elapsed() / 10);
        prendre(&mut v, |t| t.id == l[14].id);
        let p = centre(&v, |t| t.groupe == Some(1));
        assert_eq!(mener(&mut v, p), Cible::Groupe(1));
        photo(&mut v, "lanceur_glisse");
        v.glisse = None;
        v.ouvrir_groupe(0, false);
        photo(&mut v, "lanceur_groupe");
        assert_eq!(v.tuiles.iter().filter(|t| t.cadre).count(), 6);
        v.fermer_groupe();
        v.recherche = "tab".into(); // dans un groupe, mais trouvable
        photo(&mut v, "lanceur_recherche");
        assert_eq!(v.tuiles[0].nom, "Tableur");
        (v.trouves, v.cherche_encore) = (recherche::tests::exemples(), true);
        photo(&mut v, "lanceur_fichiers");
        assert_eq!((v.titres.len(), v.tuiles.iter().filter(|t| t.lieu == Lieu::Trouve).count()), (2, 7));
        let mut vues = std::collections::HashSet::from([0]);
        (1..v.tuiles.len()).for_each(|_| {
            v.voisine(1, 0);
            vues.insert(v.choisie.unwrap());
        });
        assert_eq!(vues.len(), v.tuiles.len(), "tout s'atteint au clavier");
        (v.trouves, v.cherche_encore, v.choisie) = (Default::default(), false, None);
        v.recherche = "zzz".into();
        photo(&mut v, "lanceur_rien");
        v.recherche = "125*1,2+1000".into();
        photo(&mut v, "lanceur_calcul");
        assert_eq!((v.tuiles.len(), v.tuiles[0].lieu, v.tuiles[0].id.as_str()), (1, Lieu::Calcul, "1150"));
        assert!(v.zones.iter().any(|z| z.1 == Act::Web));
        v.recherche = "terminla".into();
        photo(&mut v, "lanceur_faute");
        assert_eq!(v.tuiles[0].nom, "Terminal");
        // Petit écran, grandes icônes, clair, un groupe plein à craquer.
        config::update(|c| {
            (c.lanceur_taille, c.lanceur_couleur, c.lanceur_opacite) = (TailleIcones::Grande, Couleur::Clair, 80);
            c.lanceur_groupes[0].applis = l.iter().take(30).map(|a| a.id.clone()).collect();
        });
        let mut v = vue(1366, 768);
        v.ouvrir_groupe(0, true);
        photo(&mut v, "lanceur_petit");
        let r = v.cadre;
        assert!(r.0 >= 0.0 && r.0 + r.2 <= v.libre.2, "{r:?}");
        // Trop haut pour l'écran : son nom est en haut, et la page défile jusqu'à sa fin.
        assert!(r.1 - v.vise >= 0.0 && r.1 + r.3 <= v.total);
        assert_eq!(v.tuiles.iter().filter(|t| t.cadre).count(), 30);
    }

    /// Le groupe grandit depuis sa place, puis tout est exactement où il faut.
    #[test]
    #[ignore = "réglages d'essai"]
    fn mouvement_groupe() {
        preparer();
        let c = config::get();
        let mut v = vue(1920, 1080);
        v.dessiner();
        for ouvrir in [true, false] {
            let avant = v.places();
            let ferme = v.tuiles.iter().find(|t| t.groupe == Some(0)).map(|t| t.r);
            v.groupe = ouvrir.then_some(0);
            v.ranger(&c);
            let apres: Vec<R4> = v.tuiles.iter().map(|t| t.r).collect();
            let cadre = v.cadre;
            let a = |ms| std::time::Instant::now() - std::time::Duration::from_millis(ms);
            v.mouvement = Some((a(50), avant.clone()));
            v.dessiner();
            assert!(v.mouvement.is_some());
            assert!(v.tuiles.iter().zip(&apres).any(|(t, r)| t.r != *r), "rien ne bouge");
            if let (true, Some(f)) = (ouvrir, ferme) {
                assert!(v.cadre.2 > f.2 && v.cadre.2 < cadre.2 && v.cadre.3 < cadre.3, "{:?}", v.cadre);
                crate::render::enregistrer(&v.canvas, "lanceur_mouvement");
            }
            v.mouvement = Some((a(500), avant));
            v.dessiner();
            assert!(v.mouvement.is_none());
            assert_eq!(v.tuiles.iter().map(|t| t.r).collect::<Vec<_>>(), apres);
        }
    }

    /// Tout ce qu'on fait à la souris et au clavier, sans fenêtre.
    #[test]
    #[ignore]
    fn ranger_ses_applis() {
        let l = preparer();
        let id = |i: usize| l[i].id.clone();
        let groupes = || config::get().lanceur_groupes.clone();
        let mut v = vue(1920, 1080);
        v.dessiner();
        // Sur un groupe : l'appli s'en va de la liste.
        prendre(&mut v, |t| t.id == id(14));
        let p = centre(&v, |t| t.groupe == Some(1));
        mener(&mut v, p);
        v.lacher();
        assert_eq!(groupes()[1].applis.last(), Some(&id(14)));
        assert!(!v.tuiles.iter().any(|t| t.id == id(14)));
        // Une appli sur une autre : un groupe s'ouvre, on tape son nom.
        prendre(&mut v, |t| t.id == id(32));
        let p = centre(&v, |t| t.id == id(31) && t.lieu == Lieu::Liste);
        assert_eq!(mener(&mut v, p), Cible::Avec(id(31)));
        v.lacher();
        assert_eq!((v.groupe, v.renomme.clone()), (Some(2), Some(String::new())));
        V.with(|x| *x.borrow_mut() = Some(v));
        "Jeux".chars().for_each(|c| taper(HWND::default(), c as u32));
        assert!(touche(HWND::default(), VK_RETURN));
        assert_eq!((groupes()[2].nom.as_str(), groupes()[2].applis.clone()), ("Jeux", vec![id(31), id(32)]));
        // La sortir du groupe : d'abord dans le cadre, puis dehors. Le groupe reste ouvert.
        let mut v = V.with(|x| x.borrow_mut().take()).unwrap();
        assert_eq!(v.groupe, Some(2));
        prendre(&mut v, |t| t.cadre && t.id == id(31));
        let p = centre(&v, |t| t.cadre && t.id == id(32));
        assert_eq!(mener(&mut v, (p.0 + 20.0, p.1)), Cible::Place(2, 2));
        let bas = (4.0, v.libre.1 + v.libre.3 - 8.0);
        assert_eq!(mener(&mut v, bas), Cible::Liste);
        v.lacher();
        assert_eq!((v.groupe, groupes()[2].applis.clone()), (Some(2), vec![id(32)]));
        assert!(v.tuiles.iter().any(|t| t.id == id(31)));
        // Épingler laisse l'appli dans la liste ; la lâcher ailleurs la désépingle.
        prendre(&mut v, |t| t.id == id(31));
        let p = centre(&v, |t| t.lieu == Lieu::Epinglee(0));
        assert_eq!(mener(&mut v, (p.0 - 20.0, p.1)), Cible::Epinglees(0));
        v.lacher();
        assert_eq!(config::get().lanceur_epingles[0], id(31));
        assert_eq!(v.tuiles.iter().filter(|t| t.id == id(31)).count(), 2);
        prendre(&mut v, |t| t.lieu == Lieu::Epinglee(0));
        mener(&mut v, bas);
        v.lacher();
        assert!(!config::get().lanceur_epingles.contains(&id(31)));
        // Un groupe créé par le bouton, sans lui donner de nom, puis Échap en deux temps.
        V.with(|x| *x.borrow_mut() = Some(v));
        nouveau_groupe(Some(&id(5)));
        assert!(!groupes()[3].nom.is_empty() && groupes()[3].applis == [id(5)]);
        touche(HWND::default(), VK_ESCAPE);
        assert_eq!(with(|v| (v.renomme.is_none(), v.groupe)), Some((true, Some(3))));
        touche(HWND::default(), VK_ESCAPE);
        assert_eq!(with(|v| v.groupe), Some(None));
        V.with(|x| *x.borrow_mut() = None);
    }

    /// Le clavier parcourt toutes les applis, dans les deux sens.
    #[test]
    #[ignore]
    fn clavier_lanceur() {
        preparer();
        let mut v = vue(1920, 1080);
        v.dessiner();
        let n = v.tuiles.len();
        let mut vues = std::collections::HashSet::new();
        for i in 0..n {
            v.voisine(1, 0);
            assert!(vues.insert(v.choisie.unwrap()), "{i}");
        }
        let derniere = v.choisie;
        v.voisine(1, 0);
        assert_eq!(v.choisie, derniere, "la dernière");
        (0..200).for_each(|_| v.voisine(0, -1));
        assert!(matches!(v.tuiles[v.choisie.unwrap()].lieu, Lieu::Epinglee(_)), "tout en haut");
        (0..200).for_each(|_| v.voisine(0, 1));
        assert!(v.choisie.unwrap() > n - 14, "tout en bas");
        // Un groupe ouvert est sur le chemin.
        v.ouvrir_groupe(0, false);
        v.voisine(1, 0);
        assert!(matches!(v.tuiles[v.choisie.unwrap()].lieu, Lieu::Groupe(0, 0)), "on commence dedans");
        (0..v.tuiles.len()).for_each(|_| v.voisine(-1, 0));
        let mut vues = std::collections::HashSet::from([v.choisie.unwrap()]);
        (0..v.tuiles.len() + 5).for_each(|_| {
            v.voisine(1, 0);
            vues.insert(v.choisie.unwrap());
        });
        assert_eq!(vues.len(), v.tuiles.len());
        v.fermer_groupe();
        assert_eq!(v.tuiles[v.choisie.unwrap()].groupe, Some(0));
    }
}
