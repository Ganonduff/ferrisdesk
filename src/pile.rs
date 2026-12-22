//! Le contenu d'un dossier du dock : ce que montre le panneau ouvert au-dessus de son icône
//! (panneau.rs le dessine et reçoit la souris).
//!
//! Le dossier est lu dans un autre fil, qui charge aussi les icônes et le relit de temps en
//! temps : un dossier énorme, ou sur un serveur qui ne répond pas, ne bloque pas le dock.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering as Mem};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use windows::core::PCWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Shell::StrCmpLogicalW;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::render::Image;
use crate::{config, stash};

/// La clé des Téléchargements dans `dock_tri_inverse`.
pub const TELECHARGEMENTS: &str = "telechargements";
/// Au-delà, le panneau renvoie à l'Explorateur.
pub const MAX: usize = 400;
/// Temps laissé au dossier pour arriver avant de dessiner sans lui.
const PATIENCE: u64 = 180;

#[derive(Clone, PartialEq, Debug)]
pub struct Element {
    pub chemin: PathBuf,
    pub nom: String,
    pub dossier: bool,
    date: SystemTime,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Etat {
    Lecture,
    Pret,
    Introuvable,
    Refuse,
}

/// Les éléments montrés, et combien il y en a en tout.
type Liste = Result<(Vec<Element>, usize), Etat>;
type Icone = Option<Arc<Image>>;

struct Demande {
    n: u32,
    dossier: PathBuf,
    par_date: bool,
}

/// Ce que renvoie le fil, avec le numéro de la demande.
enum Nouvelle {
    Liste(u32, Liste),
    Icone(PathBuf, Icone),
}

/// Ce dossier est-il trié du plus récent au plus ancien ? C'est l'habitude pour les
/// Téléchargements ; les autres sont triés par nom.
pub fn par_date(cle: &str) -> bool {
    (cle == TELECHARGEMENTS) != config::get().dock_tri_inverse.iter().any(|c| c.eq_ignore_ascii_case(cle))
}

pub fn trier(cle: &str, date: bool) {
    config::update(|c| {
        c.dock_tri_inverse.retain(|x| !x.eq_ignore_ascii_case(cle));
        if date != (cle == TELECHARGEMENTS) {
            c.dock_tri_inverse.push(cle.to_string());
        }
    });
}

/// Le contenu d'un dossier, trié, sans les fichiers cachés ou système.
fn lire(dossier: &Path, par_date: bool) -> Liste {
    use std::os::windows::fs::MetadataExt;
    let lu = std::fs::read_dir(dossier).map_err(|e| if e.kind() == std::io::ErrorKind::PermissionDenied { Etat::Refuse } else { Etat::Introuvable })?;
    let mut v: Vec<(Element, Vec<u16>)> = lu
        .flatten()
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            let a = m.file_attributes(); // 0x2 : caché, 0x4 : système, 0x10 : dossier (ou lien vers un dossier)
            if a & 0x6 != 0 {
                return None;
            }
            let nom = e.file_name().to_string_lossy().into_owned();
            let nom = nom.strip_suffix(".lnk").or_else(|| nom.strip_suffix(".url")).unwrap_or(&nom).to_string();
            // Un fichier copié ou extrait garde sa vieille date : son arrivée ici compte aussi.
            let date = m.modified().into_iter().chain(m.created()).max().unwrap_or(SystemTime::UNIX_EPOCH);
            let large = nom.encode_utf16().chain(std::iter::once(0)).collect();
            Some((Element { chemin: e.path(), nom, dossier: a & 0x10 != 0, date }, large))
        })
        .collect();
    // Comme l'Explorateur : « Photo 2 » avant « Photo 10 ».
    let par_nom = |a: &(Element, Vec<u16>), b: &(Element, Vec<u16>)| unsafe { StrCmpLogicalW(PCWSTR(a.1.as_ptr()), PCWSTR(b.1.as_ptr())) }.cmp(&0);
    v.sort_by(|a, b| {
        let d = if par_date { b.0.date.cmp(&a.0.date) } else { b.0.dossier.cmp(&a.0.dossier) };
        if d == Ordering::Equal { par_nom(a, b) } else { d }
    });
    let total = v.len();
    v.truncate(MAX);
    Ok((v.into_iter().map(|e| e.0).collect(), total))
}

/// Le fil qui lit : il s'arrête quand le panneau se ferme.
fn lecteur(demandes: Receiver<Demande>, sortie: Sender<Nouvelle>, prevenir: impl Fn()) {
    let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    // Les fichiers du même genre partagent leur icône.
    let mut images: HashMap<i32, Icone> = HashMap::new();
    let mut genres: HashMap<String, Option<i32>> = HashMap::new();
    let mut faits: HashSet<PathBuf> = HashSet::new();
    let mut cours: Option<Demande> = None;
    let mut suivante: Option<Demande> = None;
    let mut derniere: Option<Liste> = None;
    let mut pause = Duration::from_millis(1500);
    'tout: loop {
        let recue = match suivante.take() {
            Some(d) => Ok(d),
            None => demandes.recv_timeout(pause),
        };
        match recue {
            Ok(d) => {
                cours = Some(d);
                derniere = None;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        let Some(d) = &cours else { continue };
        let debut = Instant::now();
        let liste = lire(&d.dossier, d.par_date);
        // Un dossier long à lire est relu moins souvent.
        pause = Duration::from_millis(1500).max(debut.elapsed() * 20);
        if derniere.as_ref() == Some(&liste) {
            continue;
        }
        derniere = Some(liste.clone());
        if sortie.send(Nouvelle::Liste(d.n, liste.clone())).is_err() {
            break;
        }
        prevenir();
        for e in liste.into_iter().flat_map(|l| l.0) {
            match demandes.try_recv() {
                Ok(d) => {
                    suivante = Some(d);
                    continue 'tout;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => break 'tout,
                Err(_) => {}
            }
            if !faits.insert(e.chemin.clone()) {
                continue;
            }
            let genre = if e.dossier { None } else {
                let ext = e.chemin.extension().unwrap_or_default().to_string_lossy().to_lowercase();
                *genres.entry(ext).or_insert_with_key(|x| stash::index_genre(x))
            };
            let icone = genre.or_else(|| stash::index_icone(&e.chemin)).and_then(|i| images.entry(i).or_insert_with(|| stash::icone_index(i).map(Arc::new)).clone());
            if sortie.send(Nouvelle::Icone(e.chemin, icone)).is_err() {
                break 'tout;
            }
            prevenir();
        }
    }
    if com.is_ok() {
        unsafe { CoUninitialize() };
    }
}

pub struct Pile {
    pub racine: PathBuf,
    cle: String,
    nom: String,
    pub dossier: PathBuf,
    /// Les dossiers traversés pour arriver à celui-ci, et la ligne où on en était.
    avant: Vec<(PathBuf, usize)>,
    pub etat: Etat,
    pub elements: Vec<Element>,
    pub total: usize,
    icones: HashMap<PathBuf, Icone>,
    /// Première ligne visible.
    pub debut: usize,
    /// L'élément choisi au clavier.
    pub choix: Option<usize>,
    /// Colonnes et lignes : elles ne diminuent pas tant que le panneau est ouvert, il
    /// changerait de taille sous la souris.
    pub cols: usize,
    pub lignes: usize,
    /// Ce qui tient à l'écran.
    lignes_max: usize,
    n: u32,
    demandes: Sender<Demande>,
    nouvelles: Receiver<Nouvelle>,
    /// Un message attend déjà d'être lu par la fenêtre.
    prevenue: Arc<AtomicBool>,
}

impl Pile {
    /// `cle` : son nom dans les réglages. La fenêtre reçoit `msg` quand il y a du nouveau.
    pub fn nouvelle(racine: PathBuf, cle: &str, nom: &str, hwnd: HWND, msg: u32) -> Self {
        let (demandes, rx) = channel();
        let (tx, nouvelles) = channel();
        let prevenue = Arc::new(AtomicBool::new(false));
        let (h, p) = (hwnd.0 as isize, prevenue.clone());
        std::thread::spawn(move || {
            lecteur(rx, tx, || {
                if h != 0 && !p.swap(true, Mem::AcqRel) {
                    let _ = unsafe { PostMessageW(HWND(h as *mut _), msg, WPARAM(0), LPARAM(0)) };
                }
            })
        });
        let mut p = Self {
            dossier: racine.clone(),
            racine,
            cle: cle.into(),
            nom: nom.into(),
            avant: Vec::new(),
            etat: Etat::Lecture,
            elements: Vec::new(),
            total: 0,
            icones: HashMap::new(),
            debut: 0,
            choix: None,
            cols: 3,
            lignes: 1,
            lignes_max: usize::MAX,
            n: 0,
            demandes,
            nouvelles,
            prevenue,
        };
        p.aller(p.dossier.clone());
        p
    }

    /// Le nom du dossier montré.
    pub fn titre(&self) -> String {
        if self.avant.is_empty() { self.nom.clone() } else { self.dossier.file_name().unwrap_or_default().to_string_lossy().into_owned() }
    }

    pub fn icone(&self, e: &Element) -> Icone {
        self.icones.get(&e.chemin).cloned().flatten()
    }

    pub fn dans_un_sous_dossier(&self) -> bool {
        !self.avant.is_empty()
    }

    pub fn par_date(&self) -> bool {
        par_date(&self.cle)
    }

    fn aller(&mut self, dossier: PathBuf) {
        self.dossier = dossier;
        (self.etat, self.total, self.debut, self.choix) = (Etat::Lecture, 0, 0, None);
        self.elements.clear();
        self.relire();
    }

    /// Demande une nouvelle lecture, et attend un peu : un dossier ordinaire s'affiche d'un coup.
    pub fn relire(&mut self) {
        self.n += 1;
        let _ = self.demandes.send(Demande { n: self.n, dossier: self.dossier.clone(), par_date: self.par_date() });
        let fin = Instant::now() + Duration::from_millis(PATIENCE);
        let n = self.n;
        let mut lue = false;
        while !(lue && self.complet()) {
            match self.nouvelles.recv_timeout(fin.saturating_duration_since(Instant::now())) {
                Ok(x) => {
                    lue |= matches!(&x, Nouvelle::Liste(m, _) if *m == n);
                    self.recevoir(x);
                }
                Err(_) => break,
            }
        }
    }

    /// Tout ce qui est visible est là, icônes comprises.
    fn complet(&self) -> bool {
        self.visibles().all(|i| self.icones.contains_key(&self.elements[i].chemin))
    }

    fn recevoir(&mut self, n: Nouvelle) {
        match n {
            Nouvelle::Icone(p, i) => {
                self.icones.insert(p, i);
            }
            Nouvelle::Liste(n, _) if n != self.n => {}
            Nouvelle::Liste(_, l) => {
                let choisi = self.choix.and_then(|i| self.elements.get(i)).map(|e| e.chemin.clone());
                (self.etat, self.elements, self.total) = match l {
                    Ok((e, t)) => (Etat::Pret, e, t),
                    Err(e) => (e, Vec::new(), 0),
                };
                self.choix = choisi.and_then(|c| self.elements.iter().position(|e| e.chemin == c));
                let n = self.elements.len();
                self.cols = self.cols.max(match n {
                    0..=3 => 3,
                    4..=12 => 4,
                    13..=20 => 5,
                    _ => 6,
                });
                self.lignes = self.lignes.max(n.div_ceil(self.cols)).min(self.lignes_max);
                self.defiler(0);
            }
        }
    }

    /// Prend ce que le fil a envoyé.
    pub fn nouvelles(&mut self) {
        self.prevenue.store(false, Mem::Release);
        while let Ok(n) = self.nouvelles.try_recv() {
            self.recevoir(n);
        }
    }

    /// Le nombre de lignes ne dépasse pas ce qui tient à l'écran.
    pub fn limiter(&mut self, lignes: usize) {
        self.lignes_max = lignes.max(1);
        self.lignes = self.lignes.min(self.lignes_max);
        self.defiler(0);
    }

    fn fin(&self) -> usize {
        self.elements.len().div_ceil(self.cols).saturating_sub(self.lignes)
    }

    pub fn defilable(&self) -> bool {
        self.fin() > 0
    }

    pub fn defiler(&mut self, lignes: i32) {
        self.debut = (self.debut as i32 + lignes).clamp(0, self.fin() as i32) as usize;
    }

    pub fn visibles(&self) -> std::ops::Range<usize> {
        let d = (self.debut * self.cols).min(self.elements.len());
        d..(d + self.lignes * self.cols).min(self.elements.len())
    }

    /// Entre dans un sous-dossier.
    pub fn entrer(&mut self, dossier: PathBuf) {
        self.avant.push((self.dossier.clone(), self.debut));
        self.aller(dossier);
    }

    /// Revient au dossier d'avant ; faux si c'est déjà le premier.
    pub fn retour(&mut self) -> bool {
        let Some((d, ligne)) = self.avant.pop() else { return false };
        self.aller(d);
        self.debut = ligne;
        self.defiler(0);
        true
    }

    pub fn changer_tri(&mut self) {
        trier(&self.cle, !self.par_date());
        self.debut = 0;
        self.relire();
    }

    /// Les flèches du clavier : déplace le choix, et le garde visible.
    pub fn choisir(&mut self, dx: i32, dy: i32) {
        let n = self.elements.len() as i32;
        if n == 0 {
            return;
        }
        let i = match self.choix {
            None => self.visibles().start as i32,
            Some(i) => {
                let j = i as i32 + dx + dy * self.cols as i32;
                if (0..n).contains(&j) { j } else { i as i32 }
            }
        } as usize;
        self.choix = Some(i);
        let l = i / self.cols;
        self.debut = self.debut.clamp((l + 1).saturating_sub(self.lignes), l);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Un dossier d'essai rempli de fichiers vides.
    pub(crate) struct Essai(pub PathBuf);

    impl Essai {
        pub(crate) fn neuf(nom: &str, dossiers: &[&str], fichiers: &[&str]) -> Self {
            let d = std::env::temp_dir().join(format!("ferrisdesk-pile-{nom}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            dossiers.iter().for_each(|x| std::fs::create_dir_all(d.join(x)).unwrap());
            fichiers.iter().for_each(|x| std::fs::write(d.join(x), "").unwrap());
            Self(d)
        }
    }

    impl Drop for Essai {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn noms(l: &Liste) -> Vec<&str> {
        l.as_ref().unwrap().0.iter().map(|e| e.nom.as_str()).collect()
    }

    #[test]
    fn ordre() {
        let e = Essai::neuf("ordre", &["zoo", "Archives"], &["Photo 10.jpg", "photo 2.jpg", "Appli.lnk"]);
        assert_eq!(noms(&lire(&e.0, false)), ["Archives", "zoo", "Appli", "photo 2.jpg", "Photo 10.jpg"]);
        // Du plus récent au plus ancien, dossiers et fichiers mélangés.
        std::thread::sleep(Duration::from_millis(30));
        std::fs::write(e.0.join("photo 2.jpg"), "x").unwrap();
        std::thread::sleep(Duration::from_millis(30));
        std::fs::create_dir(e.0.join("neuf")).unwrap();
        assert_eq!(noms(&lire(&e.0, true))[..2], ["neuf", "photo 2.jpg"]);
        assert_eq!(lire(&e.0.join("absent"), false), Err(Etat::Introuvable));
    }

    #[test]
    fn navigation() {
        let f: Vec<String> = (0..60).map(|i| format!("fichier {i}.txt")).collect();
        let e = Essai::neuf("nav", &["sous"], &f.iter().map(String::as_str).collect::<Vec<_>>());
        std::fs::write(e.0.join("sous\\dedans.txt"), "").unwrap();
        let mut p = Pile::nouvelle(e.0.clone(), "essai-nav\\", "Essai", HWND::default(), 0);
        assert_eq!((p.etat, p.elements.len(), p.cols, p.titre().as_str()), (Etat::Pret, 61, 6, "Essai"));
        p.limiter(4);
        assert!(p.defilable());
        p.defiler(100);
        assert_eq!((p.debut, p.visibles()), (7, 42..61));
        p.defiler(-4);
        // Dans le sous-dossier puis retour, à la même ligne.
        p.entrer(e.0.join("sous"));
        assert_eq!((p.titre().as_str(), p.elements.len(), p.debut, p.cols, p.lignes), ("sous", 1, 0, 6, 4));
        assert!(p.retour() && !p.dans_un_sous_dossier());
        assert_eq!((p.debut, p.elements.len()), (3, 61));
        assert!(!p.retour());
        // Au clavier : le choix entraîne la liste.
        p.debut = 0;
        p.choisir(0, 0);
        (0..5).for_each(|_| p.choisir(0, 1));
        assert_eq!((p.choix, p.debut), (Some(30), 2));
        p.choisir(-100, 0);
        assert_eq!(p.choix, Some(30));
        // Un fichier arrive : la liste suit toute seule.
        std::fs::write(e.0.join("a.txt"), "").unwrap();
        let t = Instant::now();
        while p.elements.len() != 62 && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(50));
            p.nouvelles();
        }
        assert_eq!(p.elements.len(), 62);
        assert_eq!(p.elements[p.choix.unwrap()].nom, "fichier 29.txt");
        // Le dossier disparaît.
        let mut p = Pile::nouvelle(e.0.join("absent"), "x\\", "Absent", HWND::default(), 0);
        assert_eq!(p.etat, Etat::Introuvable);
        p.choisir(0, 1);
        assert_eq!(p.choix, None);
    }

    #[test]
    fn gros_dossier() {
        let f: Vec<String> = (0..MAX + 30).map(|i| format!("{i}.txt")).collect();
        let e = Essai::neuf("gros", &[], &f.iter().map(String::as_str).collect::<Vec<_>>());
        let l = lire(&e.0, false).unwrap();
        assert_eq!((l.0.len(), l.1), (MAX, MAX + 30));
        assert_eq!(l.0[10].nom, "10.txt");
        // L'icône du genre est celle du fichier ; un raccourci a la sienne.
        assert_eq!(stash::index_genre("txt"), stash::index_icone(&l.0[10].chemin));
        assert!(stash::index_genre("txt").is_some() && stash::index_genre("lnk").is_none());
    }
}
