//! Le verre du dock et de l'îlot : une vitre posée juste derrière leur fenêtre, à leur forme.
//!
//! Le dock et l'îlot sont des fenêtres transparentes dessinées à la main, que Windows ne sait pas
//! flouter. Le verre des enclos, lui, ne connaît que les rectangles. On passe donc par le moteur
//! d'images de Windows (Windows.UI.Composition) : il floute ce qu'il y a derrière une fenêtre, et
//! découpe le résultat en rectangles arrondis de n'importe quelle taille.

use std::cell::RefCell;
use std::ffi::c_void;

use windows::core::{w, Interface, Result};
use windows::Foundation::Numerics::{Vector2, Vector3};
use windows::System::DispatcherQueueController;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_HOSTBACKDROPBRUSH};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::System::WinRT::{CreateDispatcherQueueController, DispatcherQueueOptions, DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{CompositionBrush, CompositionRoundedRectangleGeometry, Compositor, ContainerVisual, SpriteVisual};

use crate::config::Effet;

/// Un rectangle arrondi, dans la fenêtre : x, y, largeur, hauteur, rayon.
pub type Forme = (f32, f32, f32, f32, f32);

struct Vitre {
    /// Toute la fenêtre, coins arrondis comme Windows (enclos, widgets) : la forme suit sa taille.
    entiere: bool,
    /// La fenêtre qu'elle suit (dock ou îlot), et la sienne.
    devant: HWND,
    hwnd: HWND,
    _cible: DesktopWindowTarget,
    racine: ContainerVisual,
    pieces: Vec<(SpriteVisual, CompositionRoundedRectangleGeometry)>,
    pinceau: CompositionBrush,
    effet: Effet,
    formes: Vec<Forme>,
    opacite: f32,
}

thread_local! {
    /// Le moteur (`None` à l'intérieur : cette version de Windows ne l'a pas).
    static MOTEUR: RefCell<Option<Option<(DispatcherQueueController, Compositor)>>> = const { RefCell::new(None) };
    static VITRES: RefCell<Vec<Vitre>> = const { RefCell::new(Vec::new()) };
}

fn moteur() -> Option<Compositor> {
    MOTEUR.try_with(|m| {
        let mut m = m.try_borrow_mut().ok()?;
        m.get_or_insert_with(|| unsafe {
            let o = DispatcherQueueOptions { dwSize: std::mem::size_of::<DispatcherQueueOptions>() as u32, threadType: DQTYPE_THREAD_CURRENT, apartmentType: DQTAT_COM_NONE };
            let file = CreateDispatcherQueueController(o);
            match file.and_then(|f| Ok((f, Compositor::new()?))) {
                Ok(x) => Some(x),
                Err(e) => {
                    crate::journal::log(&format!("Verre : pas de moteur d'images ({e})"));
                    None
                }
            }
        })
        .as_ref()
        .map(|x| x.1.clone())
    })
    .ok()
    .flatten()
}

/// Ferrisdesk s'arrête : tout est rendu à Windows pendant que c'est encore possible (à la toute
/// fin du programme, ça bloque ou ça plante). Plus aucun verre après ça.
pub fn fin() {
    let v = VITRES.try_with(|v| v.try_borrow_mut().map(|mut v| std::mem::take(&mut *v)).unwrap_or_default());
    v.unwrap_or_default().into_iter().for_each(detruire);
    let m = MOTEUR.try_with(|m| m.try_borrow_mut().ok().and_then(|mut m| m.replace(None))).ok().flatten().flatten();
    if let Some((file, moteur)) = m {
        let _ = moteur.Close();
        // Sa file ne se ferme qu'avec une boucle de messages, qui est finie.
        std::mem::forget(file);
    }
}

/// Cet effet a-t-il besoin d'une vitre ? (Les autres se dessinent avec le reste.)
pub fn floute(e: Effet) -> bool {
    matches!(e, Effet::VerreDepoli | Effet::Flou)
}

impl Vitre {
    fn new(devant: HWND, effet: Effet, entiere: bool) -> Result<Self> {
        let c = moteur().ok_or_else(windows::core::Error::empty)?;
        unsafe {
            let hwnd = Self::fenetre()?;
            let oui: BOOL = TRUE;
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_HOSTBACKDROPBRUSH, &oui as *const _ as *const c_void, 4);
            let monter = || -> Result<_> {
                let cible = c.cast::<ICompositorDesktopInterop>()?.CreateDesktopWindowTarget(hwnd, false)?;
                let racine = c.CreateContainerVisual()?;
                cible.SetRoot(&racine)?;
                // Mica : le fond d'écran seul, très flouté. Sinon : tout ce qu'il y a derrière.
                let pinceau = match effet {
                    Effet::Flou => c.TryCreateBlurredWallpaperBackdropBrush().or_else(|_| c.CreateHostBackdropBrush())?,
                    _ => c.CreateHostBackdropBrush()?,
                };
                Ok((cible, racine, pinceau.cast()?))
            };
            match monter() {
                Ok((cible, racine, pinceau)) => Ok(Self { entiere, devant, hwnd, _cible: cible, racine, pieces: Vec::new(), pinceau, effet, formes: Vec::new(), opacite: 1.0 }),
                Err(e) => {
                    let _ = DestroyWindow(hwnd);
                    Err(e)
                }
            }
        }
    }

    /// La fenêtre à part : invisible à la souris, sans image à elle.
    fn fenetre() -> Result<HWND> {
        unsafe {
            let hinst: HINSTANCE = GetModuleHandleW(None)?.into();
            let class = WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(proc_), hInstance: hinst, lpszClassName: w!("FerrisdeskVerre"), ..Default::default() };
            RegisterClassExW(&class);
            // Sans LAYERED, TRANSPARENT ne laisse pas passer les clics vers les autres applis.
            let ex = WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST;
            let hwnd = CreateWindowExW(ex, w!("FerrisdeskVerre"), w!(""), WS_POPUP, 0, 0, 1, 1, HWND::default(), HMENU::default(), hinst, None)?;
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
            Ok(hwnd)
        }
    }

    fn decouper(&mut self, formes: &[Forme]) -> Result<()> {
        if self.formes == formes {
            return Ok(());
        }
        let c = moteur().ok_or_else(windows::core::Error::empty)?;
        while self.pieces.len() < formes.len() {
            let v = c.CreateSpriteVisual()?;
            v.SetBrush(&self.pinceau)?;
            let g = c.CreateRoundedRectangleGeometry()?;
            v.SetClip(&c.CreateGeometricClipWithGeometry(&g)?)?;
            self.racine.Children()?.InsertAtTop(&v)?;
            self.pieces.push((v, g));
        }
        for (i, (v, g)) in self.pieces.iter().enumerate() {
            let Some(&(x, y, w, h, r)) = formes.get(i).filter(|f| f.2 > 0.0 && f.3 > 0.0) else {
                v.SetIsVisible(false)?;
                continue;
            };
            v.SetIsVisible(true)?;
            v.SetOffset(Vector3 { X: x, Y: y, Z: 0.0 })?;
            v.SetSize(Vector2 { X: w, Y: h })?;
            g.SetSize(Vector2 { X: w, Y: h })?;
            g.SetCornerRadius(Vector2 { X: r, Y: r })?;
        }
        self.formes = formes.to_vec();
        Ok(())
    }

    /// Même place, même visibilité que sa fenêtre, juste derrière elle.
    fn suivre(&mut self) {
        unsafe {
            let mut r = RECT::default();
            let _ = GetWindowRect(self.devant, &mut r);
            if self.entiere {
                let coin = 8.0 * GetDpiForWindow(self.devant).max(96) as f32 / 96.0;
                let _ = self.decouper(&[(0.0, 0.0, (r.right - r.left) as f32, (r.bottom - r.top) as f32, coin)]);
            }
            let vu = if IsWindowVisible(self.devant).as_bool() { SWP_SHOWWINDOW } else { SWP_HIDEWINDOW };
            let _ = SetWindowPos(self.hwnd, self.devant, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOACTIVATE | SWP_NOSENDCHANGING | vu);
        }
    }
}

extern "system" fn proc_(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

/// Pose le verre derrière `devant`, aux formes données. Un effet sans flou l'enlève.
/// Faux si Windows ne sait pas le faire : le fond doit alors rester assez opaque.
pub fn poser(devant: HWND, effet: Effet, opacite: f32, formes: &[Forme]) -> bool {
    placer(devant, effet, opacite, Some(formes))
}

/// Pareil derrière toute une fenêtre ordinaire (enclos, widget, vue des applis).
pub fn poser_entier(hwnd: HWND, effet: Effet, opacite: f32) -> bool {
    placer(hwnd, effet, opacite, None)
}

fn placer(devant: HWND, effet: Effet, opacite: f32, formes: Option<&[Forme]>) -> bool {
    if devant.is_invalid() {
        return false; // dessins hors écran
    }
    if !floute(effet) || opacite <= 0.0 {
        retirer(devant);
        return true;
    }
    if VITRES.with(|v| v.try_borrow().map_or(true, |v| !v.iter().any(|x| x.devant == devant && x.effet == effet))) {
        retirer(devant);
        let Ok(x) = Vitre::new(devant, effet, formes.is_none()) else { return false };
        VITRES.with(|v| v.borrow_mut().push(x));
    }
    VITRES.with(|v| {
        let Ok(mut v) = v.try_borrow_mut() else { return true };
        let Some(x) = v.iter_mut().find(|x| x.devant == devant) else { return false };
        if x.opacite != opacite {
            x.opacite = opacite;
            let _ = x.racine.SetOpacity(opacite);
        }
        let ok = formes.map_or(true, |f| x.decouper(f).is_ok());
        x.suivre();
        ok
    })
}

fn detruire(v: Vitre) {
    let h = v.hwnd;
    drop(v);
    unsafe {
        let _ = DestroyWindow(h);
    }
}

/// `devant` a bougé, s'est caché ou est repassé devant les autres (WM_WINDOWPOSCHANGED).
pub fn suivre(devant: HWND) {
    let _ = VITRES.try_with(|v| {
        if let Ok(mut v) = v.try_borrow_mut() {
            v.iter_mut().filter(|x| x.devant == devant).for_each(Vitre::suivre);
        }
    });
}

/// Enlève le verre de `devant` (et celui des fenêtres qui n'existent plus).
pub fn retirer(devant: HWND) {
    let partis = VITRES.try_with(|v| {
        let Ok(mut v) = v.try_borrow_mut() else { return Vec::new() };
        let (partis, restent) = std::mem::take(&mut *v).into_iter().partition(|x| x.devant == devant || unsafe { !IsWindow(x.devant).as_bool() });
        *v = restent;
        partis
    });
    partis.unwrap_or_default().into_iter().for_each(detruire);
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Gdi::*;

    unsafe fn pomper(ms: u128) {
        let t = std::time::Instant::now();
        while t.elapsed().as_millis() < ms {
            let mut m = MSG::default();
            while PeekMessageW(&mut m, HWND::default(), 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&m);
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    extern "system" fn dessous(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        unsafe { DefWindowProcW(h, m, wp, lp) }
    }

    /// Un clic traverse le verre et tombe sur l'appli de derrière. Vu depuis un autre programme :
    /// dans le nôtre, Windows interroge nos fenêtres et la réponse n'est pas la même.
    /// Montré une seconde : `cargo test clic_traverse_reel -- --ignored`
    #[test]
    #[ignore]
    fn clic_traverse_reel() {
        const POINTS: [(i32, i32); 3] = [(1510, 710), (1650, 720), (1650, 880)];
        unsafe {
            let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            if std::env::var("FERRISDESK_CLIC").is_ok() {
                for (x, y) in POINTS {
                    let mut b = [0u16; 64];
                    let n = GetClassNameW(WindowFromPoint(POINT { x, y }), &mut b) as usize;
                    println!("vu={}", String::from_utf16_lossy(&b[..n]));
                }
                return;
            }
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
            let ex = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST;
            let c = WNDCLASSW { lpfnWndProc: Some(dessous), lpszClassName: w!("EssaiDessous"), ..Default::default() };
            RegisterClassW(&c);
            let fond = CreateWindowExW(ex, w!("EssaiDessous"), w!(""), WS_POPUP | WS_VISIBLE, 1500, 700, 300, 200, HWND::default(), HMENU::default(), None, None).unwrap();
            for effet in [Effet::Flou, Effet::VerreDepoli] {
                let devant = CreateWindowExW(ex | WS_EX_LAYERED | WS_EX_TRANSPARENT, w!("STATIC"), w!(""), WS_POPUP | WS_VISIBLE, 1500, 700, 300, 200, HWND::default(), HMENU::default(), None, None).unwrap();
                assert!(poser(devant, effet, 0.75, &[(100.0, 0.0, 100.0, 40.0, 20.0)]));
                pomper(200);
                let mut fils = std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", "--ignored", "--nocapture", "verre::tests::clic_traverse_reel"])
                    .env("FERRISDESK_CLIC", "1")
                    .stdout(std::process::Stdio::piped())
                    .spawn()
                    .unwrap();
                while fils.try_wait().unwrap().is_none() {
                    pomper(20);
                }
                let s = String::from_utf8_lossy(&fils.wait_with_output().unwrap().stdout).into_owned();
                assert_eq!(s.matches("vu=EssaiDessous").count(), POINTS.len(), "{effet:?} : {s}");
                retirer(devant);
                let _ = DestroyWindow(devant);
            }
            let _ = DestroyWindow(fond);
        }
    }

    /// Quitter avec du verre encore posé ne plante pas (code 7 attendu) :
    /// `cargo test sortie_avec_verre -- --ignored`
    #[test]
    #[ignore]
    fn sortie_avec_verre() {
        if std::env::var("FERRISDESK_SORTIE").is_err() {
            let s = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "--ignored", "--nocapture", "--test-threads=1", "verre::tests::sortie_avec_verre"])
                .env("FERRISDESK_SORTIE", "1")
                .output()
                .unwrap();
            assert_eq!(s.status.code(), Some(7), "{}", String::from_utf8_lossy(&s.stderr));
            return;
        }
        extern "system" fn enclos(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
            match m {
                WM_WINDOWPOSCHANGED => suivre(h),
                WM_DESTROY => retirer(h),
                _ => {}
            }
            unsafe { DefWindowProcW(h, m, wp, lp) }
        }
        unsafe {
            let _ = windows::Win32::System::Ole::OleInitialize(None);
            let c = WNDCLASSW { lpfnWndProc: Some(enclos), lpszClassName: w!("EssaiSortie"), ..Default::default() };
            RegisterClassW(&c);
            let h = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, w!("EssaiSortie"), w!(""), WS_POPUP | WS_VISIBLE, 1500, 700, 200, 100, HWND::default(), HMENU::default(), None, None).unwrap();
            assert!(poser_entier(h, Effet::Flou, 0.5));
            // Les vues des bureaux aussi, avec leur minuterie en attente.
            assert!(std::env::var("LOCALAPPDATA").unwrap().contains("ferrisdesk-essai"));
            crate::config::update(|c| c.bureaux_apercus = true);
            crate::bureaux_vue::config_changed();
            assert!(!crate::bureaux_vue::hwnds().is_empty());
            pomper(200);
            std::thread::sleep(std::time::Duration::from_millis(1500));
            crate::bureaux_vue::arreter();
            fin();
            crate::gardien::quitter(7);
        }
    }

    /// Le vrai verre, devant nos propres rayures, montré deux secondes sur l'écran :
    /// `FERRISDESK_RENDU=dossier cargo test verre_reel -- --ignored`
    #[test]
    #[ignore]
    fn verre_reel() {
        unsafe {
            let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
            let (x0, y0, w, h) = (1500, 200, 640, 420);
            let ex = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST;
            let fen = |x, y, w, h| CreateWindowExW(ex, w!("STATIC"), w!(""), WS_POPUP | WS_VISIBLE, x, y, w, h, HWND::default(), HMENU::default(), None, None).unwrap();
            let fond = fen(x0, y0, w, h);
            pomper(50);
            let dc = GetDC(fond);
            for i in 0..w / 20 {
                let c = [0x2040E0, 0x30C060, 0xE0A030, 0xF0F0F0][(i % 4) as usize];
                FillRect(dc, &RECT { left: i * 20, top: 0, right: i * 20 + 20, bottom: h }, CreateSolidBrush(COLORREF(c)));
            }
            ReleaseDC(fond, dc);
            // (Les fenêtres « de devant » sont vides et transparentes : on ne voit que leur verre.)
            let devant = |x, y| CreateWindowExW(ex | WS_EX_LAYERED, w!("STATIC"), w!(""), WS_POPUP | WS_VISIBLE, x0 + x, y0 + y, 290, 170, HWND::default(), HMENU::default(), None, None).unwrap();
            let f = [devant(20, 20), devant(330, 20), devant(20, 220), devant(330, 220)];
            assert!(poser(f[0], Effet::VerreDepoli, 1.0, &[(0.0, 0.0, 290.0, 80.0, 40.0), (40.0, 90.0, 200.0, 80.0, 20.0)]));
            assert!(poser(f[1], Effet::Flou, 1.0, &[(0.0, 0.0, 290.0, 170.0, 30.0)]));
            assert!(poser(f[2], Effet::VerreDepoli, 0.5, &[(0.0, -30.0, 290.0, 200.0, 30.0)]));
            assert!(poser(f[3], Effet::VerreDepoli, 1.0, &[(0.0, 0.0, 290.0, 170.0, 30.0)]));
            // Derrière une fenêtre ordinaire : verre à moitié effacé, et un carré net dessus.
            let g = CreateWindowExW(ex, w!("STATIC"), w!(""), WS_POPUP | WS_THICKFRAME, x0 + 330, y0 + 220, 200, 170, HWND::default(), HMENU::default(), None, None).unwrap();
            crate::enclos::apply_glass(g, crate::config::Couleur::Noir, Effet::VerreDepoli, 50);
            let _ = SetWindowPos(g, HWND_TOPMOST, x0 + 330, y0 + 220, 290, 170, SWP_SHOWWINDOW | SWP_NOACTIVATE);
            suivre(g);
            pomper(50);
            let (s2, dc) = (crate::Surface::new(290, 170), GetDC(g));
            for i in 0..290 * 170 {
                let (x, y) = (i % 290, i / 290);
                *s2.bits.add(i as usize) = if (100..150).contains(&x) && (50..100).contains(&y) { 0xFFFF_FFFF } else { 0x3000_0000 };
            }
            let _ = BitBlt(dc, 0, 0, 290, 170, s2.dc, 0, 0, SRCCOPY);
            ReleaseDC(g, dc);
            // La dernière est cachée : son verre aussi.
            let _ = ShowWindow(f[3], SW_HIDE);
            suivre(f[3]);
            pomper(1500);
            let ecran = GetDC(HWND::default());
            let s = crate::Surface::new(w, h);
            BitBlt(s.dc, 0, 0, w, h, ecran, x0, y0, SRCCOPY).unwrap();
            let mut c = crate::render::Canvas::new(w, h);
            std::ptr::copy_nonoverlapping(s.bits, c.px.as_mut_ptr(), (w * h) as usize);
            c.px.iter_mut().for_each(|p| *p |= 0xFF00_0000);
            crate::render::enregistrer_calque(&c, "verre_reel");
            ReleaseDC(HWND::default(), ecran);
            f.iter().chain([&g]).for_each(|h| retirer(*h));
            assert!(VITRES.with(|v| v.borrow().is_empty()));
            for h in f.iter().chain([&g, &fond]) {
                let _ = DestroyWindow(*h);
            }
        }
    }
}
