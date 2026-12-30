//! Toutes les applis installées, comme le menu Démarrer les connaît (dossier `shell:AppsFolder`),
//! et leurs icônes. Tout est lu dans un autre fil et gardé en mémoire : la vue des applis
//! (lanceur.rs) s'ouvre aussitôt, puis se complète.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::core::{w, Interface, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Shell::PropertiesSystem::PROPERTYKEY;
use windows::Win32::UI::Shell::{BHID_EnumItems, IEnumShellItems, IShellItem, IShellItem2, SHCreateItemFromParsingName, SIGDN, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::render::Image;
use crate::stash;

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Appli {
    /// Son identifiant dans le menu Démarrer (AppUserModelID).
    pub id: String,
    pub nom: String,
    /// Le nom en minuscules et sans accents : tri et recherche.
    pub cle: String,
}

#[derive(Default)]
struct Etat {
    liste: Arc<Vec<Appli>>,
    icones: HashMap<String, Option<Arc<Image>>>,
    /// Taille des icônes en mémoire.
    px: i32,
    lue: bool,
    en_cours: bool,
}

fn etat() -> &'static Mutex<Etat> {
    static E: OnceLock<Mutex<Etat>> = OnceLock::new();
    E.get_or_init(Default::default)
}

/// Les applis, par ordre alphabétique, et si la liste a déjà été lue une fois.
pub fn liste() -> (Arc<Vec<Appli>>, bool) {
    etat().lock().map(|e| (e.liste.clone(), e.lue)).unwrap_or_default()
}

pub fn icone(id: &str) -> Option<Arc<Image>> {
    etat().lock().ok()?.icones.get(id).cloned().flatten()
}

/// Relit la liste, puis charge les icônes qui manquent, à cette taille. `fenetre` reçoit `msg`
/// à chaque nouveauté.
pub fn relever(px: i32, fenetre: HWND, msg: u32) {
    let Ok(mut e) = etat().lock() else { return };
    if e.px != px {
        e.icones.clear();
        e.px = px;
    }
    if std::mem::replace(&mut e.en_cours, true) {
        return; // le fil en cours verra la nouvelle taille
    }
    drop(e);
    let h = fenetre.0 as isize;
    std::thread::spawn(move || unsafe {
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let prevenir = || {
            if h != 0 {
                let _ = PostMessageW(HWND(h as *mut c_void), msg, WPARAM(0), LPARAM(0));
            }
        };
        match lire() {
            Ok(l) => {
                if let Ok(mut e) = etat().lock() {
                    e.icones.retain(|id, _| l.iter().any(|a| a.id == *id));
                    (e.liste, e.lue) = (Arc::new(l), true);
                }
            }
            Err(e) => crate::journal::log(&format!("Liste des applis illisible ({e})")),
        }
        prevenir();
        let mut dernier = Instant::now();
        loop {
            // La prochaine appli sans icône, à la taille voulue en ce moment.
            let suivante = etat().lock().ok().and_then(|mut e| {
                let id = e.liste.iter().find(|a| !e.icones.contains_key(&a.id)).map(|a| a.id.clone());
                if id.is_none() {
                    e.en_cours = false;
                }
                id.map(|id| (id, e.px))
            });
            let Some((id, px)) = suivante else { break };
            let im = stash::icone_appli_px(&id, px).map(Arc::new);
            if let Ok(mut e) = etat().lock() {
                if e.px == px {
                    e.icones.insert(id, im);
                }
            }
            if dernier.elapsed() > Duration::from_millis(120) {
                dernier = Instant::now();
                prevenir();
            }
        }
        prevenir();
        if com {
            CoUninitialize();
        }
    });
}

/// Les applis, lues maintenant si elles ne l'ont jamais été. (Lent : jamais dans le fil principal,
/// et dans un fil où COM est prêt.)
pub fn toutes() -> Arc<Vec<Appli>> {
    let (l, lue) = liste();
    if lue {
        return l;
    }
    let l = Arc::new(unsafe { lire() }.unwrap_or_default());
    if let Ok(mut e) = etat().lock() {
        e.liste = l.clone();
    }
    l
}

unsafe fn nom(i: &IShellItem, sorte: SIGDN) -> Option<String> {
    let p = i.GetDisplayName(sorte).ok()?;
    let t = p.to_string().ok();
    CoTaskMemFree(Some(p.0 as *const c_void));
    t.filter(|t| !t.is_empty())
}

unsafe fn lire() -> windows::core::Result<Vec<Appli>> {
    let dossier: IShellItem = SHCreateItemFromParsingName(w!("shell:AppsFolder"), None)?;
    let e: IEnumShellItems = dossier.BindToHandler(None, &BHID_EnumItems)?;
    let mut out: Vec<Appli> = Vec::new();
    loop {
        let mut un = [None];
        let mut n = 0u32;
        if e.Next(&mut un, Some(&mut n)).is_err() || n == 0 {
            break;
        }
        let Some(i) = un[0].take() else { break };
        let (Some(nom), Some(id)) = (nom(&i, SIGDN_NORMALDISPLAY), nom(&i, SIGDN_PARENTRELATIVEPARSING)) else { continue };
        if est_une_appli(&nom, &id) {
            out.push(Appli { cle: simplifier(&nom), nom, id });
        }
    }
    out.sort_by(|a, b| a.cle.cmp(&b.cle).then_with(|| a.id.cmp(&b.id)));
    // Le même programme rangé deux fois dans le menu Démarrer.
    out.dedup_by(|a, b| a.id == b.id);
    Ok(out)
}

/// Le menu Démarrer contient aussi des aides, des sites web et des désinstalleurs.
fn est_une_appli(nom: &str, id: &str) -> bool {
    let (n, i) = (simplifier(nom), id.to_lowercase());
    let document = [".chm", ".txt", ".htm", ".html", ".url", ".pdf", ".rtf", ".md"].iter().any(|e| i.ends_with(e));
    let desinstalle = n.starts_with("uninstall") || n.starts_with("desinstall") || n.ends_with(" uninstaller") || n.ends_with(" uninstall");
    !document && !desinstalle && !i.starts_with("http:") && !i.starts_with("https:")
}

/// Minuscules, sans accents : « Éditeur » se trouve en tapant « edit ».
pub fn simplifier(t: &str) -> String {
    t.to_lowercase()
        .chars()
        .map(|c| match c {
            'à' | 'â' | 'ä' | 'á' | 'ã' | 'å' => 'a',
            'ç' => 'c',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'î' | 'ï' | 'í' | 'ì' => 'i',
            'ñ' => 'n',
            'ô' | 'ö' | 'ó' | 'ò' | 'õ' => 'o',
            'û' | 'ü' | 'ù' | 'ú' => 'u',
            '’' => '\'',
            _ => c,
        })
        .collect()
}

/// Ce qu'on a tapé, prêt à être comparé à des noms simplifiés.
pub struct Critere {
    texte: String,
    mots: Vec<String>,
}

impl Critere {
    pub fn nouveau(recherche: &str) -> Option<Self> {
        let texte = simplifier(recherche.trim());
        let mots = texte.split_whitespace().map(str::to_string).collect();
        (!texte.is_empty()).then_some(Self { texte, mots })
    }

    /// Les plus proches d'abord : le nom commence ainsi (0), puis un de ses mots (1), puis il
    /// contient tous les mots tapés (2), puis ses initiales (3).
    pub fn rang(&self, cle: &str) -> Option<u8> {
        let siens = || cle.split(|c: char| !c.is_alphanumeric()).filter(|m| !m.is_empty());
        let initiales = || self.texte.chars().count() > 1 && siens().filter_map(|m| m.chars().next()).collect::<String>().starts_with(&self.texte);
        if !self.mots.iter().all(|m| cle.contains(m.as_str())) {
            initiales().then_some(3)
        } else if cle.starts_with(&self.texte) {
            Some(0)
        } else if self.mots.iter().all(|m| siens().any(|s| s.starts_with(m.as_str()))) {
            Some(1)
        } else {
            Some(2)
        }
    }
}

/// Combien de fautes séparent ce qui est tapé (`m`) du début de ce mot : une lettre en trop,
/// oubliée, changée, ou deux lettres inversées.
fn fautes(m: &[char], mot: &[char]) -> usize {
    let mut avant: Vec<usize> = Vec::new();
    let mut ligne: Vec<usize> = (0..=mot.len()).collect();
    for i in 1..=m.len() {
        let mut neuve = vec![i; mot.len() + 1];
        for j in 1..=mot.len() {
            neuve[j] = (ligne[j - 1] + (m[i - 1] != mot[j - 1]) as usize).min(ligne[j] + 1).min(neuve[j - 1] + 1);
            if i > 1 && j > 1 && m[i - 1] == mot[j - 2] && m[i - 2] == mot[j - 1] {
                neuve[j] = neuve[j].min(avant[j - 2] + 1);
            }
        }
        avant = std::mem::replace(&mut ligne, neuve);
    }
    // Le mot n'est peut-être pas fini : la suite ne compte pas.
    ligne.into_iter().min().unwrap_or(0)
}

/// Le nombre de fautes de toute la recherche, ou rien si elle est trop loin de ce nom.
fn a_peu_pres(c: &Critere, cle: &str) -> Option<usize> {
    let siens: Vec<Vec<char>> = cle.split(|c: char| !c.is_alphanumeric()).filter(|m| !m.is_empty()).map(|m| m.chars().collect()).collect();
    let mut total = 0;
    for m in &c.mots {
        if cle.contains(m.as_str()) {
            continue;
        }
        let m: Vec<char> = m.chars().collect();
        // Trop court, tout se ressemble.
        let permis = match m.len() {
            0..=3 => return None,
            4..=7 => 1,
            _ => 2,
        };
        // La première lettre est presque toujours la bonne, ou inversée avec la suivante.
        total += siens.iter().filter(|s| m[..2].contains(&s[0])).map(|s| fautes(&m, s)).min().filter(|n| *n <= permis)?;
    }
    Some(total)
}

/// Les applis qui répondent à cette recherche, les plus proches d'abord. Si aucune ne répond,
/// celles dont le nom y ressemble à une faute de frappe près.
pub fn chercher(applis: &[Appli], recherche: &str) -> Vec<Appli> {
    let Some(c) = Critere::nouveau(recherche) else { return Vec::new() };
    let mut v: Vec<(u8, &Appli)> = applis.iter().filter_map(|a| c.rang(&a.cle).map(|r| (r, a))).collect();
    if v.is_empty() {
        v = applis.iter().filter_map(|a| a_peu_pres(&c, &a.cle).map(|n| (n as u8, a))).collect();
    }
    v.sort_by_key(|x| x.0); // (tri stable : l'ordre alphabétique reste)
    v.into_iter().map(|x| x.1.clone()).collect()
}

/// Le programme d'une appli classique ; rien pour celles du Store.
pub fn programme(id: &str) -> Option<String> {
    // System.Link.TargetParsingPath
    const CIBLE: PROPERTYKEY = PROPERTYKEY { fmtid: windows::core::GUID::from_u128(0xb9b4b3fc_2b51_4a42_b5d8_324146afcf25), pid: 2 };
    let p: Vec<u16> = format!("shell:AppsFolder\\{id}").encode_utf16().chain([0]).collect();
    unsafe {
        let i: IShellItem = SHCreateItemFromParsingName(PCWSTR(p.as_ptr()), None).ok()?;
        let t = i.cast::<IShellItem2>().ok()?.GetString(&CIBLE).ok()?;
        let s = t.to_string().ok();
        CoTaskMemFree(Some(t.0 as *const c_void));
        s.filter(|s| s.to_lowercase().ends_with(".exe") && std::path::Path::new(s).exists())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn fautes_de_frappe() {
        let l: Vec<Appli> = ["Google Chrome", "Calculatrice", "Visual Studio Code", "Firefox", "Paint", "Steam", "Éditeur de code", "Spotify"].map(appli).into();
        let noms = |t: &str| chercher(&l, t).into_iter().map(|a| a.nom).collect::<Vec<_>>();
        for (t, n) in [("chorme", "Google Chrome"), ("chrme", "Google Chrome"), ("hcrome", "Google Chrome"), ("calculatirce", "Calculatrice"), ("claculat", "Calculatrice"), ("visaul code", "Visual Studio Code"), ("fierfox", "Firefox"), ("stema", "Steam"), ("spotfy", "Spotify"), ("editeru", "Éditeur de code")] {
            assert_eq!(noms(t).first().map(String::as_str), Some(n), "{t}");
        }
        // Une vraie réponse passe avant, et seule.
        assert_eq!(noms("pain"), ["Paint"]);
        for t in ["zzzz", "pan", "facture", "document"] {
            assert!(noms(t).is_empty(), "{t} : {:?}", noms(t));
        }
    }

    pub(crate) fn appli(nom: &str) -> Appli {
        Appli { id: format!("Demo.{}", nom.replace(' ', "")), nom: nom.into(), cle: simplifier(nom) }
    }

    /// Des applis et des icônes inventées, pour les rendus.
    /// Remplace les applis de ce PC par celles-ci (nom, icône).
    pub(crate) fn inventer(l: Vec<(String, Image)>) -> Vec<Appli> {
        let mut e = etat().lock().unwrap();
        e.px = l[0].1.w;
        let mut v: Vec<Appli> = l
            .into_iter()
            .map(|(n, i)| {
                let a = appli(&n);
                e.icones.insert(a.id.clone(), Some(Arc::new(i)));
                a
            })
            .collect();
        v.sort_by(|a, b| a.cle.cmp(&b.cle));
        (e.liste, e.lue) = (Arc::new(v.clone()), true);
        v
    }

    pub(crate) fn exemples() -> Vec<Appli> {
        let noms = [
            "Agenda", "Atelier photo", "Bloc-notes", "Calculatrice", "Carnet", "Cartes", "Chirp", "Courriel", "Dessin vectoriel", "Éditeur de code", "Enregistreur", "Facturier", "Galerie", "Harbor", "Horloge", "Journal", "Lattice",
            "Lecteur vidéo", "Météo", "Musique", "Navigateur", "Orbit Studio", "Paint", "Podcasts", "Présentations", "Rappels", "Réseau", "Sauvegarde", "Tableur", "Terminal", "Traitement de texte", "Vinyl", "Visionneuse",
        ];
        let l: Vec<Appli> = noms.iter().map(|n| appli(n)).collect();
        let mut e = etat().lock().unwrap();
        let t = 64;
        e.px = t;
        for (i, a) in l.iter().enumerate() {
            let c = [0x005B_65F2u32, 0x0021_96F3, 0x0034_C759, 0x00FF_9F0A, 0x00AF_52DE, 0x00FF_453A, 0x0030_B0C7][i % 7];
            // Un carré arrondi.
            let px = (0..t * t)
                .map(|k| {
                    let (x, y) = ((k % t) as f32 - 31.5, (k / t) as f32 - 31.5);
                    let d = ((x.abs() - 16.0).max(0.0).powi(2) + (y.abs() - 16.0).max(0.0).powi(2)).sqrt();
                    if d <= 14.0 { 0xFF00_0000 | c } else { 0 }
                })
                .collect();
            e.icones.insert(a.id.clone(), Some(Arc::new(Image { w: t, h: t, px })));
        }
        (e.liste, e.lue) = (Arc::new(l.clone()), true);
        l
    }

    #[test]
    fn recherche() {
        let l: Vec<Appli> = ["Bloc-notes", "Éditeur de code", "Notes adhésives", "Outil de code", "Visual Studio Code"].iter().map(|n| appli(n)).collect();
        let noms = |r: &str| chercher(&l, r).into_iter().map(|a| a.nom).collect::<Vec<_>>();
        assert_eq!(noms("note"), ["Notes adhésives", "Bloc-notes"]);
        assert_eq!(noms("édit"), ["Éditeur de code"]);
        assert_eq!(noms("code stu"), ["Visual Studio Code"]);
        assert_eq!(noms("vsc"), ["Visual Studio Code"]);
        assert_eq!(noms("tudio"), ["Visual Studio Code"]);
        assert!(noms("zzz").is_empty() && noms("  ").is_empty());
    }

    #[test]
    fn tri_des_applis() {
        assert!(est_une_appli("Orbit", "Orbit.exe") && est_une_appli("Réseau", "Demo!App"));
        assert!(!est_une_appli("Orbit Help", "{6D809377}\\Orbit\\aide.chm"));
        assert!(!est_une_appli("Site d'Orbit", "https://exemple.org/"));
        assert!(!est_une_appli("Désinstaller Orbit", "x") && !est_une_appli("Uninstall Orbit", "x"));
    }

    /// Les applis de ce PC (nombres seulement) : `cargo test --release applis_reelles -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn applis_reelles() {
        let t = Instant::now();
        relever(52, HWND::default(), 0);
        while !liste().1 {
            std::thread::sleep(Duration::from_millis(5));
        }
        let (l, _) = liste();
        println!("{} applis en {:?}", l.len(), t.elapsed());
        while etat().lock().unwrap().en_cours {
            std::thread::sleep(Duration::from_millis(20));
        }
        let sans = l.iter().filter(|a| icone(&a.id).is_none()).count();
        println!("icônes en {:?}, {sans} sans icône", t.elapsed());
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        println!("{} avec un programme", l.iter().filter(|a| programme(&a.id).is_some()).count());
        assert!(l.len() > 10 && sans * 5 < l.len());
        assert!(chercher(&l, "calc").iter().any(|a| a.id.contains("Calculator")));
    }
}
