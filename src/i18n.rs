//! Traduction français / anglais.
//!
//! Chaque texte est écrit dans les deux langues à l'endroit où il sert :
//! `tr("Ouvrir", "Open")`. La langue vient des réglages, ou de Windows en « Auto ».

use crate::config::{self, Langue};

/// Langue effectivement utilisée (jamais `Auto`).
pub fn langue() -> Langue {
    match config::get().langue {
        Langue::Auto => systeme(),
        l => l,
    }
}

fn systeme() -> Langue {
    // Identifiant de langue principal : 0x0C = français.
    let id = unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() };
    if id & 0x3FF == 0x0C {
        Langue::Fr
    } else {
        Langue::En
    }
}

/// Renvoie le texte dans la langue choisie.
pub fn tr(fr: &'static str, en: &'static str) -> &'static str {
    if langue() == Langue::Fr {
        fr
    } else {
        en
    }
}
