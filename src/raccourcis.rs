//! Raccourcis clavier, valables partout dans Windows, même quand une autre appli est devant.
//!
//! Windows les réserve pour nous (RegisterHotKey) et nous envoie WM_HOTKEY : on ne lit donc
//! jamais ce qui est tapé ailleurs. Une combinaison déjà prise par une autre appli est refusée,
//! et les réglages le disent.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;

use crate::arbre::Dir;
use crate::config::{self, Config};
use crate::i18n::tr;
use crate::mosaique::Ordre;

/// Numéros de WM_HOTKEY : 1 est à Impr écran (main.rs).
const ECHAP: i32 = 2;
const BASE: i32 = 10;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    EnclosDevant,
    EnclosCacher,
    Rabat,
    Ilot,
    Notifs,
    Presse,
    Dock,
    Reglages,
    Applis,
    Mosaique,
    // Seulement quand la mosaïque est active (mosaique.rs).
    AllerGauche,
    AllerDroite,
    AllerHaut,
    AllerBas,
    DeplacerGauche,
    DeplacerDroite,
    DeplacerHaut,
    DeplacerBas,
    Agrandir,
    Tourner,
    Liberer,
}

pub const ACTIONS: [Action; 21] = [Action::EnclosDevant, Action::EnclosCacher, Action::Rabat, Action::Ilot, Action::Notifs, Action::Presse, Action::Dock, Action::Reglages, Action::Applis, Action::Mosaique, Action::AllerGauche, Action::AllerDroite, Action::AllerHaut, Action::AllerBas, Action::DeplacerGauche, Action::DeplacerDroite, Action::DeplacerHaut, Action::DeplacerBas, Action::Agrandir, Action::Tourner, Action::Liberer];

/// Celles qui agissent dans la mosaïque.
pub const DANS_MOSAIQUE: [(Action, Ordre); 11] = [
    (Action::AllerGauche, Ordre::Aller(Dir::Gauche)),
    (Action::AllerDroite, Ordre::Aller(Dir::Droite)),
    (Action::AllerHaut, Ordre::Aller(Dir::Haut)),
    (Action::AllerBas, Ordre::Aller(Dir::Bas)),
    (Action::DeplacerGauche, Ordre::Deplacer(Dir::Gauche)),
    (Action::DeplacerDroite, Ordre::Deplacer(Dir::Droite)),
    (Action::DeplacerHaut, Ordre::Deplacer(Dir::Haut)),
    (Action::DeplacerBas, Ordre::Deplacer(Dir::Bas)),
    (Action::Agrandir, Ordre::Agrandir),
    (Action::Tourner, Ordre::Tourner),
    (Action::Liberer, Ordre::Liberer),
];

const WIN: u32 = MOD_WIN.0;
const CTRL: u32 = MOD_CONTROL.0;
const ALT: u32 = MOD_ALT.0;
const MAJ: u32 = MOD_SHIFT.0;

/// Une combinaison : les touches Ctrl, Alt, Maj et Win (MOD_*), et la touche (VK_*).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Touches {
    pub mods: u32,
    pub touche: u32,
}

impl Action {
    /// Son nom dans reglages.json.
    pub fn cle(self) -> &'static str {
        match self {
            Action::EnclosDevant => "enclos_devant",
            Action::EnclosCacher => "enclos_cacher",
            Action::Rabat => "rabat",
            Action::Ilot => "ilot",
            Action::Notifs => "notifications",
            Action::Presse => "presse_papiers",
            Action::Dock => "dock",
            Action::Reglages => "reglages",
            Action::Applis => "applis",
            Action::Mosaique => "mosaique",
            Action::AllerGauche => "mosaique_aller_gauche",
            Action::AllerDroite => "mosaique_aller_droite",
            Action::AllerHaut => "mosaique_aller_haut",
            Action::AllerBas => "mosaique_aller_bas",
            Action::DeplacerGauche => "mosaique_deplacer_gauche",
            Action::DeplacerDroite => "mosaique_deplacer_droite",
            Action::DeplacerHaut => "mosaique_deplacer_haut",
            Action::DeplacerBas => "mosaique_deplacer_bas",
            Action::Agrandir => "mosaique_agrandir",
            Action::Tourner => "mosaique_tourner",
            Action::Liberer => "mosaique_liberer",
        }
    }

    pub fn nom(self) -> &'static str {
        match self {
            Action::EnclosDevant => tr("Enclos devant les fenêtres", "Pens in front of windows"),
            Action::EnclosCacher => tr("Cacher ou montrer les enclos", "Hide or show the pens"),
            Action::Rabat => tr("Ouvrir ou fermer le rabat", "Open or close the flap"),
            Action::Ilot => tr("Ouvrir l'îlot", "Open the island"),
            Action::Notifs => "Notifications",
            Action::Presse => tr("Historique du presse-papiers", "Clipboard history"),
            Action::Dock => tr("Afficher ou masquer le dock", "Show or hide the dock"),
            Action::Reglages => tr("Réglages de Ferrisdesk", "Ferrisdesk settings"),
            Action::Applis => tr("Toutes les applis", "All apps"),
            Action::Mosaique => tr("Activer ou arrêter la mosaïque", "Turn tiling on or off"),
            Action::AllerGauche => tr("Passer à la fenêtre de gauche", "Go to the window on the left"),
            Action::AllerDroite => tr("Passer à la fenêtre de droite", "Go to the window on the right"),
            Action::AllerHaut => tr("Passer à la fenêtre du dessus", "Go to the window above"),
            Action::AllerBas => tr("Passer à la fenêtre du dessous", "Go to the window below"),
            Action::DeplacerGauche => tr("Déplacer la fenêtre à gauche", "Move the window left"),
            Action::DeplacerDroite => tr("Déplacer la fenêtre à droite", "Move the window right"),
            Action::DeplacerHaut => tr("Déplacer la fenêtre en haut", "Move the window up"),
            Action::DeplacerBas => tr("Déplacer la fenêtre en bas", "Move the window down"),
            Action::Agrandir => tr("Donner tout l'espace à la fenêtre", "Give the window all the space"),
            Action::Tourner => tr("Côte à côte, ou l'une sur l'autre", "Side by side, or stacked"),
            Action::Liberer => tr("Sortir la fenêtre de la mosaïque, ou la remettre", "Take the window out of the tiling, or put it back"),
        }
    }

    /// D'origine : Win + Alt + une lettre que Windows laisse libre. Pas Ctrl + Alt, qui est
    /// aussi AltGr et sert à taper des caractères (@, €...).
    fn origine(self) -> Option<Touches> {
        let lettre = match self {
            Action::EnclosDevant => 'E',
            Action::EnclosCacher => 'X',
            Action::Rabat => 'C', // le coin
            Action::Ilot => 'I',
            Action::Notifs => 'A', // les alertes
            Action::Presse => 'V', // comme Win + V
            Action::Dock => return None,
            Action::Reglages => 'O', // les options
            Action::Applis => 'S',   // Start
            Action::Mosaique => return Some(Touches { mods: WIN | ALT, touche: VK_SPACE.0 as u32 }),
            Action::AllerGauche => return Some(Touches { mods: CTRL | WIN | ALT, touche: VK_LEFT.0 as u32 }),
            Action::AllerDroite => return Some(Touches { mods: CTRL | WIN | ALT, touche: VK_RIGHT.0 as u32 }),
            Action::AllerHaut => return Some(Touches { mods: CTRL | WIN | ALT, touche: VK_UP.0 as u32 }),
            Action::AllerBas => return Some(Touches { mods: CTRL | WIN | ALT, touche: VK_DOWN.0 as u32 }),
            Action::DeplacerGauche => return Some(Touches { mods: WIN | ALT | MAJ, touche: VK_LEFT.0 as u32 }),
            Action::DeplacerDroite => return Some(Touches { mods: WIN | ALT | MAJ, touche: VK_RIGHT.0 as u32 }),
            Action::DeplacerHaut => return Some(Touches { mods: WIN | ALT | MAJ, touche: VK_UP.0 as u32 }),
            Action::DeplacerBas => return Some(Touches { mods: WIN | ALT | MAJ, touche: VK_DOWN.0 as u32 }),
            Action::Agrandir => return Some(Touches { mods: WIN | ALT, touche: VK_RETURN.0 as u32 }),
            Action::Tourner => return Some(Touches { mods: WIN | ALT | MAJ, touche: VIRTUAL_KEY(b'R' as u16).0 as u32 }),
            Action::Liberer => return Some(Touches { mods: WIN | ALT | MAJ, touche: VIRTUAL_KEY(b'F' as u16).0 as u32 }),
        };
        Some(Touches { mods: WIN | ALT, touche: lettre as u32 })
    }

    /// La combinaison choisie, ou celle d'origine.
    pub fn touches(self, c: &Config) -> Option<Touches> {
        c.raccourcis.get(self.cle()).copied().unwrap_or(self.origine())
    }

    /// Ce qu'elle demande à la mosaïque.
    pub fn ordre(self) -> Option<Ordre> {
        DANS_MOSAIQUE.iter().find(|x| x.0 == self).map(|x| x.1)
    }

    /// Windows a refusé de la réserver : une autre appli l'a déjà.
    pub fn refuse(self) -> bool {
        REFUSES.load(Ordering::Relaxed) & (1 << self as u32) != 0
    }
}

static MAIN: AtomicIsize = AtomicIsize::new(0);
static REFUSES: AtomicU32 = AtomicU32::new(0);
static SUSPENDUS: AtomicBool = AtomicBool::new(false);

fn main_hwnd() -> HWND {
    HWND(MAIN.load(Ordering::Relaxed) as *mut c_void)
}

pub fn init(main: HWND) {
    MAIN.store(main.0 as isize, Ordering::Relaxed);
    appliquer();
}

/// Réserve les combinaisons choisies, après avoir rendu les anciennes. Vrai si la liste de
/// celles que Windows refuse a changé.
pub fn appliquer() -> bool {
    let (h, c) = (main_hwnd(), config::get());
    let mut refuses = 0;
    unsafe {
        for a in ACTIONS {
            let _ = UnregisterHotKey(h, BASE + a as i32);
        }
        if c.raccourcis_actifs && !SUSPENDUS.load(Ordering::Relaxed) {
            for a in ACTIONS {
                // Les flèches ne sont prises que pendant la mosaïque.
                if !c.mosaique && a.ordre().is_some() {
                    continue;
                }
                let Some(t) = a.touches(&c) else { continue };
                if RegisterHotKey(h, BASE + a as i32, HOT_KEY_MODIFIERS(t.mods) | MOD_NOREPEAT, t.touche).is_err() {
                    refuses |= 1 << a as u32;
                }
            }
        }
    }
    REFUSES.swap(refuses, Ordering::Relaxed) != refuses
}

/// Pendant qu'on choisit une combinaison dans les réglages, les nôtres ne doivent pas réagir.
pub fn suspendre(oui: bool) {
    SUSPENDUS.store(oui, Ordering::Relaxed);
    appliquer();
}

/// Échap ferme les enclos passés devant. Réservée seulement pendant ce temps-là.
pub fn echap(oui: bool) {
    unsafe {
        let _ = UnregisterHotKey(main_hwnd(), ECHAP);
        if oui {
            let _ = RegisterHotKey(main_hwnd(), ECHAP, MOD_NOREPEAT, VK_ESCAPE.0 as u32);
        }
    }
}

/// L'action d'un WM_HOTKEY. `None` : Échap (ou un numéro qui n'est pas à nous).
pub fn action(id: usize) -> Option<Action> {
    ACTIONS.into_iter().find(|a| (BASE + *a as i32) as usize == id)
}

/// Donne une combinaison à une action (`None` : aucune). Elle est retirée à celle qui l'avait.
pub fn choisir(a: Action, t: Option<Touches>) {
    config::update(|c| {
        if t.is_some() {
            for autre in ACTIONS.into_iter().filter(|b| *b != a) {
                if autre.touches(c) == t {
                    c.raccourcis.insert(autre.cle().into(), None);
                }
            }
        }
        if t == a.origine() {
            c.raccourcis.remove(a.cle());
        } else {
            c.raccourcis.insert(a.cle().into(), t);
        }
    });
}

/// Les touches Ctrl, Alt, Maj et Win enfoncées en ce moment.
pub fn mods_enfoncees() -> u32 {
    let bas = |v: VIRTUAL_KEY| unsafe { GetKeyState(v.0 as i32) } < 0;
    let mut m = 0;
    for (oui, x) in [(bas(VK_LWIN) || bas(VK_RWIN), WIN), (bas(VK_CONTROL), CTRL), (bas(VK_MENU), ALT), (bas(VK_SHIFT), MAJ)] {
        if oui {
            m |= x;
        }
    }
    m
}

/// Cette touche ne fait que modifier les autres (Ctrl, Alt, Maj, Win).
pub fn modificateur(vk: u32) -> bool {
    [VK_LWIN, VK_RWIN, VK_CONTROL, VK_LCONTROL, VK_RCONTROL, VK_MENU, VK_LMENU, VK_RMENU, VK_SHIFT, VK_LSHIFT, VK_RSHIFT].iter().any(|v| v.0 as u32 == vk)
}

/// Pourquoi cette combinaison gênerait dans les autres applis (Ctrl + C, Alt + F4...).
pub fn deconseillee(t: Touches) -> Option<&'static str> {
    let fonction = (VK_F1.0 as u32..=VK_F24.0 as u32).contains(&t.touche);
    let ferme = t.touche == VK_F4.0 as u32 && t.mods & WIN == 0;
    let libre = t.mods & WIN != 0
        || t.mods.count_ones() >= 2
        || (fonction && (t.mods != 0 || t.touche >= VK_F13.0 as u32));
    (!libre || ferme).then(|| tr("Il faut Win, ou deux touches parmi Ctrl, Alt et Maj.", "Use Win, or two keys among Ctrl, Alt and Shift."))
}

/// Ctrl + Alt est aussi AltGr.
pub fn est_altgr(t: Touches) -> bool {
    t.mods == CTRL | ALT || t.mods == CTRL | ALT | MAJ
}

/// « Win + Alt + » : les touches déjà enfoncées.
pub fn debut(mods: u32) -> String {
    [(WIN, "Win"), (CTRL, "Ctrl"), (ALT, "Alt"), (MAJ, tr("Maj", "Shift"))].iter().filter(|m| mods & m.0 != 0).map(|m| format!("{} + ", m.1)).collect()
}

/// « Win + Alt + E ».
pub fn texte(t: Touches) -> String {
    format!("{}{}", debut(t.mods), nom_touche(t.touche))
}

fn nom_touche(vk: u32) -> String {
    let connus = [
        (VK_SPACE, tr("Espace", "Space")),
        (VK_RETURN, tr("Entrée", "Enter")),
        (VK_TAB, "Tab"),
        (VK_LEFT, "←"),
        (VK_RIGHT, "→"),
        (VK_UP, "↑"),
        (VK_DOWN, "↓"),
        (VK_HOME, tr("Début", "Home")),
        (VK_END, tr("Fin", "End")),
        (VK_PRIOR, tr("Page haut", "Page Up")),
        (VK_NEXT, tr("Page bas", "Page Down")),
        (VK_INSERT, tr("Inser", "Insert")),
        (VK_PAUSE, "Pause"),
    ];
    if let Some(c) = connus.iter().find(|c| c.0 .0 as u32 == vk) {
        return c.1.into();
    }
    if (VK_F1.0 as u32..=VK_F24.0 as u32).contains(&vk) {
        return format!("F{}", vk - VK_F1.0 as u32 + 1);
    }
    if (VK_NUMPAD0.0 as u32..=VK_NUMPAD9.0 as u32).contains(&vk) {
        return format!("{} {}", tr("Pavé", "Numpad"), vk - VK_NUMPAD0.0 as u32);
    }
    // Ce que la touche écrit sur ce clavier (le bit de poids fort signale un accent mort).
    let c = unsafe { MapVirtualKeyW(vk, MAPVK_VK_TO_CHAR) } & 0x7FFF_FFFF;
    match char::from_u32(c).filter(|c| !c.is_control() && !c.is_whitespace()) {
        Some(c) => c.to_uppercase().collect(),
        None => format!("{} {vk}", tr("Touche", "Key")),
    }
}

/// Le texte d'une entrée de menu, avec son raccourci à droite.
pub fn avec(label: &str, a: Action) -> String {
    let c = config::get();
    match a.touches(&c).filter(|_| c.raccourcis_actifs && !a.refuse()) {
        Some(t) => format!("{label}\t{}", texte(t)),
        None => label.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(mods: u32, c: char) -> Touches {
        Touches { mods, touche: c as u32 }
    }

    #[test]
    fn combinaisons() {
        // Celles d'origine sont toutes différentes, permises, et sans AltGr.
        let o: Vec<Touches> = ACTIONS.iter().filter_map(|a| a.origine()).collect();
        assert!(o.iter().enumerate().all(|(i, x)| !o[..i].contains(x) && deconseillee(*x).is_none() && !est_altgr(*x)));
        // Ce qui casserait les autres applis est refusé.
        let f = |mods, v: VIRTUAL_KEY| Touches { mods, touche: v.0 as u32 };
        for mauvais in [t(0, 'A'), t(CTRL, 'C'), t(MAJ, 'A'), t(ALT, 'E'), f(0, VK_F5), f(ALT, VK_F4), f(ALT, VK_TAB)] {
            assert!(deconseillee(mauvais).is_some(), "{mauvais:?}");
        }
        for bon in [t(WIN, 'J'), t(CTRL | MAJ, 'K'), f(CTRL, VK_F9), f(0, VK_F13)] {
            assert!(deconseillee(bon).is_none(), "{bon:?}");
        }
        assert_eq!(texte(t(WIN | ALT, 'E')), "Win + Alt + E");
        assert_eq!(texte(f(CTRL, VK_F9)), "Ctrl + F9");
        assert!(est_altgr(t(CTRL | ALT, 'E')));
        assert_eq!(ACTIONS.iter().map(|a| action((BASE + *a as i32) as usize)).collect::<Vec<_>>(), ACTIONS.map(Some));
        assert_eq!(action(1).or(action(2)), None);
    }

    /// Les choix s'enregistrent et se relisent ; un nom d'action inconnu (version plus
    /// récente) ne fait pas perdre les réglages.
    #[test]
    fn relecture() {
        let mut c = Config::default();
        assert_eq!(Action::Dock.touches(&c), None);
        c.raccourcis.insert(Action::Dock.cle().into(), Some(t(WIN | CTRL, 'K')));
        c.raccourcis.insert(Action::Ilot.cle().into(), None);
        c.raccourcis.insert("plus_tard".into(), Some(t(WIN, 'J')));
        let c: Config = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!(Action::Dock.touches(&c), Some(t(WIN | CTRL, 'K')));
        assert_eq!(Action::Ilot.touches(&c), None);
        assert_eq!(Action::Rabat.touches(&c), Some(t(WIN | ALT, 'C')));
        // Un fichier d'avant les raccourcis.
        let c: Config = serde_json::from_str("{}").unwrap();
        assert!(c.raccourcis_actifs && Action::EnclosDevant.touches(&c).is_some());
    }

    /// Réserve vraiment les combinaisons, un instant (dossier d'essai) :
    /// `cargo test --release reserver_reel -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn reserver_reel() {
        assert!(std::env::var("LOCALAPPDATA").unwrap().contains("ferrisdesk-essai"));
        config::update(|c| *c = Config::default());
        appliquer();
        let refusees: Vec<_> = ACTIONS.into_iter().filter(|a| a.refuse()).collect();
        println!("refusées : {refusees:?}");
        // Déjà prise (ici, par nous-mêmes, sous un autre numéro) : signalée.
        choisir(Action::Dock, Some(t(WIN | ALT, 'J')));
        unsafe {
            RegisterHotKey(HWND::default(), 77, MOD_WIN | MOD_ALT, 'J' as u32).unwrap();
            assert!(appliquer() && Action::Dock.refuse());
            assert_eq!(avec("Dock", Action::Dock), "Dock");
            let _ = UnregisterHotKey(HWND::default(), 77);
        }
        assert!(appliquer() && !Action::Dock.refuse());
        assert_eq!(avec("Dock", Action::Dock), "Dock\tWin + Alt + J");
        // Reprise par une autre action : la première n'a plus rien.
        choisir(Action::Ilot, Some(t(WIN | ALT, 'J')));
        assert_eq!(Action::Dock.touches(&config::get()), None);
        // Remise à celle d'origine : plus rien d'écrit pour elle.
        choisir(Action::Ilot, Some(t(WIN | ALT, 'I')));
        assert!(!config::get().raccourcis.contains_key("ilot"));
        // Suspendus pendant la saisie : la combinaison redevient libre. (Pas celle d'origine :
        // un Ferrisdesk ouvert à côté la garde.)
        choisir(Action::Ilot, Some(t(WIN | ALT, 'J')));
        assert!(appliquer() && !Action::Ilot.refuse());
        suspendre(true);
        unsafe {
            RegisterHotKey(HWND::default(), 77, MOD_WIN | MOD_ALT, 'J' as u32).unwrap();
            let _ = UnregisterHotKey(HWND::default(), 77);
        }
        suspendre(false);
        config::update(|c| c.raccourcis_actifs = false);
        appliquer();
        assert!(refusees.is_empty() || crate::gardien::instance_ouverte());
    }
}
