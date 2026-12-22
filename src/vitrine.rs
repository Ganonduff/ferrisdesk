//! L'image de présentation du README (docs/img/desktop.png), dessinée hors écran par le
//! vrai code de Ferrisdesk. Le fond, les applis et les fichiers sont inventés.
//!
//! `LOCALAPPDATA=…\ferrisdesk-essai FERRISDESK_RENDU=dossier cargo test --release vitrine_readme -- --ignored`

use std::path::PathBuf;

use crate::config::{self, Effet, IlotStyle, Langue};
use crate::perf::Mesure;
use crate::render::{self, Canvas, Image};
use crate::stash::Item;

const W: i32 = 1600;
const H: i32 = 900;

type Rgb = [u8; 3];

fn melange(a: Rgb, b: Rgb, t: f32) -> Rgb {
    std::array::from_fn(|i| (a[i] as f32 + (b[i] as f32 - a[i] as f32) * t.clamp(0.0, 1.0)) as u8)
}

/// Hasard toujours pareil, entre 0 et 1.
fn alea(n: u32) -> f32 {
    let mut x = n.wrapping_mul(0x9E37_79B9) ^ 0x5bd1_e995;
    x ^= x >> 15;
    x = x.wrapping_mul(0x85EB_CA77);
    x ^= x >> 13;
    (x & 0xFFFF) as f32 / 65535.0
}

// ---------------------------------------------------------------------------
// Fond d'écran : une lune à facettes au-dessus de montagnes

/// Une crête : (graine, hauteur moyenne, relief, largeur d'un sommet, couleur claire, couleur sombre).
type Crete = (u32, f32, f32, f32, Rgb, Rgb);

const CRETES: [Crete; 4] = [
    (11, 560.0, 150.0, 210.0, [104, 96, 140], [58, 62, 104]),
    (29, 655.0, 170.0, 260.0, [52, 84, 120], [24, 38, 74]),
    (47, 770.0, 120.0, 300.0, [206, 112, 84], [112, 48, 66]),
    (83, 868.0, 90.0, 340.0, [60, 28, 58], [22, 12, 34]),
];

/// Couleur de cette crête en (x, y), ou None si elle est plus bas.
fn crete(c: &Crete, x: f32, y: f32) -> Option<Rgb> {
    let (graine, base, relief, pas, clair, sombre) = *c;
    let sommet = |i: i32| {
        let k = graine * 1000 + (i + 50) as u32;
        // Un sommet sur deux est un creux.
        let h = if i % 2 == 0 { 0.45 + 0.55 * alea(k) } else { -0.35 * alea(k) };
        ((i as f32 + 0.5 * (alea(k + 500) - 0.5)) * pas * 0.5, base - h * relief)
    };
    let i0 = (x / (pas * 0.5)).floor() as i32;
    let i = (i0 - 1..=i0 + 1).find(|&i| sommet(i).0 <= x && x < sommet(i + 1).0)?;
    let ((x0, y0), (x1, y1)) = (sommet(i), sommet(i + 1));
    let t = (x - x0) / (x1 - x0);
    let ligne = y0 + (y1 - y0) * t;
    if y < ligne {
        return None;
    }
    // Versant éclairé ou dans l'ombre, cassé par une arête qui descend du sommet.
    let (px, py) = if y0 < y1 { (x0, y0) } else { (x1, y1) };
    let dev = (x - px) / (y - py).max(1.0);
    let arete = 0.25 * (alea(graine + i as u32 + 7) - 0.5) + 0.16 * (((y - py) / 58.0).fract() - 0.5).abs();
    let lumiere = if dev < arete { 0.85 } else { 0.22 };
    let facette = alea(graine * 77 + i as u32 * 13 + (dev * 2.6 + 9.0) as u32 * 31) * 0.2;
    Some(melange(sombre, clair, lumiere - 0.11 + facette))
}

fn fond() -> Canvas {
    const MILIEU: (f32, f32, f32) = (790.0, 440.0, 300.0);
    let germes: Vec<(f32, f32, u32)> = (0..46)
        .map(|i| {
            let (a, r) = (alea(i) * std::f32::consts::TAU, alea(i + 99).sqrt() * MILIEU.2);
            (MILIEU.0 + r * a.cos(), MILIEU.1 + r * a.sin(), i)
        })
        .collect();
    let etoiles: Vec<(f32, f32, f32)> = (0..70).map(|i| (alea(i + 300) * W as f32, alea(i + 400) * 470.0, 0.5 + alea(i + 500) * 1.3)).collect();
    let point = |x: f32, y: f32| -> Rgb {
        if let Some(c) = CRETES.iter().rev().find_map(|c| crete(c, x, y)) {
            return c;
        }
        let d = ((x - MILIEU.0).powi(2) + (y - MILIEU.1).powi(2)).sqrt();
        if d < MILIEU.2 {
            let g = germes.iter().min_by(|a, b| ((a.0 - x).powi(2) + (a.1 - y).powi(2)).total_cmp(&((b.0 - x).powi(2) + (b.1 - y).powi(2)))).unwrap();
            let t = (g.0 - MILIEU.0) / MILIEU.2 * 0.5 + 0.5 + (alea(g.2 + 700) - 0.5) * 0.35;
            let c = if t < 0.5 { melange([238, 226, 192], [196, 160, 170], t * 2.0) } else { melange([196, 160, 170], [78, 128, 166], t * 2.0 - 1.0) };
            return c;
        }
        let ciel = if y < 420.0 { melange([7, 10, 32], [48, 32, 70], y / 420.0) } else { melange([48, 32, 70], [150, 82, 92], (y - 420.0) / 300.0) };
        let halo = (1.0 - (d - MILIEU.2) / 170.0).max(0.0).powi(2) * 0.28;
        let e = etoiles.iter().map(|e| (1.0 - ((e.0 - x).powi(2) + (e.1 - y).powi(2)).sqrt() / e.2).max(0.0)).fold(0.0, f32::max);
        melange(melange(ciel, [214, 150, 160], halo), [235, 235, 250], e)
    };
    let mut c = Canvas::new(W, H);
    for y in 0..H {
        for x in 0..W {
            // Quatre échantillons par pixel : bords lisses.
            let mut s = [0u32; 3];
            for (dx, dy) in [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)] {
                let p = point(x as f32 + dx, y as f32 + dy);
                (0..3).for_each(|i| s[i] += p[i] as u32);
            }
            c.px[(y * W + x) as usize] = 0xFF00_0000 | (s[0] / 4) << 16 | (s[1] / 4) << 8 | (s[2] / 4);
        }
    }
    c
}

// ---------------------------------------------------------------------------
// Icônes inventées (96 px)

fn image(f: impl FnOnce(&mut Canvas)) -> Image {
    let mut c = Canvas::new(96, 96);
    f(&mut c);
    Image { w: 96, h: 96, px: c.px }
}

/// Carré arrondi en dégradé, et un dessin blanc.
fn appli(haut: Rgb, bas: Rgb, f: impl Fn(&mut Canvas, Rgb)) -> Image {
    image(|c| {
        let mut masque = Canvas::new(96, 96);
        masque.fill_round_rect(4.0, 4.0, 88.0, 88.0, 22.0, [255, 255, 255], 1.0);
        for y in 0..96 {
            for x in 0..96 {
                let a = (masque.px[(y * 96 + x) as usize] >> 24) as f32 / 255.0;
                c.blend(x, y, melange(haut, bas, y as f32 / 96.0), a);
            }
        }
        f(c, [255, 255, 255]);
    })
}

fn cercle(c: &mut Canvas, x: f32, y: f32, r: f32, lw: f32, rgb: Rgb) {
    for k in 0..36 {
        let (a, b) = (k as f32 / 36.0 * std::f32::consts::TAU, (k + 1) as f32 / 36.0 * std::f32::consts::TAU);
        c.line(x + r * a.cos(), y + r * a.sin(), x + r * b.cos(), y + r * b.sin(), lw, rgb, 1.0);
    }
}

fn disque(c: &mut Canvas, x: f32, y: f32, r: f32, rgb: Rgb) {
    c.fill_round_rect(x - r, y - r, r * 2.0, r * 2.0, r, rgb, 1.0);
}

fn trait_(c: &mut Canvas, pts: &[(f32, f32)], lw: f32, rgb: Rgb) {
    for p in pts.windows(2) {
        c.line(p[0].0, p[0].1, p[1].0, p[1].1, lw, rgb, 1.0);
    }
}

/// Les applis fictives : (nom, icône).
fn icone(nom: &str) -> Image {
    match nom {
        "Orbit" => appli([92, 108, 255], [48, 40, 160], |c, b| {
            disque(c, 48.0, 48.0, 15.0, b);
            trait_(c, &[(20.0, 62.0), (34.0, 60.0), (62.0, 40.0), (77.0, 32.0)], 5.0, [190, 200, 255]);
        }),
        "Notely" => appli([255, 200, 70], [240, 140, 30], |c, b| {
            for (y, w) in [(32.0, 40.0), (48.0, 40.0), (64.0, 24.0)] {
                c.line(28.0, y, 28.0 + w, y, 7.0, b, 1.0);
            }
        }),
        "Pulse" => appli([255, 90, 120], [190, 30, 90], |c, b| trait_(c, &[(18.0, 50.0), (34.0, 50.0), (42.0, 28.0), (54.0, 70.0), (62.0, 50.0), (78.0, 50.0)], 6.0, b)),
        "Harbor" => appli([40, 190, 200], [10, 100, 140], |c, b| {
            cercle(c, 48.0, 28.0, 7.0, 5.0, b);
            c.line(48.0, 36.0, 48.0, 74.0, 6.0, b, 1.0);
            c.line(36.0, 46.0, 60.0, 46.0, 6.0, b, 1.0);
            trait_(c, &[(24.0, 56.0), (31.0, 69.0), (48.0, 75.0), (65.0, 69.0), (72.0, 56.0)], 6.0, b);
        }),
        "Chirp" => appli([70, 210, 130], [20, 130, 90], |c, b| {
            c.fill_round_rect(24.0, 26.0, 48.0, 36.0, 14.0, b, 1.0);
            trait_(c, &[(38.0, 60.0), (34.0, 74.0), (50.0, 60.0)], 6.0, b);
            [38.0, 48.0, 58.0].into_iter().for_each(|x| disque(c, x, 44.0, 3.4, [30, 150, 100]));
        }),
        "Lumen" => appli([180, 110, 255], [100, 40, 190], |c, b| {
            disque(c, 48.0, 42.0, 16.0, b);
            c.fill_round_rect(41.0, 56.0, 14.0, 8.0, 2.0, b, 1.0);
            c.line(43.0, 71.0, 53.0, 71.0, 5.0, b, 1.0);
        }),
        "Canopy" => appli([130, 200, 80], [50, 120, 50], |c, b| {
            trait_(c, &[(48.0, 22.0), (28.0, 60.0), (68.0, 60.0), (48.0, 22.0)], 6.0, b);
            c.line(48.0, 46.0, 48.0, 76.0, 6.0, b, 1.0);
        }),
        "Mosaic" => appli([70, 80, 100], [30, 34, 48], |c, _| {
            for (x, y, k) in [(26.0, 26.0, [255, 110, 90]), (50.0, 26.0, [255, 200, 80]), (26.0, 50.0, [90, 200, 150]), (50.0, 50.0, [90, 150, 255])] {
                c.fill_round_rect(x, y, 20.0, 20.0, 5.0, k, 1.0);
            }
        }),
        "Vinyl" => appli([50, 50, 58], [18, 18, 24], |c, b| {
            cercle(c, 48.0, 48.0, 26.0, 4.0, [120, 120, 135]);
            cercle(c, 48.0, 48.0, 18.0, 3.0, [90, 90, 104]);
            disque(c, 48.0, 48.0, 9.0, [244, 122, 69]);
            disque(c, 48.0, 48.0, 2.5, b);
        }),
        "Lattice" => appli([255, 130, 70], [214, 60, 30], |c, b| {
            let p = [(30.0, 32.0), (66.0, 30.0), (48.0, 52.0), (32.0, 70.0), (68.0, 68.0)];
            for q in p {
                c.line(48.0, 52.0, q.0, q.1, 4.0, b, 0.8);
                disque(c, q.0, q.1, 7.0, b);
            }
        }),
        _ => dossier([250, 196, 76]),
    }
}

fn dossier(coul: Rgb) -> Image {
    image(|c| {
        c.fill_round_rect(10.0, 20.0, 36.0, 24.0, 6.0, melange(coul, [0, 0, 0], 0.22), 1.0);
        c.fill_round_rect(10.0, 28.0, 76.0, 50.0, 7.0, melange(coul, [0, 0, 0], 0.12), 1.0);
        c.fill_round_rect(10.0, 36.0, 76.0, 42.0, 7.0, coul, 1.0);
        c.fill_round_rect(14.0, 37.0, 68.0, 2.0, 1.0, [255, 255, 255], 0.4);
    })
}

/// Page blanche avec une bande de couleur.
fn page(coul: Rgb) -> Image {
    image(|c| {
        c.fill_round_rect(20.0, 8.0, 56.0, 80.0, 7.0, [0, 0, 0], 0.25);
        c.fill_round_rect(20.0, 6.0, 56.0, 80.0, 7.0, [248, 248, 251], 1.0);
        for (y, w) in [(24.0, 34.0), (34.0, 34.0), (44.0, 22.0)] {
            c.line(31.0, y, 31.0 + w, y, 4.0, [196, 198, 210], 1.0);
        }
        c.fill_round_rect(14.0, 56.0, 46.0, 20.0, 5.0, coul, 1.0);
        c.line(23.0, 66.0, 51.0, 66.0, 5.0, [255, 255, 255], 0.95);
    })
}

/// Petit paysage, comme une miniature de photo.
fn photo(ciel: Rgb, sol: Rgb) -> Image {
    image(|c| {
        c.fill_round_rect(8.0, 16.0, 80.0, 62.0, 6.0, [250, 250, 252], 1.0);
        c.fill_round_rect(12.0, 20.0, 72.0, 54.0, 3.0, ciel, 1.0);
        disque(c, 66.0, 34.0, 7.0, [255, 236, 170]);
        for x in 12..84 {
            let h = 18.0 + 13.0 * (x as f32 / 11.0).sin().abs();
            c.fill_rect(x, 74 - h as i32, 1, h as i32, sol, 1.0, &|_, _| true);
        }
    })
}

fn element(nom: &str, icon: Image) -> Item {
    Item { path: PathBuf::from(nom), name: nom.to_string(), icon: Some(icon) }
}

fn applis(noms: &[&str]) -> Vec<Item> {
    noms.iter().map(|n| element(n, icone(n))).collect()
}

const BLEU: Rgb = [62, 120, 230];
const VERT: Rgb = [40, 160, 100];
const ROUGE: Rgb = [216, 70, 64];

// ---------------------------------------------------------------------------

/// Pose une toile (transparente) sur une autre, avec des coins arrondis de rayon `r`.
fn poser(sur: &mut Canvas, c: &Canvas, x: i32, y: i32, r: f32) {
    let mut masque = Canvas::new(c.w, c.h);
    masque.fill_round_rect(0.0, 0.0, c.w as f32, c.h as f32, r, [255, 255, 255], 1.0);
    for j in 0..c.h {
        for i in 0..c.w {
            let k = (j * c.w + i) as usize;
            sur.blend_premul(x + i, y + j, c.px[k], if r > 0.0 { (masque.px[k] >> 24) as f32 / 255.0 } else { 1.0 });
        }
    }
}

/// Ombre douce sous une fenêtre, comme celle que Windows ajoute.
fn ombre(sur: &mut Canvas, x: i32, y: i32, w: i32, h: i32) {
    for k in 0..12 {
        let d = k as f32;
        // Anneau : seulement autour, le verre reste clair.
        for (rx, ry, rw, rh) in [
            (x as f32 - d, y as f32 + 3.0 - d, w as f32 + 2.0 * d, 1.0),
            (x as f32 - d, y as f32 + h as f32 + d, w as f32 + 2.0 * d, 1.0),
            (x as f32 - 1.0 - d, y as f32 + 4.0 - d, 1.0, h as f32 + 2.0 * d - 4.0),
            (x as f32 + w as f32 + d, y as f32 + 4.0 - d, 1.0, h as f32 + 2.0 * d - 4.0),
        ] {
            sur.fill_round_rect(rx, ry, rw, rh, 0.0, [0, 0, 0], 0.2 * (1.0 - d / 12.0).powi(2));
        }
    }
}

#[test]
#[ignore]
fn vitrine_readme() {
    assert!(std::env::var("LOCALAPPDATA").unwrap().contains("ferrisdesk-essai"), "ne pas toucher aux vrais réglages");
    unsafe {
        let _ = windows::Win32::System::Ole::OleInitialize(None);
    }
    config::update(|c| {
        c.langue = Langue::En;
        c.enclos_effet = Effet::VerreTransparent;
        c.enclos_opacite = 45;
        (c.widget_effet, c.widget_opacite) = (c.enclos_effet, c.enclos_opacite);
        c.ilot_style = IlotStyle::Encoche;
        c.ilot_date = true;
        c.ilot_batterie = false;
        c.ilot_pilule_gauche = Vec::new();
        c.ilot_pilule_droite = vec!["sys:taskmgr".into(), "sys:desktop".into(), "sys:calc".into()];
        c.taille_ouvert = 450;
        (c.dock, c.dock_barre, c.dock_zone, c.dock_perf, c.dock_heure) = (true, true, true, true, false);
        c.dock_taille = 48;
        c.perf_mesures = vec![Mesure::Cpu, Mesure::CpuTemp, Mesure::Gpu, Mesure::GpuTemp, Mesure::Ram, Mesure::Reception, Mesure::Envoi];
    });
    let mut bureau = fond();

    // Enclos
    let fichiers = |l: &[(&str, Rgb)]| l.iter().map(|(n, c)| element(n, page(*c))).collect::<Vec<_>>();
    let enclos = [
        ("Apps", applis(&["Orbit", "Notely", "Mosaic"]), (28, 90, 330, 134)),
        ("Documents", fichiers(&[("Budget.ods", VERT), ("Travel plan.odt", BLEU), ("Guide.pdf", ROUGE), ("Recipes.odt", BLEU), ("Savings.ods", VERT)]), (28, 244, 330, 222)),
        (
            "Pictures",
            vec![element("Sunrise.png", photo([250, 170, 130], [90, 60, 110])), element("Lake.png", photo([130, 190, 230], [50, 110, 120])), element("Forest.png", photo([180, 210, 190], [40, 100, 70]))],
            (28, 486, 330, 134),
        ),
    ];
    for (nom, items, (x, y, w, h)) in enclos {
        ombre(&mut bureau, x, y, w, h);
        let c = crate::enclos::tests::vitrine(nom, items, w, h);
        poser(&mut bureau, &c, x, y, 8.0);
    }

    // Widgets
    let mesures = crate::perf::tests::exemple();
    for (perf, (x, y, w, h)) in [(false, (1292, 482, 280, 130)), (true, (1292, 630, 280, 180))] {
        ombre(&mut bureau, x, y, w, h);
        let c = crate::widgets::vitrine(perf.then(|| mesures.clone()), w, h);
        poser(&mut bureau, &c, x, y, 8.0);
    }

    // Îlot et dock : dessinés pour l'écran entier, on en prend le milieu.
    let c = crate::ilot::vitrine();
    poser(&mut bureau, &c, (W - c.w) / 2, 0, 0.0);
    let dock = [("Orbit", true), ("Harbor", false), ("Chirp", true), ("Lumen", false), ("Pulse", false), ("Canopy", true), ("Vinyl", true), ("Lattice", true)];
    let c = crate::dock::tests::vitrine(dock.iter().enumerate().map(|(i, (n, ouvert))| (n.to_string(), icone(n), i < 6, *ouvert)).collect(), &mesures);
    poser(&mut bureau, &c, (W - c.w) / 2, H - c.h, 0.0);

    // Rabat ouvert, avec le vrai fond d'écran à son dos.
    let mut app = crate::App::new(Default::default());
    let t = app.size;
    let (x0, y0) = (W - t, 0);
    let dessous: Vec<u8> = (0..t).flat_map(|y| (0..t).map(move |x| (x, y))).flat_map(|(x, y)| bureau.px[((y0 + y) * W + x0 + x) as usize].to_le_bytes()).collect();
    app.items = applis(&["Pulse", "Vinyl", "Old projects"]);
    app.items.extend(fichiers(&[("Draft.odt", BLEU), ("Invoice.pdf", ROUGE)]));
    app.items.push(element("Beach.png", photo([150, 210, 240], [230, 200, 140])));
    app.cases = (0..6).map(Some).collect();
    app.d = app.open_d;
    render::draw_fold(&mut app.canvas, app.d, app.scale, Some(&dessous), false, false, crate::reserve_color());
    app.draw_items(1.0);
    poser(&mut bureau, &app.canvas, x0, y0, 0.0);

    render::enregistrer(&bureau, "desktop");
}
