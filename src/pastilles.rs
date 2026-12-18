//! Pastilles du dock : ce qui attend derrière une icône.
//!
//! - la Corbeille : nombre d'éléments ;
//! - un nombre écrit par l'appli dans son titre, « (3) WhatsApp » ou
//!   « Boîte de réception (12) - Gmail » ;
//! - la petite icône que l'appli pose elle-même sur la barre des tâches
//!   (reçue par trayhost.rs quand le dock remplace la barre) ;
//! - un simple point quand une fenêtre réclame l'attention (elle « clignote »).

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, OnceLock};

use windows::Win32::Foundation::HWND;

use crate::render::Image;

#[derive(Clone)]
pub enum Pastille {
    Nombre(u32),
    Icone(Arc<Image>),
    Point,
}

static CORBEILLE: AtomicI64 = AtomicI64::new(0);

thread_local! {
    static CLIGNOTE: RefCell<HashSet<isize>> = RefCell::new(HashSet::new());
    static ICONES: RefCell<HashMap<isize, Arc<Image>>> = RefCell::new(HashMap::new());
}

/// Compte la Corbeille régulièrement, dans un fil à part (lent si elle est pleine).
pub fn suivre_corbeille() {
    static LANCE: OnceLock<()> = OnceLock::new();
    if LANCE.set(()).is_err() {
        return;
    }
    std::thread::spawn(|| loop {
        use windows::Win32::UI::Shell::{SHQueryRecycleBinW, SHQUERYRBINFO};
        let mut q = SHQUERYRBINFO { cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32, ..Default::default() };
        if unsafe { SHQueryRecycleBinW(None, &mut q) }.is_ok() {
            CORBEILLE.store(q.i64NumItems, Ordering::Relaxed);
        }
        std::thread::sleep(std::time::Duration::from_secs(4));
    });
}

/// La Corbeille contient-elle quelque chose ? (pour choisir son icône)
pub fn corbeille_pleine() -> bool {
    CORBEILLE.load(Ordering::Relaxed) > 0
}

pub fn corbeille() -> Option<Pastille> {
    let n = CORBEILLE.load(Ordering::Relaxed);
    (n > 0).then_some(Pastille::Nombre(n.min(u32::MAX as i64) as u32))
}

pub fn clignote(h: HWND, oui: bool) {
    CLIGNOTE.with(|c| {
        let mut c = c.borrow_mut();
        if oui {
            c.insert(h.0 as isize);
        } else {
            c.remove(&(h.0 as isize));
        }
    });
}

pub fn poser_icone(h: HWND, img: Option<Arc<Image>>) {
    ICONES.with(|c| {
        let mut c = c.borrow_mut();
        match img {
            Some(i) => c.insert(h.0 as isize, i),
            None => c.remove(&(h.0 as isize)),
        };
    });
}

/// Nombre de messages non lus annoncé par un titre de fenêtre.
pub fn nombre_du_titre(titre: &str) -> Option<u32> {
    let lire = |s: &str| -> Option<u32> {
        let (n, _) = s.strip_prefix('(')?.split_once(')')?;
        n.trim_end_matches('+').parse().ok().filter(|n| *n > 0)
    };
    if let Some(n) = lire(titre.trim_start_matches(|c: char| !c.is_alphanumeric() && c != '(')) {
        return Some(n);
    }
    // Au milieu du titre, seulement pour les messageries : « rapport (2).pdf »
    // n'a rien à voir avec des messages non lus.
    let bas = titre.to_lowercase();
    let messagerie = ["gmail", "outlook", "réception", "inbox", "proton mail", "messenger", "yahoo"].iter().any(|m| bas.contains(m));
    messagerie.then(|| titre.match_indices('(').find_map(|(i, _)| lire(&titre[i..]))).flatten()
}

/// La pastille d'une appli, d'après toutes ses fenêtres.
pub fn appli(fenetres: &[HWND], titre: impl Fn(HWND) -> String) -> Option<Pastille> {
    let total: u32 = fenetres.iter().filter_map(|h| nombre_du_titre(&titre(*h))).fold(0, |a, b| a.saturating_add(b));
    if total > 0 {
        return Some(Pastille::Nombre(total));
    }
    if let Some(i) = ICONES.with(|c| fenetres.iter().find_map(|h| c.borrow().get(&(h.0 as isize)).cloned())) {
        return Some(Pastille::Icone(i));
    }
    CLIGNOTE.with(|c| fenetres.iter().any(|h| c.borrow().contains(&(h.0 as isize)))).then_some(Pastille::Point)
}

#[cfg(test)]
mod tests {
    use super::nombre_du_titre as n;

    #[test]
    fn titres() {
        assert_eq!(n("(3) WhatsApp"), Some(3));
        assert_eq!(n("• (12) Discord | #général"), Some(12));
        assert_eq!(n("(99+) Facebook"), Some(99));
        assert_eq!(n("Boîte de réception (7) - moi@gmail.com - Gmail - Vivaldi"), Some(7));
        assert_eq!(n("rapport (2).pdf - Lecteur"), None);
        assert_eq!(n("Gmail"), None);
        assert_eq!(n("(0) Rien"), None);
        assert_eq!(n("(brouillon) texte"), None);
    }
}
