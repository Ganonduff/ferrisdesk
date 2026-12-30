//! Les icônes de l'îlot, dessinées par Ferrisdesk : des traits ronds, ouverts, et un seul trait
//! de couleur. Chaque dessin tient dans un carré de 24, en deux parties : le corps, puis le
//! trait de couleur.
//!
//! Le langage est un petit bout de celui du SVG, en positions absolues : `M x y`, `L x y`, `H x`,
//! `V y`, `C` (courbe), `Z`, plus `A r grand sens x y` (arc de cercle) et `O x y r` (cercle).

use crate::render::Canvas;
use std::cell::RefCell;
use std::collections::HashMap;

/// Le dessin d'une icône, rangé sous le caractère qu'elle remplace dans la police de Windows.
const DESSINS: &[(char, &str, &str)] = &[
    // Accueil, notifications, météo, heure, applis
    ('\u{E80F}', "M5 13.5 V20.5 H19 V13.5", "M2.5 11 L12 3.5 L21.5 11"),
    ('\u{EA8F}', "M4 17 C5.5 15.5 6 13.5 6 9 A6 0 1 18 9 C18 13.5 18.5 15.5 20 17 Z", "M9.8 21 H14.2"),
    ('\u{E753}', "M7 20 A4.5 0 1 6.7 11 A5.8 0 1 17.8 12.3 A3.9 0 1 17.5 20 Z", "M15 5 A4.5 0 1 21 10"),
    ('\u{E787}', "M3 12.5 V18 A3 0 0 6 21 H18 A3 0 0 21 18 V12.5", "M3 8.5 V8 A3 0 1 6 5 H18 A3 0 1 21 8 V8.5 Z M8 2.5 V5 M16 2.5 V5"),
    ('\u{E71D}', "M4 4 H10 V10 H4 Z M4 14 H10 V20 H4 Z M14 14 H20 V20 H14 Z", "O17 7 3.3"),
    // Musique, minuteur, étagère, presse-papiers, bureaux, icônes cachées, mises à jour, réglages
    ('\u{E8D6}', "M9.5 14.5 V5.5 L20.5 3 V11.5", "O6.5 18 3 O17.5 15 3"),
    ('\u{E916}', "M17 6.6 A8.5 1 0 20.5 13.5", "M12 13.5 L16 9.5 M10 2 H14"),
    ('\u{E8B7}', "M3 13.5 V18 A2 0 0 5 20 H19 A2 0 0 21 18 V13.5", "M3 9.5 V6 A2 0 1 5 4 H9.5 L12 7 H19 A2 0 1 21 9 V9.5 Z"),
    ('\u{E77F}', "M7.5 4.7 H6.5 A2 0 0 4.5 6.7 V19 A2 0 0 6.5 21 H17.5 A2 0 0 19.5 19 V6.7 A2 0 0 17.5 4.7 H16.5", "M9 3 H15 V6.5 H9 Z"),
    ('\u{E7C4}', "M9 4 H19 A2 0 1 21 6 V13 A2 0 1 19 15 H10 A2 0 1 8 13 V5 A1 0 1 9 4 Z", "M3.5 9 V17.5 A2 0 0 5.5 19.5 H16"),
    ('\u{E70E}', "M5 18.5 H19", "M6 12.5 L12 6.5 L18 12.5"),
    ('\u{E895}', "M19.7 14.2 A8 0 1 5.2 16.2 M4.7 20.5 V16 H9.2", "M4.3 9.8 A8 0 1 18.8 7.8 M19.3 3.5 V8 H14.8"),
    ('\u{E713}', "M3 7 H11 M19 7 H21 M3 17 H5 M13 17 H21", "O15 7 3 O9 17 3"),
    // Lecture, pause, précédent, suivant, arrêt, ajouter, recommencer
    ('\u{E768}', "M7 9 V5.2 A.7 0 1 8 4.6 L19 11.4 A.7 0 1 19 12.6 L8 19.4 A.7 0 1 7 18.8 V15", ""),
    ('\u{E769}', "M8.5 5 V19 M15.5 5 V19", ""),
    ('\u{E892}', "M18.5 9.5 V5.5 L9 12 L18.5 18.5 V14.5 M5.5 5.5 V18.5", ""),
    ('\u{E893}', "M5.5 9.5 V5.5 L15 12 L5.5 18.5 V14.5 M18.5 5.5 V18.5", ""),
    ('\u{E71A}', "M7 6 H17 A1 0 1 18 7 V17 A1 0 1 17 18 H7 A1 0 1 6 17 V7 A1 0 1 7 6 Z", ""),
    ('\u{E710}', "M12 4.5 V19.5 M4.5 12 H19.5", ""),
    ('\u{E72C}', "M5.2 7.8 A8 1 1 4.3 14.2", "M5 3.5 V8 H9.5"),
    // Son, son coupé, Wi-Fi, Bluetooth, mode sombre, capture, verrou, luminosité
    ('\u{E767}', "M11 5 L6.5 9 H3.5 V15 H6.5 L11 19 Z", "M14.8 9 A4.2 0 1 14.8 15 M17.5 5.8 A8.5 0 1 17.5 18.2"),
    ('\u{E74F}', "M11 5 L6.5 9 H3.5 V15 H6.5 L11 19 Z", "M15.5 9.5 L20.5 14.5 M20.5 9.5 L15.5 14.5"),
    ('\u{E701}', "M2.8 9.8 A12.8 0 1 21.2 9.8 M6.3 13.8 A7.9 0 1 17.7 13.8", "O12 18.3 .7"),
    ('\u{E702}', "M7 7.5 L17 16.5 L12 21 V3 L17 7.5 L7 16.5", ""),
    ('\u{E708}', "M20 14.5 A8.5 1 1 9.5 4 A7.7 0 0 20 14.5 Z", "M18 3.5 V7.5 M16 5.5 H20"),
    ('\u{E722}', "M8 6.5 H5 A2 0 0 3 8.5 V17.5 A2 0 0 5 19.5 H19 A2 0 0 21 17.5 V8.5 A2 0 0 19 6.5 H16 L14.5 4.2 H9.5 Z", "O12 13 3.3"),
    ('\u{E72E}', "M6 11 H18 A1 0 1 19 12 V19.5 A1 0 1 18 20.5 H6 A1 0 1 5 19.5 V12 A1 0 1 6 11 Z", "M8 11 V7 A4 0 1 16 7 V11"),
    ('\u{E706}', "M12 2.5 V4 M12 20 V21.5 M2.5 12 H4 M20 12 H21.5 M5.3 5.3 L6.3 6.3 M17.7 17.7 L18.7 18.7 M5.3 18.7 L6.3 17.7 M17.7 6.3 L18.7 5.3", "O12 12 3.8"),
    // Copier, épingler, masquer, fermer, chercher
    ('\u{E8C8}', "M10 9 H19 A1 0 1 20 10 V19.5 A1 0 1 19 20.5 H10 A1 0 1 9 19.5 V10 A1 0 1 10 9 Z", "M5.5 15.5 H4 V3.5 H15 V5.5"),
    ('\u{E718}', "M8 3.5 H16 M9.5 3.5 V10 L6 14.5 H18 L14.5 10 V3.5", "M12 14.5 V21"),
    ('\u{ED1A}', "M2.5 12 C5 7.5 8.5 5.5 12 5.5 C15.5 5.5 19 7.5 21.5 12 C19 16.5 15.5 18.5 12 18.5 C8.5 18.5 5 16.5 2.5 12 Z", "M4.5 4 L19.5 20"),
    ('\u{E711}', "M5.5 5.5 L18.5 18.5 M18.5 5.5 L5.5 18.5", ""),
    ('\u{E721}', "O10.5 10.5 7", "M15.7 15.7 L21 21"),
    // Texte, lien, image, fichier, tout
    ('\u{E8D2}', "M4.5 20 L12 4 L19.5 20", "M7.7 14.5 H16.3"),
    ('\u{E71B}', "M10 7 H7.5 A5 0 0 7.5 17 H10 M14 7 H16.5 A5 0 1 16.5 17 H14", "M9 12 H15"),
    ('\u{E91B}', "M5.5 4 H18.5 A2 0 1 20.5 6 V18 A2 0 1 18.5 20 H5.5 A2 0 1 3.5 18 V6 A2 0 1 5.5 4 Z M4 17 L9 12 L15.5 19.5", "O15.5 8.8 1.4"),
    ('\u{E8A5}', "M13 3 H7 A2 0 0 5 5 V19 A2 0 0 7 21 H17 A2 0 0 19 19 V9.5", "M13.5 3 L19 8.5 H13.5 Z"),
    ('\u{E8FD}', "M9.5 6 H20.5 M9.5 12 H20.5 M9.5 18 H20.5", "O4.5 6 .5 O4.5 12 .5 O4.5 18 .5"),
    // Micro, caméra
    ('\u{E720}', "M9 6 A3 0 1 15 6 V11 A3 0 1 9 11 Z", "M5.5 11 A6.5 0 0 18.5 11 M12 17.5 V21"),
    ('\u{E714}', "M4.5 6.5 H13.5 A2 0 1 15.5 8.5 V15.5 A2 0 1 13.5 17.5 H4.5 A2 0 1 2.5 15.5 V8.5 A2 0 1 4.5 6.5 Z", "M15.5 10.5 L21.5 7 V17 L15.5 13.5"),
];

type P = (f32, f32);
type Traits = Vec<(P, P)>;

/// Découpe un dessin en petits segments.
fn segments(d: &str) -> Traits {
    // « M5 13.5 » : la lettre et son premier nombre se touchent.
    let mut mots = Vec::new();
    for m in d.split_whitespace() {
        let (l, n) = m.split_at(m.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) as usize);
        mots.extend([l, n].into_iter().filter(|s| !s.is_empty()));
    }
    let mut out = Traits::new();
    let (mut i, mut ici, mut depart) = (0, (0.0, 0.0), (0.0, 0.0));
    while i < mots.len() {
        let ordre = mots[i];
        i += 1;
        let mut n = || {
            i += 1;
            mots.get(i - 1).and_then(|s| s.parse::<f32>().ok()).unwrap_or(0.0)
        };
        let mut vers = |ici: &mut P, p: P| {
            out.push((*ici, p));
            *ici = p;
        };
        match ordre {
            "M" => {
                ici = (n(), n());
                depart = ici;
            }
            "L" => vers(&mut ici, (n(), n())),
            "H" => {
                let y = ici.1;
                vers(&mut ici, (n(), y));
            }
            "V" => {
                let x = ici.0;
                vers(&mut ici, (x, n()));
            }
            "Z" => vers(&mut ici, depart),
            "C" => {
                let (a, b, c, d) = (ici, (n(), n()), (n(), n()), (n(), n()));
                for k in 1..=8 {
                    let t = k as f32 / 8.0;
                    let u = 1.0 - t;
                    let m = |a: f32, b: f32, c: f32, d: f32| u * u * u * a + 3.0 * u * u * t * b + 3.0 * u * t * t * c + t * t * t * d;
                    vers(&mut ici, (m(a.0, b.0, c.0, d.0), m(a.1, b.1, c.1, d.1)));
                }
            }
            "O" => {
                let (x, y, r) = (n(), n(), n());
                ici = (x + r, y);
                for k in 1..=24 {
                    let t = k as f32 / 24.0 * std::f32::consts::TAU;
                    vers(&mut ici, (x + r * t.cos(), y + r * t.sin()));
                }
            }
            "A" => {
                let (r, grand, sens, fin) = (n(), n() > 0.0, n() > 0.0, (n(), n()));
                let (dx, dy) = (fin.0 - ici.0, fin.1 - ici.1);
                let corde = dx.hypot(dy).max(1e-3);
                let r = r.max(corde / 2.0);
                let h = (r * r - corde * corde / 4.0).max(0.0).sqrt() * if grand == sens { -1.0 } else { 1.0 };
                let c = ((ici.0 + fin.0) / 2.0 - dy / corde * h, (ici.1 + fin.1) / 2.0 + dx / corde * h);
                let angle = |p: P| (p.1 - c.1).atan2(p.0 - c.0);
                let de = angle(ici);
                let tour = std::f32::consts::TAU;
                let mut arc = (angle(fin) - de).rem_euclid(tour);
                if !sens {
                    arc -= tour;
                }
                let pas = ((arc.abs() * r / 1.2).ceil() as usize).clamp(3, 32);
                for k in 1..=pas {
                    let t = de + arc * k as f32 / pas as f32;
                    vers(&mut ici, (c.0 + r * t.cos(), c.1 + r * t.sin()));
                }
            }
            _ => {}
        }
    }
    out
}

thread_local! {
    static PRETS: RefCell<HashMap<char, Option<(Traits, Traits)>>> = RefCell::new(HashMap::new());
}

/// Dessine l'icône `ch` centrée en (cx, cy), grande comme un caractère de `px`. `ton` : la couleur
/// du deuxième trait. Faux si l'icône n'existe pas ici.
#[allow(clippy::too_many_arguments)]
pub fn dessiner(c: &mut Canvas, ch: char, cx: f32, cy: f32, px: f32, rgb: [u8; 3], ton: [u8; 3], op: f32) -> bool {
    PRETS.with(|p| {
        let mut p = p.borrow_mut();
        let pret = p.entry(ch).or_insert_with(|| DESSINS.iter().find(|d| d.0 == ch).map(|d| (segments(d.1), segments(d.2))));
        let Some((corps, trait_)) = pret else {
            return false;
        };
        let e = px * 1.24 / 24.0;
        let w = (1.9 * e).max(1.25);
        let (x, y) = (cx - 12.0 * e, cy - 12.0 * e);
        tracer(c, corps, x, y, e, w, rgb, op);
        tracer(c, trait_, x, y, e, w, ton, op);
        true
    })
}

/// Trace tous les segments d'un coup : là où deux se touchent, rien n'est peint deux fois.
#[allow(clippy::too_many_arguments)]
fn tracer(c: &mut Canvas, traits: &Traits, x: f32, y: f32, e: f32, w: f32, rgb: [u8; 3], op: f32) {
    if traits.is_empty() || op <= 0.0 {
        return;
    }
    let bord = w / 2.0 + 1.0;
    let (mut a, mut b) = ((f32::MAX, f32::MAX), (f32::MIN, f32::MIN));
    for p in traits.iter().flat_map(|s| [s.0, s.1]) {
        a = (a.0.min(p.0), a.1.min(p.1));
        b = (b.0.max(p.0), b.1.max(p.1));
    }
    let de = |v: f32, o: f32| ((o + v * e - bord).floor() as i32).max(0);
    let a_ = |v: f32, o: f32, max: i32| ((o + v * e + bord).ceil() as i32).min(max);
    for yy in de(a.1, y)..a_(b.1, y, c.h) {
        for xx in de(a.0, x)..a_(b.0, x, c.w) {
            let p = ((xx as f32 + 0.5 - x) / e, (yy as f32 + 0.5 - y) / e);
            let d2 = traits.iter().fold(f32::MAX, |m, (u, v)| {
                let d = (v.0 - u.0, v.1 - u.1);
                let t = (((p.0 - u.0) * d.0 + (p.1 - u.1) * d.1) / (d.0 * d.0 + d.1 * d.1).max(1e-6)).clamp(0.0, 1.0);
                m.min((p.0 - u.0 - t * d.0).powi(2) + (p.1 - u.1 - t * d.1).powi(2))
            });
            let cov = (w / 2.0 - d2.sqrt() * e + 0.5).clamp(0.0, 1.0);
            if cov > 0.0 {
                c.blend(xx, yy, rgb, cov * op);
            }
        }
    }
}

/// La couleur du deuxième trait, assez vive pour se voir à côté d'un texte `fg`.
pub fn ton(accent: [u8; 3], fg: [u8; 3]) -> [u8; 3] {
    let lum = |c: [u8; 3]| c[0] as f32 * 0.3 + c[1] as f32 * 0.59 + c[2] as f32 * 0.11;
    let (clair, l) = (lum(fg) > 128.0, lum(accent));
    let (vers, part) = if clair { (255.0, ((155.0 - l) / 110.0).max(0.0)) } else { (0.0, ((l - 120.0) / 135.0).max(0.0)) };
    accent.map(|v| (v as f32 + (vers - v as f32) * part.min(0.8)) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn les_dessins_se_lisent() {
        for (ch, corps, trait_) in DESSINS {
            let s = [segments(corps), segments(trait_)].concat();
            assert!(!s.is_empty());
            for p in s.iter().flat_map(|s| [s.0, s.1]) {
                assert!((0.5..=23.5).contains(&p.0) && (0.5..=23.5).contains(&p.1), "{:x} sort du carré : {p:?}", *ch as u32);
            }
            let m = |d: &str| d.split_whitespace().all(|m| m.trim_start_matches(|c: char| "MLHVCZAO".contains(c)).parse::<f32>().is_ok() || m == "Z");
            assert!(m(corps) && m(trait_), "{:x}", *ch as u32);
        }
    }

    #[test]
    fn un_ton_toujours_visible() {
        assert_eq!(ton([120, 190, 250], [255; 3]), [120, 190, 250], "déjà vif : inchangé");
        assert!(ton([0, 0, 120], [255; 3])[0] > 60);
        assert!(ton([255, 240, 120], [20; 3])[0] < 200);
    }

    /// Toutes les icônes, en grand et à leur vraie taille : `FERRISDESK_RENDU=<dossier>`.
    #[test]
    #[ignore]
    fn rendu_traits() {
        let mut c = Canvas::new(1000, 420);
        c.fill_round_rect(0.0, 0.0, 1000.0, 420.0, 0.0, [34, 36, 43], 1.0);
        for (i, d) in DESSINS.iter().enumerate() {
            let (x, y) = ((i % 13) as f32 * 76.0 + 40.0, (i / 13) as f32 * 130.0 + 40.0);
            for (dy, px) in [(0.0, 52.0), (50.0, 20.0), (76.0, 14.0)] {
                dessiner(&mut c, d.0, x, y + dy, px, [255; 3], [47, 185, 191], 1.0);
            }
        }
        crate::render::enregistrer(&c, "traits");
    }
}
