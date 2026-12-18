//! Le style du titre d'un enclos (police, taille, gras...) et son dessin.
//!
//! Le texte est dessiné par Windows (GDI) : toutes les polices installées marchent, y
//! compris celles qui n'ont pas de vrai gras ou de vrai italique.

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Controls::Dialogs::*;

use crate::render::Canvas;
use crate::Surface;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Cote {
    Gauche,
    Centre,
    Droite,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct Style {
    pub police: String,
    /// Hauteur du texte en pixels, à l'échelle 100 %.
    pub taille: f32,
    pub gras: bool,
    pub italique: bool,
    pub souligne: bool,
    pub cote: Cote,
    /// Barre de titre masquée ; None : comme dans les réglages.
    pub masque: Option<bool>,
    /// La montrer au passage de la souris ; None : comme dans les réglages.
    pub survol: Option<bool>,
}

impl Default for Style {
    fn default() -> Self {
        Self { police: "Segoe UI".into(), taille: 13.0, gras: false, italique: false, souligne: false, cote: Cote::Centre, masque: None, survol: None }
    }
}

const TAILLE_MIN: f32 = 8.0;
const TAILLE_MAX: f32 = 64.0;

impl Style {
    /// Taille utilisable, même si le fichier de réglages contient n'importe quoi.
    fn px(&self) -> f32 {
        if self.taille.is_finite() { self.taille.clamp(TAILLE_MIN, TAILLE_MAX) } else { 13.0 }
    }

    /// Hauteur de la barre de titre à l'échelle 100 % : elle grandit avec le texte.
    pub fn barre(&self) -> f32 {
        (self.px() * 1.35 + 12.0).max(32.0).round()
    }

    fn logfont(&self, scale: f32) -> LOGFONTW {
        let mut lf = LOGFONTW {
            lfHeight: -(self.px() * scale).round() as i32,
            lfWeight: if self.gras { 700 } else { 400 },
            lfItalic: self.italique as u8,
            lfUnderline: self.souligne as u8,
            lfCharSet: DEFAULT_CHARSET,
            lfQuality: ANTIALIASED_QUALITY,
            ..Default::default()
        };
        for (d, c) in lf.lfFaceName.iter_mut().zip(self.police.encode_utf16().take(31)) {
            *d = c;
        }
        lf
    }

    /// Police Windows de ce style (à détruire par l'appelant).
    pub unsafe fn police_gdi(&self, scale: f32) -> HFONT {
        CreateFontIndirectW(&self.logfont(scale))
    }

    /// La boîte « Police » de Windows. Vrai si l'utilisateur a validé.
    pub fn choisir(&mut self, hwnd: HWND) -> bool {
        unsafe {
            let dc = GetDC(HWND::default());
            let dpi = GetDeviceCaps(dc, LOGPIXELSY).max(96) as f32;
            ReleaseDC(HWND::default(), dc);
            let mut lf = self.logfont(dpi / 96.0);
            let mut cf = CHOOSEFONTW {
                lStructSize: std::mem::size_of::<CHOOSEFONTW>() as u32,
                hwndOwner: hwnd,
                lpLogFont: &mut lf,
                Flags: CF_SCREENFONTS | CF_INITTOLOGFONTSTRUCT | CF_FORCEFONTEXIST | CF_NOVERTFONTS | CF_LIMITSIZE,
                nSizeMin: 6,
                nSizeMax: 48,
                ..Default::default()
            };
            if !ChooseFontW(&mut cf).as_bool() {
                return false;
            }
            let n = lf.lfFaceName.iter().position(|c| *c == 0).unwrap_or(lf.lfFaceName.len());
            self.police = String::from_utf16_lossy(&lf.lfFaceName[..n]);
            self.taille = cf.iPointSize as f32 / 10.0 * 96.0 / 72.0; // dixièmes de point -> pixels
            self.gras = lf.lfWeight >= 600;
            self.italique = lf.lfItalic != 0;
            true
        }
    }
}

/// Un texte déjà dessiné : l'opacité de chaque pixel.
pub struct Rendu {
    cle: String,
    w: i32,
    h: i32,
    /// Marge autour du texte (les lettres penchées débordent un peu).
    marge: i32,
    px: Vec<u8>,
}

impl Rendu {
    /// Dessine `texte`, raccourci avec « … » s'il dépasse `max_w`. Réutilise `ancien` si
    /// rien n'a changé (la barre est redessinée à chaque image d'une animation).
    pub fn nouveau(ancien: Option<Rendu>, texte: &str, style: &Style, scale: f32, max_w: f32) -> Option<Rendu> {
        let cle = format!("{texte}|{scale}|{}|{style:?}", max_w as i32);
        if let Some(a) = ancien.filter(|a| a.cle == cle) {
            return Some(a);
        }
        if texte.is_empty() || max_w < 1.0 {
            return None;
        }
        unsafe {
            let mut t: Vec<u16> = texte.encode_utf16().collect();
            let drapeaux = DT_SINGLELINE | DT_NOPREFIX | DT_LEFT | DT_TOP;
            let police = style.police_gdi(scale);
            let mesure = Surface::new(1, 1);
            let vieille = SelectObject(mesure.dc, police);
            let mut r = RECT::default();
            DrawTextW(mesure.dc, &mut t, &mut r, drapeaux | DT_CALCRECT);
            SelectObject(mesure.dc, vieille);
            let marge = (style.px() * scale * 0.35).ceil() as i32;
            let (tw, th) = (r.right.min(max_w as i32).max(1), r.bottom.max(1));
            let (w, h) = (tw + marge * 2, th);
            let s = Surface::new(w, h);
            if s.bits.is_null() {
                let _ = DeleteObject(police);
                return None;
            }
            let n = (w * h) as usize;
            std::ptr::write_bytes(s.bits, 0, n);
            let vieille = SelectObject(s.dc, police);
            SetBkMode(s.dc, TRANSPARENT);
            SetTextColor(s.dc, windows::Win32::Foundation::COLORREF(0x00FF_FFFF));
            let mut r = RECT { left: marge, top: 0, right: marge + tw, bottom: th };
            DrawTextW(s.dc, &mut t, &mut r, drapeaux | DT_END_ELLIPSIS | DT_NOCLIP);
            let _ = GdiFlush();
            let px = std::slice::from_raw_parts(s.bits, n).iter().map(|p| ((p >> 8) & 255) as u8).collect();
            SelectObject(s.dc, vieille);
            let _ = DeleteObject(police);
            Some(Rendu { cle, w, h, marge, px })
        }
    }

    pub fn largeur(&self) -> f32 {
        (self.w - self.marge * 2) as f32
    }

    pub fn hauteur(&self) -> f32 {
        self.h as f32
    }

    /// Pose le texte avec son coin haut-gauche en (x, y).
    pub fn poser(&self, c: &mut Canvas, x: f32, y: f32, rgb: [u8; 3], op: f32) {
        let (x0, y0) = (x.round() as i32 - self.marge, y.round() as i32);
        for j in 0..self.h {
            for i in 0..self.w {
                let a = self.px[(j * self.w + i) as usize];
                if a > 0 {
                    c.blend(x0 + i, y0 + j, rgb, a as f32 / 255.0 * op);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rendu(t: &str, s: &Style, max: f32) -> Rendu {
        Rendu::nouveau(None, t, s, 1.0, max).unwrap()
    }

    fn encre(r: &Rendu) -> u32 {
        r.px.iter().map(|p| *p as u32).sum()
    }

    #[test]
    fn styles_visibles() {
        let n = Style::default();
        let base = rendu("Documents", &n, 500.0);
        assert!(encre(&base) > 0);
        assert!(encre(&rendu("Documents", &Style { gras: true, ..n.clone() }, 500.0)) > encre(&base));
        assert!(encre(&rendu("Documents", &Style { souligne: true, ..n.clone() }, 500.0)) > encre(&base));
        assert!(rendu("Documents", &Style { italique: true, ..n.clone() }, 500.0).px != base.px);
        assert!(rendu("Documents", &Style { police: "Times New Roman".into(), ..n.clone() }, 500.0).px != base.px);
        assert!(rendu("Documents", &Style { taille: 26.0, ..n.clone() }, 500.0).largeur() > base.largeur() * 1.7);
        // Trop long : raccourci à la place disponible.
        assert!(rendu("Documents", &n, 40.0).largeur() <= 40.0);
    }

    #[test]
    fn anciens_fichiers_et_hauteur() {
        assert_eq!(serde_json::from_str::<Style>("{}").unwrap(), Style::default());
        assert_eq!(Style::default().barre(), 32.0); // comme avant
        assert!(Style { taille: 30.0, ..Default::default() }.barre() > 50.0);
        assert!(Style { taille: 9999.0, ..Default::default() }.barre() < 120.0);
    }
}
