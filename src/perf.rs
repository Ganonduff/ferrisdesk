//! Affichage des performances du PC, partagé par le dock, l'îlot et le widget :
//! choix des mesures, textes et petites icônes animées.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::config::Langue;
use crate::enclos::Entry;
use crate::i18n::{langue, tr};
use crate::render::{Canvas, Text};
use crate::sysinfo::Perf;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Mesure {
    Cpu,
    CpuTemp,
    Gpu,
    GpuTemp,
    Ram,
    Vram,
    Reception,
    Envoi,
}

pub const MESURES: [Mesure; 8] = [Mesure::Cpu, Mesure::CpuTemp, Mesure::Gpu, Mesure::GpuTemp, Mesure::Ram, Mesure::Vram, Mesure::Reception, Mesure::Envoi];

impl Mesure {
    pub fn nom(self) -> &'static str {
        match self {
            Mesure::Cpu => "CPU",
            Mesure::CpuTemp => tr("Température CPU", "CPU temp."),
            Mesure::Gpu => "GPU",
            Mesure::GpuTemp => tr("Température GPU", "GPU temp."),
            Mesure::Ram => "RAM",
            Mesure::Vram => "VRAM",
            Mesure::Reception => tr("Téléchargement", "Download"),
            Mesure::Envoi => tr("Envoi", "Upload"),
        }
    }

    /// Cette mesure existe-t-elle sur ce PC ?
    pub fn existe(self, p: &Perf) -> bool {
        match self {
            Mesure::CpuTemp => p.cpu_temp.is_some(),
            Mesure::Gpu => p.gpu.is_some(),
            Mesure::GpuTemp => p.gpu_temp.is_some(),
            Mesure::Vram => p.vram_used_gb.is_some() && p.vram_total_gb.is_some(),
            _ => true,
        }
    }
}

/// Coche ou décoche une mesure (l'ordre d'affichage reste toujours le même).
pub fn basculer(choix: &mut Vec<Mesure>, m: Mesure) {
    if choix.contains(&m) {
        choix.retain(|x| *x != m);
    } else {
        choix.push(m);
    }
}

/// Entrées de menu « Mesures affichées », numérotées à partir de `base`.
pub fn menu(base: u32) -> Vec<Entry<'static>> {
    let choix = crate::config::get().perf_mesures.clone();
    MESURES.iter().enumerate().map(|(i, m)| Entry::Item(base + i as u32, m.nom(), choix.contains(m))).collect()
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Icone {
    Cpu,
    Gpu,
    Ram,
    Vram,
    Thermometre,
    /// (réception, envoi)
    Reseau(bool, bool),
}

/// Une case d'affichage : une icône et une ou deux valeurs.
#[derive(Clone)]
pub struct Tuile {
    pub icone: Icone,
    /// Nom complet (bulle du dock, widget).
    pub nom: &'static str,
    /// Texte, et température en °C si c'en est une (pour la colorer).
    pub lignes: Vec<(String, Option<f32>)>,
    /// Remplissage, de 0 à 1.
    pub part: f32,
    /// Dernière minute, de 0 à 1.
    pub hist: Vec<f32>,
}

fn decimale(v: f64) -> String {
    let t = if v < 10.0 { format!("{v:.1}") } else { format!("{v:.0}") };
    if langue() == Langue::Fr { t.replace('.', ",") } else { t }
}

/// Vitesse lisible : « 820 Ko/s », « 12 Mo/s ».
fn vitesse(octets: f64) -> String {
    let fr = langue() == Langue::Fr;
    let (ko, mo) = if fr { ("Ko/s", "Mo/s") } else { ("KB/s", "MB/s") };
    if octets < 1_000_000.0 {
        format!("{:.0} {ko}", octets / 1000.0)
    } else {
        format!("{} {mo}", decimale(octets / 1_000_000.0))
    }
}

fn gigas(v: f32) -> String {
    format!("{} {}", decimale(v as f64), tr("Go", "GB"))
}

/// Les mesures choisies, regroupées par composant. Celles que ce PC ne donne pas sont
/// laissées de côté.
pub fn tuiles(choix: &[Mesure], p: &Perf) -> Vec<Tuile> {
    let voulu = |m: Mesure| choix.contains(&m) && m.existe(p);
    let pct = |h: &VecDeque<f32>| h.iter().map(|v| (v / 100.0).clamp(0.0, 1.0)).collect::<Vec<_>>();
    let mut out = Vec::new();
    let processeurs = [
        (Icone::Cpu, tr("Processeur", "Processor"), voulu(Mesure::Cpu).then_some(p.cpu), p.cpu_temp.filter(|_| voulu(Mesure::CpuTemp)), &p.cpu_hist),
        (Icone::Gpu, tr("Carte graphique", "Graphics"), p.gpu.filter(|_| voulu(Mesure::Gpu)), p.gpu_temp.filter(|_| voulu(Mesure::GpuTemp)), &p.gpu_hist),
    ];
    for (icone, nom, usage, temp, hist) in processeurs {
        let mut lignes = Vec::new();
        lignes.extend(usage.map(|u| (format!("{u:.0} %"), None)));
        lignes.extend(temp.map(|t| (format!("{t:.0}°"), Some(t))));
        match (usage, temp) {
            (Some(u), _) => out.push(Tuile { icone, nom, lignes, part: u / 100.0, hist: pct(hist) }),
            (None, Some(t)) => out.push(Tuile { icone: Icone::Thermometre, nom, lignes, part: (t - 25.0) / 75.0, hist: Vec::new() }),
            _ => {}
        }
    }
    if voulu(Mesure::Ram) {
        out.push(Tuile { icone: Icone::Ram, nom: tr("Mémoire", "Memory"), lignes: vec![(format!("{:.0} %", p.ram), None), (gigas(p.ram_used_gb), None)], part: p.ram / 100.0, hist: pct(&p.ram_hist) });
    }
    if let (true, Some(u), Some(t)) = (voulu(Mesure::Vram), p.vram_used_gb, p.vram_total_gb) {
        let part = if t > 0.0 { u / t } else { 0.0 };
        out.push(Tuile { icone: Icone::Vram, nom: tr("Mémoire vidéo", "Video memory"), lignes: vec![(format!("{:.0} %", part * 100.0), None), (gigas(u), None)], part, hist: pct(&p.vram_hist) });
    }
    let (r, e) = (voulu(Mesure::Reception), voulu(Mesure::Envoi));
    if r || e {
        let mut lignes = Vec::new();
        lignes.extend(r.then(|| (format!("↓ {}", vitesse(p.recu)), None)));
        lignes.extend(e.then(|| (format!("↑ {}", vitesse(p.envoye)), None)));
        // Pas de maximum connu : le graphique s'adapte au plus haut de la minute (au moins 1 Mo/s).
        let max = p.net_hist.iter().copied().fold(1_000_000.0, f32::max);
        out.push(Tuile { icone: Icone::Reseau(r, e), nom: tr("Réseau", "Network"), lignes, part: 0.0, hist: p.net_hist.iter().map(|v| v / max).collect() });
    }
    for t in &mut out {
        t.part = t.part.clamp(0.0, 1.0);
    }
    out
}

/// Du bleu (froid) au rouge (très chaud).
pub fn couleur_temp(t: f32) -> [u8; 3] {
    const ETAPES: [(f32, [f32; 3]); 4] = [(35.0, [100.0, 190.0, 255.0]), (60.0, [255.0, 204.0, 80.0]), (78.0, [255.0, 140.0, 50.0]), (92.0, [255.0, 70.0, 60.0])];
    for w in ETAPES.windows(2) {
        if t < w[1].0 {
            let k = ((t - w[0].0) / (w[1].0 - w[0].0)).clamp(0.0, 1.0);
            return std::array::from_fn(|i| (w[0].1[i] + (w[1].1[i] - w[0].1[i]) * k) as u8);
        }
    }
    [255, 70, 60]
}

impl Tuile {
    pub fn couleur(&self) -> [u8; 3] {
        match self.icone {
            Icone::Cpu => [84, 166, 255],
            Icone::Gpu => [190, 130, 255],
            Icone::Ram => [82, 214, 130],
            Icone::Vram => [255, 176, 72],
            Icone::Thermometre => self.lignes.first().and_then(|l| l.1).map(couleur_temp).unwrap_or([255, 140, 50]),
            Icone::Reseau(..) => [90, 205, 250],
        }
    }

    pub fn bulle(&self) -> String {
        format!("{} : {}", self.nom, self.texte("  ·  "))
    }

    pub fn texte(&self, entre: &str) -> String {
        self.lignes.iter().map(|l| l.0.as_str()).collect::<Vec<_>>().join(entre)
    }

    /// Largeur dans le dock, en nombre d'icônes. Fixe, pour que rien ne bouge quand les chiffres changent.
    pub fn largeur(&self) -> f32 {
        match self.icone {
            Icone::Reseau(..) => 1.9,
            Icone::Ram | Icone::Vram => 1.4,
            _ => 1.28,
        }
    }

    /// Hauteur de la tuile dans un dock vertical (1 = une icône) : icône, puis texte dessous.
    pub fn hauteur(&self) -> f32 {
        0.62 + self.lignes.len() as f32 * 0.3
    }
}

// ---------------------------------------------------------------------------
// Animation

/// Position de chaque animation. Elle avance plus vite quand le composant travaille.
#[derive(Clone, Copy, Default)]
struct Phases {
    cpu: f32,
    gpu: f32,
    ram: f32,
    recu: f32,
    envoye: f32,
    /// Activité du réseau, de 0 à 1.
    act_recu: f32,
    act_envoye: f32,
}

thread_local! {
    static PHASES: RefCell<(Phases, Option<Instant>)> = const { RefCell::new((Phases { cpu: 0.0, gpu: 0.0, ram: 0.0, recu: 0.0, envoye: 0.0, act_recu: 0.0, act_envoye: 0.0 }, None)) };
}

/// Fait avancer les animations du temps écoulé (peut être appelé par plusieurs fenêtres).
pub fn avancer(p: &Perf) {
    PHASES.with(|c| {
        let (ph, avant) = &mut *c.borrow_mut();
        let dt = avant.map(|t| t.elapsed().as_secs_f32()).unwrap_or(0.0).min(0.5);
        *avant = Some(Instant::now());
        // Échelle logarithmique : 10 Ko/s se voit à peine, 50 Mo/s est au maximum.
        let activite = |o: f64| ((o.max(1.0).log10() as f32 - 4.0) / 3.7).clamp(0.0, 1.0);
        let vers = |a: &mut f32, b: f32| *a += (b - *a) * (dt * 3.0).min(1.0);
        vers(&mut ph.act_recu, activite(p.recu));
        vers(&mut ph.act_envoye, activite(p.envoye));
        let tour = |v: &mut f32, parsec: f32| *v = (*v + dt * parsec).fract();
        tour(&mut ph.cpu, 0.25 + p.cpu / 100.0 * 1.2);
        tour(&mut ph.gpu, 0.12 + p.gpu.unwrap_or(0.0) / 100.0 * 2.2);
        tour(&mut ph.ram, 0.22);
        let (a, b) = (ph.act_recu, ph.act_envoye);
        tour(&mut ph.recu, 0.25 + a * 1.3);
        tour(&mut ph.envoye, 0.25 + b * 1.3);
    });
}

fn cadre(c: &mut Canvas, x: f32, y: f32, w: f32, h: f32, lw: f32, rgb: [u8; 3], op: f32) {
    let r = lw * 0.9;
    c.line(x + r, y, x + w - r, y, lw, rgb, op);
    c.line(x + r, y + h, x + w - r, y + h, lw, rgb, op);
    c.line(x, y + r, x, y + h - r, lw, rgb, op);
    c.line(x + w, y + r, x + w, y + h - r, lw, rgb, op);
}

/// Dessine l'icône animée d'une tuile, centrée en (cx, cy), dans un carré de côté `t`.
pub fn icone(c: &mut Canvas, tuile: &Tuile, cx: f32, cy: f32, t: f32, fg: [u8; 3], op: f32) {
    use std::f32::consts::{PI, TAU};
    let ph = PHASES.with(|p| p.borrow().0);
    let u = t / 24.0;
    let lw = (1.5 * u).max(1.1);
    let coul = lisible(tuile.couleur(), fg);
    let trait_op = 0.82 * op;
    match tuile.icone {
        Icone::Cpu => {
            // Une puce : le cœur se remplit avec la charge et respire.
            let d = 7.5 * u;
            for k in [-3.6, 0.0, 3.6] {
                let k = k * u;
                for (ax, ay, bx, by) in [(k, -d - 2.6 * u, k, -d), (k, d, k, d + 2.6 * u), (-d - 2.6 * u, k, -d, k), (d, k, d + 2.6 * u, k)] {
                    c.line(cx + ax, cy + ay, cx + bx, cy + by, lw, fg, trait_op * 0.8);
                }
            }
            cadre(c, cx - d, cy - d, d * 2.0, d * 2.0, lw, fg, trait_op);
            let k = 4.6 * u;
            let souffle = 0.5 + 0.5 * (ph.cpu * TAU).sin();
            let halo = k + 1.4 * u * souffle;
            c.fill_round_rect(cx - halo, cy - halo, halo * 2.0, halo * 2.0, 2.2 * u, coul, (0.14 + 0.14 * souffle) * op);
            let plein = k * 2.0 * tuile.part.max(0.12);
            c.fill_round_rect(cx - k, cy + k - plein, k * 2.0, plein, 1.2 * u, coul, (0.8 + 0.2 * souffle) * op);
        }
        Icone::Gpu => {
            // Une carte graphique dont le ventilateur tourne.
            let (w, h) = (10.5 * u, 7.2 * u);
            cadre(c, cx - w, cy - h, w * 2.0, h * 2.0, lw, fg, trait_op);
            for x in [-5.0, -1.0, 3.0] {
                c.line(cx + x * u, cy + h + 1.0 * u, cx + x * u, cy + h + 2.6 * u, lw, fg, trait_op * 0.8);
            }
            let r = 5.0 * u;
            for k in 0..20 {
                let (a, b) = (k as f32 / 20.0 * TAU, (k + 1) as f32 / 20.0 * TAU);
                c.line(cx + r * a.cos(), cy + r * a.sin(), cx + r * b.cos(), cy + r * b.sin(), lw * 0.7, coul, 0.45 * op);
            }
            for k in 0..3 {
                let a = (ph.gpu + k as f32 / 3.0) * TAU;
                let (bx, by) = (cx + r * 0.78 * a.cos(), cy + r * 0.78 * a.sin());
                let (mx, my) = (cx + r * 0.42 * (a - 0.5).cos(), cy + r * 0.42 * (a - 0.5).sin());
                c.line(cx, cy, mx, my, 2.1 * u, coul, 0.95 * op);
                c.line(mx, my, bx, by, 2.3 * u, coul, 0.95 * op);
            }
        }
        Icone::Ram => {
            // Une barrette : les puces s'allument avec l'occupation, un reflet les parcourt.
            let (w, h) = (10.5 * u, 5.0 * u);
            cadre(c, cx - w, cy - h, w * 2.0, h * 2.0, lw, fg, trait_op);
            for k in 0..6 {
                let x = cx - 7.5 * u + k as f32 * 3.0 * u;
                c.line(x, cy + h + 1.0 * u, x, cy + h + 2.6 * u, lw, fg, trait_op * 0.7);
            }
            for k in 0..4 {
                let allume = (tuile.part * 4.0 - k as f32).clamp(0.0, 1.0);
                let reflet = (1.0 - (ph.ram * 7.0 - k as f32 - 1.0).abs()).max(0.0);
                let x = cx - 8.2 * u + k as f32 * 4.4 * u;
                c.fill_round_rect(x, cy - 2.8 * u, 3.2 * u, 5.6 * u, 0.8 * u, coul, (0.18 + 0.62 * allume + 0.2 * reflet) * op);
            }
        }
        Icone::Vram => {
            // Trois couches de mémoire, remplies de bas en haut.
            for k in 0..3 {
                let y = cy + (4.4 - k as f32 * 5.4) * u;
                let plein = (tuile.part * 3.0 - k as f32).clamp(0.0, 1.0);
                let reflet = (1.0 - (ph.ram * 5.0 - k as f32 - 1.0).abs()).max(0.0);
                c.fill_round_rect(cx - 9.5 * u, y, 19.0 * u, 3.9 * u, 1.6 * u, fg, (0.2 + 0.12 * reflet) * op);
                if plein > 0.02 {
                    c.fill_round_rect(cx - 9.5 * u, y, (19.0 * u * plein).max(3.2 * u), 3.9 * u, 1.6 * u, coul, (0.8 + 0.2 * reflet) * op);
                }
            }
        }
        Icone::Thermometre => {
            let haut = cy - 10.0 * u;
            let bas = cy + 5.5 * u;
            let w = 2.9 * u;
            c.line(cx - w, haut + w, cx - w, bas - 1.5 * u, lw, fg, trait_op);
            c.line(cx + w, haut + w, cx + w, bas - 1.5 * u, lw, fg, trait_op);
            for k in 0..8 {
                let (a, b) = (PI + k as f32 / 8.0 * PI, PI + (k + 1) as f32 / 8.0 * PI);
                c.line(cx + w * a.cos(), haut + w + w * a.sin(), cx + w * b.cos(), haut + w + w * b.sin(), lw, fg, trait_op);
            }
            let souffle = 0.5 + 0.5 * (ph.ram * TAU).sin();
            let boule = (4.4 + 0.5 * souffle) * u;
            c.fill_round_rect(cx - boule, bas + 1.0 * u - boule, boule * 2.0, boule * 2.0, boule, coul, op);
            let sommet = bas - (bas - haut - w) * tuile.part.clamp(0.08, 1.0);
            c.line(cx, bas, cx, sommet, 2.6 * u, coul, op);
        }
        Icone::Reseau(r, e) => {
            // Des chevrons glissent dans le sens du trafic.
            let deux = r && e;
            let fleches = [(r, 1.0, if deux { -5.2 } else { 0.0 }, ph.recu, ph.act_recu, [90, 205, 250]), (e, -1.0, if deux { 5.2 } else { 0.0 }, ph.envoye, ph.act_envoye, [150, 224, 110])];
            for (la, sens, dx, phase, act, coul) in fleches {
                let coul = lisible(coul, fg);
                if !la {
                    continue;
                }
                let x = cx + dx * u;
                let l = if deux { 3.6 * u } else { 5.4 * u };
                for k in 0..3 {
                    let pos = (phase + k as f32 / 3.0).fract();
                    let y = cy + sens * (pos * 2.0 - 1.0) * 8.5 * u;
                    let a = (pos * PI).sin() * (0.35 + 0.65 * act) * op;
                    c.line(x - l, y - sens * l * 0.45, x, y + sens * l * 0.45, 2.0 * u, coul, a);
                    c.line(x, y + sens * l * 0.45, x + l, y - sens * l * 0.45, 2.0 * u, coul, a);
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Mises en page

const TOUT: &dyn Fn(i32, i32) -> bool = &|_, _| true;

fn couleur_ligne(temp: Option<f32>, fg: [u8; 3]) -> [u8; 3] {
    temp.map(|t| lisible(couleur_temp(t), fg)).unwrap_or(fg)
}

/// Couleur assombrie quand le fond est clair (donc le texte sombre), pour rester lisible.
fn lisible(rgb: [u8; 3], fg: [u8; 3]) -> [u8; 3] {
    if fg[0] < 128 {
        rgb.map(|v| (v as f32 * 0.6) as u8)
    } else {
        rgb
    }
}

/// Une tuile du dock : icône à gauche, une ou deux valeurs à droite. `b` : taille d'une icône du dock.
pub fn tuile_dock(c: &mut Canvas, text: &mut Text, t: &Tuile, x: f32, mid_y: f32, b: f32, fg: [u8; 3]) {
    let cote = b * 0.56;
    icone(c, t, x + cote / 2.0, mid_y, cote, fg, 1.0);
    let tx = x + cote + b * 0.1;
    let deux = t.lignes.len() > 1;
    let fs = b * if deux { 0.245 } else { 0.28 };
    let pas = fs * 1.28;
    let haut = mid_y - pas * t.lignes.len() as f32 / 2.0 - fs * 0.06;
    for (i, (s, temp)) in t.lignes.iter().enumerate() {
        let op = if i == 0 || temp.is_some() || matches!(t.icone, Icone::Reseau(..)) { 1.0 } else { 0.7 };
        text.draw(c, tx, haut + pas * i as f32, s, fs, couleur_ligne(*temp, fg), op, TOUT);
    }
}

/// La même dans un dock vertical : le texte sous l'icône. (`cx` : milieu ; `y` : haut.)
pub fn tuile_dock_verticale(c: &mut Canvas, text: &mut Text, t: &Tuile, cx: f32, y: f32, b: f32, fg: [u8; 3]) {
    let cote = b * 0.52;
    icone(c, t, cx, y + cote / 2.0, cote, fg, 1.0);
    for (i, (s, temp)) in t.lignes.iter().enumerate() {
        // Une vitesse peut être longue (« 112 Mo/s ») : elle doit tenir dans la largeur du dock.
        let fs = b * 0.24;
        let fs = fs * (b * 1.2 / text.measure(s, fs).max(1.0)).min(1.0);
        let op = if i == 0 || temp.is_some() || matches!(t.icone, Icone::Reseau(..)) { 1.0 } else { 0.7 };
        let l = text.measure(s, fs);
        text.draw(c, cx - l / 2.0, y + b * (0.56 + 0.3 * i as f32), s, fs, couleur_ligne(*temp, fg), op, TOUT);
    }
}

/// Largeur de la version sur une ligne (pilule de l'îlot).
pub fn largeur_ligne(text: &mut Text, tuiles: &[Tuile], k: f32) -> f32 {
    let n = tuiles.len().saturating_sub(1) as f32;
    tuiles.iter().map(|t| 21.0 * k + text.measure(&t.texte(" "), 11.5 * k)).sum::<f32>() + n * 10.0 * k
}

/// Version sur une ligne : petites icônes et valeurs.
pub fn ligne(c: &mut Canvas, text: &mut Text, tuiles: &[Tuile], mut x: f32, cy: f32, k: f32, fg: [u8; 3], op: f32) {
    for t in tuiles {
        icone(c, t, x + 8.5 * k, cy, 17.0 * k, fg, op);
        x += 21.0 * k;
        for (i, (s, temp)) in t.lignes.iter().enumerate() {
            let s = if i + 1 < t.lignes.len() { format!("{s} ") } else { s.clone() };
            text.draw(c, x, cy - 11.5 * k * 0.68, &s, 11.5 * k, couleur_ligne(*temp, fg), 0.9 * op, TOUT);
            x += text.measure(&s, 11.5 * k);
        }
        x += 10.0 * k;
    }
}

/// Version détaillée : une rangée par composant, avec le graphique de la dernière minute.
pub fn rangees(c: &mut Canvas, text: &mut Text, bold: &mut Text, tuiles: &[Tuile], r: (f32, f32, f32, f32), k: f32, fg: [u8; 3], op: f32) {
    let (x, y0, w, h) = r;
    if tuiles.is_empty() {
        let s = tr("Aucune mesure choisie", "Nothing selected");
        let tw = text.measure(s, 12.0 * k);
        text.draw(c, x + (w - tw) / 2.0, y0 + h / 2.0 - 8.0 * k, s, 12.0 * k, fg, 0.6 * op, TOUT);
        return;
    }
    let rh = h / tuiles.len() as f32;
    let cote = (rh * 0.72).min(30.0 * k);
    let texte_x = x + cote + 10.0 * k;
    let texte_w = 104.0 * k;
    for (i, t) in tuiles.iter().enumerate() {
        let y = y0 + rh * i as f32;
        let mid = y + rh / 2.0;
        icone(c, t, x + cote / 2.0, mid, cote, fg, op);
        if matches!(t.icone, Icone::Reseau(true, true)) {
            // Deux vitesses : une par ligne.
            for (j, (s, _)) in t.lignes.iter().enumerate() {
                bold.draw(c, texte_x, mid + (j as f32 - 1.0) * 15.5 * k, s, 12.0 * k, fg, op, TOUT);
            }
        } else {
            text.draw(c, texte_x, mid - 16.0 * k, t.nom, 11.0 * k, fg, 0.65 * op, TOUT);
            let mut lx = texte_x;
            for (s, temp) in &t.lignes {
                bold.draw(c, lx, mid - 1.5 * k, s, 13.0 * k, couleur_ligne(*temp, fg), op, TOUT);
                lx += bold.measure(s, 13.0 * k) + 8.0 * k;
            }
        }
        let gx = texte_x + texte_w;
        let gw = x + w - gx;
        if gw < 50.0 * k {
            continue;
        }
        let (gy, gh) = (y + 5.0 * k, rh - 10.0 * k);
        c.fill_round_rect(gx, gy, gw, gh, 5.0 * k, fg, 0.06 * op);
        let coul = t.couleur();
        let pas = gw / 59.0;
        let debut = gx + gw - pas * t.hist.len().saturating_sub(1) as f32;
        let mut avant: Option<(f32, f32)> = None;
        for (j, v) in t.hist.iter().enumerate() {
            let (px, py) = (debut + pas * j as f32, gy + gh - gh * v.clamp(0.0, 1.0));
            if let Some((ax, ay)) = avant {
                c.fill_round_rect(ax, (ay + py) / 2.0, px - ax, gy + gh - (ay + py) / 2.0, 0.0, coul, 0.16 * op);
                c.line(ax, ay, px, py, 1.5 * k, coul, op);
            }
            avant = Some((px, py));
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn exemple() -> Perf {
        let onde = |a: f32, b: f32| (0..60).map(|i| a + b * (i as f32 / 6.0).sin()).collect::<VecDeque<f32>>();
        Perf {
            cpu: 37.0,
            gpu: Some(64.0),
            ram: 59.0,
            ram_used_gb: 9.3,
            ram_total_gb: 15.6,
            vram_used_gb: Some(3.1),
            vram_total_gb: Some(8.0),
            cpu_temp: Some(52.0),
            gpu_temp: Some(81.0),
            recu: 12_400_000.0,
            envoye: 340_000.0,
            pret: true,
            cpu_hist: onde(37.0, 20.0),
            gpu_hist: onde(64.0, 15.0),
            ram_hist: onde(59.0, 2.0),
            vram_hist: onde(39.0, 5.0),
            net_hist: onde(6_000_000.0, 5_000_000.0),
        }
    }

    #[test]
    fn regroupement() {
        let p = exemple();
        let t = tuiles(&MESURES, &p);
        assert_eq!(t.iter().map(|t| t.icone).collect::<Vec<_>>(), [Icone::Cpu, Icone::Gpu, Icone::Ram, Icone::Vram, Icone::Reseau(true, true)]);
        assert_eq!(t[0].lignes.len(), 2);
        // Seulement la température : un thermomètre.
        assert_eq!(tuiles(&[Mesure::CpuTemp], &p)[0].icone, Icone::Thermometre);
        // Une mesure que le PC ne donne pas n'apparaît pas.
        let sans = Perf { gpu_temp: None, ..exemple() };
        assert!(tuiles(&[Mesure::GpuTemp], &sans).is_empty());
        assert_eq!(tuiles(&[Mesure::Gpu, Mesure::GpuTemp], &sans)[0].lignes.len(), 1);
        assert!(tuiles(&[], &p).is_empty());
    }

    #[test]
    fn couleurs_de_temperature() {
        assert_eq!(couleur_temp(20.0), [100, 190, 255]);
        assert_eq!(couleur_temp(110.0), [255, 70, 60]);
    }

    /// Planche de contrôle (dock, îlot, widget) : `FERRISDESK_RENDU=dossier cargo test --release rendu_perf -- --ignored`
    #[test]
    #[ignore]
    fn rendu_perf() {
        let p = exemple();
        let (mut text, mut bold) = (Text::new(), Text::with_fonts(&["seguisb.ttf", "segoeui.ttf"]));
        let mut c = Canvas::new(760, 470);
        let mut t = tuiles(&MESURES, &p);
        t.extend(tuiles(&[Mesure::GpuTemp], &p));
        avancer(&p);
        // Trois instants de l'animation, à la taille du dock.
        for k in 0..3 {
            for _ in 0..6 {
                std::thread::sleep(std::time::Duration::from_millis(40));
                avancer(&p);
            }
            let mut x = 12.0;
            for t in &t {
                tuile_dock(&mut c, &mut text, t, x, 36.0 + k as f32 * 58.0, 48.0, [240, 240, 245]);
                x += t.largeur() * 48.0 + 10.0;
            }
        }
        // En grand, pour juger du dessin.
        for (i, t) in t.iter().enumerate() {
            icone(&mut c, t, 60.0 + i as f32 * 110.0, 225.0, 84.0, [240, 240, 245], 1.0);
        }
        ligne(&mut c, &mut text, &t, 12.0, 295.0, 1.0, [240, 240, 245], 1.0);
        rangees(&mut c, &mut text, &mut bold, &t[..5], (12.0, 315.0, 300.0, 150.0), 0.75, [240, 240, 245], 1.0);
        crate::render::enregistrer(&c, "perf");
    }
}
