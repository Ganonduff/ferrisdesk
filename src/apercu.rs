//! Aperçus au survol du dock : une miniature en direct de chaque fenêtre de
//! l'appli (dessinée par Windows lui-même, comme dans la vraie barre des tâches).
//! Clic : ramener la fenêtre ; × ou clic molette : la fermer.

use std::cell::RefCell;

use windows::core::w;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::dock::{activate, win_title};
use crate::config::{self, Couleur, DockCote, Effet};
use crate::enclos::apply_glass;
use crate::render::{Canvas, Text};
use crate::{ecrans, Surface};

const FERMER: usize = 1;
const VERIFIER: usize = 2;

struct Carte {
    win: HWND,
    thumb: isize,
    titre: String,
    /// Rectangles (client) : toute la carte, la miniature, le ×.
    r: RECT,
    image: RECT,
    croix: RECT,
}

struct Apercu {
    hwnd: HWND,
    s: f32,
    canvas: Canvas,
    surface: Surface,
    text: Text,
    cartes: Vec<Carte>,
    ancre: (i32, i32),
    survol: Option<(usize, bool)>,
}

thread_local! {
    static A: RefCell<Option<Apercu>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut Apercu) -> R) -> Option<R> {
    A.with(|s| s.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

pub fn ouvert() -> bool {
    A.with(|s| s.try_borrow().map(|a| a.is_some()).unwrap_or(true))
}

fn dans(r: &RECT, x: i32, y: i32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

/// Montre les fenêtres à côté du point (`ax`, `ay`) de l'écran, du côté opposé au dock.
pub fn montrer(fenetres: &[HWND], ax: i32, ay: i32) {
    if fenetres.is_empty() {
        fermer();
        return;
    }
    if !ouvert() {
        creer();
    }
    with(|a| {
        unsafe {
            let _ = KillTimer(a.hwnd, FERMER);
        }
        a.ancre = (ax, ay);
        a.remplir(fenetres);
    });
}

fn creer() {
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(proc_),
            hInstance: hinst,
            hCursor: LoadCursorW(HINSTANCE::default(), IDC_ARROW).unwrap_or_default(),
            lpszClassName: w!("FerrisdeskApercu"),
            ..Default::default()
        };
        RegisterClassExW(&class);
        let ex = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE;
        let Ok(hwnd) = CreateWindowExW(ex, w!("FerrisdeskApercu"), w!(""), WS_POPUP | WS_THICKFRAME, 0, 0, 10, 10, HWND::default(), HMENU::default(), hinst, None) else {
            return;
        };
        apply_glass(hwnd, Couleur::Noir, Effet::VerreDepoli, 0);
        A.with(|a| {
            *a.borrow_mut() = Some(Apercu {
                hwnd,
                s: 1.0,
                canvas: Canvas::new(1, 1),
                surface: Surface::new(1, 1),
                text: Text::new(),
                cartes: Vec::new(),
                ancre: (0, 0),
                survol: None,
            })
        });
        SetTimer(hwnd, VERIFIER, 500, None);
    }
}

/// Ferme dans un instant, sauf si la souris entre dans l'aperçu.
pub fn fermer_bientot() {
    with(|a| unsafe {
        SetTimer(a.hwnd, FERMER, 280, None);
    });
}

pub fn fermer() {
    if let Some(mut a) = A.with(|s| s.try_borrow_mut().ok().and_then(|mut g| g.take())) {
        a.vider();
        unsafe {
            let _ = DestroyWindow(a.hwnd);
        }
    }
}

impl Apercu {
    fn vider(&mut self) {
        for c in self.cartes.drain(..) {
            unsafe {
                let _ = DwmUnregisterThumbnail(c.thumb);
            }
        }
    }

    fn remplir(&mut self, fenetres: &[HWND]) {
        self.vider();
        self.survol = None;
        unsafe {
            let hmon = MonitorFromPoint(POINT { x: self.ancre.0, y: self.ancre.1 }, MONITOR_DEFAULTTONEAREST);
            let Some(ec) = ecrans::tous().into_iter().find(|e| e.hmon == hmon) else { return };
            self.s = ec.echelle;
            let s = self.s;
            let cote = config::get().dock_cote;
            let dispo = match cote {
                DockCote::Gauche => ec.rect.right - self.ancre.0,
                DockCote::Droite => self.ancre.0 - ec.rect.left,
                _ => ec.rect.right - ec.rect.left,
            } as f32 - 32.0 * s;
            let (marge, titre_h) = (8.0 * s, 30.0 * s);

            // Taille de chaque miniature, en gardant les proportions de la fenêtre.
            let mut th: Vec<(HWND, isize, f32, f32)> = Vec::new();
            for &h in fenetres {
                let Ok(t) = DwmRegisterThumbnail(self.hwnd, h) else { continue };
                let src = DwmQueryThumbnailSourceSize(t).unwrap_or(SIZE { cx: 16, cy: 10 });
                let (cw, ch) = (src.cx.max(1) as f32, src.cy.max(1) as f32);
                let k = (230.0 * s / cw).min(140.0 * s / ch);
                th.push((h, t, cw * k, ch * k));
            }
            let largeur = |w: f32| (w + marge * 2.0).max(150.0 * s);
            let total: f32 = th.iter().map(|t| largeur(t.2)).sum();
            let reduit = (dispo / total.max(1.0)).clamp(0.55, 1.0);
            let haut = th.iter().map(|t| t.3).fold(60.0 * s, f32::max) * reduit;

            let mut x = marge;
            for (h, t, w, hh) in th {
                let (w, hh) = (w * reduit, hh * reduit);
                let cw = largeur(w);
                if x + cw > dispo {
                    // Plus de place : le reste est dans la liste, au clic.
                    let _ = DwmUnregisterThumbnail(t);
                    continue;
                }
                let r = RECT { left: x as i32, top: marge as i32, right: (x + cw) as i32, bottom: (marge * 2.0 + titre_h + haut) as i32 };
                let (ix, iy) = (x + (cw - w) / 2.0, marge + titre_h + (haut - hh) / 2.0);
                let image = RECT { left: ix as i32, top: iy as i32, right: (ix + w) as i32, bottom: (iy + hh) as i32 };
                let croix = RECT { left: r.right - (28.0 * s) as i32, top: r.top + (3.0 * s) as i32, right: r.right - (4.0 * s) as i32, bottom: r.top + (27.0 * s) as i32 };
                let p = DWM_THUMBNAIL_PROPERTIES {
                    dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY,
                    rcDestination: image,
                    opacity: 255,
                    fVisible: TRUE,
                    ..Default::default()
                };
                let _ = DwmUpdateThumbnailProperties(t, &p);
                self.cartes.push(Carte { win: h, thumb: t, titre: win_title(h), r, image, croix });
                x += cw;
            }
            let (pw, ph) = ((x + marge) as i32, (marge * 3.0 + titre_h + haut) as i32);
            let (px, py) = ecrans::pres_du_dock(cote, self.ancre, pw, ph, &ec.rect, (10.0 * s) as i32);
            let _ = SetWindowPos(self.hwnd, HWND_TOPMOST, px, py, pw, ph, SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_FRAMECHANGED);
            let _ = InvalidateRect(self.hwnd, None, false);
        }
    }

    fn dessiner(&mut self) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        let (w, h) = (rc.right.max(1), rc.bottom.max(1));
        if self.canvas.w != w || self.canvas.h != h {
            self.canvas = Canvas::new(w, h);
            self.surface = unsafe { Surface::new(w, h) };
        }
        let s = self.s;
        self.canvas.px.fill(0);
        self.canvas.fill_round_rect(0.0, 0.0, w as f32, h as f32, 0.0, [22, 22, 28], 0.55);
        let all = |_: i32, _: i32| true;
        for (i, c) in self.cartes.iter().enumerate() {
            let (x, y) = (c.r.left as f32, c.r.top as f32);
            let cw = (c.r.right - c.r.left) as f32;
            let dessus = self.survol.filter(|v| v.0 == i);
            if dessus.is_some() {
                self.canvas.fill_round_rect(x, y, cw, (c.r.bottom - c.r.top) as f32, 8.0 * s, [255, 255, 255], 0.14);
            }
            // Fond sombre derrière la miniature (certaines fenêtres réduites n'ont pas d'image).
            let im = &c.image;
            self.canvas.fill_round_rect(im.left as f32, im.top as f32, (im.right - im.left) as f32, (im.bottom - im.top) as f32, 3.0 * s, [0, 0, 0], 0.35);
            let fs = 12.0 * s;
            let place = cw - 16.0 * s - if dessus.is_some() { 24.0 * s } else { 0.0 };
            let titre = raccourcir(&mut self.text, &c.titre, fs, place);
            self.text.draw(&mut self.canvas, x + 8.0 * s, y + 7.0 * s, &titre, fs, [244, 244, 248], 0.95, &all);
            if let Some((_, croix)) = dessus {
                let r = &c.croix;
                let (cx, cy) = ((r.left + r.right) as f32 / 2.0, (r.top + r.bottom) as f32 / 2.0);
                if croix {
                    let d = (r.right - r.left) as f32;
                    self.canvas.fill_round_rect(r.left as f32, r.top as f32, d, d, 6.0 * s, [214, 48, 48], 0.95);
                }
                let k = 4.5 * s;
                self.canvas.line(cx - k, cy - k, cx + k, cy + k, 1.6 * s, [255, 255, 255], 0.95);
                self.canvas.line(cx + k, cy - k, cx - k, cy + k, 1.6 * s, [255, 255, 255], 0.95);
            }
        }
        unsafe {
            if self.surface.bits.is_null() {
                return;
            }
            std::ptr::copy_nonoverlapping(self.canvas.px.as_ptr(), self.surface.bits, (w * h) as usize);
            let dc = GetDC(self.hwnd);
            let _ = BitBlt(dc, 0, 0, w, h, self.surface.dc, 0, 0, SRCCOPY);
            ReleaseDC(self.hwnd, dc);
        }
    }

    fn sous(&self, x: i32, y: i32) -> Option<(usize, bool)> {
        self.cartes.iter().position(|c| dans(&c.r, x, y)).map(|i| (i, dans(&self.cartes[i].croix, x, y)))
    }
}

/// Raccourcit un texte avec « … » pour qu'il tienne dans `max`.
pub fn raccourcir(t: &mut Text, s: &str, px: f32, max: f32) -> String {
    if t.measure(s, px) <= max {
        return s.to_string();
    }
    let mut c: Vec<char> = s.chars().collect();
    while c.pop().is_some() {
        let essai = format!("{}…", c.iter().collect::<String>().trim_end());
        if t.measure(&essai, px) <= max {
            return essai;
        }
    }
    "…".into()
}

fn point(lp: LPARAM) -> (i32, i32) {
    ((lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32)
}

extern "system" fn proc_(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_NCCALCSIZE if wp.0 != 0 => LRESULT(0),
            WM_NCHITTEST => LRESULT(HTCLIENT as isize),
            // Toujours dessinée comme active, pour garder le verre dépoli.
            WM_NCACTIVATE => DefWindowProcW(hwnd, msg, WPARAM(1), LPARAM(-1)),
            WM_NCPAINT => LRESULT(0),
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                BeginPaint(hwnd, &mut ps);
                with(|a| a.dessiner());
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_TIMER if wp.0 == FERMER => {
                let _ = KillTimer(hwnd, FERMER);
                fermer();
                LRESULT(0)
            }
            WM_TIMER => {
                // Une fenêtre a pu se fermer pendant que l'aperçu est ouvert.
                let etat = with(|a| (a.cartes.len(), a.cartes.iter().map(|c| c.win).filter(|h| IsWindow(*h).as_bool()).collect::<Vec<_>>()));
                if let Some((avant, reste)) = etat {
                    if reste.is_empty() {
                        fermer();
                    } else if reste.len() != avant {
                        with(|a| a.remplir(&reste));
                    }
                }
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let (x, y) = point(lp);
                with(|a| {
                    let _ = KillTimer(hwnd, FERMER);
                    let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                    let _ = TrackMouseEvent(&mut t);
                    let v = a.sous(x, y);
                    if v != a.survol {
                        a.survol = v;
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                });
                LRESULT(0)
            }
            0x02A3 /* WM_MOUSELEAVE */ => {
                SetTimer(hwnd, FERMER, 280, None);
                LRESULT(0)
            }
            WM_LBUTTONUP | WM_MBUTTONUP => {
                let (x, y) = point(lp);
                let cible = with(|a| a.sous(x, y).map(|(i, croix)| (a.cartes[i].win, croix))).flatten();
                if let Some((h, croix)) = cible {
                    if croix || msg == WM_MBUTTONUP {
                        let _ = PostMessageW(h, WM_CLOSE, WPARAM(0), LPARAM(0));
                    } else {
                        fermer();
                        activate(h);
                    }
                }
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}
