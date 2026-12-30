//! Réception des fichiers glissés, avec l'icône qui suit la souris.
//!
//! Une fenêtre qui accepte les fichiers par WS_EX_ACCEPTFILES les reçoit bien, mais
//! l'image du glissement disparaît au-dessus d'elle : c'est à la fenêtre survolée de
//! demander à Windows de la dessiner. On enregistre donc une vraie cible OLE, qui
//! transmet ensuite les fichiers par le même message WM_DROPFILES qu'avant.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;

use windows::core::{implement, Result};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::Com::*;
use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::*;
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_DROPFILES};

/// Appelé pendant le survol (position dans la fenêtre), puis avec None à la fin. Peut
/// changer l'effet annoncé à cet endroit.
pub type Survol = fn(HWND, Option<(i32, i32)>) -> Option<DROPEFFECT>;

#[implement(IDropTarget)]
struct Cible {
    hwnd: HWND,
    /// Effet annoncé (petit signe à côté de la souris), et celui de l'endroit survolé.
    effet: DROPEFFECT,
    ici: Cell<Option<DROPEFFECT>>,
    survol: Option<Survol>,
    image: Option<IDropTargetHelper>,
    /// Les fichiers en cours de survol ; None si ce ne sont pas des fichiers.
    donnees: RefCell<Option<IDataObject>>,
}

const FICHIERS: FORMATETC = FORMATETC { cfFormat: CF_HDROP.0, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 };

thread_local! {
    /// Ce qui passe au-dessus d'une de nos fenêtres, et ses chemins s'ils ont été demandés.
    static EN_COURS: RefCell<Option<(IDataObject, Option<Vec<PathBuf>>)>> = const { RefCell::new(None) };
}

/// Les fichiers en train d'être glissés. Lus seulement quand on les demande : une archive, par
/// exemple, peut devoir les préparer.
pub fn chemins() -> Vec<PathBuf> {
    let Some((d, deja)) = EN_COURS.with(|e| e.borrow().clone()) else { return Vec::new() };
    if let Some(v) = deja {
        return v;
    }
    let v = unsafe {
        d.GetData(&FICHIERS).map(|mut m| {
            let v = liste(HDROP(m.u.hGlobal.0));
            ReleaseStgMedium(&mut m);
            v
        })
    }
    .unwrap_or_default();
    EN_COURS.with(|e| {
        if let Some(e) = e.borrow_mut().as_mut() {
            e.1 = Some(v.clone());
        }
    });
    v
}

/// Les chemins d'un dépôt.
pub fn liste(h: HDROP) -> Vec<PathBuf> {
    unsafe {
        (0..DragQueryFileW(h, u32::MAX, None))
            .map(|i| {
                let mut b = vec![0u16; DragQueryFileW(h, i, None) as usize + 1];
                let n = DragQueryFileW(h, i, Some(&mut b)) as usize;
                PathBuf::from(String::from_utf16_lossy(&b[..n]))
            })
            .collect()
    }
}

/// La fenêtre accepte les fichiers et les reçoit par WM_DROPFILES.
pub fn accepter(hwnd: HWND, effet: DROPEFFECT, survol: Option<Survol>) {
    unsafe {
        if let Err(e) = RegisterDragDrop(hwnd, &cible(hwnd, effet, survol)) {
            // Les fichiers passent encore par WS_EX_ACCEPTFILES, sans l'image.
            crate::journal::log(&format!("Glisser-déposer : cible non enregistrée ({e})"));
        }
    }
}

pub(crate) fn cible(hwnd: HWND, effet: DROPEFFECT, survol: Option<Survol>) -> IDropTarget {
    let image = unsafe { CoCreateInstance(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER) }.ok();
    Cible { hwnd, effet, ici: Cell::new(None), survol, image, donnees: RefCell::new(None) }.into()
}

/// À appeler quand la fenêtre se ferme.
pub fn refuser(hwnd: HWND) {
    unsafe {
        let _ = RevokeDragDrop(hwnd);
    }
}

impl Cible {
    /// L'effet annoncé, parmi ceux que la source permet.
    fn choisir(&self, permis: DROPEFFECT) -> DROPEFFECT {
        if self.donnees.borrow().is_none() {
            return DROPEFFECT_NONE;
        }
        [self.ici.get().unwrap_or(self.effet), DROPEFFECT_COPY, DROPEFFECT_MOVE, DROPEFFECT_LINK].into_iter().find(|e| permis.0 & e.0 != 0).unwrap_or(DROPEFFECT_NONE)
    }

    fn survoler(&self, p: Option<&POINTL>) {
        if let Some(f) = self.survol {
            let p = p.filter(|_| self.donnees.borrow().is_some()).map(|p| {
                let mut q = POINT { x: p.x, y: p.y };
                unsafe {
                    let _ = ScreenToClient(self.hwnd, &mut q);
                }
                (q.x, q.y)
            });
            self.ici.set(f(self.hwnd, p));
        }
    }

    /// Copie la liste de fichiers et l'envoie à la fenêtre.
    unsafe fn transmettre(&self, donnees: &IDataObject, p: &POINTL) -> Result<()> {
        let mut m = donnees.GetData(&FICHIERS)?;
        let copie = OleDuplicateData(HANDLE(m.u.hGlobal.0), CF_HDROP, GMEM_MOVEABLE);
        ReleaseStgMedium(&mut m);
        let bloc = HGLOBAL(copie.0);
        let d = GlobalLock(bloc) as *mut DROPFILES;
        if d.is_null() {
            return Err(E_OUTOFMEMORY.into());
        }
        let mut q = POINT { x: p.x, y: p.y };
        let _ = ScreenToClient(self.hwnd, &mut q);
        std::ptr::write_unaligned(std::ptr::addr_of_mut!((*d).pt), q);
        std::ptr::write_unaligned(std::ptr::addr_of_mut!((*d).fNC), FALSE);
        let _ = GlobalUnlock(bloc);
        // La fenêtre libère la mémoire avec DragFinish.
        PostMessageW(self.hwnd, WM_DROPFILES, WPARAM(bloc.0 as usize), LPARAM(0))
    }
}

impl IDropTarget_Impl for Cible_Impl {
    fn DragEnter(&self, data: Option<&IDataObject>, _: MODIFIERKEYS_FLAGS, pt: &POINTL, effet: *mut DROPEFFECT) -> Result<()> {
        unsafe {
            *self.donnees.borrow_mut() = data.filter(|d| d.QueryGetData(&FICHIERS) == S_OK).cloned();
            EN_COURS.with(|e| *e.borrow_mut() = self.donnees.borrow().clone().map(|d| (d, None)));
            self.survoler(Some(pt));
            *effet = self.choisir(*effet);
            if let (Some(i), Some(d)) = (&self.image, data) {
                let _ = i.DragEnter(self.hwnd, d, &POINT { x: pt.x, y: pt.y }, *effet);
            }
        }
        Ok(())
    }

    fn DragOver(&self, _: MODIFIERKEYS_FLAGS, pt: &POINTL, effet: *mut DROPEFFECT) -> Result<()> {
        self.survoler(Some(pt));
        unsafe {
            *effet = self.choisir(*effet);
            if let Some(i) = &self.image {
                let _ = i.DragOver(&POINT { x: pt.x, y: pt.y }, *effet);
            }
        }
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        if let Some(i) = &self.image {
            let _ = unsafe { i.DragLeave() };
        }
        self.donnees.borrow_mut().take();
        EN_COURS.with(|e| e.take());
        self.survoler(None);
        Ok(())
    }

    fn Drop(&self, data: Option<&IDataObject>, _: MODIFIERKEYS_FLAGS, pt: &POINTL, effet: *mut DROPEFFECT) -> Result<()> {
        unsafe {
            let e = self.choisir(*effet);
            // « Aucun effet » pour la source : c'est nous qui déplaçons, elle ne doit rien effacer.
            *effet = DROPEFFECT_NONE;
            if let (Some(i), Some(d)) = (&self.image, data) {
                let _ = i.Drop(d, &POINT { x: pt.x, y: pt.y }, e);
            }
            let donnees = self.donnees.borrow_mut().take();
            EN_COURS.with(|e| e.take());
            self.survoler(None);
            if let Some(d) = donnees {
                self.transmettre(&d, pt)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use windows::core::{w, PCWSTR};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Input::KeyboardAndMouse::*;
    use windows::Win32::UI::WindowsAndMessaging::*;

    thread_local! {
        static RECU: RefCell<Option<(PathBuf, i32, i32)>> = const { RefCell::new(None) };
    }

    extern "system" fn proc_(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        unsafe {
            if m == WM_DROPFILES {
                let d = HDROP(wp.0 as *mut _);
                let mut b = [0u16; 520];
                let n = DragQueryFileW(d, 0, Some(&mut b)) as usize;
                let mut p = POINT::default();
                let _ = DragQueryPoint(d, &mut p);
                DragFinish(d);
                RECU.with(|r| *r.borrow_mut() = Some((PathBuf::from(String::from_utf16_lossy(&b[..n])), p.x, p.y)));
                return LRESULT(0);
            }
            DefWindowProcW(h, m, wp, lp)
        }
    }

    /// Part de vert (le fond) et de blanc, en %, dans un carré de 96 px de l'écran.
    unsafe fn couleurs(x: i32, y: i32) -> (usize, usize) {
        use windows::Win32::Graphics::Gdi::*;
        let ecran = GetDC(HWND::default());
        let s = crate::Surface::new(96, 96);
        let _ = BitBlt(s.dc, 0, 0, 96, 96, ecran, x, y, SRCCOPY);
        ReleaseDC(HWND::default(), ecran);
        let px = std::slice::from_raw_parts(s.bits, 96 * 96);
        let part = |c: u32| px.iter().filter(|p| **p & 0x00FF_FFFF == c).count() * 100 / px.len();
        (part(0x0000_FF00), part(0x00FF_FFFF))
    }

    /// Vrai glissement à la souris (pendant 2 s) entre deux points d'une petite fenêtre de test :
    /// `cargo test --release glissement_reel -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn glissement_reel() {
        unsafe {
            let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            OleInitialize(None).unwrap();
            let hinst: HINSTANCE = GetModuleHandleW(None).unwrap().into();
            let c = WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(proc_), hInstance: hinst, hbrBackground: windows::Win32::Graphics::Gdi::CreateSolidBrush(COLORREF(0x0000FF00)), lpszClassName: w!("FerrisdeskEssai"), ..Default::default() };
            RegisterClassExW(&c);
            let h = CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_ACCEPTFILES, w!("FerrisdeskEssai"), w!("essai"), WS_POPUP | WS_VISIBLE, 700, 300, 500, 400, HWND::default(), HMENU::default(), hinst, None).unwrap();
            accepter(h, DROPEFFECT_MOVE, None);
            // Un raccourci dont l'icône ronde laisse voir le fond dans les coins.
            let f = std::env::temp_dir().join("ferrisdesk glisse.url");
            std::fs::write(&f, "[InternetShortcut]\r\nURL=https://example.com\r\nIconFile=C:\\Windows\\System32\\shell32.dll\r\nIconIndex=13\r\n").unwrap();
            let mut avant = POINT::default();
            let _ = GetCursorPos(&mut avant);
            let _ = SetCursorPos(800, 400);
            mouse_event(MOUSEEVENTF_LEFTDOWN, 0, 0, 0, 0);
            std::thread::sleep(Duration::from_millis(100));
            // L'appui doit être lu par la fenêtre, sinon Windows croit le bouton déjà relâché.
            let mut m = MSG::default();
            while PeekMessageW(&mut m, HWND::default(), 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&m);
            }
            let souris = std::thread::spawn(|| {
                let mut images = Vec::new();
                let mut fond = None;
                for k in 0..20 {
                    let _ = SetCursorPos(800 + k * 10, 400 + k * 10);
                    std::thread::sleep(Duration::from_millis(80));
                    let mut r = RECT::default();
                    if let Ok(i) = FindWindowW(w!("SysDragImage"), PCWSTR::null()) {
                        if IsWindowVisible(i).as_bool() && GetWindowRect(i, &mut r).is_ok() {
                            images.push((800 + k * 10, r.left, r.right));
                            // Une seule mesure, en une copie : lire l'écran pixel par pixel prend des minutes.
                            if k == 10 {
                                fond = Some(couleurs(900 - 48, 500 - 96));
                            }
                        }
                    }
                }
                mouse_event(MOUSEEVENTF_LEFTUP, 0, 0, 0, 0);
                (images, fond)
            });
            crate::stash::drag_out(h, &[f.clone()]);
            let (images, fond) = souris.join().unwrap();
            println!("(fond visible %, blanc %) autour de l'icône : {fond:?}");
            let _ = SetCursorPos(avant.x, avant.y);
            while PeekMessageW(&mut m, HWND::default(), 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&m);
            }
            let recu = RECU.with(|r| r.borrow_mut().take());
            let reste = f.exists();
            let _ = std::fs::remove_file(&f);
            refuser(h);
            let _ = DestroyWindow(h);
            println!("image visible {}/20 fois : {images:?}\nreçu : {recu:?}, fichier intact : {reste}", images.len());
            assert!(images.len() >= 15);
            assert!(fond.is_some_and(|(vert, blanc)| vert > 60 && blanc < 10), "carré opaque autour de l'icône");
            let (p, x, y) = recu.expect("rien reçu");
            assert_eq!(p.file_name(), f.file_name());
            assert!((x - 290).abs() < 5 && (y - 290).abs() < 5);
            assert!(reste);
        }
    }
}
