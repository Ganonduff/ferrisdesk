//! Pose un fichier à l'endroit précis du bureau où on l'a lâché.
//!
//! Déplacer un fichier dans le dossier Bureau ne dit pas à Windows où mettre son icône :
//! il prend le premier emplacement libre. On attend donc que l'icône apparaisse, puis on
//! demande à la vue du bureau de la placer sous le curseur.

use std::collections::HashSet;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::time::Duration;

use windows::core::{Interface, BSTR, PCWSTR, VARIANT};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::*;

use crate::{enclos, journal, stash};

/// Un dépôt qui peut finir sur le bureau : ce que le bureau contenait avant.
pub struct Pose {
    avant: HashSet<PathBuf>,
}

fn fichiers() -> HashSet<PathBuf> {
    std::fs::read_dir(stash::desktop_dir()).map(|rd| rd.flatten().map(|e| e.path()).collect()).unwrap_or_default()
}

impl Pose {
    /// À appeler avant le déplacement.
    pub fn preparer() -> Self {
        Self { avant: fichiers() }
    }

    /// À appeler après le déplacement : place les icônes arrivées entre-temps (leur nom a pu
    /// changer en cas de doublon). Ne fait rien si (x, y) n'est pas sur le bureau : une fenêtre
    /// ou un enclos a reçu le fichier. Ne bloque pas.
    pub fn placer_nouveaux(self, x: i32, y: i32) {
        if enclos::on_desktop(x, y).is_none() {
            return;
        }
        std::thread::spawn(move || unsafe {
            // L'Explorateur fait le déplacement de son côté, un peu après le lâcher.
            let mut nouveaux: Vec<PathBuf> = Vec::new();
            for _ in 0..40 {
                nouveaux = fichiers().difference(&self.avant).cloned().collect();
                if !nouveaux.is_empty() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
            for p in &nouveaux {
                if let Err(e) = placer(p, x, y) {
                    journal::log(&format!("Bureau : icône non placée ({e})"));
                }
            }
            if com {
                CoUninitialize();
            }
        });
    }
}

unsafe fn vue() -> windows::core::Result<(IFolderView2, HWND)> {
    let sw: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL)?;
    let mut h = 0i32;
    let disp = sw.FindWindowSW(&VARIANT::from(0i32 /* CSIDL_DESKTOP */), &VARIANT::default(), SWC_DESKTOP, &mut h, SWFO_NEEDDISPATCH)?;
    let sp: IServiceProvider = disp.cast()?;
    let browser: IShellBrowser = sp.QueryService(&SID_STopLevelBrowser)?;
    let v = browser.QueryActiveShellView()?;
    let h = enclos::desktop_listview().unwrap_or(v.GetWindow()?);
    Ok((v.cast()?, h))
}

/// Fait lancer `exe` par l'Explorateur : le programme n'a alors aucun lien avec celui-ci.
pub fn lancer_par_explorateur(exe: &Path, args: &str) -> windows::core::Result<()> {
    unsafe {
        let sw: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL)?;
        let mut h = 0i32;
        let disp = sw.FindWindowSW(&VARIANT::from(0i32 /* CSIDL_DESKTOP */), &VARIANT::default(), SWC_DESKTOP, &mut h, SWFO_NEEDDISPATCH)?;
        let browser: IShellBrowser = disp.cast::<IServiceProvider>()?.QueryService(&SID_STopLevelBrowser)?;
        let fond: IDispatch = browser.QueryActiveShellView()?.GetItemObject(SVGIO_BACKGROUND)?;
        let shell: IShellDispatch2 = fond.cast::<IShellFolderViewDual>()?.Application()?.cast()?;
        // (« shell:AppsFolder\\… » n'a pas de dossier de travail.)
        let dossier = exe.parent().filter(|_| exe.is_absolute()).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        shell.ShellExecute(&BSTR::from(exe.to_string_lossy().as_ref()), &VARIANT::from(BSTR::from(args)), &VARIANT::from(BSTR::from(dossier.as_str())), &VARIANT::from(BSTR::from("open")), &VARIANT::from(1i32))
    }
}

/// Ouvre un programme, un fichier ou une adresse `shell:` par l'Explorateur, hors du fil de
/// l'interface. Lancé directement, il resterait rattaché à Ferrisdesk : le Gestionnaire des
/// tâches comptait ainsi tout un navigateur dans le démarrage de Ferrisdesk.
pub fn ouvrir(cible: &str, args: &str) {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY, SW_SHOWNORMAL};
    let (cible, args) = (cible.to_string(), args.to_string());
    unsafe {
        // Le clic nous donne le droit de passer devant : on le cède à ce qui va s'ouvrir.
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
    std::thread::spawn(move || unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
        if let Err(e) = lancer_par_explorateur(Path::new(&cible), &args) {
            crate::journal::log(&format!("Ouverture par l'Explorateur impossible ({:#x}) : ouverture directe", e.code().0));
            let w = |t: &str| t.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
            let (c, a) = (w(&cible), w(&args));
            ShellExecuteW(HWND::default(), windows::core::w!("open"), PCWSTR(c.as_ptr()), PCWSTR(a.as_ptr()), PCWSTR::null(), SW_SHOWNORMAL);
        }
        windows::Win32::System::Com::CoUninitialize();
    });
}

unsafe fn placer(fichier: &Path, x: i32, y: i32) -> windows::core::Result<()> {
    let (vue, liste) = vue()?;
    let nom: Vec<u16> = fichier.as_os_str().to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect();
    let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
    SHParseDisplayName(PCWSTR(nom.as_ptr()), None, &mut pidl, 0, None)?;
    let enfant = ILFindLastID(pidl) as *const ITEMIDLIST;

    // L'Explorateur met un instant à montrer la nouvelle icône.
    let mut r = vue.GetItemPosition(enfant).map(|_| ());
    for _ in 0..60 {
        if r.is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
        r = vue.GetItemPosition(enfant).map(|_| ());
    }
    if r.is_ok() {
        // L'icône centrée sous le curseur, comme l'aperçu pendant le glissement.
        let mut p = POINT { x, y };
        let _ = ScreenToClient(liste, &mut p);
        let (mut mode, mut taille) = (FOLDERVIEWMODE::default(), 48i32);
        let _ = vue.GetViewModeAndIconSize(&mut mode, &mut taille);
        p.x -= taille / 2;
        p.y -= taille / 2;
        // Windows l'a déjà mise au bon endroit (à une demi-case près) : on n'y touche plus.
        let mut pas = POINT { x: 96, y: 96 };
        let _ = vue.GetSpacing(&mut pas);
        if vue.GetItemPosition(enfant).is_ok_and(|q| (q.x - p.x).abs() <= pas.x / 2 + 2 && (q.y - p.y).abs() <= pas.y / 2 + 2) {
            CoTaskMemFree(Some(pidl as *const c_void));
            return Ok(());
        }
        r = vue.SelectAndPositionItems(1, &enfant, Some(&p), SVSI_POSITIONITEM.0 as u32);
    }
    CoTaskMemFree(Some(pidl as *const c_void));
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe fn position(p: &Path) -> Option<(i32, i32)> {
        let (v, _) = vue().ok()?;
        let nom: Vec<u16> = p.to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect();
        let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
        SHParseDisplayName(PCWSTR(nom.as_ptr()), None, &mut pidl, 0, None).ok()?;
        let r = v.GetItemPosition(ILFindLastID(pidl)).ok().map(|p| (p.x, p.y));
        CoTaskMemFree(Some(pidl as *const c_void));
        r
    }

    /// Pose deux vrais fichiers de test sur le bureau (puis les efface) :
    /// `cargo test --release pose_reelle -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn pose_reelle() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let (v, l) = vue().unwrap();
            println!("{} icône(s), drapeaux {:#x}, espacement {:?}, liste {:?}", v.ItemCount(SVGIO_ALLVIEW).unwrap(), v.GetCurrentFolderFlags().unwrap(), { let mut e = POINT::default(); let _ = v.GetSpacing(&mut e); (e.x, e.y) }, l);
            let src = std::env::temp_dir().join("ferrisdesk-pose");
            let _ = std::fs::create_dir_all(&src);
            let bureau = stash::desktop_dir();
            let cas = [("ferrisdesk test A.txt", 1000, 500), ("ferrisdesk test B.txt", 1010, 510), ("ferrisdesk test C.txt", 2900, 600)];
            let mut vus = Vec::new();
            for (n, x, y) in cas {
                let f = src.join(n);
                std::fs::write(&f, "test").unwrap();
                let avant = fichiers();
                assert!(stash::move_to(HWND::default(), &[f], &bureau));
                assert_eq!(fichiers().difference(&avant).count(), 1);
                placer(&bureau.join(n), x, y).unwrap();
                std::thread::sleep(Duration::from_millis(2500));
                let p = position(&bureau.join(n));
                println!("{n} : lâché en ({x}, {y}), icône en {p:?}");
                vus.push(p);
            }
            std::thread::sleep(Duration::from_secs(3));
            let apres: Vec<_> = cas.iter().map(|(n, ..)| position(&bureau.join(n))).collect();
            for (n, ..) in cas {
                let _ = std::fs::remove_file(bureau.join(n));
            }
            println!("3 s plus tard : {apres:?}");
            // B est lâché sur A : Windows lui donne la place et décale A. B et C ne bougent plus.
            assert_eq!(apres[1..], vus[1..]);
            for (p, (_, x, y)) in vus.iter().zip(cas) {
                let p = p.expect("icône absente du bureau");
                // À une demi-case près (grille du bureau).
                assert!((p.0 + 24 - x).abs() <= 50 && (p.1 + 24 - y).abs() <= 50, "{p:?} pour ({x}, {y})");
            }
        }
    }

    /// Programme, fichier et appli du Store ouverts par l'Explorateur, sans lien avec nous :
    /// `cargo test ouverture_reelle -- --ignored --nocapture` (ouvre puis ferme la table des caractères)
    #[test]
    #[ignore]
    fn ouverture_reelle() {
        let d = std::env::temp_dir().join("ferrisdesk ouverture");
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("essai.cmd"), "@echo %1 %CD%> \"%~dp0fait.txt\"").unwrap();
        ouvrir(&d.join("essai.cmd").to_string_lossy(), "bonjour");
        ouvrir("charmap.exe", "");
        ouvrir("shell:AppsFolder\\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App", "");
        std::thread::sleep(Duration::from_secs(4));
        println!("{}", std::fs::read_to_string(d.join("fait.txt")).unwrap());
    }
}
