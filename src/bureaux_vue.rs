//! Les bureaux virtuels en direct sur le bureau : jusqu'à quatre petits écrans, sur un côté,
//! légèrement tournés. Un clic y va.
//!
//! Les fenêtres sont montrées par Windows lui-même (les miniatures de la barre des tâches), dans
//! une scène DirectComposition qui sait les mettre en perspective. La fonction qui fait le lien
//! n'est pas documentée : si elle manque, on dessine les fenêtres en schéma.

use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::sync::Arc;

use windows::core::{w, Interface, Result, HRESULT, PCSTR};
use windows::Foundation::Numerics::{Matrix3x2, Matrix4x4};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_WARP;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectComposition::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::bureaux::{self, Bureau, Fenetre};
use crate::config::{self, BureauxCote};
use crate::render::{Canvas, Image, Text};
use crate::{devant, ecrans, reglages};

const MAX: usize = 4;
/// Relit les fenêtres, et anime le redressement au survol.
const RELIRE: usize = 1;
const ANIMER: usize = 2;

type Partage = unsafe extern "system" fn(HWND, HWND, u32, *const DWM_THUMBNAIL_PROPERTIES, *mut c_void, *mut *mut c_void, *mut isize) -> HRESULT;

struct Scene {
    ctx: ID3D11DeviceContext,
    dev: IDCompositionDesktopDevice,
    partage: Option<Partage>,
}

impl Scene {
    fn new() -> Result<Self> {
        unsafe {
            let (mut d, mut ctx) = (None, None);
            for t in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
                if D3D11CreateDevice(None, t, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut d), None, Some(&mut ctx)).is_ok() {
                    break;
                }
            }
            let (Some(d), Some(ctx)) = (d, ctx) else { return Err(windows::core::Error::empty()) };
            let dev: IDCompositionDesktopDevice = DCompositionCreateDevice3(&d.cast::<IDXGIDevice>()?)?;
            // DwmpCreateSharedThumbnailVisual : sans nom, seulement un numéro.
            let f = LoadLibraryW(w!("dwmapi.dll")).ok().and_then(|m| GetProcAddress(m, PCSTR(147 as *const u8)));
            Ok(Self { ctx, dev, partage: f.map(|f| std::mem::transmute::<_, Partage>(f)) })
        }
    }

    /// Une image dans la scène.
    fn image(&self, c: &Canvas) -> Result<IDCompositionSurface> {
        unsafe {
            let s = self.dev.CreateSurface(c.w as u32, c.h as u32, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_ALPHA_MODE_PREMULTIPLIED)?;
            let mut o = POINT::default();
            let t: ID3D11Texture2D = s.BeginDraw(None, &mut o)?;
            let b = D3D11_BOX { left: o.x as u32, top: o.y as u32, front: 0, right: (o.x + c.w) as u32, bottom: (o.y + c.h) as u32, back: 1 };
            self.ctx.UpdateSubresource(&t, 0, Some(&b), c.px.as_ptr() as *const c_void, c.w as u32 * 4, 0);
            s.EndDraw()?;
            Ok(s)
        }
    }
}

/// `neuve` : la carte graphique a redémarré, l'ancienne scène ne vaut plus rien.
fn scene(neuve: bool) -> Result<Rc<Scene>> {
    SCENE.with(|s| {
        let mut s = s.borrow_mut();
        if let Some(x) = s.upgrade().filter(|_| !neuve) {
            return Ok(x);
        }
        let x = Rc::new(Scene::new()?);
        *s = Rc::downgrade(&x);
        Ok(x)
    })
}

/// Où poser une vue, et ce qu'elle montre.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Poste {
    place: RECT,
    ecran: (f32, f32, f32, f32),
    s: f32,
    n: usize,
    moniteur: RECT,
}

struct Vue {
    hwnd: HWND,
    /// Le rang du bureau qu'elle montre, et l'écran dont elle montre les fenêtres.
    n: usize,
    moniteur: RECT,
    place: RECT,
    bureau: Option<Bureau>,
    actuel: bool,
    fen: Vec<Fenetre>,
    vignettes: Vec<isize>,
    _cible: IDCompositionTarget,
    racine: IDCompositionVisual2,
    tourne: IDCompositionMatrixTransform3D,
    /// L'écran (contour compris) dans la fenêtre.
    ecran: (f32, f32, f32, f32),
    s: f32,
    survol: bool,
    /// 1 : tournée ; 0 : de face.
    angle_t: f32,
}

struct Etat {
    scene: Rc<Scene>,
    vues: Vec<Vue>,
    text: Text,
    icones: HashMap<isize, Option<Arc<Image>>>,
    /// La carte graphique a redémarré (pilote, veille) : tout est à refaire.
    perdue: bool,
}

thread_local! {
    static E: RefCell<Option<Etat>> = const { RefCell::new(None) };
    /// La même carte graphique pour les vues du bureau et l'îlot.
    static SCENE: RefCell<Weak<Scene>> = const { RefCell::new(Weak::new()) };
    /// Les fenêtres dont Windows n'a pas donné l'image.
    static SANS_IMAGE: RefCell<HashSet<isize>> = RefCell::new(HashSet::new());
    static DIRECTS: RefCell<Vec<Direct>> = const { RefCell::new(Vec::new()) };
}

fn with<R>(f: impl FnOnce(&mut Etat) -> R) -> Option<R> {
    E.try_with(|e| e.try_borrow_mut().ok().and_then(|mut e| e.as_mut().map(f))).ok().flatten()
}

/// Tourne un rectangle posé en (cx, cy) autour de son axe vertical, vu d'un peu plus loin que
/// sa largeur. Positif : le bord gauche s'approche.
fn perspective(cx: f32, cy: f32, w: f32, degres: f32) -> Matrix4x4 {
    let (sin, cos) = degres.to_radians().sin_cos();
    let p = sin / (w * 2.5);
    // T(-c) · Ry · P · T(c), vecteurs en ligne ; rien n'a de profondeur au départ.
    Matrix4x4 {
        M11: cos + p * cx, M12: p * cy, M13: 0.0, M14: p,
        M21: 0.0, M22: 1.0, M23: 0.0, M24: 0.0,
        M31: 0.0, M32: 0.0, M33: 1.0, M34: 0.0,
        M41: -cx * cos + cx * (1.0 - p * cx), M42: cy * (1.0 - p * cx) - cy, M43: 0.0, M44: 1.0 - p * cx,
    }
}

impl Vue {
    fn new(sc: &Scene, &Poste { place: r, ecran, s, n, moniteur }: &Poste) -> Result<Self> {
        unsafe {
            let hinst: HINSTANCE = GetModuleHandleW(None)?.into();
            RegisterClassExW(&WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(proc_),
                hInstance: hinst,
                hCursor: LoadCursorW(HINSTANCE::default(), IDC_HAND).unwrap_or_default(),
                lpszClassName: w!("FerrisdeskBureaux"),
                ..Default::default()
            });
            let ex = WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
            let hwnd = CreateWindowExW(ex, w!("FerrisdeskBureaux"), w!("Ferrisdesk"), WS_POPUP, r.left, r.top, r.right - r.left, r.bottom - r.top, HWND::default(), HMENU::default(), hinst, None)?;
            let monter = || -> Result<_> {
                let cible = sc.dev.CreateTargetForHwnd(hwnd, true)?;
                let racine = sc.dev.CreateVisual()?;
                let tourne = sc.dev.CreateMatrixTransform3D()?;
                racine.SetEffect(&tourne)?;
                cible.SetRoot(&racine)?;
                Ok((cible, racine, tourne))
            };
            match monter() {
                Ok((cible, racine, tourne)) => Ok(Self { hwnd, n, moniteur, place: r, bureau: None, actuel: false, fen: Vec::new(), vignettes: Vec::new(), _cible: cible, racine, tourne, ecran, s, survol: false, angle_t: 1.0 }),
                Err(e) => {
                    let _ = DestroyWindow(hwnd);
                    Err(e)
                }
            }
        }
    }

    fn tourner(&self) {
        let c = config::get();
        let (x, y, w, h) = self.ecran;
        let a = c.bureaux_angle as f32 * self.angle_t * if c.bureaux_cote == BureauxCote::Gauche { 1.0 } else { -1.0 };
        unsafe {
            let _ = self.tourne.SetMatrix(&perspective(x + w / 2.0, y + h / 2.0, w, a));
        }
    }

    fn lacher(&mut self) {
        for t in self.vignettes.drain(..) {
            unsafe {
                let _ = DwmUnregisterThumbnail(t);
            }
        }
    }

    /// Refait la scène : le contour, les fenêtres (de la plus loin à la plus proche), le nom.
    fn monter(&mut self, sc: &Scene, text: &mut Text, icones: &mut HashMap<isize, Option<Arc<Image>>>) -> Result<()> {
        let Some(b) = self.bureau.clone() else { return Ok(()) };
        let (x, y, w, h) = self.ecran;
        let s = self.s;
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
            self.racine.RemoveAllVisuals()?;
        }
        self.lacher();
        let r = 9.0 * s;
        let dessous = Canvas::new(rc.right.max(1), rc.bottom.max(1));
        let (mut dessous, mut dessus) = (dessous, Canvas::new(rc.right.max(1), rc.bottom.max(1)));
        // À peine teinté : on voit toujours le fond d'écran à travers.
        dessous.fill_round_rect(x, y, w, h, r, [12, 14, 20], 0.26);
        let dedans = unsafe { sc.dev.CreateVisual()? };
        let mut schema = Vec::new();
        for f in self.fen.iter().rev() {
            match vignette(sc, self.hwnd, self.ecran, f) {
                Ok((v, t)) => unsafe {
                    self.vignettes.push(t);
                    dedans.AddVisual(&v, false, None)?; // sans repère : devant les autres
                },
                Err(_) => schema.insert(0, *f),
            }
        }
        if !schema.is_empty() {
            let mut t = Canvas::new(dessous.w, dessous.h);
            bureaux::dessiner_fenetres(&mut t, (x, y, w, h), s, r, &schema, icones);
            for i in 0..t.px.len() {
                if t.px[i] != 0 {
                    dessous.blend_premul(i as i32 % t.w, i as i32 / t.w, t.px[i], 1.0);
                }
            }
        }
        let (ep, col, op) = if self.actuel { (2.2 * s, reglages::accent(), 1.0) } else { (1.3 * s, [255; 3], if self.survol { 0.95 } else { 0.55 }) };
        bureaux::contour(&mut dessus, (x, y, w, h), r, ep, col, op);
        // Le nom, sous l'écran, lisible sur n'importe quel fond.
        let px = 12.0 * s;
        let nom = text.wrap2(&b.nom, px, w - 8.0 * s).into_iter().next().unwrap_or_default();
        let tw = text.measure(&nom, px);
        let (tx, ty) = (x + (w - tw) / 2.0, y + h + 5.0 * s);
        for (dx, dy, o) in [(0.0, 1.0, 0.8), (1.0, 0.0, 0.4), (-1.0, 0.0, 0.4), (0.0, 2.0, 0.4)] {
            text.draw(&mut dessus, tx + dx * s, ty + dy * s, &nom, px, [0; 3], o, &|_, _| true);
        }
        text.draw(&mut dessus, tx, ty, &nom, px, [255; 3], if self.actuel || self.survol { 1.0 } else { 0.85 }, &|_, _| true);
        unsafe {
            let (a, c) = (sc.dev.CreateVisual()?, sc.dev.CreateVisual()?);
            a.SetContent(&sc.image(&dessous)?)?;
            c.SetContent(&sc.image(&dessus)?)?;
            dedans.SetClip(&arrondi(sc, self.ecran, r)?)?;
            for v in [&a, &dedans, &c] {
                v.SetBorderMode(DCOMPOSITION_BORDER_MODE_SOFT)?;
                self.racine.AddVisual(v, false, None)?;
            }
        }
        self.tourner();
        unsafe { sc.dev.Commit() }
    }
}

/// L'image en direct d'une fenêtre, à sa place dans le petit écran.
fn vignette(sc: &Scene, hwnd: HWND, (x, y, w, h): (f32, f32, f32, f32), f: &Fenetre) -> Result<(IDCompositionVisual, isize)> {
    let partage = sc.partage.ok_or_else(windows::core::Error::empty)?;
    let [fx, fy, fw, fh] = f.place;
    let p = DWM_THUMBNAIL_PROPERTIES {
        dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY | 0x0400_0000, // en 3D
        rcDestination: RECT { left: 0, top: 0, right: (fw * w).round().max(1.0) as i32, bottom: (fh * h).round().max(1.0) as i32 },
        opacity: 255,
        fVisible: TRUE,
        ..Default::default()
    };
    unsafe {
        let (mut v, mut t) = (std::ptr::null_mut(), 0isize);
        partage(hwnd, HWND(f.hwnd as *mut c_void), 2, &p, sc.dev.as_raw(), &mut v, &mut t).ok()?;
        if v.is_null() {
            return Err(windows::core::Error::empty());
        }
        let v = windows::core::IUnknown::from_raw(v).cast::<IDCompositionVisual>()?;
        v.SetOffsetX2(x + fx * w)?;
        v.SetOffsetY2(y + fy * h)?;
        Ok((v, t))
    }
}

/// Découpe en rectangle arrondi.
unsafe fn arrondi(sc: &Scene, (x, y, w, h): (f32, f32, f32, f32), r: f32) -> Result<IDCompositionRectangleClip> {
    let c = sc.dev.CreateRectangleClip()?;
    c.SetLeft2(x)?;
    c.SetTop2(y)?;
    c.SetRight2(x + w)?;
    c.SetBottom2(y + h)?;
    c.SetTopLeftRadiusX2(r)?;
    c.SetTopLeftRadiusY2(r)?;
    c.SetTopRightRadiusX2(r)?;
    c.SetTopRightRadiusY2(r)?;
    c.SetBottomLeftRadiusX2(r)?;
    c.SetBottomLeftRadiusY2(r)?;
    c.SetBottomRightRadiusX2(r)?;
    c.SetBottomRightRadiusY2(r)?;
    Ok(c)
}

// ---------------------------------------------------------------------------
// Dans l'îlot : les images en direct, posées sur ses miniatures

/// Une miniature de l'îlot : sa place dans la fenêtre de l'îlot, et ce qu'on y voit.
#[derive(Clone)]
pub struct Carte {
    pub n: usize,
    pub place: (f32, f32, f32, f32),
    pub fen: Vec<Fenetre>,
}

/// Ce qui est montré : les miniatures, la zone où elles défilent (gauche, droite), l'arrondi, et
/// la croix de fermeture, redessinée ici parce que les images passent devant l'îlot.
#[derive(Default)]
pub struct Rangee {
    pub cartes: Vec<Carte>,
    pub zone: (f32, f32),
    /// Le bas du panneau : pendant l'ouverture, il découvre les miniatures.
    pub bas: f32,
    /// La taille à laquelle préparer les images (`place` peut être à une autre échelle).
    pub taille: (f32, f32),
    pub rayon: f32,
    pub opacite: f32,
    pub croix: Option<(f32, f32, Canvas)>,
}

struct Posee {
    n: usize,
    taille: (f32, f32),
    fen: Vec<Fenetre>,
    visuel: IDCompositionVisual2,
    vignettes: Vec<isize>,
}

impl Posee {
    fn lacher(&mut self) {
        for t in self.vignettes.drain(..) {
            unsafe {
                let _ = DwmUnregisterThumbnail(t);
            }
        }
    }
}

struct Direct {
    ilot: HWND,
    hwnd: HWND,
    scene: Rc<Scene>,
    _cible: IDCompositionTarget,
    racine: IDCompositionVisual2,
    fond: IDCompositionVisual2,
    croix: IDCompositionVisual2,
    croix_px: Vec<u32>,
    posees: Vec<Posee>,
    place: RECT,
    visible: bool,
}

impl Direct {
    fn new(ilot: HWND) -> Result<Self> {
        let scene = scene(false)?;
        if scene.partage.is_none() {
            return Err(windows::core::Error::empty());
        }
        unsafe {
            let hinst: HINSTANCE = GetModuleHandleW(None)?.into();
            RegisterClassExW(&WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(proc_direct), hInstance: hinst, lpszClassName: w!("FerrisdeskDirect"), ..Default::default() });
            // La souris la traverse ; et comme elle appartient à l'îlot, elle reste juste devant lui.
            let ex = WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST;
            let hwnd = CreateWindowExW(ex, w!("FerrisdeskDirect"), w!(""), WS_POPUP, 0, 0, 1, 1, ilot, HMENU::default(), hinst, None)?;
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
            let monter = || -> Result<_> {
                let d = &scene.dev;
                let cible = d.CreateTargetForHwnd(hwnd, true)?;
                let (racine, fond, croix) = (d.CreateVisual()?, d.CreateVisual()?, d.CreateVisual()?);
                racine.AddVisual(&fond, false, None)?;
                racine.AddVisual(&croix, false, None)?;
                cible.SetRoot(&racine)?;
                Ok((cible, racine, fond, croix))
            };
            match monter() {
                Ok((cible, racine, fond, croix)) => Ok(Self { ilot, hwnd, scene: scene.clone(), _cible: cible, racine, fond, croix, croix_px: Vec::new(), posees: Vec::new(), place: RECT::default(), visible: false }),
                Err(e) => {
                    let _ = DestroyWindow(hwnd);
                    Err(e)
                }
            }
        }
    }

    fn vider(&mut self) {
        for mut p in self.posees.drain(..) {
            p.lacher();
            unsafe {
                let _ = self.fond.RemoveVisual(&p.visuel);
            }
        }
    }

    fn cacher(&mut self) {
        if std::mem::take(&mut self.visible) {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
            self.vider();
            let _ = unsafe { self.scene.dev.Commit() };
        }
    }

    fn detruire(mut self) {
        self.vider();
        let h = self.hwnd;
        drop(self);
        unsafe {
            let _ = DestroyWindow(h);
        }
    }

    fn montrer(&mut self, r: &Rangee) -> Result<()> {
        unsafe {
            let mut ou = RECT::default();
            GetWindowRect(self.ilot, &mut ou)?;
            let sc = self.scene.clone();
            // Les miniatures sorties de la rangée, ou dont les fenêtres ont bougé, sont refaites.
            let (fond, posees) = (&self.fond, &mut self.posees);
            let mut vieilles = Vec::new();
            posees.retain_mut(|p| {
                let garde = r.cartes.iter().any(|c| c.n == p.n && c.fen == p.fen) && p.taille == r.taille;
                if !garde {
                    vieilles.append(&mut p.vignettes);
                    let _ = fond.RemoveVisual(&p.visuel);
                }
                garde
            });
            for c in &r.cartes {
                let (x, y, w, h) = c.place;
                if !posees.iter().any(|p| p.n == c.n) {
                    let visuel = sc.dev.CreateVisual()?;
                    let (w, h) = r.taille;
                    let mut p = Posee { n: c.n, taille: r.taille, fen: c.fen.clone(), visuel, vignettes: Vec::new() };
                    for f in c.fen.iter().rev() {
                        // (Sans image : le schéma dessiné dessous par l'îlot reste visible.)
                        match vignette(&sc, self.hwnd, (0.0, 0.0, w, h), f) {
                            Ok((v, t)) => {
                                p.vignettes.push(t);
                                p.visuel.AddVisual(&v, false, None)?;
                            }
                            Err(_) => SANS_IMAGE.with(|s| {
                                s.borrow_mut().insert(f.hwnd);
                            }),
                        }
                    }
                    // Le contour de l'îlot, d'un pixel, dépasse tout autour.
                    p.visuel.SetClip(&arrondi(&sc, (1.0, 1.0, w - 2.0, h - 2.0), (r.rayon - 1.0).max(0.0))?)?;
                    p.visuel.SetBorderMode(DCOMPOSITION_BORDER_MODE_SOFT)?;
                    fond.AddVisual(&p.visuel, false, None)?;
                    posees.push(p);
                }
                if let Some(p) = posees.iter().find(|p| p.n == c.n) {
                    let m = Matrix3x2 { M11: w / p.taille.0, M12: 0.0, M21: 0.0, M22: h / p.taille.1, M31: 0.0, M32: 0.0 };
                    p.visuel.SetTransform2(&m)?;
                    p.visuel.SetOffsetX2(x)?;
                    p.visuel.SetOffsetY2(y)?;
                }
            }
            match &r.croix {
                Some((x, y, c)) => {
                    if self.croix_px != c.px {
                        self.croix.SetContent(&sc.image(c)?)?;
                        self.croix_px = c.px.clone();
                    }
                    self.croix.SetOffsetX2(*x)?;
                    self.croix.SetOffsetY2(*y)?;
                }
                None if !self.croix_px.is_empty() => {
                    self.croix.SetContent(None)?;
                    self.croix_px.clear();
                }
                None => {}
            }
            let l = (ou.right - ou.left) as f32;
            self.racine.SetClip(&arrondi(&sc, (r.zone.0.max(0.0), 0.0, r.zone.1.min(l) - r.zone.0.max(0.0), r.bas), 0.0)?)?;
            self.racine.cast::<IDCompositionVisual3>()?.SetOpacity2(r.opacite)?;
            sc.dev.Commit()?;
            // Les anciennes images partent après l'arrivée des nouvelles : pas de trou entre les deux.
            for t in vieilles {
                let _ = DwmUnregisterThumbnail(t);
            }
            if !self.visible || self.place != ou {
                (self.visible, self.place) = (true, ou);
                let _ = SetWindowPos(self.hwnd, HWND::default(), ou.left, ou.top, ou.right - ou.left, ou.bottom - ou.top, SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_SHOWWINDOW);
            }
        }
        Ok(())
    }
}

/// Prépare la scène avant que l'onglet s'ouvre (la première fois prend un quart de seconde), et
/// dit si les images en direct marchent ici.
pub fn preparer_direct(ilot: HWND) {
    if ilot.is_invalid() {
        return;
    }
    SANS_IMAGE.with(|s| s.borrow_mut().clear());
    DIRECTS.with(|d| {
        if let Ok(mut d) = d.try_borrow_mut() {
            if !d.iter().any(|x| x.ilot == ilot) {
                d.extend(Direct::new(ilot));
            }
        }
    });
}

/// Cette fenêtre a-t-elle son image en direct dans cet îlot ? (Sinon : à dessiner en schéma.)
pub fn en_direct(ilot: HWND, f: &Fenetre) -> bool {
    DIRECTS.with(|d| d.try_borrow().is_ok_and(|d| d.iter().any(|x| x.ilot == ilot))) && !SANS_IMAGE.with(|s| s.borrow().contains(&f.hwnd))
}

/// Pose les images en direct sur les miniatures de cet îlot ; une rangée vide les enlève.
pub fn direct(ilot: HWND, r: &Rangee) {
    if ilot.is_invalid() {
        return; // dessins hors écran
    }
    let _ = DIRECTS.try_with(|d| {
        let Ok(mut d) = d.try_borrow_mut() else { return };
        let i = d.iter().position(|x| x.ilot == ilot);
        if r.cartes.is_empty() || r.opacite <= 0.01 || unsafe { !IsWindowVisible(ilot).as_bool() } {
            if let Some(i) = i {
                d[i].cacher();
            }
            return;
        }
        let i = match i {
            Some(i) => i,
            None => match Direct::new(ilot) {
                Ok(x) => {
                    d.push(x);
                    d.len() - 1
                }
                Err(_) => return, // l'îlot garde ses schémas
            },
        };
        if d[i].montrer(r).is_err() {
            // Carte graphique redémarrée : on recommencera avec une neuve.
            d.swap_remove(i).detruire();
            SCENE.with(|s| *s.borrow_mut() = Weak::new());
        }
    });
}

/// L'îlot a été caché (plein écran…) ou n'existe plus.
pub fn direct_cacher(ilot: HWND, pour_de_bon: bool) {
    let parti = DIRECTS.try_with(|d| {
        let mut d = d.try_borrow_mut().ok()?;
        let i = d.iter().position(|x| x.ilot == ilot)?;
        if pour_de_bon {
            return Some(d.swap_remove(i));
        }
        d[i].cacher();
        None
    });
    if let Some(x) = parti.ok().flatten() {
        x.detruire();
    }
}

extern "system" fn proc_direct(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

/// Les bureaux montrés : tous, ou les quatre autour de celui où l'on est.
fn montres(total: usize, actuel: usize) -> std::ops::Range<usize> {
    let d = actuel.saturating_sub(1).min(total.saturating_sub(MAX));
    d..(d + MAX).min(total)
}

/// Place de chaque vue : une colonne au milieu du côté choisi.
fn places(travail: &RECT, ecran: &RECT, s: f32, taille: u32, cote: BureauxCote, n: usize) -> Vec<(RECT, (f32, f32, f32, f32))> {
    let format = (ecran.bottom - ecran.top) as f32 / (ecran.right - ecran.left).max(1) as f32;
    let (mx, my, nom) = (14.0 * s, 14.0 * s, 24.0 * s);
    let dispo = (travail.bottom - travail.top) as f32 - 24.0 * s;
    // Quatre écrans hauts ne tiennent pas toujours : ils rapetissent ensemble.
    let w = (taille as f32 * s).min((dispo / n.max(1) as f32 - my * 2.0 - nom) / format).max(60.0 * s);
    let h = w * format;
    let (lw, lh) = (w + mx * 2.0, h + my * 2.0 + nom);
    let haut = travail.top as f32 + ((travail.bottom - travail.top) as f32 - lh * n as f32) / 2.0;
    let x = if cote == BureauxCote::Gauche { travail.left as f32 + 6.0 * s } else { travail.right as f32 - lw - 6.0 * s };
    (0..n)
        .map(|i| {
            let y = haut + lh * i as f32;
            (RECT { left: x as i32, top: y as i32, right: (x + lw) as i32, bottom: (y + lh) as i32 }, (mx, my, w, h))
        })
        .collect()
}

pub fn hwnds() -> Vec<HWND> {
    with(|e| e.vues.iter().map(|v| v.hwnd).collect()).unwrap_or_default()
}

/// Ferme les vues, et rend la scène pour les suivantes.
fn fermer() -> Option<Rc<Scene>> {
    E.with(|e| e.borrow_mut().take()).map(|e| {
        for mut v in e.vues {
            v.lacher();
            let h = v.hwnd;
            drop(v);
            unsafe {
                let _ = DestroyWindow(h);
            }
        }
        e.scene
    })
}

/// Ferrisdesk s'arrête.
pub fn arreter() {
    fermer();
    let d = DIRECTS.try_with(|d| d.try_borrow_mut().map(|mut d| std::mem::take(&mut *d)).unwrap_or_default());
    d.unwrap_or_default().into_iter().for_each(Direct::detruire);
}

/// Réglages, écrans ou liste des bureaux changés : on refait les vues.
pub fn config_changed() {
    let c = config::get();
    if !c.bureaux_apercus {
        fermer();
        return;
    }
    let e = bureaux::etat();
    let p = postes(&choisis(ecrans::tous(), &c.bureaux_ecran), &e, &c);
    // Un autre réglage a changé (ou seulement l'inclinaison) : les mêmes vues restent.
    let pareil = with(|x| {
        let m = !x.perdue && x.vues.len() == p.len() && x.vues.iter().zip(&p).all(|(v, p)| Poste { place: v.place, ecran: v.ecran, s: v.s, n: v.n, moniteur: v.moniteur } == *p);
        if m {
            x.vues.iter().for_each(Vue::tourner);
            let _ = unsafe { x.scene.dev.Commit() };
        }
        m
    });
    if pareil == Some(true) {
        actualiser();
    } else {
        ouvrir(&p);
    }
}

/// Les écrans où montrer les bureaux. Celui qu'on a choisi est débranché : le principal.
fn choisis(mut tous: Vec<ecrans::Ecran>, voulu: &str) -> Vec<ecrans::Ecran> {
    if voulu != "*" {
        let i = tous.iter().position(|e| e.cle == voulu).unwrap_or(0);
        tous = tous.into_iter().skip(i).take(1).collect();
    }
    tous
}

fn postes(ecs: &[ecrans::Ecran], e: &bureaux::Etat, c: &config::Config) -> Vec<Poste> {
    let vus = montres(e.liste.len(), e.actuel);
    ecs.iter()
        .flat_map(|ec| {
            let p = places(&ec.travail, &ec.rect, ec.echelle, c.bureaux_taille, c.bureaux_cote, vus.len());
            p.into_iter().zip(vus.clone()).map(|((place, ecran), n)| Poste { place, ecran, s: ec.echelle, n, moniteur: ec.rect })
        })
        .collect()
}

fn ouvrir(postes: &[Poste]) {
    let perdue = with(|x| x.perdue) == Some(true);
    let _garde = fermer();
    let scene = match scene(perdue) {
        Ok(s) => s,
        Err(e) => return crate::journal::log(&format!("Aperçus des bureaux : pas de scène ({e})")),
    };
    let vues: Vec<Vue> = postes.iter().filter_map(|p| Vue::new(&scene, p).ok()).collect();
    let hs: Vec<HWND> = vues.iter().map(|v| v.hwnd).collect();
    E.with(|e| *e.borrow_mut() = Some(Etat { scene, vues, text: Text::with_fonts(&["seguisb.ttf", "segoeui.ttf"]), icones: HashMap::new(), perdue: false }));
    actualiser();
    for (i, h) in hs.iter().enumerate() {
        devant::ranger(*h);
        unsafe {
            let _ = ShowWindow(*h, SW_SHOWNOACTIVATE);
            if i == 0 {
                SetTimer(*h, RELIRE, 700, None);
            }
        }
    }
}

/// Le bureau actuel ou la liste a changé (voir `bureaux::WM_BUREAUX`).
pub fn bureaux_changes() {
    config_changed();
}

/// Relit les fenêtres, et ne refait que les vues qui ont changé.
fn actualiser() {
    let e = bureaux::etat();
    let mut par_ecran: Vec<(RECT, Vec<Vec<Fenetre>>)> = Vec::new();
    with(|x| {
        let Etat { scene, vues, text, icones, perdue } = x;
        for v in vues {
            let i = par_ecran.iter().position(|p| p.0 == v.moniteur).unwrap_or_else(|| {
                par_ecran.push((v.moniteur, bureaux::fenetres(&e, &v.moniteur)));
                par_ecran.len() - 1
            });
            let fen = &par_ecran[i].1;
            let (b, f, a) = (e.liste.get(v.n).cloned(), fen.get(v.n).cloned().unwrap_or_default(), v.n == e.actuel);
            if v.bureau != b || v.fen != f || v.actuel != a {
                (v.bureau, v.fen, v.actuel) = (b, f, a);
                *perdue |= v.monter(scene, text, icones).is_err();
            }
        }
    });
}

fn survoler(hwnd: HWND, oui: bool) {
    let change = with(|x| {
        let Etat { scene, vues, text, icones, perdue } = x;
        let v = vues.iter_mut().find(|v| v.hwnd == hwnd)?;
        if v.survol == oui {
            return None;
        }
        v.survol = oui;
        *perdue |= v.monter(scene, text, icones).is_err();
        Some(())
    });
    if change.flatten().is_some() {
        unsafe {
            SetTimer(hwnd, ANIMER, 15, None);
            if oui {
                let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                let _ = TrackMouseEvent(&mut t);
            }
        }
    }
}

extern "system" fn proc_(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_WINDOWPOSCHANGING if !cfg!(test) => {
                devant::garder_au_fond(lp);
                LRESULT(0)
            }
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            WM_MOUSEMOVE => {
                survoler(hwnd, true);
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                survoler(hwnd, false);
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                if let Some(n) = with(|e| e.vues.iter().find(|v| v.hwnd == hwnd).map(|v| v.n)).flatten() {
                    devant::quitter();
                    bureaux::aller(n);
                }
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                reglages::open_tab(reglages::onglet::BUREAUX);
                LRESULT(0)
            }
            WM_TIMER if wp.0 == ANIMER => {
                let fini = with(|e| {
                    let Etat { scene, vues, .. } = e;
                    let Some(v) = vues.iter_mut().find(|v| v.hwnd == hwnd) else { return true };
                    let but = if v.survol { 0.0 } else { 1.0 };
                    v.angle_t += (but - v.angle_t) * 0.22;
                    let fini = (v.angle_t - but).abs() < 0.01;
                    if fini {
                        v.angle_t = but;
                    }
                    v.tourner();
                    let _ = scene.dev.Commit();
                    fini
                });
                if fini != Some(false) {
                    let _ = KillTimer(hwnd, ANIMER);
                }
                LRESULT(0)
            }
            WM_TIMER => {
                if with(|e| e.perdue) == Some(true) {
                    config_changed();
                } else {
                    actualiser();
                }
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Gdi::*;

    #[test]
    fn quatre_autour_du_bureau_actuel() {
        assert_eq!(montres(1, 0), 0..1);
        assert_eq!(montres(4, 3), 0..4);
        assert_eq!(montres(7, 0), 0..4);
        assert_eq!(montres(7, 3), 2..6);
        assert_eq!(montres(7, 6), 3..7);
    }

    #[test]
    fn places_dans_l_ecran() {
        let e = RECT { left: 0, top: 0, right: 1920, bottom: 1080 };
        for (t, s) in [(RECT { left: 0, top: 42, right: 1920, bottom: 1000 }, 1.0), (RECT { left: 100, top: 0, right: 1920, bottom: 700 }, 1.5)] {
            for cote in [BureauxCote::Gauche, BureauxCote::Droite] {
                for n in 1..=4 {
                    let p = places(&t, &e, s, 420, cote, n);
                    assert_eq!(p.len(), n);
                    assert!(p.iter().all(|(r, _)| r.left >= t.left && r.right <= t.right && r.top >= t.top && r.bottom <= t.bottom), "{n} {p:?}");
                    assert!(p.windows(2).all(|w| w[0].0.bottom <= w[1].0.top + 1));
                }
            }
        }
    }

    #[test]
    fn sur_l_ecran_choisi() {
        let ec = |cle: &str, x: i32, echelle| {
            let r = RECT { left: x, top: 0, right: x + 1600, bottom: 900 };
            ecrans::Ecran { cle: cle.into(), hmon: Default::default(), principal: x == 0, rect: r, travail: r, echelle }
        };
        let tous = || vec![ec("a", 0, 1.0), ec("b", 1600, 1.5)];
        let e = bureaux::Etat { liste: vec![Bureau { id: Default::default(), nom: String::new(), fond: None }; 6], actuel: 5 };
        let c = config::Config::default();
        let vu = |voulu: &str| postes(&choisis(tous(), voulu), &e, &c).iter().map(|p| (p.moniteur.left, p.n)).collect::<Vec<_>>();
        let sur = |x: i32| (2..6).map(|n| (x, n)).collect::<Vec<_>>();
        assert_eq!(vu(""), sur(0));
        assert_eq!(vu("b"), sur(1600));
        assert_eq!(vu("débranché"), sur(0));
        assert_eq!(vu("*"), [sur(0), sur(1600)].concat());
        assert!(postes(&tous(), &e, &c).iter().all(|p| p.place.left >= p.moniteur.left && p.place.right <= p.moniteur.right));
        assert!(postes(&choisis(Vec::new(), "*"), &e, &c).is_empty() && choisis(Vec::new(), "").is_empty());
    }

    #[test]
    fn perspective_du_bon_cote() {
        let m = perspective(100.0, 50.0, 200.0, 20.0);
        let p = |x: f32, y: f32| {
            let w = x * m.M14 + y * m.M24 + m.M44;
            ((x * m.M11 + y * m.M21 + m.M41) / w, (x * m.M12 + y * m.M22 + m.M42) / w)
        };
        let (cx, cy) = p(100.0, 50.0);
        assert!((cx - 100.0).abs() < 0.01 && (cy - 50.0).abs() < 0.01, "le milieu ne bouge pas");
        let (g, d) = (p(0.0, 100.0).1 - p(0.0, 0.0).1, p(200.0, 100.0).1 - p(200.0, 0.0).1);
        assert!(g > 100.0 && d < 100.0, "le bord gauche s'approche : {g} {d}");
    }

    fn pomper(ms: u128) {
        let t = std::time::Instant::now();
        while t.elapsed().as_millis() < ms {
            unsafe {
                let mut m = MSG::default();
                while PeekMessageW(&mut m, HWND::default(), 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&m);
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    unsafe fn rayures(h: HWND, w: i32, ht: i32, cs: &[u32]) {
        let dc = GetDC(h);
        for i in 0..=w / 40 {
            let b = CreateSolidBrush(COLORREF(cs[i as usize % cs.len()]));
            FillRect(dc, &RECT { left: i * 40, top: 0, right: i * 40 + 40, bottom: ht }, b);
            let _ = DeleteObject(b);
        }
        ReleaseDC(h, dc);
    }

    /// Les images en direct devant un faux îlot (visible 2 s) : place, croix, défilement, clics qui
    /// traversent (vus d'un autre programme) : `cargo test direct_reel -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn direct_reel() {
        const CLIC: (i32, i32) = (1100 + 60, 100 + 60);
        unsafe {
            let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            if std::env::var("FERRISDESK_CLIC").is_ok() {
                let mut b = [0u16; 64];
                let n = GetClassNameW(WindowFromPoint(POINT { x: CLIC.0, y: CLIC.1 }), &mut b) as usize;
                println!("vu={}", String::from_utf16_lossy(&b[..n]));
                return;
            }
            let ex = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
            let fen = |ex, x, y, w, h| CreateWindowExW(ex, w!("STATIC"), w!(""), WS_POPUP | WS_VISIBLE, x, y, w, h, HWND::default(), HMENU::default(), None, None).unwrap();
            let (zw, zh) = (500, 200);
            let src = fen(ex, 1120, 110, 360, 180);
            let oui: BOOL = TRUE;
            DwmSetWindowAttribute(src, DWMWA_CLOAK, &oui as *const _ as *const c_void, 4).unwrap();
            let ilot = fen(ex | WS_EX_TOPMOST, 1100, 100, zw, zh);
            pomper(80);
            let gris = |h, c| { let dc = GetDC(h); let b = CreateSolidBrush(COLORREF(c)); FillRect(dc, &RECT { left: 0, top: 0, right: 600, bottom: 300 }, b); let _ = DeleteObject(b); ReleaseDC(h, dc); };
            gris(ilot, 0x00302820);
            gris(src, 0x0030_90F0);
            let pleine = vec![Fenetre { hwnd: src.0 as isize, place: [0.0, 0.0, 1.0, 1.0] }];
            let mut croix = Canvas::new(20, 20);
            croix.px.fill(0xFFE8_1123);
            let mut r = Rangee { zone: (10.0, 490.0), bas: 200.0, taille: (160.0, 90.0), rayon: 8.0, opacite: 1.0, croix: Some((150.0, 25.0, croix)), ..Default::default() };
            r.cartes = vec![Carte { n: 0, place: (20.0, 20.0, 160.0, 90.0), fen: pleine.clone() }, Carte { n: 1, place: (200.0, 20.0, 160.0, 90.0), fen: vec![] }, Carte { n: 2, place: (400.0, 20.0, 160.0, 90.0), fen: pleine }];
            let t = std::time::Instant::now();
            direct(ilot, &r);
            println!("première fois : {:?}", t.elapsed());
            let t = std::time::Instant::now();
            for _ in 0..50 {
                direct(ilot, &r);
            }
            println!("image suivante : {:?}", t.elapsed() / 50);
            pomper(400);
            let photo = |nom: &str| {
                let ecran = GetDC(HWND::default());
                let s = crate::Surface::new(zw, zh);
                BitBlt(s.dc, 0, 0, zw, zh, ecran, 1100, 100, SRCCOPY).unwrap();
                let mut c = Canvas::new(zw, zh);
                std::ptr::copy_nonoverlapping(s.bits, c.px.as_mut_ptr(), (zw * zh) as usize);
                c.px.iter_mut().for_each(|p| *p |= 0xFF00_0000);
                crate::render::enregistrer_calque(&c, nom);
                ReleaseDC(HWND::default(), ecran);
                move |x: i32, y: i32| c.px[(y * zw + x) as usize] & 0xFF_FFFF
            };
            const IMAGE: u32 = 0xF09030;
            const FOND: u32 = 0x202830;
            const ROUGE: u32 = 0xE81123;
            let p = photo("direct1");
            assert_eq!([p(60, 60), p(160, 35), p(280, 60), p(450, 60), p(495, 60), p(21, 21), p(60, 120)], [IMAGE, ROUGE, FOND, IMAGE, FOND, FOND, FOND]);
            let mut fils = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", "--ignored", "--nocapture", "bureaux_vue::tests::direct_reel"]).env("FERRISDESK_CLIC", "1").stdout(std::process::Stdio::piped()).spawn().unwrap();
            while fils.try_wait().unwrap().is_none() {
                pomper(20);
            }
            let s = String::from_utf8_lossy(&fils.wait_with_output().unwrap().stdout).into_owned();
            assert!(s.contains("vu=Static"), "le clic arrive à l'îlot : {s}");
            // En direct, après un défilement, la croix partie.
            r.cartes.iter_mut().for_each(|c| c.place.0 -= 100.0);
            r.croix = None;
            direct(ilot, &r);
            gris(src, 0x0040_B060);
            pomper(300);
            let p = photo("direct2");
            assert_eq!([p(5, 60), p(40, 60), p(160, 35), p(320, 60), p(440, 60)], [FOND, 0x60B040, FOND, 0x60B040, 0x60B040]);
            // Pendant l'ouverture : plus petit, mais les mêmes images (rien n'est refait).
            let avant: Vec<isize> = DIRECTS.with(|d| d.borrow()[0].posees.iter().flat_map(|p| p.vignettes.clone()).collect());
            r.cartes[2].place = (300.0, 40.0, 80.0, 45.0);
            direct(ilot, &r);
            pomper(200);
            let p = photo("direct_petit");
            assert_eq!([p(305, 60), p(375, 60), p(385, 60), p(340, 90)], [0x60B040, 0x60B040, FOND, FOND]);
            assert_eq!(avant, DIRECTS.with(|d| d.borrow()[0].posees.iter().flat_map(|p| p.vignettes.clone()).collect::<Vec<_>>()));
            // Une fenêtre introuvable : à dessiner en schéma, les autres non.
            let perdue = Fenetre { hwnd: 0, place: [0.0, 0.0, 0.5, 0.5] };
            assert!(en_direct(ilot, &r.cartes[0].fen[0]));
            r.cartes[1].fen = vec![perdue];
            direct(ilot, &r);
            assert!(!en_direct(ilot, &perdue) && en_direct(ilot, &r.cartes[0].fen[0]));
            // Onglet quitté, puis rouvert, puis îlot détruit.
            direct(ilot, &Rangee::default());
            pomper(200);
            assert_eq!(photo("direct3")(40, 60), FOND);
            assert!(DIRECTS.with(|d| d.borrow()[0].posees.is_empty()));
            direct(ilot, &r);
            pomper(200);
            assert_eq!(photo("direct4")(40, 60), 0x60B040);
            direct_cacher(ilot, true);
            assert!(DIRECTS.with(|d| d.borrow().is_empty()));
            let _ = (DestroyWindow(ilot), DestroyWindow(src));
        }
    }

    /// Quatre vraies vues, avec nos propres fenêtres d'essai, dont une cachée comme le sont celles
    /// d'un autre bureau (visible 2 s) : `FERRISDESK_RENDU=dossier cargo test vues_reelles -- --ignored`
    #[test]
    #[ignore]
    fn vues_reelles() {
        assert!(std::env::var("LOCALAPPDATA").unwrap().contains("ferrisdesk-essai"));
        config::update(|c| *c = config::Config { bureaux_apercus: true, bureaux_angle: 18, ..Default::default() });
        unsafe {
            let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let ex = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
            let fen = |ex, x, y, w, h| CreateWindowExW(ex, w!("STATIC"), w!(""), WS_POPUP | WS_VISIBLE, x, y, w, h, HWND::default(), HMENU::default(), None, None).unwrap();
            let zone = RECT { left: 1100, top: 100, right: 1500, bottom: 980 };
            let (zw, zh) = (zone.right - zone.left, zone.bottom - zone.top);
            // Les sources sont sous le fond, l'une d'elles en plus cachée par Windows.
            let a = fen(ex, 1120, 120, 360, 220);
            let b = fen(ex, 1120, 400, 360, 220);
            let oui: BOOL = TRUE;
            DwmSetWindowAttribute(b, DWMWA_CLOAK, &oui as *const _ as *const c_void, 4).unwrap();
            let fond = fen(ex | WS_EX_TOPMOST, zone.left, zone.top, zw, zh);
            pomper(80);
            rayures(fond, zw, zh, &[0x00705030, 0x00806040]);
            rayures(a, 360, 220, &[0x0030_90F0, 0x00C0_5020, 0x0040_B060]);
            rayures(b, 360, 220, &[0x00F0F0F0, 0x0020_20D0]);

            let scene = Scene::new().unwrap();
            assert!(scene.partage.is_some());
            let (mut text, mut icones) = (Text::with_fonts(&["seguisb.ttf"]), HashMap::new());
            let ecran = RECT { left: 0, top: 0, right: 1920, bottom: 1080 };
            let mut vues = Vec::new();
            for (i, (r, ec)) in places(&zone, &ecran, 1.0, 260, BureauxCote::Droite, 4).into_iter().enumerate() {
                let mut v = Vue::new(&scene, &Poste { place: r, ecran: ec, s: 1.0, n: i, moniteur: ecran }).unwrap();
                let f = |h: HWND, p| Fenetre { hwnd: h.0 as isize, place: p };
                v.fen = match i {
                    0 => vec![f(a, [0.35, 0.3, 0.5, 0.6]), f(b, [0.05, 0.1, 0.5, 0.5])],
                    1 => vec![f(b, [0.0, 0.0, 1.0, 1.0])],
                    2 => vec![],
                    _ => vec![f(HWND::default(), [0.1, 0.1, 0.6, 0.7])], // introuvable : en schéma
                };
                v.bureau = Some(Bureau { id: Default::default(), nom: ["Bureau 1", "Musique", "Bureau 3", "Jeux"][i].into(), fond: None });
                (v.actuel, v.survol) = (i == 0, i == 2);
                v.angle_t = if i == 2 { 0.0 } else { 1.0 };
                v.monter(&scene, &mut text, &mut icones).unwrap();
                assert_eq!(v.vignettes.len(), [2, 1, 0, 0][i], "vue {i}");
                let _ = SetWindowPos(v.hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
                vues.push(v);
            }
            pomper(500);
            let photo = |nom: &str| {
                let ecran = GetDC(HWND::default());
                let s = crate::Surface::new(zw, zh);
                BitBlt(s.dc, 0, 0, zw, zh, ecran, zone.left, zone.top, SRCCOPY).unwrap();
                let mut c = Canvas::new(zw, zh);
                std::ptr::copy_nonoverlapping(s.bits, c.px.as_mut_ptr(), (zw * zh) as usize);
                c.px.iter_mut().for_each(|p| *p |= 0xFF00_0000);
                crate::render::enregistrer_calque(&c, nom);
                ReleaseDC(HWND::default(), ecran);
                c.px
            };
            let avant = photo("vues");
            // La première de la liste est devant : là où les deux se croisent, on voit ses couleurs.
            let (r, ec) = (vues[0].place, vues[0].ecran);
            let (px, py) = (r.left - zone.left + (ec.0 + ec.2 * 0.45) as i32, r.top - zone.top + (ec.1 + ec.3 * 0.45) as i32);
            let vu = avant[(py * zw + px) as usize] & 0xFF_FFFF;
            assert!([0xF09030, 0x2050C0, 0x60B040].contains(&vu), "{vu:06x}");
            // En direct : la fenêtre cachée change, son aperçu aussi, sans rien refaire.
            rayures(b, 360, 220, &[0x0000_FFFF, 0x00FF_00FF]);
            pomper(400);
            assert!(photo("vues2") != avant, "l'aperçu suit la fenêtre");
            for mut v in vues {
                v.lacher();
                let _ = DestroyWindow(v.hwnd);
            }
            for h in [a, b, fond] {
                let _ = DestroyWindow(h);
            }
        }
    }
}
