//! Rendu logiciel dans un tampon BGRA prémultiplié, envoyé ensuite à
//! UpdateLayeredWindow. Les pixels à alpha 0 laissent passer les clics.

use std::collections::HashMap;
use std::f32::consts::FRAC_1_SQRT_2;
use std::sync::{Arc, Mutex};

use ab_glyph::{Font, FontVec, ScaleFont};

pub struct Canvas {
    pub w: i32,
    pub h: i32,
    pub px: Vec<u32>,
}

/// Image BGRA prémultipliée (icônes de fichiers).
pub struct Image {
    pub w: i32,
    pub h: i32,
    pub px: Vec<u32>,
}

impl Image {
    /// La même image dans une autre couleur : ses ombres et ses reflets restent.
    pub fn teinte(&self, c: [u8; 3]) -> Image {
        let lum = |p: u32| ((p >> 16) & 255) as f32 * 0.3 + ((p >> 8) & 255) as f32 * 0.59 + (p & 255) as f32 * 0.11;
        let somme: f32 = self.px.iter().map(|p| (p >> 24) as f32).sum();
        // La luminosité moyenne de l'image (de 0 à 1) devient la couleur demandée.
        let m = (self.px.iter().map(|p| lum(*p)).sum::<f32>() / somme.max(1.0)).clamp(0.05, 0.95);
        let px = self.px.iter().map(|p| {
            let a = (p >> 24) as f32 / 255.0;
            if a <= 0.0 {
                return 0;
            }
            let l = (lum(*p) / 255.0 / a).min(1.0);
            let [r, g, b] = c.map(|v| {
                let v = v as f32;
                (if l < m { v * l / m } else { v + (255.0 - v) * (l - m) / (1.0 - m) }) * a
            });
            pack(r, g, b, a)
        });
        Image { w: self.w, h: self.h, px: px.collect() }
    }
}

#[inline]
fn pack(r: f32, g: f32, b: f32, a: f32) -> u32 {
    let c = |v: f32| v.clamp(0.0, 255.0) as u32;
    (c(a * 255.0) << 24) | (c(r) << 16) | (c(g) << 8) | c(b)
}

impl Canvas {
    pub fn new(w: i32, h: i32) -> Self {
        Self { w, h, px: vec![0; (w * h) as usize] }
    }

    /// Mélange (source over) d'une couleur non prémultipliée avec une opacité.
    #[inline]
    pub fn blend(&mut self, x: i32, y: i32, rgb: [u8; 3], a: f32) {
        if x < 0 || y < 0 || x >= self.w || y >= self.h || a <= 0.0 {
            return;
        }
        let a = a.min(1.0);
        let i = (y * self.w + x) as usize;
        let d = self.px[i];
        let inv = 1.0 - a;
        let da = ((d >> 24) & 255) as f32;
        let dr = ((d >> 16) & 255) as f32;
        let dg = ((d >> 8) & 255) as f32;
        let db = (d & 255) as f32;
        self.px[i] = pack(
            rgb[0] as f32 * a + dr * inv,
            rgb[1] as f32 * a + dg * inv,
            rgb[2] as f32 * a + db * inv,
            a + da / 255.0 * inv,
        );
    }

    /// Reflets d'une vitre : lumière en haut, bande oblique, bords brillants.
    pub fn reflets(&mut self, s: f32) {
        let (w, h) = (self.w as f32, self.h as f32);
        let haut = (h * 0.45).min(90.0 * s);
        for y in 0..self.h {
            for x in 0..self.w {
                let (fx, fy) = (x as f32, y as f32);
                let lumiere = 0.13 * (1.0 - fy / haut).max(0.0).powi(2);
                // Bande oblique, aux bords adoucis.
                let d = (fx + fy * 0.8 - w * 0.62).abs() / (w * 0.13).max(1.0);
                let bande = 0.05 * (1.0 - d).clamp(0.0, 1.0);
                let bord = if y == 0 {
                    0.42
                } else if y == self.h - 1 {
                    0.16
                } else if x == 0 || x == self.w - 1 {
                    0.12 + 0.18 * (1.0 - fy / h)
                } else {
                    0.0
                };
                self.blend(x, y, [255, 255, 255], lumiere + bande + bord);
            }
        }
    }

    /// Reflet d'une vitre claire sur un rectangle arrondi (dock, îlot).
    pub fn reflet_forme(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, op: f32) {
        let r = r.min(h / 2.0).min(w / 2.0);
        for yy in y.max(0.0).round() as i32..((y + h).round() as i32).min(self.h) {
            let d = yy as f32 + 0.5 - y;
            let coin = (r - d).max(r - (h - d)).max(0.0);
            let bord = r - (r * r - coin * coin).max(0.0).sqrt();
            let a = 0.04 + 0.20 * (1.0 - d / (h * 0.5).min(60.0)).max(0.0).powi(2);
            for xx in (x + bord).ceil().max(0.0) as i32..((x + w - bord).floor() as i32).min(self.w) {
                self.blend(xx, yy, [255, 255, 255], a * op);
            }
        }
    }

    /// Mélange d'un pixel déjà prémultiplié, avec une opacité globale.
    #[inline]
    pub fn blend_premul(&mut self, x: i32, y: i32, s: u32, op: f32) {
        if x < 0 || y < 0 || x >= self.w || y >= self.h {
            return;
        }
        let sa = ((s >> 24) & 255) as f32 * op;
        if sa <= 0.0 {
            return;
        }
        let i = (y * self.w + x) as usize;
        if sa == 255.0 && op == 1.0 {
            self.px[i] = s; // opaque : rien ne reste du fond
            return;
        }
        let d = self.px[i];
        let inv = 1.0 - sa / 255.0;
        let ch = |sh: u32| ((s >> sh) & 255) as f32 * op + ((d >> sh) & 255) as f32 * inv;
        let a = sa + ((d >> 24) & 255) as f32 * inv;
        self.px[i] = (a.clamp(0.0, 255.0) as u32) << 24
            | (ch(16).clamp(0.0, 255.0) as u32) << 16
            | (ch(8).clamp(0.0, 255.0) as u32) << 8
            | ch(0).clamp(0.0, 255.0) as u32;
    }

    pub fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, rgb: [u8; 3], a: f32, clip: &dyn Fn(i32, i32) -> bool) {
        for yy in y.max(0)..(y + h).min(self.h) {
            for xx in x.max(0)..(x + w).min(self.w) {
                if clip(xx, yy) {
                    self.blend(xx, yy, rgb, a);
                }
            }
        }
    }

    /// Rectangle aux coins arrondis, antialiasé.
    pub fn fill_round_rect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, rgb: [u8; 3], a: f32) {
        let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
        let (debut, fin) = ((x.floor() as i32).max(0), ((x + w).ceil() as i32).min(self.w));
        // Entre les coins, toute une ligne a la même couverture : elle se remplit d'un coup.
        let marge = r.max(0.5);
        let (d0, d1) = (((x + marge).ceil() as i32 + 1).max(debut), ((x + w - marge).floor() as i32 - 1).min(fin));
        for yy in (y.floor() as i32).max(0)..((y + h).ceil() as i32).min(self.h) {
            let mut xx = debut;
            while xx < fin {
                if xx == d0 && d1 > d0 {
                    let py = yy as f32 + 0.5;
                    let mut cov = (py - y + 0.5).min(y + h - py + 0.5).clamp(0.0, 1.0);
                    if r >= 0.5 {
                        cov = cov.min((r - (py - py.max(y + r).min(y + h - r)).abs() + 0.5).clamp(0.0, 1.0));
                    }
                    if cov > 0.0 {
                        self.blend_ligne(xx, d1, yy, rgb, a * cov);
                    }
                    xx = d1;
                    continue;
                }
                let (px, py) = (xx as f32 + 0.5, yy as f32 + 0.5);
                let cov_x = (px - x + 0.5).min(x + w - px + 0.5).clamp(0.0, 1.0);
                let cov_y = (py - y + 0.5).min(y + h - py + 0.5).clamp(0.0, 1.0);
                let mut cov = cov_x.min(cov_y);
                if r >= 0.5 {
                    let cx = px.max(x + r).min(x + w - r); // (pas clamp : bornes parfois inversées d'un cheveu)
                    let cy = py.max(y + r).min(y + h - r);
                    let dist = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt();
                    cov = cov.min((r - dist + 0.5).clamp(0.0, 1.0));
                }
                if cov > 0.0 {
                    self.blend(xx, yy, rgb, a * cov);
                }
                xx += 1;
            }
        }
    }

    /// `blend` de `x0` à `x1` (exclu) sur une ligne. Les pixels voisins sont souvent pareils :
    /// le mélange n'est refait que quand le fond change.
    fn blend_ligne(&mut self, x0: i32, x1: i32, y: i32, rgb: [u8; 3], a: f32) {
        let mut vu: Option<(u32, u32)> = None;
        for x in x0..x1 {
            let i = (y * self.w + x) as usize;
            match vu {
                Some((avant, apres)) if avant == self.px[i] => self.px[i] = apres,
                _ => {
                    let avant = self.px[i];
                    self.blend(x, y, rgb, a);
                    vu = Some((avant, self.px[i]));
                }
            }
        }
    }

    /// Rectangle collé par le haut à autre chose : seuls les coins du bas sont arrondis.
    pub fn fill_bas_arrondi(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, rgb: [u8; 3], a: f32) {
        let r = r.min(w / 2.0).min(h).max(0.0);
        for yy in (y.floor() as i32).max(0)..((y + h).ceil() as i32).min(self.h) {
            for xx in (x.floor() as i32).max(0)..((x + w).ceil() as i32).min(self.w) {
                let (px, py) = (xx as f32 + 0.5, yy as f32 + 0.5);
                let mut cov = (px - x + 0.5).min(x + w - px + 0.5).min(py - y + 0.5).min(y + h - py + 0.5).clamp(0.0, 1.0);
                if r >= 0.5 && py > y + h - r {
                    let cx = px.max(x + r).min(x + w - r);
                    let d = ((px - cx).powi(2) + (py - (y + h - r)).powi(2)).sqrt();
                    cov = cov.min((r - d + 0.5).clamp(0.0, 1.0));
                }
                if cov > 0.0 {
                    self.blend(xx, yy, rgb, a * cov);
                }
            }
        }
    }

    /// Trait antialiasé d'épaisseur `w`, aux bouts arrondis.
    pub fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, w: f32, rgb: [u8; 3], a: f32) {
        let r = w / 2.0;
        let (minx, maxx) = (x0.min(x1) - r - 1.0, x0.max(x1) + r + 1.0);
        let (miny, maxy) = (y0.min(y1) - r - 1.0, y0.max(y1) + r + 1.0);
        let (dx, dy) = (x1 - x0, y1 - y0);
        let len2 = (dx * dx + dy * dy).max(1e-6);
        for yy in (miny.floor() as i32).max(0)..(maxy.ceil() as i32).min(self.h) {
            for xx in (minx.floor() as i32).max(0)..(maxx.ceil() as i32).min(self.w) {
                let (px, py) = (xx as f32 + 0.5, yy as f32 + 0.5);
                let t = (((px - x0) * dx + (py - y0) * dy) / len2).clamp(0.0, 1.0);
                let (qx, qy) = (x0 + t * dx, y0 + t * dy);
                let d2 = (px - qx).powi(2) + (py - qy).powi(2);
                if d2 > (r + 0.5) * (r + 0.5) {
                    continue;
                }
                let cov = (r - d2.sqrt() + 0.5).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend(xx, yy, rgb, a * cov);
                }
            }
        }
    }

    /// Un arc aux bouts arrondis, qui part du haut et tourne comme une montre. `part` : 1 = le tour.
    #[allow(clippy::too_many_arguments)]
    pub fn arc(&mut self, cx: f32, cy: f32, r: f32, w: f32, part: f32, rgb: [u8; 3], a: f32) {
        use std::f32::consts::TAU;
        let fin = part.clamp(0.0, 1.0) * TAU;
        let (demi, bord) = (w / 2.0, r + w / 2.0 + 1.0);
        let bout = |t: f32| (cx + r * t.sin(), cy - r * t.cos());
        let bouts = [bout(0.0), bout(fin)];
        for yy in ((cy - bord).floor() as i32).max(0)..((cy + bord).ceil() as i32).min(self.h) {
            for xx in ((cx - bord).floor() as i32).max(0)..((cx + bord).ceil() as i32).min(self.w) {
                let (px, py) = (xx as f32 + 0.5, yy as f32 + 0.5);
                let (dx, dy) = (px - cx, py - cy);
                let d2 = dx * dx + dy * dy;
                if d2 > bord * bord || d2 < (r - demi - 1.0).max(0.0).powi(2) {
                    continue;
                }
                let dedans = part >= 1.0 || dx.atan2(-dy).rem_euclid(TAU) <= fin;
                let d = if dedans { (d2.sqrt() - r).abs() } else { bouts.iter().map(|b| (px - b.0).hypot(py - b.1)).fold(f32::MAX, f32::min) };
                let cov = (demi - d + 0.5).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend(xx, yy, rgb, a * cov);
                }
            }
        }
    }

    /// Dessine une image en la redimensionnant (bilinéaire) vers `size` × `size`.
    pub fn draw_image(&mut self, img: &Image, x: i32, y: i32, size: i32, op: f32, clip: &dyn Fn(i32, i32) -> bool) {
        if img.w == 0 || img.h == 0 || size <= 0 {
            return;
        }
        let sx = img.w as f32 / size as f32;
        let sy = img.h as f32 / size as f32;
        for j in 0..size {
            for i in 0..size {
                let (px, py) = (x + i, y + j);
                if !clip(px, py) {
                    continue;
                }
                let fx = ((i as f32 + 0.5) * sx - 0.5).max(0.0);
                let fy = ((j as f32 + 0.5) * sy - 0.5).max(0.0);
                let x0 = (fx as i32).min(img.w - 1);
                let y0 = (fy as i32).min(img.h - 1);
                let x1 = (x0 + 1).min(img.w - 1);
                let y1 = (y0 + 1).min(img.h - 1);
                let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
                let p = |xx: i32, yy: i32| img.px[(yy * img.w + xx) as usize];
                // Quatre points pareils (fond transparent, aplat) : rien à mélanger.
                let (a, b, c_, d) = (p(x0, y0), p(x1, y0), p(x0, y1), p(x1, y1));
                if a == b && a == c_ && a == d {
                    if a != 0 {
                        self.blend_premul(px, py, a, op);
                    }
                    continue;
                }
                let mix = |sh: u32| {
                    let c = |v: u32| ((v >> sh) & 255) as f32;
                    let top = c(a) * (1.0 - tx) + c(b) * tx;
                    let bot = c(c_) * (1.0 - tx) + c(d) * tx;
                    (top * (1.0 - ty) + bot * ty).round().clamp(0.0, 255.0) as u32
                };
                let s = mix(24) << 24 | mix(16) << 16 | mix(8) << 8 | mix(0);
                self.blend_premul(px, py, s, op);
            }
        }
    }
}

/// Paramètres du pli. Coordonnées « coin » : u = distance au bord droit,
/// v = distance au bord haut. La ligne de pli est u + v = d.
/// - u + v < d          → zone révélée (la réserve, sombre)
/// - u ≤ d, v ≤ d, sinon → le rabat (dos de la page)
/// - au-delà             → ombre portée puis transparent
///
/// Le calcul se fait toujours pour le coin haut-droit ; `flip_x` / `flip_y`
/// retournent ensuite le résultat pour les autres coins.
pub fn draw_fold(c: &mut Canvas, d: f32, scale: f32, capture: Option<&[u8]>, flip_x: bool, flip_y: bool, reserve: [f32; 3]) {
    c.px.fill(0);
    let w = c.w;
    let h = c.h;
    let fx = |x: i32| if flip_x { w - 1 - x } else { x };
    let fy = |y: i32| if flip_y { h - 1 - y } else { y };
    let shadow = 16.0 * scale;
    let lim = (d + shadow * 2.0).ceil() as i32;
    let paper = [236.0f32, 232.0, 224.0];

    for y in 0..lim.min(c.h) {
        let v = y as f32 + 0.5;
        for x in (w - lim).max(0)..w {
            let u = (w - 1 - x) as f32 + 0.5;
            let s = u + v;
            let i = (fy(y) * w + fx(x)) as usize;

            if s < d {
                // Réserve : fond sombre avec ombre intérieure le long du pli.
                let depth = (d - s) * FRAC_1_SQRT_2;
                let shade = 1.0 - 0.6 * (-depth / (12.0 * scale)).exp();
                let glow = 1.0 + 0.10 * (1.0 - (u + v) / d.max(1.0));
                let k = shade * glow;
                c.px[i] = pack(reserve[0] * k, reserve[1] * k, reserve[2] * k, 1.0);
            } else if u <= d + 0.5 && v <= d + 0.5 {
                // Rabat : on lit le pixel symétrique par rapport au pli.
                let cov = (d - u + 0.5).clamp(0.0, 1.0) * (d - v + 0.5).clamp(0.0, 1.0);
                let su = d - v;
                let sv = d - u;
                let t = ((s - d) / d.max(1.0)).clamp(0.0, 1.0); // 0 au pli, 1 à la pointe

                let base = match capture {
                    Some(px) => {
                        let sx = (w - 1 - su as i32).clamp(0, w - 1);
                        let sy = (sv as i32).clamp(0, c.h - 1);
                        let k = ((fy(sy) * w + fx(sx)) * 4) as usize;
                        [px[k + 2] as f32, px[k + 1] as f32, px[k] as f32]
                    }
                    None => paper,
                };

                // Éclat près du pli + léger assombrissement vers la pointe :
                // donne l'impression d'une feuille qui se courbe.
                let sheen = 0.32 * (-((s - d) / (0.16 * d.max(1.0))).powi(2)).exp();
                let dark = if capture.is_some() { 0.78 + 0.22 * (1.0 - t) } else { 0.90 + 0.10 * (1.0 - t) };
                let mut col = [0.0f32; 3];
                for k in 0..3 {
                    col[k] = base[k] * dark * (1.0 - sheen) + 255.0 * sheen;
                }
                // Liseré sur les bords extérieurs pour bien détacher le rabat.
                let edge = (d - u).min(d - v);
                if edge < 1.5 * scale {
                    for k in &mut col {
                        *k *= 0.82;
                    }
                }

                // Ombre sous le rabat aux bords antialiasés.
                let ex = (u - d).max(0.0);
                let ey = (v - d).max(0.0);
                let sh = 0.34 * (-(ex * ex + ey * ey).sqrt() / (5.0 * scale)).exp() * (1.0 - cov);
                c.px[i] = pack(col[0] * cov, col[1] * cov, col[2] * cov, cov + sh);
            } else {
                // Ombre portée par le rabat sur le bureau.
                let ex = (u - d).max(0.0);
                let ey = (v - d).max(0.0);
                let dist = (ex * ex + ey * ey).sqrt();
                let a = 0.34 * (-dist / (5.0 * scale)).exp();
                if a * 255.0 >= 1.0 {
                    c.px[i] = pack(0.0, 0.0, 0.0, a);
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Texte (polices de Windows, lues avec ab_glyph)

/// Un caractère dessiné à une taille donnée.
struct Glyphe {
    avance: f32,
    /// Coin haut-gauche de l'image par rapport au point d'écriture (y vers le bas).
    x: f32,
    y: f32,
    w: usize,
    h: usize,
    couverture: Vec<u8>,
}

/// Une police et ses caractères déjà dessinés, communs à toutes les fenêtres.
struct Police {
    font: FontVec,
    cache: HashMap<(char, u32), Glyphe>,
}

/// Au-delà, on repart de zéro (les animations de taille en créent beaucoup).
const GLYPHES_MAX: usize = 3000;

/// Polices ouvertes, par nom de fichier : une seule copie pour tout le programme.
static POLICES: Mutex<Vec<(String, Arc<Mutex<Police>>)>> = Mutex::new(Vec::new());

impl Police {
    fn ouvrir(fichier: &str) -> Option<Arc<Mutex<Police>>> {
        let mut l = POLICES.lock().ok()?;
        if let Some((_, p)) = l.iter().find(|(n, _)| n == fichier) {
            return Some(p.clone());
        }
        let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
        let octets = std::fs::read(format!("{windir}\\Fonts\\{fichier}")).ok()?;
        let p = Arc::new(Mutex::new(Police { font: FontVec::try_from_vec(octets).ok()?, cache: HashMap::new() }));
        l.push((fichier.to_string(), p.clone()));
        Some(p)
    }

    /// Échelle d'ab_glyph (hauteur de ligne) pour une taille `px` du cadratin.
    fn echelle(&self, px: f32) -> f32 {
        px * self.font.height_unscaled() / self.font.units_per_em().unwrap_or(2048.0)
    }

    fn ascent(&self, px: f32) -> f32 {
        self.font.as_scaled(self.echelle(px)).ascent()
    }

    fn glyphe(&mut self, ch: char, px: f32) -> &Glyphe {
        if self.cache.len() > GLYPHES_MAX {
            self.cache.clear();
        }
        let echelle = self.echelle(px);
        let font = &self.font;
        self.cache.entry((ch, (px * 10.0) as u32)).or_insert_with(|| {
            let id = font.glyph_id(ch);
            let avance = font.as_scaled(echelle).h_advance(id);
            let mut g = Glyphe { avance, x: 0.0, y: 0.0, w: 0, h: 0, couverture: Vec::new() };
            if let Some(o) = font.outline_glyph(id.with_scale(echelle)) {
                let b = o.px_bounds();
                (g.x, g.y, g.w, g.h) = (b.min.x, b.min.y, b.width() as usize, b.height() as usize);
                g.couverture = vec![0; g.w * g.h];
                o.draw(|x, y, c| {
                    if let Some(p) = g.couverture.get_mut(y as usize * g.w + x as usize) {
                        *p = (c * 255.0).round().clamp(0.0, 255.0) as u8;
                    }
                });
            }
            g
        })
    }
}

pub struct Text {
    police: Option<Arc<Mutex<Police>>>,
}

impl Text {
    pub fn new() -> Self {
        Self::with_fonts(&["segoeui.ttf", "arial.ttf"])
    }

    /// Police système au choix (la première trouvée), ex. Segoe UI Semibold.
    pub fn with_fonts(files: &[&str]) -> Self {
        Self { police: files.iter().find_map(|f| Police::ouvrir(f)) }
    }

    fn police(&self) -> Option<std::sync::MutexGuard<'_, Police>> {
        self.police.as_ref()?.lock().ok()
    }

    /// Hauteur au-dessus de la ligne de base, pour cette taille.
    pub fn ascent(&self, px: f32) -> f32 {
        self.police().map(|p| p.ascent(px)).unwrap_or(px * 0.8)
    }

    pub fn measure(&mut self, s: &str, px: f32) -> f32 {
        let Some(mut p) = self.police() else { return 0.0 };
        s.chars().map(|ch| p.glyphe(ch, px).avance).sum()
    }

    /// Dessine `s` avec le haut du texte en `y`.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(&mut self, c: &mut Canvas, x: f32, y: f32, s: &str, px: f32, rgb: [u8; 3], op: f32, clip: &dyn Fn(i32, i32) -> bool) {
        let Some(mut p) = self.police() else { return };
        let base = y + p.ascent(px);
        let mut pen = x;
        for ch in s.chars() {
            let g = p.glyphe(ch, px);
            let gx = (pen + g.x).round() as i32;
            let gy = (base + g.y).round() as i32;
            for j in 0..g.h {
                for i in 0..g.w {
                    let cov = g.couverture[j * g.w + i] as f32 / 255.0;
                    let (px_, py_) = (gx + i as i32, gy + j as i32);
                    if cov > 0.0 && clip(px_, py_) {
                        c.blend(px_, py_, rgb, cov * op);
                    }
                }
            }
            pen += g.avance;
        }
    }

    /// Coupe un nom sur deux lignes au maximum, avec « … » si ça déborde.
    pub fn wrap2(&mut self, s: &str, px: f32, max_w: f32) -> Vec<String> {
        let mut lines = Vec::new();
        let mut rest: Vec<char> = s.chars().collect();
        for line_no in 0..2 {
            if rest.is_empty() {
                break;
            }
            let mut n = 0;
            let mut wsum = 0.0;
            while n < rest.len() {
                let cw = self.measure(&rest[n].to_string(), px);
                if wsum + cw > max_w && n > 0 {
                    break;
                }
                wsum += cw;
                n += 1;
            }
            // Couper de préférence après une espace ou un séparateur.
            if n < rest.len() && line_no == 0 {
                if let Some(p) = rest[..n].iter().rposition(|c| matches!(c, ' ' | '-' | '_' | '.')) {
                    if p > 0 {
                        n = p + 1;
                    }
                }
            }
            let mut line: String = rest[..n].iter().collect();
            rest.drain(..n);
            if line_no == 1 && !rest.is_empty() {
                while !line.is_empty() && self.measure(&format!("{line}…"), px) > max_w {
                    line.pop();
                }
                line.push('…');
            }
            lines.push(line.trim().to_string());
        }
        lines
    }
}

/// Enregistre une toile en image brute (largeur, hauteur, pixels), sur fond bleu
/// nuit : sert aux tests de rendu, quand on ne peut pas regarder l'écran.
#[cfg(test)]
pub fn enregistrer(c: &Canvas, nom: &str) {
    let dossier = std::env::var("FERRISDESK_RENDU").unwrap_or_else(|_| std::env::temp_dir().display().to_string());
    let mut fond = Canvas::new(c.w, c.h);
    fond.px.fill(0xFF24_3A5E);
    for y in 0..c.h {
        for x in 0..c.w {
            fond.blend_premul(x, y, c.px[(y * c.w + x) as usize], 1.0);
        }
    }
    let mut v: Vec<u8> = Vec::new();
    v.extend(c.w.to_le_bytes());
    v.extend(c.h.to_le_bytes());
    v.extend(fond.px.iter().flat_map(|p| p.to_le_bytes()));
    std::fs::write(format!("{dossier}/{nom}.raw"), v).unwrap();
}

/// La même chose sans fond : la transparence est gardée (pixels prémultipliés).
#[cfg(test)]
pub fn enregistrer_calque(c: &Canvas, nom: &str) {
    let dossier = std::env::var("FERRISDESK_RENDU").unwrap();
    let mut v: Vec<u8> = Vec::with_capacity(8 + c.px.len() * 4);
    v.extend(c.w.to_le_bytes());
    v.extend(c.h.to_le_bytes());
    v.extend(c.px.iter().flat_map(|p| p.to_le_bytes()));
    std::fs::write(format!("{dossier}/{nom}.raw"), v).unwrap();
}

#[cfg(test)]
mod tests_memoire {
    use super::*;

    fn prive() -> f64 {
        use windows::Win32::System::ProcessStatus::*;
        use windows::Win32::System::Threading::GetCurrentProcess;
        let mut m = PROCESS_MEMORY_COUNTERS_EX { cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32, ..Default::default() };
        unsafe {
            GetProcessMemoryInfo(GetCurrentProcess(), &mut m as *mut _ as *mut PROCESS_MEMORY_COUNTERS, m.cb).unwrap();
        }
        m.PrivateUsage as f64 / 1048576.0
    }

    /// Ce que coûte chaque police : `cargo test --release memoire_polices -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn memoire_polices() {
        for f in ["segoeui.ttf", "seguisb.ttf", "segoeuib.ttf", "SegoeIcons.ttf", "segmdl2.ttf", "seguisym.ttf"] {
            let a = prive();
            let t0 = std::time::Instant::now();
            let t = Text::with_fonts(&[f]);
            println!("{f} : {:.1} Mo, {} ms", prive() - a, t0.elapsed().as_millis());
            let b = prive();
            let t2 = Text::with_fonts(&[f]);
            println!("   deuxieme fois : {:.1} Mo", prive() - b);
            drop((t, t2));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Les raccourcis de calcul donnent exactement la même image que le calcul point par point.
    #[test]
    fn memes_pixels() {
        let mut g = 7u32;
        let mut hasard = |n: u32| {
            g = g.wrapping_mul(1664525).wrapping_add(1013904223);
            (g >> 8) % n
        };
        let fond = |c: &mut Canvas, n: u32| c.px.iter_mut().enumerate().for_each(|(i, p)| *p = if n == 0 { 0 } else { [0x80402010, 0xFF336699, 0][(i / 37 + n as usize) % 3] });
        for tour in 0..400u32 {
            let (mut a, mut b) = (Canvas::new(120, 70), Canvas::new(120, 70));
            fond(&mut a, tour % 4);
            fond(&mut b, tour % 4);
            let mut f = |n: u32| hasard(n * 8) as f32 / 8.0;
            let (x, y, w, h, r) = (f(130) - 10.0, f(80) - 10.0, f(130), f(80), f(40));
            let op = 0.2 + f(1) * 0.9;
            a.fill_round_rect(x, y, w, h, r, [200, 90, 30], op);
            let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
            for yy in (y.floor() as i32).max(0)..((y + h).ceil() as i32).min(70) {
                for xx in (x.floor() as i32).max(0)..((x + w).ceil() as i32).min(120) {
                    let (px, py) = (xx as f32 + 0.5, yy as f32 + 0.5);
                    let mut cov = (px - x + 0.5).min(x + w - px + 0.5).clamp(0.0, 1.0).min((py - y + 0.5).min(y + h - py + 0.5).clamp(0.0, 1.0));
                    if r >= 0.5 {
                        let (cx, cy) = (px.max(x + r).min(x + w - r), py.max(y + r).min(y + h - r));
                        cov = cov.min((r - ((px - cx).powi(2) + (py - cy).powi(2)).sqrt() + 0.5).clamp(0.0, 1.0));
                    }
                    if cov > 0.0 {
                        b.blend(xx, yy, [200, 90, 30], op * cov);
                    }
                }
            }
            assert!(a.px == b.px, "rectangle {x} {y} {w} {h} {r} {op}");
        }
        // Une image à sa taille, opaque ou transparente : recopiée telle quelle.
        let img = Image { w: 8, h: 8, px: (0..64u32).map(|i| if i % 3 == 0 { 0 } else { 0xFF000000 | i * 0x030201 }).collect() };
        let mut c = Canvas::new(8, 8);
        c.draw_image(&img, 0, 0, 8, 1.0, &|_, _| true);
        assert!(c.px == img.px);
    }
}
