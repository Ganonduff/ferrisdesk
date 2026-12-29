//! Les menus de Ferrisdesk, en verre dépoli comme ceux de Windows 11.
//!
//! `suivre` remplace `TrackPopupMenu` : mêmes menus (HMENU), même réponse. On relit les
//! éléments et on les dessine nous-mêmes, car Windows ne sait pas rendre ses menus classiques
//! transparents. Le menu clic droit des fichiers y passe aussi : ses sous-menus et ses icônes
//! sont demandés à Windows par les mêmes messages que d'habitude (voir menu_shell.rs).
//!
//! Le menu n'est jamais la fenêtre active : la fenêtre qui l'ouvre le reste, et cette boucle
//! prend ses touches et sa souris jusqu'au choix.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{DRAWITEMSTRUCT, MEASUREITEMSTRUCT, ODA_DRAWENTIRE, ODT_MENU};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::config::{self, Couleur, Effet};
use crate::render::{Canvas, Image, Text};
use crate::{enclos, reglages, stash, Surface};

pub const CLASSE: PCWSTR = w!("FerrisdeskMenuVerre");
/// Temps passé sur un élément avant d'ouvrir son sous-menu.
const ATTENTE: Duration = Duration::from_millis(220);

static OUVERT: AtomicBool = AtomicBool::new(false);
static FERMER: AtomicBool = AtomicBool::new(false);

pub fn ouvert() -> bool {
    OUVERT.load(Ordering::Relaxed)
}

/// Referme le menu ouvert, sans choix.
pub fn fermer() {
    FERMER.store(true, Ordering::Relaxed);
}

struct Ligne {
    id: u32,
    texte: String,
    /// À droite (« Ctrl+C »).
    touches: String,
    /// Lettre à taper pour le choisir.
    lettre: Option<char>,
    coche: bool,
    grise: bool,
    trait_: bool,
    sous: Option<HMENU>,
    image: Option<Image>,
    /// Dessiné par son programme : l'image est l'élément entier.
    entier: bool,
    y: f32,
    h: f32,
}

impl Ligne {
    fn choisissable(&self) -> bool {
        !self.trait_ && !self.grise
    }
}

/// Un menu ou un sous-menu ouvert.
struct Volet {
    hwnd: HWND,
    lignes: Vec<Ligne>,
    survol: Option<usize>,
    s: f32,
    rect: RECT,
    /// Hauteur de tout le contenu, et ce qui a défilé (menu plus haut que l'écran).
    total: f32,
    defil: f32,
    /// Place gardée à gauche pour les icônes et les coches.
    marge: f32,
    verre: bool,
    canvas: Canvas,
    surface: Surface,
}

impl Drop for Volet {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

extern "system" fn proc_(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_NCCALCSIZE if wp.0 != 0 => LRESULT(0),
            WM_NCACTIVATE => DefWindowProcW(hwnd, msg, WPARAM(1), LPARAM(-1)), // garde le verre (voir enclos.rs)
            WM_NCPAINT => LRESULT(0),
            WM_ERASEBKGND => LRESULT(1),
            WM_NCHITTEST => LRESULT(HTCLIENT as isize),
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

/// Montre ce menu et attend. Renvoie l'élément choisi, ou 0.
pub unsafe fn suivre(m: HMENU, alignement: TRACK_POPUP_MENU_FLAGS, pt: POINT, proprio: HWND) -> u32 {
    if !config::get().menus_verre {
        return TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON | alignement, pt.x, pt.y, 0, proprio, None).0 as u32;
    }
    if OUVERT.swap(true, Ordering::Relaxed) {
        return 0; // un seul menu à la fois, comme Windows
    }
    FERMER.store(false, Ordering::Relaxed);
    let r = Suivi::boucle(m, alignement, pt, proprio);
    OUVERT.store(false, Ordering::Relaxed);
    r
}

/// Le menu en cours : le premier volet, puis ses sous-menus ouverts.
struct Suivi {
    volets: Vec<Volet>,
    proprio: HWND,
    /// Sous-menu à ouvrir (ou à fermer) si la souris reste sur cet élément.
    attente: Option<(Instant, usize, usize)>,
    /// Un bouton a été enfoncé dans le menu : le relâcher choisit.
    appui: bool,
    souris: POINT,
}

enum Fin {
    Non,
    Oui(u32),
}

impl Suivi {
    unsafe fn boucle(m: HMENU, alignement: TRACK_POPUP_MENU_FLAGS, pt: POINT, proprio: HWND) -> u32 {
        SendMessageW(proprio, WM_INITMENUPOPUP, WPARAM(m.0 as usize), LPARAM(0));
        let Some(premier) = Volet::ouvrir(m, proprio, Place::Point(pt, alignement)) else { return 0 };
        let racine = premier.hwnd;
        let mut s = Suivi { volets: vec![premier], proprio, attente: None, appui: false, souris: POINT { x: i32::MIN, y: i32::MIN } };
        let devant = GetForegroundWindow();
        SetCapture(racine);
        SetTimer(racine, 1, 25, None);
        // Le bouton qui a ouvert le menu peut être encore enfoncé.
        let mut relache = false;
        let mut msg = MSG::default();
        loop {
            if !GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
                PostQuitMessage(msg.wParam.0 as i32);
                return 0;
            }
            if FERMER.load(Ordering::Relaxed) {
                return 0;
            }
            let fin = match msg.message {
                WM_PAINT if s.volets.iter().any(|v| v.hwnd == msg.hwnd) => {
                    let _ = ValidateRect(msg.hwnd, None);
                    if let Some(v) = s.volets.iter().find(|v| v.hwnd == msg.hwnd) {
                        v.presenter();
                    }
                    Fin::Non
                }
                WM_TIMER if msg.hwnd == racine => {
                    // Une autre fenêtre passe devant, ou un clic ailleurs (que la capture ne voit
                    // pas toujours si c'est dans une autre appli).
                    let bouton = [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON].iter().any(|b| GetAsyncKeyState(b.0 as i32) < 0);
                    let mut p = POINT::default();
                    let ailleurs = bouton && relache && GetCursorPos(&mut p).is_ok() && s.sous(p).is_none();
                    relache |= !bouton;
                    if GetForegroundWindow() != devant || ailleurs {
                        Fin::Oui(0)
                    } else {
                        s.attendre();
                        Fin::Non
                    }
                }
                WM_CANCELMODE => Fin::Oui(0),
                WM_MOUSEWHEEL => {
                    s.molette(((msg.wParam.0 >> 16) & 0xFFFF) as i16);
                    Fin::Non
                }
                WM_MOUSEFIRST..=WM_MOUSELAST => {
                    let mut p = POINT { x: (msg.lParam.0 & 0xFFFF) as i16 as i32, y: ((msg.lParam.0 >> 16) & 0xFFFF) as i16 as i32 };
                    let _ = ClientToScreen(msg.hwnd, &mut p);
                    s.souris(msg.message, p)
                }
                WM_KEYDOWN | WM_SYSKEYDOWN => {
                    let _ = TranslateMessage(&msg);
                    s.touche(VIRTUAL_KEY(msg.wParam.0 as u16))
                }
                WM_CHAR | WM_SYSCHAR => s.lettre(char::from_u32(msg.wParam.0 as u32).unwrap_or('\0')),
                WM_KEYUP | WM_SYSKEYUP => Fin::Non,
                _ => {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                    Fin::Non
                }
            };
            if let Fin::Oui(id) = fin {
                let _ = ReleaseCapture();
                return id;
            }
        }
    }

    /// Le volet sous ce point, et sa ligne.
    fn sous(&self, p: POINT) -> Option<(usize, Option<usize>)> {
        self.volets.iter().enumerate().rev().find(|(_, v)| unsafe { PtInRect(&v.rect, p) }.as_bool()).map(|(n, v)| (n, v.ligne_a((p.y - v.rect.top) as f32)))
    }

    unsafe fn souris(&mut self, msg: u32, p: POINT) -> Fin {
        let sous = self.sous(p);
        match msg {
            WM_MOUSEMOVE => {
                // (Windows en envoie aussi sans mouvement : le clavier garderait mal sa place.)
                if (p.x, p.y) == (self.souris.x, self.souris.y) {
                    return Fin::Non;
                }
                self.souris = p;
                match sous {
                    Some((n, l)) => self.survoler(n, l),
                    None => {
                        // Sortie : seul l'élément du sous-menu ouvert reste marqué.
                        let n = self.volets.len() - 1;
                        self.volets[n].marquer(None);
                        self.attente = None;
                    }
                }
                Fin::Non
            }
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_LBUTTONDBLCLK | WM_RBUTTONDBLCLK => {
                let Some((n, l)) = sous else { return Fin::Oui(0) };
                self.appui = true;
                if let Some(i) = l.filter(|&i| self.volets[n].lignes[i].sous.is_some()) {
                    self.ouvrir_sous(n, i, false);
                }
                Fin::Non
            }
            WM_LBUTTONUP | WM_RBUTTONUP => {
                if !std::mem::take(&mut self.appui) {
                    return Fin::Non; // la fin du clic qui a ouvert le menu
                }
                match sous {
                    Some((n, Some(i))) => self.choisir(n, i, false),
                    _ => Fin::Non,
                }
            }
            _ => Fin::Non,
        }
    }

    unsafe fn survoler(&mut self, n: usize, l: Option<usize>) {
        // Au-dessus d'un sous-menu, le chemin qui y mène reste marqué.
        if self.volets[n].survol == l {
            return;
        }
        self.volets[n].marquer(l);
        self.attente = l.map(|i| (Instant::now(), n, i));
    }

    /// La souris est restée assez longtemps : ouvre le sous-menu, ou ferme celui d'un autre.
    unsafe fn attendre(&mut self) {
        let Some((t, n, i)) = self.attente else { return };
        if t.elapsed() < ATTENTE || n >= self.volets.len() {
            return;
        }
        self.attente = None;
        if self.volets[n].survol != Some(i) {
            return;
        }
        if self.volets[n].lignes[i].sous.is_some() {
            self.ouvrir_sous(n, i, false);
        } else {
            self.volets.truncate(n + 1);
        }
    }

    unsafe fn ouvrir_sous(&mut self, n: usize, i: usize, clavier: bool) {
        self.attente = None;
        let v = &self.volets[n];
        let l = &v.lignes[i];
        let Some(m) = l.sous.filter(|_| l.choisissable()) else { return };
        let (h, y) = (l.h as i32, v.rect.top + (l.y - v.defil) as i32);
        let place = Place::Cote(RECT { left: v.rect.left, right: v.rect.right, top: y, bottom: y + h });
        self.volets.truncate(n + 1);
        self.volets[n].marquer(Some(i));
        // C'est le moment où Windows remplit « Envoyer vers » ou « Ouvrir avec ».
        SendMessageW(self.proprio, WM_INITMENUPOPUP, WPARAM(m.0 as usize), LPARAM(i as isize));
        if let Some(mut v) = Volet::ouvrir(m, self.proprio, place) {
            if clavier {
                v.avancer(1);
            }
            self.volets.push(v);
        }
    }

    unsafe fn choisir(&mut self, n: usize, i: usize, clavier: bool) -> Fin {
        let l = &self.volets[n].lignes[i];
        if !l.choisissable() {
            return Fin::Non;
        }
        if l.sous.is_some() {
            // (Déjà ouvert par l'appui de la souris.)
            if clavier {
                self.ouvrir_sous(n, i, true);
            }
            return Fin::Non;
        }
        Fin::Oui(l.id)
    }

    unsafe fn touche(&mut self, k: VIRTUAL_KEY) -> Fin {
        let n = self.volets.len() - 1;
        let sur = self.volets[n].survol;
        self.attente = None;
        match k {
            VK_ESCAPE | VK_LEFT if n > 0 => {
                self.volets.pop();
            }
            VK_ESCAPE | VK_MENU | VK_F10 => return Fin::Oui(0),
            VK_DOWN => self.volets[n].avancer(1),
            VK_UP => self.volets[n].avancer(-1),
            VK_HOME | VK_END => {
                self.volets[n].survol = None;
                self.volets[n].avancer(if k == VK_HOME { 1 } else { -1 });
            }
            VK_RIGHT => {
                if let Some(i) = sur.filter(|&i| self.volets[n].lignes[i].sous.is_some()) {
                    self.ouvrir_sous(n, i, true);
                }
            }
            VK_RETURN | VK_SPACE => {
                if let Some(i) = sur {
                    return self.choisir(n, i, true);
                }
            }
            _ => {}
        }
        Fin::Non
    }

    /// Une lettre choisit l'élément qui l'a soulignée, ou passe au suivant qui commence ainsi.
    unsafe fn lettre(&mut self, c: char) -> Fin {
        if c.is_control() || c == ' ' {
            return Fin::Non;
        }
        let c = c.to_lowercase().next().unwrap_or(c);
        let n = self.volets.len() - 1;
        let v = &self.volets[n];
        let trouver = |f: &dyn Fn(&Ligne) -> bool| v.lignes.iter().enumerate().filter(|(_, l)| l.choisissable() && f(l)).map(|(i, _)| i).collect::<Vec<_>>();
        let mut l = trouver(&|l| l.lettre == Some(c));
        if l.is_empty() {
            l = trouver(&|l| l.lettre.is_none() && l.texte.to_lowercase().starts_with(c));
        } else if l.len() == 1 {
            return self.choisir(n, l[0], true);
        }
        if let Some(&i) = l.iter().find(|&&i| v.survol.is_none_or(|s| i > s)).or(l.first()) {
            self.volets[n].marquer(Some(i));
            self.volets[n].montrer(i);
        }
        Fin::Non
    }

    unsafe fn molette(&mut self, delta: i16) {
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        if let Some((n, _)) = self.sous(p) {
            self.volets.truncate(n + 1);
            let v = &mut self.volets[n];
            v.defiler(v.defil - delta as f32 / 120.0 * 60.0 * v.s);
            let l = v.ligne_a((p.y - v.rect.top) as f32);
            v.survol = l;
            v.dessiner();
        }
    }
}

enum Place {
    Point(POINT, TRACK_POPUP_MENU_FLAGS),
    /// À côté de cet élément d'un menu.
    Cote(RECT),
}

impl Volet {
    unsafe fn ouvrir(m: HMENU, proprio: HWND, place: Place) -> Option<Volet> {
        let ancre = match &place {
            Place::Point(p, _) => *p,
            Place::Cote(r) => POINT { x: r.left, y: r.top },
        };
        let mon = MonitorFromPoint(ancre, MONITOR_DEFAULTTONEAREST);
        let (mut dpi, mut y) = (96, 96);
        let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dpi, &mut y);
        let s = dpi as f32 / 96.0;
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(mon, &mut mi);
        // Ouvert depuis le dock ou la barre : tout l'écran, sinon la partie libre.
        let ecran = if PtInRect(&mi.rcWork, ancre).as_bool() { mi.rcWork } else { mi.rcMonitor };

        let mut lignes = lire(m, proprio, s);
        // Pas de trait au début, à la fin, ni deux de suite.
        while lignes.last().is_some_and(|l| l.trait_) {
            lignes.pop();
        }
        let mut avant = true;
        lignes.retain(|l| !std::mem::replace(&mut avant, l.trait_) || !l.trait_);
        if lignes.is_empty() {
            return None;
        }
        // Un peu plus serré quand le menu est long.
        let mut texte = Text::new();
        let pad = 4.0 * s;
        let mut haut = 0.0;
        for rang in [31.0, 27.0] {
            haut = pad;
            for l in &mut lignes {
                l.h = match (l.trait_, l.entier) {
                    (true, _) => 9.0 * s,
                    (_, true) => l.image.as_ref().map_or(0.0, |i| i.h as f32).max(rang * s),
                    _ => rang * s,
                };
                l.y = haut;
                haut += l.h;
            }
            haut += pad;
            if haut <= (ecran.bottom - ecran.top) as f32 - 16.0 * s {
                break;
            }
        }
        let marge = if lignes.iter().any(|l| l.coche || (l.image.is_some() && !l.entier) || glyphe(&l.texte).is_some()) { 42.0 } else { 14.0 } * s;
        let px = 14.0 * s;
        let large = lignes
            .iter()
            .map(|l| match &l.image {
                Some(i) if l.entier => i.w as f32 + 8.0 * s,
                _ => {
                    let t = if l.touches.is_empty() { 0.0 } else { 28.0 * s + texte.measure(&l.touches, 12.0 * s) };
                    marge + texte.measure(&l.texte, px) + t + if l.sous.is_some() { 44.0 } else { 20.0 } * s
                }
            })
            .fold(150.0 * s, f32::max)
            .min(520.0 * s);
        let (w, h) = (large.ceil() as i32, haut.ceil().min((ecran.bottom - ecran.top) as f32 - 8.0 * s) as i32);
        let (x, y) = placer(&place, w, h, &ecran, s);

        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        RegisterClassExW(&WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(proc_), hInstance: hinst, hCursor: LoadCursorW(HINSTANCE::default(), IDC_ARROW).unwrap_or_default(), lpszClassName: CLASSE, ..Default::default() });
        let hwnd = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE, CLASSE, w!(""), WS_POPUP | WS_THICKFRAME, x, y, w, h, HWND::default(), HMENU::default(), hinst, None).ok()?;
        let sombre = reglages::is_dark();
        enclos::apply_glass(hwnd, if sombre { Couleur::Noir } else { Couleur::Clair }, Effet::VerreDepoli, 0);
        // Le fin contour des menus de Windows.
        let bord: u32 = if sombre { 0x0046_4646 } else { 0x00D0_D0D0 };
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, &bord as *const _ as *const c_void, 4);
        // Sans verre (Windows 10), un fond plein.
        let genre = DWMSBT_TRANSIENTWINDOW;
        let verre = DwmSetWindowAttribute(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, &genre as *const _ as *const c_void, 4).is_ok();
        let _ = SetWindowPos(hwnd, HWND_TOPMOST, x, y, w, h, SWP_NOACTIVATE | SWP_FRAMECHANGED);
        let mut v = Volet { hwnd, lignes, survol: None, s, rect: RECT { left: x, top: y, right: x + w, bottom: y + h }, total: haut, defil: 0.0, marge, verre, canvas: Canvas::new(w, h), surface: Surface::new(w, h) };
        v.dessiner();
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        v.presenter();
        Some(v)
    }

    fn ligne_a(&self, y: f32) -> Option<usize> {
        let y = y + self.defil;
        self.lignes.iter().position(|l| y >= l.y && y < l.y + l.h).filter(|&i| !self.lignes[i].trait_)
    }

    unsafe fn marquer(&mut self, l: Option<usize>) {
        if self.survol != l {
            self.survol = l;
            self.dessiner();
        }
    }

    /// Passe à l'élément suivant (ou précédent), en sautant les traits et les grisés.
    unsafe fn avancer(&mut self, sens: isize) {
        let n = self.lignes.len() as isize;
        let mut i = self.survol.map(|i| i as isize).unwrap_or(if sens > 0 { -1 } else { n });
        for _ in 0..n {
            i = (i + sens).rem_euclid(n);
            if self.lignes[i as usize].choisissable() {
                self.marquer(Some(i as usize));
                self.montrer(i as usize);
                return;
            }
        }
    }

    unsafe fn montrer(&mut self, i: usize) {
        let (l, h, p) = (&self.lignes[i], self.canvas.h as f32, 4.0 * self.s);
        let d = self.defil.max(l.y + l.h + p - h).min(l.y - p);
        self.defiler(d);
    }

    unsafe fn defiler(&mut self, d: f32) {
        let d = d.clamp(0.0, (self.total - self.canvas.h as f32).max(0.0));
        if d != self.defil {
            self.defil = d;
            self.dessiner();
        }
    }

    unsafe fn dessiner(&mut self) {
        let s = self.s;
        let sombre = reglages::is_dark();
        let (fg, fond) = if sombre { ([255, 255, 255], [44, 44, 44]) } else { ([26, 26, 26], [249, 249, 249]) };
        let (w, h) = (self.canvas.w as f32, self.canvas.h as f32);
        self.canvas.px.fill(0);
        // Un voile, pour que le texte reste lisible sur un fond clair ou chargé.
        self.canvas.fill_round_rect(0.0, 0.0, w, h, 0.0, fond, if self.verre { 0.35 } else { 1.0 });
        let (mut texte, mut icones) = (Text::new(), Text::with_fonts(&["SegoeIcons.ttf", "segmdl2.ttf"]));
        let px = 14.0 * s;
        let asc = texte.ascent(px);
        let tout = |_: i32, _: i32| true;
        for (i, l) in self.lignes.iter().enumerate() {
            let y = l.y - self.defil;
            if y + l.h < 0.0 || y > h {
                continue;
            }
            if l.trait_ {
                self.canvas.fill_round_rect(0.0, (y + l.h / 2.0).floor(), w, s.floor().max(1.0), 0.0, fg, 0.10);
                continue;
            }
            if self.survol == Some(i) {
                self.canvas.fill_round_rect(4.0 * s, y + s, w - 8.0 * s, l.h - 2.0 * s, 4.0 * s, fg, if l.grise { 0.03 } else { 0.08 });
            }
            let op = if l.grise { 0.36 } else { 1.0 };
            let cy = y + l.h / 2.0;
            if let (true, Some(im)) = (l.entier, &l.image) {
                poser(&mut self.canvas, im, 4.0 * s, cy - im.h as f32 / 2.0, op);
                continue;
            }
            let mut signe = |c: &mut Canvas, ch: char, cx: f32, t: f32, op: f32| {
                let (g, a) = (ch.to_string(), icones.ascent(t));
                let gw = icones.measure(&g, t);
                icones.draw(c, cx - gw / 2.0, cy - a + t / 2.0, &g, t, fg, op, &tout);
            };
            let cx = 21.0 * s;
            if l.coche {
                signe(&mut self.canvas, '\u{E73E}', cx, 14.0 * s, op);
            } else if let Some(im) = &l.image {
                let t = (16.0 * s).round();
                self.canvas.draw_image(im, (cx - t / 2.0) as i32, (cy - t / 2.0) as i32, t as i32, op, &tout);
            } else if let Some(ch) = glyphe(&l.texte) {
                signe(&mut self.canvas, ch, cx, 15.0 * s, op * 0.92);
            }
            let mut fin = w - 16.0 * s;
            if l.sous.is_some() {
                signe(&mut self.canvas, '\u{E76C}', w - 18.0 * s, 10.0 * s, op * 0.8);
                fin -= 20.0 * s;
            }
            if !l.touches.is_empty() {
                let t = 12.0 * s;
                fin -= texte.measure(&l.touches, t);
                let a = texte.ascent(t);
                texte.draw(&mut self.canvas, fin, cy - a * 0.64, &l.touches, t, fg, op * 0.6, &tout);
                fin -= 8.0 * s;
            }
            let t = raccourcir(&mut texte, &l.texte, px, fin - self.marge);
            texte.draw(&mut self.canvas, self.marge, cy - asc * 0.64, &t, px, fg, op, &tout);
        }
        // Il en reste plus haut ou plus bas.
        for (la, ch, y) in [(self.defil > 0.5, '\u{E70E}', 7.0 * s), (self.defil + h < self.total - 0.5, '\u{E70D}', h - 7.0 * s)] {
            if la {
                self.canvas.fill_round_rect(0.0, y - 7.0 * s, w, 14.0 * s, 0.0, fond, 0.85);
                let t = 9.0 * s;
                let (g, a) = (ch.to_string(), icones.ascent(t));
                let gw = icones.measure(&g, t);
                icones.draw(&mut self.canvas, (w - gw) / 2.0, y - a + t / 2.0, &g, t, fg, 0.8, &tout);
            }
        }
        self.presenter();
    }

    unsafe fn presenter(&self) {
        let (w, h) = (self.canvas.w, self.canvas.h);
        if self.surface.bits.is_null() || self.hwnd.is_invalid() {
            return;
        }
        std::ptr::copy_nonoverlapping(self.canvas.px.as_ptr(), self.surface.bits, (w * h) as usize);
        let dc = GetDC(self.hwnd);
        let _ = BitBlt(dc, 0, 0, w, h, self.surface.dc, 0, 0, SRCCOPY);
        ReleaseDC(self.hwnd, dc);
    }
}

/// Coin haut-gauche du menu : là où on l'a demandé, de l'autre côté s'il dépasse de l'écran.
fn placer(place: &Place, w: i32, h: i32, e: &RECT, s: f32) -> (i32, i32) {
    let (x, y) = match place {
        Place::Point(p, a) => {
            let x = if a.contains(TPM_RIGHTALIGN) {
                p.x - w
            } else if a.contains(TPM_CENTERALIGN) {
                p.x - w / 2
            } else if p.x + w > e.right {
                p.x - w
            } else {
                p.x
            };
            let y = if a.contains(TPM_BOTTOMALIGN) {
                p.y - h
            } else if a.contains(TPM_VCENTERALIGN) {
                p.y - h / 2
            } else if p.y + h > e.bottom && p.y - h >= e.top {
                p.y - h
            } else {
                p.y
            };
            (x, y)
        }
        Place::Cote(r) => {
            let k = (4.0 * s) as i32;
            (if r.right - k + w > e.right { r.left + k - w } else { r.right - k }, r.top - k)
        }
    };
    (x.min(e.right - w).max(e.left), y.min(e.bottom - h).max(e.top))
}

fn raccourcir(t: &mut Text, s: &str, px: f32, max: f32) -> String {
    if t.measure(s, px) <= max {
        return s.to_string();
    }
    let mut c: Vec<char> = s.chars().collect();
    while c.len() > 1 {
        c.pop();
        let essai = format!("{}…", c.iter().collect::<String>().trim_end());
        if t.measure(&essai, px) <= max {
            return essai;
        }
    }
    "…".into()
}

/// Pose une image telle quelle.
fn poser(c: &mut Canvas, im: &Image, x: f32, y: f32, op: f32) {
    for j in 0..im.h {
        for i in 0..im.w {
            c.blend_premul(x as i32 + i, y as i32 + j, im.px[(j * im.w + i) as usize], op);
        }
    }
}

// ---------------------------------------------------------------------------
// Lecture du menu de Windows

/// « &Ouvrir	Ctrl+O » : texte, touches, lettre soulignée.
fn decouper(t: &str) -> (String, String, Option<char>) {
    let (t, touches) = t.split_once('\t').unwrap_or((t, ""));
    let (mut s, mut lettre, mut it) = (String::new(), None, t.chars());
    while let Some(c) = it.next() {
        if c != '&' {
            s.push(c);
        } else if let Some(c) = it.next() {
            if c != '&' {
                lettre = c.to_lowercase().next();
            }
            s.push(c);
        }
    }
    (s.trim().to_string(), touches.trim().to_string(), lettre)
}

unsafe fn lire(m: HMENU, proprio: HWND, s: f32) -> Vec<Ligne> {
    let mut out = Vec::new();
    for i in 0..GetMenuItemCount(m).max(0) as u32 {
        let mut b = [0u16; 512];
        let mut mii = MENUITEMINFOW {
            cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_FTYPE | MIIM_ID | MIIM_STATE | MIIM_STRING | MIIM_BITMAP | MIIM_SUBMENU | MIIM_DATA | MIIM_CHECKMARKS,
            dwTypeData: PWSTR(b.as_mut_ptr()),
            cch: b.len() as u32 - 1,
            ..Default::default()
        };
        if GetMenuItemInfoW(m, i, true, &mut mii).is_err() {
            continue;
        }
        let trait_ = mii.fType.contains(MFT_SEPARATOR);
        let (texte, touches, lettre) = decouper(&String::from_utf16_lossy(&b[..b.iter().position(|c| *c == 0).unwrap_or(0)]));
        let mut l = Ligne {
            id: mii.wID,
            texte,
            touches,
            lettre,
            coche: mii.fState.contains(MFS_CHECKED),
            grise: mii.fState.0 & MFS_GRAYED.0 != 0,
            trait_,
            sous: (!mii.hSubMenu.is_invalid()).then_some(mii.hSubMenu),
            image: None,
            entier: false,
            y: 0.0,
            h: 0.0,
        };
        if !trait_ {
            if mii.fType.contains(MFT_OWNERDRAW) {
                l.image = dessine_ailleurs(m, proprio, &mii, s);
                l.entier = l.image.is_some();
            } else {
                let bmp = if mii.hbmpItem.0.is_null() { mii.hbmpUnchecked } else { mii.hbmpItem };
                l.image = match bmp.0 as isize {
                    -1 => dessine_ailleurs(m, proprio, &mii, s), // HBMMENU_CALLBACK
                    0..=11 => None,                              // aucune, ou signes de Windows (réduire, fermer…)
                    _ => image(bmp),
                };
            }
            if let Some(im) = l.image.as_mut().filter(|_| !l.entier && reglages::is_dark()) {
                eclaircir(im);
            }
            if l.texte.is_empty() && !l.entier {
                continue;
            }
        }
        out.push(l);
    }
    out
}

unsafe fn image(bmp: HBITMAP) -> Option<Image> {
    let mut b = BITMAP::default();
    if GetObjectW(bmp, std::mem::size_of::<BITMAP>() as i32, Some(&mut b as *mut _ as *mut c_void)) == 0 {
        return None;
    }
    let (w, h) = (b.bmWidth, b.bmHeight.abs());
    if !(1..=256).contains(&w) || !(1..=256).contains(&h) {
        return None;
    }
    let dc = GetDC(HWND::default());
    let mut px = stash::bitmap_bits(dc, bmp, w, h);
    ReleaseDC(HWND::default(), dc);
    if px.iter().all(|p| p >> 24 == 0) {
        px.iter_mut().for_each(|p| *p |= 0xFF00_0000); // image sans transparence
    }
    Some(Image { w, h, px })
}

/// Une icône d'un seul ton foncé (« Partager ») serait invisible sur un menu sombre : on lui
/// donne la couleur du texte.
fn eclaircir(im: &mut Image) {
    let canaux = |p: u32| [(p >> 16 & 0xFF), (p >> 8 & 0xFF), (p & 0xFF)];
    let foncee = im.px.iter().filter(|p| **p >> 24 > 40).all(|&p| {
        let (a, c) = (p >> 24, canaux(p));
        let (min, max) = (c.iter().min().unwrap_or(&0) * 255 / a, c.iter().max().unwrap_or(&0) * 255 / a);
        max < 110 && max - min < 24
    });
    if foncee {
        im.px.iter_mut().for_each(|p| *p = (*p >> 24) * 0x0101_0101);
    }
}

/// Icône ou élément que son programme dessine lui-même. On le lui fait dessiner sur du noir
/// puis sur du blanc : la différence donne la transparence.
unsafe fn dessine_ailleurs(m: HMENU, proprio: HWND, mii: &MENUITEMINFOW, s: f32) -> Option<Image> {
    let mut mesure = MEASUREITEMSTRUCT { CtlType: ODT_MENU, itemID: mii.wID, itemData: mii.dwItemData, itemWidth: (16.0 * s) as u32, itemHeight: (16.0 * s) as u32, ..Default::default() };
    SendMessageW(proprio, WM_MEASUREITEM, WPARAM(0), LPARAM(&mut mesure as *mut _ as isize));
    let (w, h) = (mesure.itemWidth.clamp(1, 500) as i32, mesure.itemHeight.clamp(1, 200) as i32);
    let rendre = |fond: u32| {
        let t = Surface::new(w, h);
        if t.bits.is_null() {
            return None;
        }
        let px = std::slice::from_raw_parts_mut(t.bits, (w * h) as usize);
        px.fill(fond);
        let d = DRAWITEMSTRUCT { CtlType: ODT_MENU, itemID: mii.wID, itemAction: ODA_DRAWENTIRE, hwndItem: HWND(m.0), hDC: t.dc, rcItem: RECT { left: 0, top: 0, right: w, bottom: h }, itemData: mii.dwItemData, ..Default::default() };
        SendMessageW(proprio, WM_DRAWITEM, WPARAM(0), LPARAM(&d as *const _ as isize));
        let _ = GdiFlush();
        Some(px.to_vec())
    };
    let px = transparence(&rendre(0)?, &rendre(0x00FF_FFFF)?);
    px.iter().any(|p| p >> 24 != 0).then_some(Image { w, h, px })
}

/// Le même dessin sur du noir et sur du blanc, en une image transparente prémultipliée.
fn transparence(noir: &[u32], blanc: &[u32]) -> Vec<u32> {
    noir.iter()
        .zip(blanc)
        .map(|(n, b)| {
            let canal = |p: &u32, d: u32| (p >> d & 0xFF) as i32;
            let ecart = (canal(b, 8) - canal(n, 8)).clamp(0, 255) as u32;
            let a = 255 - ecart;
            let c = |d: u32| (canal(n, d) as u32).min(a) << d;
            a << 24 | c(16) | c(8) | c(0)
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Icônes

/// Le signe des commandes courantes, reconnues à leur texte (celles de Windows et les nôtres).
/// (Les demander à Windows par leur nom interne ferait planter certaines extensions.)
fn glyphe(texte: &str) -> Option<char> {
    let t = texte.to_lowercase().replace('’', "'");
    let t = t.trim_end_matches(['…', '.', ' ']);
    // Texte entier, puis débuts de texte.
    let exact = match t {
        "ouvrir" | "open" => '\u{E8E5}',
        "couper" | "cut" => '\u{E8C6}',
        "copier" | "copy" => '\u{E8C8}',
        "coller" | "paste" => '\u{E77F}',
        "supprimer" | "delete" => '\u{E74D}',
        "renommer" | "rename" => '\u{E8AC}',
        "propriétés" | "properties" => '\u{E946}',
        "partager" | "share" => '\u{E72D}',
        "couleur" | "color" => '\u{E790}',
        "verrouiller" | "lock" => '\u{E72E}',
        "actualiser" | "refresh" => '\u{E72C}',
        "fermer" | "fermer la fenêtre" | "close" | "close window" => '\u{E8BB}',
        "horloge" | "clock" => '\u{E823}',
        "calendrier" | "calendar" => '\u{E787}',
        "mémo" | "memo" => '\u{E70B}',
        "performances" | "performance" => '\u{E9D9}',
        _ => '\0',
    };
    if exact != '\0' {
        return Some(exact);
    }
    const DEBUTS: [(&[&str], char); 27] = [
        (&["ouvrir l'emplacement", "open file location", "afficher dans l'explorateur", "show in file explorer", "ouvrir dans l'explorateur", "open in file explorer", "ouvrir le dossier", "open the stash", "open folder"], '\u{E838}'),
        (&["ouvrir avec", "open with"], '\u{E7AC}'),
        (&["ouvrir dans le terminal", "open in terminal"], '\u{E756}'),
        (&["copier en tant que chemin", "copy as path"], '\u{E8C8}'),
        (&["créer un raccourci", "create shortcut"], '\u{E71B}'),
        (&["envoyer vers", "send to"], '\u{E724}'),
        (&["restaurer les versions", "restore previous"], '\u{E81C}'),
        (&["épingler", "pin ", "garder dans", "keep in"], '\u{E718}'),
        (&["détacher", "désépingler", "unpin", "retirer d", "remove from"], '\u{E77A}'),
        (&["ajouter aux favoris", "add to favorites"], '\u{E734}'),
        (&["résoudre les problèmes", "troubleshoot"], '\u{E90F}'),
        (&["remettre sur le bureau", "put back on", "tout remettre", "put everything back"], '\u{E7F4}'),
        (&["réglages", "settings", "options", "pen options", "island settings", "pen settings", "dock settings", "widget settings"], '\u{E713}'),
        (&["nouvel enclos dossier", "new folder pen"], '\u{E8F4}'),
        (&["nouvel", "nouveau", "nouvelle", "new ", "ajouter", "add "], '\u{E710}'),
        (&["gestionnaire des tâches", "task manager"], '\u{E9D9}'),
        (&["quitter", "quit"], '\u{E7E8}'),
        (&["vider", "empty"], '\u{E74D}'),
        (&["restaurer", "restore"], '\u{E777}'),
        (&["supprimer", "delete"], '\u{E74D}'),
        (&["cacher", "masquer", "hide", "se cacher"], '\u{ED1A}'),
        (&["montrer", "afficher", "show"], '\u{E890}'),
        (&["changer de dossier", "change folder"], '\u{E8DE}'),
        (&["règle de tri", "sorting rule", "trier", "ranger le bureau", "tidy"], '\u{E8CB}'),
        (&["barre de titre", "title bar"], '\u{E7C4}'),
        (&["verrouiller", "lock "], '\u{E72E}'),
        (&["mettre à jour", "update to"], '\u{E895}'),
    ];
    DEBUTS.iter().find(|(d, _)| d.iter().any(|d| t.starts_with(d))).map(|(_, g)| *g)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texte_de_menu() {
        assert_eq!(decouper("&Ouvrir\tCtrl+O"), ("Ouvrir".into(), "Ctrl+O".into(), Some('o')));
        assert_eq!(decouper("Son && lumière"), ("Son & lumière".into(), "".into(), None));
        assert_eq!(glyphe("Ouvrir l’emplacement du fichier"), Some('\u{E838}'));
        assert_eq!(glyphe("Copier"), Some('\u{E8C8}'));
        assert_eq!(glyphe("Réglages des enclos…"), Some('\u{E713}'));
        assert_eq!(glyphe("7-Zip"), None);
    }

    #[test]
    fn places() {
        let e = RECT { left: 0, top: 0, right: 1000, bottom: 800 };
        let p = |x, y, a| placer(&Place::Point(POINT { x, y }, a), 200, 300, &e, 1.0);
        assert_eq!(p(100, 100, TPM_LEFTALIGN), (100, 100));
        assert_eq!(p(950, 700, TPM_LEFTALIGN), (750, 400)); // de l'autre côté de la souris
        assert_eq!(p(100, 400, TPM_BOTTOMALIGN), (100, 100));
        assert_eq!(p(500, 400, TPM_CENTERALIGN | TPM_BOTTOMALIGN), (400, 100));
        let c = |l, r| placer(&Place::Cote(RECT { left: l, right: r, top: 50, bottom: 80 }), 200, 300, &e, 1.0);
        assert_eq!(c(100, 300), (296, 46));
        assert_eq!(c(700, 900), (504, 46)); // plus de place à droite
    }

    #[test]
    fn image_transparente() {
        // Rien, rouge plein, gris à moitié.
        let r = transparence(&[0, 0x00FF_0000, 0x0040_4040], &[0x00FF_FFFF, 0x00FF_0000, 0x00BF_BFBF]);
        assert_eq!(r, [0, 0xFFFF_0000, 0x8040_4040]);
    }

    #[test]
    fn icones_foncees() {
        let mut noire = Image { w: 3, h: 1, px: vec![0, 0xFF20_2020, 0x8010_1010] };
        eclaircir(&mut noire);
        assert_eq!(noire.px, [0, 0xFFFF_FFFF, 0x8080_8080]);
        let couleurs = vec![0xFF20_2020, 0xFF00_78D4];
        let mut bleue = Image { w: 2, h: 1, px: couleurs.clone() };
        eclaircir(&mut bleue);
        assert_eq!(bleue.px, couleurs);
    }

    /// Un vrai menu sur le bureau (4 s) : icônes, coche, sous-menu, clavier, souris, fermeture.
    /// FERRISDESK_RENDU=dossier garde deux captures. `cargo test --release menu_verre_reel -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn menu_verre_reel() {
        unsafe {
            let hinst: HINSTANCE = GetModuleHandleW(None).unwrap().into();
            RegisterClassExW(&WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(proc_), hInstance: hinst, lpszClassName: w!("EssaiMenu"), ..Default::default() });
            let avant = GetForegroundWindow();
            let h = CreateWindowExW(WS_EX_TOOLWINDOW, w!("EssaiMenu"), w!(""), WS_POPUP, 0, 0, 0, 0, HWND::default(), HMENU::default(), hinst, None).unwrap();
            let (m, sous) = (CreatePopupMenu().unwrap(), CreatePopupMenu().unwrap());
            for (id, t) in [(20, w!("Noir")), (21, w!("Bleu"))] {
                let _ = AppendMenuW(sous, MF_STRING, id, t);
            }
            let _ = AppendMenuW(m, MF_STRING, 1, w!("&Renommer"));
            let _ = AppendMenuW(m, MF_STRING | MF_GRAYED, 2, w!("Coller\tCtrl+V"));
            let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(m, MF_POPUP, sous.0 as usize, w!("Couleur"));
            let _ = AppendMenuW(m, MF_STRING | MF_CHECKED, 4, w!("Verrouiller les enclos"));
            let _ = AppendMenuW(m, MF_STRING, 5, w!("Quitter"));
            let p = POINT { x: 420, y: 320 };
            // Envoie ces messages l'un après l'autre pendant que le menu attend.
            let jouer = |gestes: Vec<(u64, u32, usize, isize)>| {
                crate::dock::activate(h);
                let brut = h.0 as isize;
                let t = std::thread::spawn(move || {
                    let mut vus = Vec::new();
                    for (ms, msg, wp, lp) in gestes {
                        std::thread::sleep(Duration::from_millis(ms));
                        vus.push(ouvert());
                        // La souris va à la fenêtre du menu, le clavier à celle qui l'a ouvert.
                        let f = if (WM_MOUSEFIRST..=WM_MOUSELAST).contains(&msg) { FindWindowW(CLASSE, None).unwrap_or_default() } else { HWND(brut as *mut _) };
                        let _ = PostMessageW(f, msg, WPARAM(wp), LPARAM(lp));
                    }
                    vus
                });
                let r = suivre(m, TPM_LEFTALIGN, p, h);
                assert!(t.join().unwrap().iter().all(|v| *v), "le menu s'est fermé trop tôt");
                assert!(!ouvert() && FindWindowW(CLASSE, None).is_err());
                r
            };
            let k = |v: VIRTUAL_KEY| (60, WM_KEYDOWN, v.0 as usize, 0);
            // Clavier : saute le grisé et le trait, entre dans le sous-menu, en ressort, choisit.
            assert_eq!(jouer(vec![(200, WM_KEYDOWN, VK_DOWN.0 as usize, 0), k(VK_RETURN)]), 1);
            assert_eq!(jouer(vec![k(VK_DOWN), k(VK_DOWN), k(VK_RIGHT), k(VK_DOWN), k(VK_RETURN)]), 21);
            assert_eq!(jouer(vec![k(VK_DOWN), k(VK_DOWN), k(VK_RIGHT), k(VK_ESCAPE), k(VK_DOWN), k(VK_RETURN)]), 4);
            assert_eq!(jouer(vec![(60, WM_CHAR, 'r' as usize, 0)]), 1);
            assert_eq!(jouer(vec![k(VK_ESCAPE)]), 0);
            // Souris : relâcher le bouton d'ouverture ne choisit rien, un élément grisé non plus.
            let s = GetDpiForMonitor_(p);
            let ici = |y: f32| ((y * s) as isize) << 16 | (60.0 * s) as isize;
            let clic = |y: f32| [(60, WM_LBUTTONDOWN, 1, ici(y)), (40, WM_LBUTTONUP, 0, ici(y))];
            let mut g = vec![(100, WM_RBUTTONUP, 0, ici(20.0))];
            g.extend(clic(50.0));
            g.extend(clic(20.0));
            assert_eq!(jouer(g), 1);
            assert_eq!(jouer(vec![(100, WM_LBUTTONDOWN, 1, -5isize & 0xFFFF)]), 0, "clic à côté");
            // Capture, avec le sous-menu ouvert au survol.
            let photo = std::thread::spawn(|| {
                std::thread::sleep(Duration::from_millis(900));
                if let Ok(d) = std::env::var("FERRISDESK_RENDU") {
                    let _ = std::os::windows::process::CommandExt::creation_flags(&mut std::process::Command::new("python"), 0x0800_0000).args(["-c", "import sys;from PIL import ImageGrab;ImageGrab.grab((380,280,1000,640)).save(sys.argv[1])", &format!("{d}/menu.png")]).status();
                }
            });
            assert_eq!(jouer(vec![(100, WM_MOUSEMOVE, 0, ici(88.0)), (2200, WM_CANCELMODE, 0, 0)]), 0);
            let _ = photo.join();
            let _ = DestroyMenu(m);
            let _ = DestroyWindow(h);
            crate::dock::activate(avant);
        }
    }

    #[allow(non_snake_case)]
    unsafe fn GetDpiForMonitor_(p: POINT) -> f32 {
        let (mut x, mut y) = (96, 96);
        let _ = GetDpiForMonitor(MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST), MDT_EFFECTIVE_DPI, &mut x, &mut y);
        x as f32 / 96.0
    }
}
