//! Affichage des performances du PC, partagé par le dock, l'îlot et le widget :
//! choix des mesures, textes et jauges en cercle.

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

/// Une case d'affichage : une jauge en cercle et une ou deux valeurs.
#[derive(Clone)]
pub struct Tuile {
    pub icone: Icone,
    /// Nom complet (bulle du dock, widget), et le court, à côté du cercle.
    pub nom: &'static str,
    pub court: &'static str,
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
        let court = if icone == Icone::Cpu { "CPU" } else { "GPU" };
        match (usage, temp) {
            (Some(u), _) => out.push(Tuile { icone, nom, court, lignes, part: u / 100.0, hist: pct(hist) }),
            (None, Some(t)) => out.push(Tuile { icone: Icone::Thermometre, nom, court, lignes, part: (t - 25.0) / 75.0, hist: Vec::new() }),
            _ => {}
        }
    }
    if voulu(Mesure::Ram) {
        out.push(Tuile { icone: Icone::Ram, nom: tr("Mémoire", "Memory"), court: "RAM", lignes: vec![(format!("{:.0} %", p.ram), None), (gigas(p.ram_used_gb), None)], part: p.ram / 100.0, hist: pct(&p.ram_hist) });
    }
    if let (true, Some(u), Some(t)) = (voulu(Mesure::Vram), p.vram_used_gb, p.vram_total_gb) {
        let part = if t > 0.0 { u / t } else { 0.0 };
        out.push(Tuile { icone: Icone::Vram, nom: tr("Mémoire vidéo", "Video memory"), court: "VRAM", lignes: vec![(format!("{:.0} %", part * 100.0), None), (gigas(u), None)], part, hist: pct(&p.vram_hist) });
    }
    let (r, e) = (voulu(Mesure::Reception), voulu(Mesure::Envoi));
    if r || e {
        let mut lignes = Vec::new();
        lignes.extend(r.then(|| (format!("↓ {}", vitesse(p.recu)), None)));
        lignes.extend(e.then(|| (format!("↑ {}", vitesse(p.envoye)), None)));
        // Pas de maximum connu : le graphique s'adapte au plus haut de la minute (au moins 1 Mo/s).
        let max = p.net_hist.iter().copied().fold(1_000_000.0, f32::max);
        out.push(Tuile { icone: Icone::Reseau(r, e), nom: tr("Réseau", "Network"), court: "", lignes, part: 0.0, hist: p.net_hist.iter().map(|v| v / max).collect() });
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
            Icone::Reseau(..) => 2.12,
            Icone::Ram | Icone::Vram => 1.62,
            _ => 1.42,
        }
    }

    /// Hauteur de la tuile dans un dock vertical (1 = une icône) : cercle, puis texte dessous.
    pub fn hauteur(&self) -> f32 {
        0.86 + self.a_cote().len() as f32 * 0.27
    }

    /// Ce qui s'écrit au milieu du cercle : « 37 », ou « 52° ». Rien pour le réseau.
    fn centre(&self) -> &str {
        match self.icone {
            Icone::Reseau(..) => "",
            _ => self.lignes.first().map_or("", |l| l.0.trim_end_matches(" %")),
        }
    }

    /// Ce qui s'écrit à côté : le nom, puis la deuxième valeur (ou les deux vitesses).
    fn a_cote(&self) -> Vec<(&str, Option<f32>)> {
        let l = self.lignes.iter().map(|l| (l.0.as_str(), l.1));
        match self.icone {
            Icone::Reseau(..) => l.collect(),
            _ => std::iter::once((self.court, None)).chain(l.skip(1)).collect(),
        }
    }
}

// ---------------------------------------------------------------------------
// Animation

/// Où en est chaque cercle : il glisse vers la nouvelle valeur au lieu de sauter.
/// Processeur, carte graphique, mémoire, mémoire vidéo, température, réception, envoi.
type Jauges = [f32; 7];

thread_local! {
    static JAUGES: RefCell<(Jauges, Option<Instant>)> = const { RefCell::new(([0.0; 7], None)) };
    /// Un cercle n'est pas encore arrivé (à un centième de tour près).
    static EN_ROUTE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn rang(i: Icone) -> usize {
    match i {
        Icone::Cpu => 0,
        Icone::Gpu => 1,
        Icone::Ram => 2,
        Icone::Vram => 3,
        Icone::Thermometre => 4,
        Icone::Reseau(..) => 5,
    }
}

/// Fait avancer les cercles du temps écoulé (peut être appelé par plusieurs fenêtres).
pub fn avancer(p: &Perf) {
    // Échelle logarithmique : 10 Ko/s se voit à peine, 50 Mo/s fait le tour.
    let debit = |o: f64| (o.max(1.0).log10() as f32 - 4.0) / 3.7;
    let vram = p.vram_used_gb.zip(p.vram_total_gb).map_or(0.0, |(u, t)| if t > 0.0 { u / t } else { 0.0 });
    // (La température n'a pas de cercle à elle quand l'usage est là : voir `icone`.)
    let buts = [p.cpu / 100.0, p.gpu.unwrap_or(0.0) / 100.0, p.ram / 100.0, vram, 0.0, debit(p.recu), debit(p.envoye)];
    JAUGES.with(|c| {
        let (j, avant) = &mut *c.borrow_mut();
        // La première fois, et quand on dessine rarement : droit au but.
        let dt = avant.map_or(1.0, |t| t.elapsed().as_secs_f32());
        *avant = Some(Instant::now());
        for (v, but) in j.iter_mut().zip(buts) {
            let ecart = but.clamp(0.0, 1.0) - *v;
            if ecart.abs() < 0.002 {
                continue;
            }
            *v += ecart * (dt * 6.0).min(1.0);
        }
        EN_ROUTE.set(j.iter().zip(buts).any(|(v, but)| (but.clamp(0.0, 1.0) - *v).abs() > 0.01));
    })
}

pub fn en_route() -> bool {
    EN_ROUTE.get()
}

/// Où en sont les cercles, à un cinq-centième de tour près : pareil, rien à redessiner.
pub fn etat() -> [u16; 7] {
    JAUGES.with(|j| j.borrow().0.map(|v| (v * 500.0) as u16))
}

/// Dessine la jauge d'une tuile, centrée en (cx, cy), de diamètre `t` : un cercle qui se remplit,
/// à la couleur du composant, avec sa valeur au milieu.
#[allow(clippy::too_many_arguments)]
pub fn icone(c: &mut Canvas, text: &mut Text, tuile: &Tuile, cx: f32, cy: f32, t: f32, fg: [u8; 3], op: f32) {
    let j = JAUGES.with(|j| j.borrow().0);
    let e = (t * 0.085).max(1.6);
    let r = (t - e) / 2.0;
    let cercle = |c: &mut Canvas, r: f32, part: f32, coul: [u8; 3]| {
        c.arc(cx, cy, r, e, 1.0, coul, 0.2 * op);
        // Même à zéro, un point montre d'où il part.
        c.arc(cx, cy, r, e, part.max(0.004), coul, op);
    };
    if let Icone::Reseau(recoit, envoie) = tuile.icone {
        // Deux cercles : ce qui arrive dehors, ce qui part dedans.
        let mut rayon = r;
        for (la, k, coul) in [(recoit, 5, RECEPTION), (envoie, 6, ENVOI)] {
            if la {
                cercle(c, rayon, j[k], lisible(coul, fg));
                rayon -= e * 1.7;
            }
        }
        return;
    }
    let part = if tuile.icone == Icone::Thermometre { tuile.part } else { j[rang(tuile.icone)] };
    cercle(c, r, part, lisible(tuile.couleur(), fg));
    let s = tuile.centre();
    let fs = t * 0.4;
    // « 100 » et « 52° » : un peu plus petits, pour ne pas toucher le cercle.
    let fs = fs * (t * 0.6 / text.measure(s, fs).max(1.0)).min(1.0);
    let l = text.measure(s, fs);
    text.draw(c, cx - l / 2.0, cy - fs * 0.68, s, fs, fg, op, TOUT);
}

const RECEPTION: [u8; 3] = [90, 205, 250];
const ENVOI: [u8; 3] = [150, 224, 110];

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

/// Couleur et force d'une ligne à côté du cercle : le nom est discret, les valeurs non.
fn style_ligne(t: &Tuile, i: usize, temp: Option<f32>, fg: [u8; 3]) -> ([u8; 3], f32) {
    match t.icone {
        // Chaque vitesse a la couleur de son cercle.
        Icone::Reseau(r, _) => (lisible(if i == 0 && r { RECEPTION } else { ENVOI }, fg), 1.0),
        _ => (couleur_ligne(temp, fg), if i == 0 { 0.65 } else { 1.0 }),
    }
}

/// Une tuile du dock : le cercle à gauche, une ou deux lignes à droite. `b` : taille d'une icône du dock.
pub fn tuile_dock(c: &mut Canvas, text: &mut Text, t: &Tuile, x: f32, mid_y: f32, b: f32, fg: [u8; 3]) {
    let cote = b * 0.76;
    icone(c, text, t, x + cote / 2.0, mid_y, cote, fg, 1.0);
    let tx = x + cote + b * 0.11;
    let l = t.a_cote();
    let fs = b * 0.225;
    let pas = fs * 1.3;
    let haut = mid_y - pas * l.len() as f32 / 2.0 - fs * 0.06;
    for (i, (s, temp)) in l.iter().enumerate() {
        let (coul, op) = style_ligne(t, i, *temp, fg);
        text.draw(c, tx, haut + pas * i as f32, s, fs, coul, op, TOUT);
    }
}

/// La même dans un dock vertical : le texte sous le cercle. (`cx` : milieu ; `y` : haut.)
pub fn tuile_dock_verticale(c: &mut Canvas, text: &mut Text, t: &Tuile, cx: f32, y: f32, b: f32, fg: [u8; 3]) {
    let cote = b * 0.76;
    icone(c, text, t, cx, y + cote / 2.0, cote, fg, 1.0);
    for (i, (s, temp)) in t.a_cote().into_iter().enumerate() {
        // Une vitesse peut être longue (« 112 Mo/s ») : elle doit tenir dans la largeur du dock.
        let fs = b * 0.215;
        let fs = fs * (b * 1.2 / text.measure(s, fs).max(1.0)).min(1.0);
        let (coul, op) = style_ligne(t, i, temp, fg);
        let l = text.measure(s, fs);
        text.draw(c, cx - l / 2.0, y + b * (0.8 + 0.27 * i as f32), s, fs, coul, op, TOUT);
    }
}

/// Diamètre du cercle dans la pilule, et la place qu'il prend avec son écart.
const ROND: f32 = 24.0;
const ROND_ECART: f32 = 29.0;

/// Largeur de la version sur une ligne (pilule de l'îlot).
pub fn largeur_ligne(text: &mut Text, tuiles: &[Tuile], k: f32) -> f32 {
    let n = tuiles.len().saturating_sub(1) as f32;
    let mots = |t: &Tuile| t.a_cote().iter().map(|l| l.0).collect::<Vec<_>>().join(" ");
    tuiles.iter().map(|t| ROND_ECART * k + text.measure(&mots(t), 11.5 * k)).sum::<f32>() + n * 11.0 * k
}

/// Version sur une ligne : petits cercles et valeurs.
#[allow(clippy::too_many_arguments)]
pub fn ligne(c: &mut Canvas, text: &mut Text, tuiles: &[Tuile], mut x: f32, cy: f32, k: f32, fg: [u8; 3], op: f32) {
    for t in tuiles {
        icone(c, text, t, x + ROND / 2.0 * k, cy, ROND * k, fg, op);
        x += ROND_ECART * k;
        let l = t.a_cote();
        for (i, (s, temp)) in l.iter().enumerate() {
            let s = if i + 1 < l.len() { format!("{s} ") } else { s.to_string() };
            let (coul, force) = style_ligne(t, i, *temp, fg);
            text.draw(c, x, cy - 11.5 * k * 0.68, &s, 11.5 * k, coul, force * op, TOUT);
            x += text.measure(&s, 11.5 * k);
        }
        x += 11.0 * k;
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
    let cote = (rh * 0.86).min(38.0 * k);
    let texte_x = x + cote + 10.0 * k;
    let texte_w = 96.0 * k;
    for (i, t) in tuiles.iter().enumerate() {
        let y = y0 + rh * i as f32;
        let mid = y + rh / 2.0;
        icone(c, bold, t, x + cote / 2.0, mid, cote, fg, op);
        if matches!(t.icone, Icone::Reseau(true, true)) {
            // Deux vitesses : une par ligne.
            for (j, (s, temp)) in t.lignes.iter().enumerate() {
                let (coul, force) = style_ligne(t, j, *temp, fg);
                bold.draw(c, texte_x, mid + (j as f32 - 1.0) * 15.5 * k, s, 12.0 * k, coul, force * op, TOUT);
            }
        } else {
            text.draw(c, texte_x, mid - 16.0 * k, t.nom, 11.0 * k, fg, 0.65 * op, TOUT);
            let mut lx = texte_x;
            // (Ce qui est dans le cercle n'est pas répété, sauf s'il n'y a rien d'autre à dire.)
            let deja = if t.lignes.len() > 1 { 1 } else { 0 };
            for (s, temp) in &t.lignes[deja..] {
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
        assert_eq!((t[0].centre(), t[0].a_cote()), ("37", vec![("CPU", None), ("52°", Some(52.0))]));
        assert_eq!((t[4].centre(), t[4].a_cote().len()), ("", 2));
        assert_eq!(tuiles(&[Mesure::CpuTemp], &p)[0].centre(), "52°");
        // Seulement la température : un thermomètre.
        assert_eq!(tuiles(&[Mesure::CpuTemp], &p)[0].icone, Icone::Thermometre);
        // Une mesure que le PC ne donne pas n'apparaît pas.
        let sans = Perf { gpu_temp: None, ..exemple() };
        assert!(tuiles(&[Mesure::GpuTemp], &sans).is_empty());
        assert_eq!(tuiles(&[Mesure::Gpu, Mesure::GpuTemp], &sans)[0].lignes.len(), 1);
        assert!(tuiles(&[], &p).is_empty());
    }

    #[test]
    fn les_cercles_glissent() {
        let p = exemple();
        avancer(&p);
        assert_eq!(etat()[0], 185, "droit au but la première fois");
        let q = Perf { cpu: 90.0, ..exemple() };
        std::thread::sleep(std::time::Duration::from_millis(20));
        avancer(&q);
        let v = JAUGES.with(|j| j.borrow().0[0]);
        assert!(v > 0.37 && v < 0.9, "{v}");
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
            icone(&mut c, &mut text, t, 60.0 + i as f32 * 110.0, 225.0, 84.0, [240, 240, 245], 1.0);
        }
        ligne(&mut c, &mut text, &t[..5], 12.0, 295.0, 1.0, [240, 240, 245], 1.0);
        rangees(&mut c, &mut text, &mut bold, &t[..5], (12.0, 315.0, 300.0, 150.0), 0.75, [240, 240, 245], 1.0);
        crate::render::enregistrer(&c, "perf");
    }
}
