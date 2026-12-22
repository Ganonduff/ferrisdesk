//! Les applis épinglées à la barre des tâches de Windows : le dock les reprend au premier
//! lancement, dans le même ordre.
//!
//! Windows en garde la liste dans le registre (`Taskband\Favorites`) : pour chacune, un octet à
//! zéro, une taille et son adresse dans l'Explorateur ; un octet 0xFF à la fin. Ce format n'est
//! pas documenté : s'il change, on prend les raccourcis de leur dossier, sans l'ordre. Rien
//! n'est modifié du côté de Windows.

use std::ffi::c_void;
use std::path::{Path, PathBuf};

use windows::core::{w, Interface, PCWSTR};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Com::*;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::*;

use crate::config::{self, Config};
use crate::{appmenu, dock, journal, stash};

/// Le dossier « Applications ». Ses éléments portent l'identifiant de l'appli, donné par
/// Windows avec ou sans ce début.
const APPLICATIONS: &str = "::{4234d49b-0245-4df3-b780-3893943456e1}\\";
const CORBEILLE: &str = "::{645ff040-5081-101b-9f08-00aa002f954e}";
const EXPLORATEUR: &str = "Microsoft.Windows.Explorer";

/// Une appli épinglée : ce que le dock en gardera.
#[derive(Clone, Debug, PartialEq)]
struct Epingle {
    chemin: String,
    /// Le raccourci n'existe que dans le dossier de la barre des tâches : Windows l'effacerait
    /// avec l'épingle, le dock en garde donc une copie.
    copier: bool,
}

/// Au démarrage : un nouvel utilisateur retrouve ses applis, une seule fois.
pub fn au_demarrage() {
    if config::get().dock_a_remplir {
        ajouter();
        journal::log(&format!("Premier lancement : {} appli(s) reprise(s) de la barre des tâches", config::get().dock_repris.len()));
    }
}

/// Y a-t-il quelque chose à reprendre (ou à retirer) ?
pub fn proposee(c: &Config) -> bool {
    thread_local!(static VUES: std::cell::OnceCell<Vec<Epingle>> = const { std::cell::OnceCell::new() });
    !c.dock_par_ecran && (!c.dock_repris.is_empty() || VUES.with(|v| !manquantes(v.get_or_init(epinglees), &c.dock_apps).is_empty()))
}

/// Le choix de la fenêtre d'accueil : reprend ces applis, ou retire celles qu'on a reprises.
pub fn basculer() {
    let repris = config::get().dock_repris.clone();
    if repris.is_empty() {
        return ajouter();
    }
    config::update(|c| {
        c.dock_apps.retain(|p| !repris.contains(p));
        c.dock_repris.clear();
    });
    for p in repris.iter().map(Path::new).filter(|p| p.parent() == Some(&copies())) {
        let _ = std::fs::remove_file(p);
    }
}

fn ajouter() {
    // (Lu avant de toucher aux réglages : ils sont verrouillés pendant `update`.)
    let l: Vec<String> = manquantes(&epinglees(), &config::get().dock_apps).into_iter().filter_map(garder).collect();
    config::update(|c| {
        c.dock_a_remplir = false;
        c.dock_apps.extend(l.iter().cloned());
        c.dock_repris = l;
    });
}

/// Celles que le dock n'a pas encore, sous une forme ou une autre (raccourci, programme).
fn manquantes(l: &[Epingle], dock_apps: &[String]) -> Vec<Epingle> {
    let mut vues: Vec<String> = dock_apps.iter().map(|p| dock::identite(p)).collect();
    let mut out = Vec::new();
    for e in l {
        let id = dock::identite(&e.chemin);
        if id.is_empty() || !vues.contains(&id) {
            vues.push(id);
            out.push(e.clone());
        }
    }
    out
}

fn copies() -> PathBuf {
    stash::app_dir().join("Raccourcis")
}

fn garder(e: Epingle) -> Option<String> {
    if !e.copier {
        return Some(e.chemin);
    }
    let copie = copies().join(Path::new(&e.chemin).file_name()?);
    std::fs::create_dir_all(copies()).ok()?;
    std::fs::copy(&e.chemin, &copie).ok()?;
    Some(copie.display().to_string())
}

// ---------------------------------------------------------------------------
// Ce que dit Windows

fn epinglees() -> Vec<Epingle> {
    let dossier = std::env::var("APPDATA").map(|a| PathBuf::from(a).join("Microsoft\\Internet Explorer\\Quick Launch\\User Pinned\\TaskBar")).unwrap_or_default();
    lire(&favoris(), &dossier, &menus_demarrer())
}

fn lire(favoris: &[u8], dossier: &Path, menus: &[PathBuf]) -> Vec<Epingle> {
    let mut noms: Vec<String> = decouper(favoris).iter().filter_map(|p| nom_de(p.as_ptr() as *const ITEMIDLIST)).collect();
    if noms.is_empty() {
        noms = stash::list_dir(dossier).iter().map(|p| p.display().to_string()).filter(|p| est_raccourci(p)).collect();
        noms.sort_by_key(|n| n.to_lowercase());
    }
    noms.iter().filter_map(|n| traduire(n, menus)).collect()
}

fn favoris() -> Vec<u8> {
    const CLE: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Taskband");
    unsafe {
        let mut n = 0u32;
        if RegGetValueW(HKEY_CURRENT_USER, CLE, w!("Favorites"), RRF_RT_REG_BINARY, None, None, Some(&mut n)) != ERROR_SUCCESS {
            return Vec::new();
        }
        let mut b = vec![0u8; n as usize];
        let r = RegGetValueW(HKEY_CURRENT_USER, CLE, w!("Favorites"), RRF_RT_REG_BINARY, None, Some(b.as_mut_ptr() as *mut c_void), Some(&mut n));
        b.truncate(if r == ERROR_SUCCESS { n as usize } else { 0 });
        b
    }
}

/// Les adresses de la liste. On s'arrête à la première qui n'est pas bien formée : elles sont
/// ensuite données à Windows, qui les lit sans vérifier.
fn decouper(mut b: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    while let [0, a, b1, c, d, reste @ ..] = b {
        let n = u32::from_le_bytes([*a, *b1, *c, *d]) as usize;
        let Some(adresse) = reste.get(..n).filter(|p| bien_formee(p)) else { break };
        out.push(adresse);
        b = &reste[n..];
    }
    out
}

/// Une suite de morceaux (taille sur deux octets, elle comprise) finie par une taille nulle.
fn bien_formee(p: &[u8]) -> bool {
    let mut i = 0;
    while let Some(t) = p.get(i..i + 2) {
        match u16::from_le_bytes([t[0], t[1]]) as usize {
            0 => return i > 0,
            1 | 2 => return false,
            n => i += n,
        }
    }
    false
}

/// Le chemin ou le nom interne d'une adresse de l'Explorateur.
fn nom_de(adresse: *const ITEMIDLIST) -> Option<String> {
    unsafe {
        let item: IShellItem = SHCreateItemFromIDList(adresse).ok()?;
        let p = item.GetDisplayName(SIGDN_DESKTOPABSOLUTEPARSING).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

fn est_raccourci(p: &str) -> bool {
    p.to_lowercase().ends_with(".lnk")
}

fn traduire(nom: &str, menus: &[PathBuf]) -> Option<Epingle> {
    let tel_quel = |chemin: String| Some(Epingle { chemin, copier: false });
    let id = nom.get(..APPLICATIONS.len()).filter(|d| d.eq_ignore_ascii_case(APPLICATIONS)).map_or(nom, |_| &nom[APPLICATIONS.len()..]);
    if !Path::new(id).is_absolute() {
        return appli(id);
    }
    if !Path::new(nom).exists() {
        return None;
    }
    if !est_raccourci(nom) {
        return tel_quel(nom.into());
    }
    let l = Lien::lire(Path::new(nom))?;
    if l.cible.is_empty() {
        // Pas un fichier : une appli du Store, l'Explorateur, un dossier spécial.
        if l.interne.to_lowercase().starts_with(CORBEILLE) {
            return None; // le dock a déjà la sienne
        }
        if let Some(e) = appli(&l.id) {
            return Some(e);
        }
    } else if !stash::sur_le_reseau(Path::new(&l.cible)) && !l.cible.to_lowercase().contains("\\installer\\") && !Path::new(&l.cible).exists() {
        return None; // appli désinstallée
    }
    match jumeau(Path::new(nom), &l, menus) {
        Some(p) => tel_quel(p.display().to_string()),
        None => Some(Epingle { chemin: nom.into(), copier: true }),
    }
}

/// Une appli désignée par son identifiant.
fn appli(id: &str) -> Option<Epingle> {
    let chemin = if id.eq_ignore_ascii_case(EXPLORATEUR) {
        format!("{}\\explorer.exe", std::env::var("SystemRoot").unwrap_or("C:\\Windows".into()))
    } else {
        stash::appli_existe(id).then(|| dock::epingle_store(id))?
    };
    Some(Epingle { chemin, copier: false })
}

#[derive(PartialEq)]
struct Lien {
    cible: String,
    args: String,
    id: String,
    interne: String,
}

impl Lien {
    fn lire(p: &Path) -> Option<Self> {
        unsafe {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
            let w: Vec<u16> = p.as_os_str().to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect();
            link.cast::<IPersistFile>().ok()?.Load(PCWSTR(w.as_ptr()), STGM_READ).ok()?;
            let texte = |b: &[u16]| String::from_utf16_lossy(&b[..b.iter().position(|c| *c == 0).unwrap_or(0)]);
            let (mut c, mut a) = ([0u16; 1024], [0u16; 2048]);
            let _ = link.GetPath(&mut c, std::ptr::null_mut(), 0);
            let _ = link.GetArguments(&mut a);
            let mut interne = String::new();
            if let Ok(adresse) = link.GetIDList() {
                if !adresse.is_null() {
                    interne = nom_de(adresse).unwrap_or_default();
                    CoTaskMemFree(Some(adresse as *const _));
                }
            }
            let id = link.cast::<IPropertyStore>().ok().and_then(|s| appmenu::id_de(&s)).unwrap_or_default();
            Some(Self { cible: texte(&c), args: texte(&a), id, interne })
        }
    }
}

fn menus_demarrer() -> Vec<PathBuf> {
    ["APPDATA", "PROGRAMDATA"].iter().filter_map(|v| std::env::var(v).ok()).map(|v| PathBuf::from(v).join("Microsoft\\Windows\\Start Menu\\Programs")).collect()
}

/// Le même raccourci dans le menu Démarrer : lui, l'appli le tient à jour.
fn jumeau(p: &Path, l: &Lien, menus: &[PathBuf]) -> Option<PathBuf> {
    fn chercher(dossier: &Path, nom: &std::ffi::OsStr, l: &Lien, niveau: u32) -> Option<PathBuf> {
        let mut sous = Vec::new();
        for e in std::fs::read_dir(dossier).ok()?.flatten() {
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                sous.push(e.path());
            } else if e.file_name().eq_ignore_ascii_case(nom) && Lien::lire(&e.path()).is_some_and(|x| x.cible.eq_ignore_ascii_case(&l.cible) && x.args == l.args && x.id == l.id) {
                return Some(e.path());
            }
        }
        sous.iter().filter(|_| niveau < 3).find_map(|d| chercher(d, nom, l, niveau + 1))
    }
    menus.iter().find_map(|m| chercher(m, p.file_name()?, l, 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn liste(adresses: &[Vec<u8>]) -> Vec<u8> {
        let mut b = Vec::new();
        for a in adresses {
            b.push(0);
            b.extend((a.len() as u32).to_le_bytes());
            b.extend(a);
        }
        b.push(0xFF);
        b
    }

    #[test]
    fn liste_de_windows() {
        let (a, b) = (vec![4, 0, 7, 7, 3, 0, 9, 0, 0], vec![3, 0, 1, 0, 0]);
        assert_eq!(decouper(&liste(&[a.clone(), b.clone()])), [&a[..], &b[..]]);
        assert!(decouper(&[]).is_empty() && decouper(&[0xFF]).is_empty() && decouper(&[0, 1]).is_empty());
        // Abîmée : on garde le début, sans jamais lire plus loin que la fin.
        for mauvaise in [vec![], vec![0, 0], vec![1, 0, 0, 0], vec![200, 0, 1, 0, 0], vec![4, 0, 7, 7], vec![4, 0, 7, 7, 0]] {
            assert_eq!(decouper(&liste(&[b.clone(), mauvaise])), [&b[..]]);
        }
        let mut coupee = liste(&[a.clone(), b]);
        coupee.truncate(16);
        assert_eq!(decouper(&coupee), [&a[..]]);
    }

    fn adresse(nom: &str) -> Vec<u8> {
        unsafe {
            let w: Vec<u16> = nom.encode_utf16().chain(std::iter::once(0)).collect();
            let mut p: *mut ITEMIDLIST = std::ptr::null_mut();
            SHParseDisplayName(PCWSTR(w.as_ptr()), None, &mut p, 0, None).unwrap();
            let v = std::slice::from_raw_parts(p as *const u8, ILGetSize(Some(p)) as usize).to_vec();
            CoTaskMemFree(Some(p as *const _));
            v
        }
    }

    fn lien(p: &Path, cible: &str, args: &str) {
        unsafe {
            let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            let w = |t: &str| t.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
            let (c, a, f) = (w(cible), w(args), w(&p.display().to_string()));
            l.SetPath(PCWSTR(c.as_ptr())).unwrap();
            l.SetArguments(PCWSTR(a.as_ptr())).unwrap();
            l.cast::<IPersistFile>().unwrap().Save(PCWSTR(f.as_ptr()), true).unwrap();
        }
    }

    /// Un premier lancement, avec une fausse barre des tâches (dossier d'essai) :
    /// `cargo test --release reprise_reelle -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn reprise_reelle() {
        assert!(std::env::var("LOCALAPPDATA").unwrap().contains("ferrisdesk-essai"));
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let base = stash::app_dir().join("essai-reprise");
        let _ = std::fs::remove_dir_all(&base);
        let (barre, menu) = (base.join("TaskBar"), base.join("Menu"));
        std::fs::create_dir_all(&barre).unwrap();
        std::fs::create_dir_all(menu.join("Outils")).unwrap();
        let sys = |n: &str| format!("C:\\Windows\\System32\\{n}");
        lien(&barre.join("Notes.lnk"), &sys("notepad.exe"), "");
        lien(&menu.join("Outils\\Notes.lnk"), &sys("notepad.exe"), "");
        // Même nom dans le menu Démarrer, mais pas la même chose.
        lien(&barre.join("Console.lnk"), &sys("cmd.exe"), "/k ver");
        lien(&menu.join("Console.lnk"), &sys("cmd.exe"), "");
        lien(&barre.join("Partie.lnk"), "C:\\Appli disparue\\x.exe", "");
        lien(&barre.join("Corbeille.lnk"), "::{645FF040-5081-101B-9F08-00AA002F954E}", "");
        let calc = "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App";
        let mut attendu = vec![
            Epingle { chemin: barre.join("Console.lnk").display().to_string(), copier: true },
            Epingle { chemin: menu.join("Outils\\Notes.lnk").display().to_string(), copier: false },
        ];
        let mut adresses: Vec<Vec<u8>> = ["Console.lnk", "Partie.lnk", "Corbeille.lnk", "Notes.lnk"].iter().map(|n| adresse(&barre.join(n).display().to_string())).collect();
        // Sans la liste du registre : le dossier, par ordre alphabétique.
        assert_eq!(lire(&[], &barre, &[menu.clone()]), attendu);
        if stash::appli_existe(calc) {
            adresses.insert(1, adresse(&format!("shell:AppsFolder\\{calc}")));
            attendu.insert(1, Epingle { chemin: format!("shell:AppsFolder\\{calc}"), copier: false });
        } else {
            println!("Calculatrice absente : appli du Store non essayée");
        }
        let l = lire(&liste(&adresses), &barre, &[menu.clone()]);
        assert_eq!(l, attendu);
        // Déjà dans le dock sous une autre forme : pas repris deux fois.
        assert_eq!(manquantes(&l, &[sys("notepad.exe")]).len(), l.len() - 1);
        let copie = garder(l[0].clone()).unwrap();
        assert!(Path::new(&copie).exists() && copie.contains("\\Raccourcis\\"));

        // La vraie barre des tâches de ce PC (lue seulement), comme au premier lancement.
        let t = std::time::Instant::now();
        let vraies = epinglees();
        println!("{} épinglée(s), lues en {:?}", vraies.len(), t.elapsed());
        config::update(|c| *c = Config { dock_a_remplir: true, ..Config::default() });
        au_demarrage();
        let c = config::get();
        assert_eq!((c.dock_apps.len(), c.dock_repris.clone(), c.dock_a_remplir), (manquantes(&vraies, &[]).len(), c.dock_apps.clone(), false));
        assert!(proposee(&c) || vraies.is_empty());
        // Retirées puis reprises ; ce que l'utilisateur a ajouté lui-même reste.
        config::update(|c| c.dock_apps.push("C:\\a-moi.exe".into()));
        if !vraies.is_empty() {
            basculer();
            assert_eq!(config::get().dock_apps, ["C:\\a-moi.exe"]);
            assert!(config::get().dock_repris.is_empty() && proposee(&config::get()));
            basculer();
            assert_eq!(config::get().dock_apps.len(), c.dock_apps.len() + 1);
        }
        // Une seule fois : ce qu'on retire ensuite du dock n'y revient pas au lancement suivant.
        config::update(|c| c.dock_apps.clear());
        au_demarrage();
        assert!(config::get().dock_apps.is_empty());
        let _ = std::fs::remove_dir_all(&base);
    }
}
