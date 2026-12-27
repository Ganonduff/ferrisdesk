//! Épingler sur l'îlot une appli du menu Démarrer de Windows.
//!
//! Windows ne laisse personne ajouter une ligne au menu du clic droit de son menu Démarrer. On
//! regarde donc sur quelle appli ce clic a été fait (par l'interface d'accessibilité de Windows,
//! celle des lecteurs d'écran), et c'est l'îlot qui propose de l'épingler.

use std::sync::Mutex;

use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Accessibility::{CUIAutomation, IUIAutomation};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WindowFromPoint, WM_APP};

use crate::applis::{self, simplifier, Appli};
use crate::{config, dock, ilot, journal};

/// L'appli est trouvée (envoyé à la fenêtre principale).
pub const WM_PROPOSER: u32 = WM_APP + 75;

/// L'appli sur laquelle on a cliqué, et où.
static TROUVEE: Mutex<Option<(String, i32, i32)>> = Mutex::new(None);

pub fn actif() -> bool {
    let c = config::get();
    c.ilot && c.ilot_demarrer
}

/// Les programmes qui dessinent le menu Démarrer et sa recherche (Windows 11, puis 10).
fn est_demarrer(exe: &str) -> bool {
    let nom = exe.rsplit('\\').next().unwrap_or_default().to_lowercase();
    ["startmenuexperiencehost.exe", "searchhost.exe", "searchapp.exe"].contains(&nom.as_str())
}

/// Clic droit quelque part sur l'écran.
pub fn clic_droit(main: HWND, x: i32, y: i32) {
    if !actif() || !dock::exe_of(unsafe { WindowFromPoint(POINT { x, y }) }).is_some_and(|e| est_demarrer(&e)) {
        return;
    }
    let main = main.0 as isize;
    std::thread::spawn(move || unsafe {
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        match sous(x, y) {
            Ok(Some(id)) => {
                if let Ok(mut t) = TROUVEE.lock() {
                    *t = Some((id, x, y));
                }
                let _ = PostMessageW(HWND(main as *mut _), WM_PROPOSER, WPARAM(0), LPARAM(0));
            }
            Ok(None) => {}
            Err(e) => journal::log(&format!("Menu Démarrer : l'appli sous la souris n'a pas pu être lue ({e})")),
        }
        if com {
            CoUninitialize();
        }
    });
}

pub fn proposer() {
    if let Some((id, x, y)) = TROUVEE.lock().ok().and_then(|mut t| t.take()) {
        ilot::proposer(&dock::epingle_store(&id), x, y);
    }
}

/// L'appli du menu Démarrer à cet endroit de l'écran.
unsafe fn sous(x: i32, y: i32) -> windows::core::Result<Option<String>> {
    let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
    // Relevé tout de suite : dans un instant, le menu de Windows sera devant.
    let mut element = uia.ElementFromPoint(POINT { x, y })?;
    let parents = uia.ControlViewWalker()?;
    let mut vus = Vec::new();
    // On clique sur le texte ou l'icône : l'appli est un peu plus haut.
    for _ in 0..4 {
        let t = |b: windows::core::Result<windows::core::BSTR>| b.map(|b| b.to_string()).unwrap_or_default();
        vus.push((t(element.CurrentAutomationId()), t(element.CurrentName())));
        let Ok(p) = parents.GetParentElement(&element) else { break };
        element = p;
    }
    let l = applis::toutes();
    Ok(vus.iter().find_map(|(id, nom)| reconnaitre(&l, id, nom)).map(|a| a.id.clone()))
}

/// L'appli que montre un élément du menu Démarrer : par son identifiant s'il est là, sinon par
/// son nom, que Windows fait parfois suivre d'autre chose (« Calculatrice, Application »).
fn reconnaitre<'a>(l: &'a [Appli], id: &str, nom: &str) -> Option<&'a Appli> {
    let (id, nom) = (id.to_lowercase(), simplifier(nom.trim()));
    let par_id = l.iter().filter(|a| {
        let i = a.id.to_lowercase();
        id == i || id.strip_suffix(&i).is_some_and(|d| d.ends_with('~')) || (i.len() > 8 && id.contains(&i))
    });
    let par_nom = || l.iter().filter(|a| nom.strip_prefix(&a.cle).is_some_and(|r| !a.cle.is_empty() && (r.is_empty() || (a.cle.len() > 2 && r.starts_with([',', ' '])))));
    par_id.max_by_key(|a| a.id.len()).or_else(|| par_nom().max_by_key(|a| a.cle.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reconnaitre_l_appli() {
        let l: Vec<Appli> = [("Demo.Calc_8wekyb3d8bbwe!App", "Calculatrice"), ("Chrome", "Google Chrome"), ("Demo.Paint!App", "Paint"), ("Demo.Paint3D!App", "Paint 3D"), ("X", "Éditeur")]
            .iter()
            .map(|(i, n)| Appli { id: i.to_string(), nom: n.to_string(), cle: simplifier(n) })
            .collect();
        let r = |id: &str, nom: &str| reconnaitre(&l, id, nom).map(|a| a.nom.as_str());
        assert_eq!(r("tile-P~Demo.Calc_8wekyb3d8bbwe!App", ""), Some("Calculatrice"));
        assert_eq!(r("tile-W~Chrome", "autre"), Some("Google Chrome"));
        assert_eq!(r("", "Calculatrice, Application"), Some("Calculatrice"));
        assert_eq!(r("", "Paint 3D"), Some("Paint 3D"));
        assert_eq!(r("", "Paint"), Some("Paint"));
        assert_eq!(r("", "ÉDITEUR"), Some("Éditeur"));
        // Ni un mot qui commence pareil, ni les morceaux du menu lui-même.
        assert_eq!(r("", "Paintball"), None);
        assert_eq!(r("StartMenu", "Toutes les applications"), None);
        assert_eq!(r("", ""), None);
        assert!(est_demarrer(r"C:\Windows\SystemApps\X\StartMenuExperienceHost.exe") && !est_demarrer(r"C:\Windows\explorer.exe"));
    }
}
