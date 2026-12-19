//! La réserve : un vrai dossier sur le disque, donc rien n'est perdu si
//! l'app se ferme ou plante. Déplacements faits par le shell Windows
//! (SHFileOperation), qui gère les doublons, les autres disques et l'annulation.

use std::ffi::c_void;
use std::path::{Path, PathBuf};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{ERROR_SUCCESS, HWND, SIZE};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Controls::{IImageList, ILD_TRANSPARENT};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::render::Image;

pub struct Item {
    pub path: PathBuf,
    pub name: String,
    pub icon: Option<Image>,
}

fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
    s.to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect()
}

/// Dossier de données : %LOCALAPPDATA%\Ferrisdesk. La première fois, on y reprend
/// les données de l'ancienne version (dossier « Rabat », enclos appelés « Fences »).
pub fn app_dir() -> PathBuf {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let base = PathBuf::from(std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".into()));
        let dir = base.join("Ferrisdesk");
        migrer_anciennes_donnees(&base.join("Rabat"), &dir);
        dir
    })
    .clone()
}

fn copier_dossier(de: &std::path::Path, vers: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(vers)?;
    for e in std::fs::read_dir(de)? {
        let e = e?;
        let cible = vers.join(e.file_name());
        if e.file_type()?.is_dir() {
            copier_dossier(&e.path(), &cible)?;
        } else {
            std::fs::copy(e.path(), cible)?;
        }
    }
    Ok(())
}

fn migrer_anciennes_donnees(ancien: &std::path::Path, nouveau: &std::path::Path) {
    if !nouveau.exists() && ancien.exists() {
        // Déplacement d'un coup ; si un fichier est encore ouvert, on copie à la place.
        if std::fs::rename(ancien, nouveau).is_err() {
            let _ = copier_dossier(ancien, nouveau);
        }
    }
    // Les « Fences » sont devenus des « Enclos » (même contenu, autre nom).
    if nouveau.join("Fences").exists() && !nouveau.join("Enclos").exists() {
        let _ = std::fs::rename(nouveau.join("Fences"), nouveau.join("Enclos"));
    }
    if nouveau.join("fences.json").exists() && !nouveau.join("enclos.json").exists() {
        let _ = std::fs::rename(nouveau.join("fences.json"), nouveau.join("enclos.json"));
    }
    if nouveau.join("rabat.log").exists() {
        let _ = std::fs::remove_file(nouveau.join("rabat.log"));
    }
}

/// L'icône de Ferrisdesk (ressource n° 1 de l'exe) : petite (zone de notification,
/// barre de titre) ou grande (Alt+Tab). À défaut, l'icône générique de Windows.
pub fn app_icon(petite: bool) -> HICON {
    unsafe {
        let hinst: windows::Win32::Foundation::HINSTANCE = windows::Win32::System::LibraryLoader::GetModuleHandleW(None).unwrap_or_default().into();
        let (cx, cy) = if petite { (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON)) } else { (GetSystemMetrics(SM_CXICON), GetSystemMetrics(SM_CYICON)) };
        match LoadImageW(hinst, PCWSTR(1usize as *const u16), IMAGE_ICON, cx, cy, LR_SHARED) {
            Ok(h) => HICON(h.0),
            Err(_) => LoadIconW(windows::Win32::Foundation::HINSTANCE::default(), IDI_APPLICATION).unwrap_or_default(),
        }
    }
}

pub fn stash_dir() -> PathBuf {
    let p = app_dir().join("Reserve");
    let _ = std::fs::create_dir_all(&p);
    p
}

/// Le dossier Téléchargements de l'utilisateur (même déplacé ailleurs).
pub fn telechargements_dir() -> Option<PathBuf> {
    unsafe {
        let p = SHGetKnownFolderPath(&FOLDERID_Downloads, KNOWN_FOLDER_FLAG(0), None).ok()?;
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as *const c_void));
        (!s.is_empty()).then(|| PathBuf::from(s))
    }
}

pub fn desktop_dir() -> PathBuf {
    unsafe {
        if let Ok(p) = SHGetKnownFolderPath(&FOLDERID_Desktop, KNOWN_FOLDER_FLAG(0), None) {
            let s = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0 as *const c_void));
            if !s.is_empty() {
                return PathBuf::from(s);
            }
        }
    }
    PathBuf::from(std::env::var("USERPROFILE").unwrap_or_default()).join("Desktop")
}

/// Contenu de la réserve, du plus ancien au plus récent.
pub fn list() -> Vec<PathBuf> {
    let mut v: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(stash_dir())
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .filter(|e| {
                    let n = e.file_name().to_string_lossy().to_lowercase();
                    n != "desktop.ini" && n != "thumbs.db"
                })
                .map(|e| {
                    let t = e.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
                    (t, e.path())
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v.into_iter().map(|(_, p)| p).collect()
}

/// Déplace des fichiers/dossiers vers `dest`. Renomme en cas de doublon.
pub fn move_to(hwnd: HWND, items: &[PathBuf], dest: &Path) -> bool {
    if items.is_empty() {
        return false;
    }
    let mut from: Vec<u16> = Vec::new();
    for p in items {
        from.extend(p.as_os_str().to_string_lossy().encode_utf16());
        from.push(0);
    }
    from.push(0);
    let mut to = wide(dest.as_os_str());
    to.push(0);

    let mut op = SHFILEOPSTRUCTW {
        hwnd,
        wFunc: FO_MOVE as u32,
        pFrom: PCWSTR(from.as_ptr()),
        pTo: PCWSTR(to.as_ptr()),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMMKDIR | FOF_RENAMEONCOLLISION).0 as u16,
        ..Default::default()
    };
    unsafe { SHFileOperationW(&mut op) == 0 && !op.fAnyOperationsAborted.as_bool() }
}

/// Contenu d'un dossier quelconque : dossiers d'abord, puis par nom.
/// Les fichiers cachés ou système (desktop.ini...) sont ignorés.
pub fn list_dir(dir: &Path) -> Vec<PathBuf> {
    use std::os::windows::fs::MetadataExt;
    let mut v: Vec<(bool, String, PathBuf)> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .filter_map(|e| {
                    let m = e.metadata().ok()?;
                    // 0x2 = caché, 0x4 = système
                    if m.file_attributes() & 0x6 != 0 {
                        return None;
                    }
                    Some((!m.is_dir(), e.file_name().to_string_lossy().to_lowercase(), e.path()))
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v.into_iter().map(|(_, _, p)| p).collect()
}

/// Lance un vrai glisser-déposer Windows avec ces fichiers : on peut les
/// lâcher sur le bureau, dans l'Explorateur, un autre enclos ou une appli.
/// Bloque jusqu'au lâcher. Le bouton gauche doit être enfoncé.
pub fn drag_out(hwnd: HWND, items: &[PathBuf]) {
    use windows::Win32::System::Com::IDataObject;
    use windows::Win32::System::Ole::{DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE};
    use windows::Win32::UI::Shell::Common::ITEMIDLIST;
    unsafe {
        let mut pidls: Vec<*mut ITEMIDLIST> = Vec::new();
        for p in items {
            let w = wide(p.as_os_str());
            let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
            if SHParseDisplayName(PCWSTR(w.as_ptr()), None, &mut pidl, 0, None).is_ok() && !pidl.is_null() {
                pidls.push(pidl);
            }
        }
        if !pidls.is_empty() {
            let consts: Vec<*const ITEMIDLIST> = pidls.iter().map(|p| *p as *const _).collect();
            if let Ok(arr) = SHCreateShellItemArrayFromIDLists(&consts) {
                if let Ok(data) = arr.BindToHandler::<_, IDataObject>(None, &BHID_DataObject) {
                    image_glissement(hwnd, &data, &items[0]);
                    let _ = SHDoDragDrop(hwnd, &data, None, DROPEFFECT_MOVE | DROPEFFECT_COPY | DROPEFFECT_LINK);
                }
            }
        }
        for p in pidls {
            CoTaskMemFree(Some(p as *const c_void));
        }
    }
}

/// L'image qui suit la souris : l'icône seule, sur fond transparent. Sans elle, Windows
/// fabrique un grand carré blanc autour des images qui n'ont pas de vraie miniature.
unsafe fn image_glissement(hwnd: HWND, data: &windows::Win32::System::Com::IDataObject, fichier: &Path) {
    use windows::Win32::Foundation::{COLORREF, HANDLE, POINT, SIZE};
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    let Some(icone) = file_icon(fichier) else { return };
    let t = 48 * GetDpiForWindow(hwnd).max(96) as i32 / 96;
    let mut c = crate::render::Canvas::new(t, t);
    c.draw_image(&icone, 0, 0, t, 1.0, &|_, _| true);
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: t, biHeight: -t, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() },
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    let Ok(bmp) = CreateDIBSection(HDC::default(), &bmi, DIB_RGB_COLORS, &mut bits, HANDLE::default(), 0) else { return };
    std::ptr::copy_nonoverlapping(c.px.as_ptr(), bits as *mut u32, c.px.len());
    // 0xFFFFFFFF (CLR_NONE) : pas de couleur transparente, la transparence est dans l'image.
    let image = SHDRAGIMAGE { sizeDragImage: SIZE { cx: t, cy: t }, ptOffset: POINT { x: t / 2, y: t / 2 }, hbmpDragImage: bmp, crColorKey: COLORREF(0xFFFF_FFFF) };
    let pose = CoCreateInstance::<_, IDragSourceHelper>(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER).and_then(|h| h.InitializeFromBitmap(&image, data));
    // En cas de réussite, l'image appartient à Windows.
    if let Err(e) = pose {
        let _ = DeleteObject(bmp);
        crate::journal::log(&format!("Glisser-déposer : image non posée ({e})"));
    }
}

/// Boîte « Choisir un dossier » de Windows.
pub fn pick_folder(hwnd: HWND, title: &str) -> Option<PathBuf> {
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
    unsafe {
        let dlg: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let opts = dlg.GetOptions().ok()?;
        let _ = dlg.SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM);
        let t: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
        let _ = dlg.SetTitle(PCWSTR(t.as_ptr()));
        dlg.Show(hwnd).ok()?;
        let item = dlg.GetResult().ok()?;
        let p = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as *const c_void));
        (!s.is_empty()).then(|| PathBuf::from(s))
    }
}

/// Boîte « Ouvrir un fichier » de Windows, limitée à un type (ex. « *.ics »).
pub fn pick_file(hwnd: HWND, title: &str, kind: &str, pattern: &str) -> Option<PathBuf> {
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    unsafe {
        let dlg: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let t: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
        let n: Vec<u16> = kind.encode_utf16().chain(std::iter::once(0)).collect();
        let p: Vec<u16> = pattern.encode_utf16().chain(std::iter::once(0)).collect();
        let _ = dlg.SetTitle(PCWSTR(t.as_ptr()));
        let _ = dlg.SetFileTypes(&[COMDLG_FILTERSPEC { pszName: PCWSTR(n.as_ptr()), pszSpec: PCWSTR(p.as_ptr()) }]);
        dlg.Show(hwnd).ok()?;
        let item = dlg.GetResult().ok()?;
        let s = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let out = s.to_string().unwrap_or_default();
        CoTaskMemFree(Some(s.0 as *const c_void));
        (!out.is_empty()).then(|| PathBuf::from(out))
    }
}

pub fn open(path: &Path) {
    let p = wide(path.as_os_str());
    unsafe {
        ShellExecuteW(HWND::default(), w!("open"), PCWSTR(p.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
    }
}

pub fn reveal(path: &Path) {
    let args = wide(std::ffi::OsStr::new(&format!("/select,\"{}\"", path.display())));
    unsafe {
        ShellExecuteW(HWND::default(), w!("open"), w!("explorer.exe"), PCWSTR(args.as_ptr()), PCWSTR::null(), SW_SHOWNORMAL);
    }
}

// ---------------------------------------------------------------------------
// Icônes

pub fn load_item(path: PathBuf) -> Item {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    // Les raccourcis s'affichent sans « .lnk », comme sur le bureau.
    let name = name.strip_suffix(".lnk").or_else(|| name.strip_suffix(".url")).unwrap_or(&name).to_string();
    let icon = file_icon(&path);
    Item { path, name, icon }
}

fn file_icon(path: &Path) -> Option<Image> {
    let p = wide(path.as_os_str());
    unsafe {
        let mut sfi = SHFILEINFOW::default();
        let r = SHGetFileInfoW(
            PCWSTR(p.as_ptr()),
            FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&mut sfi),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_SYSICONINDEX,
        );
        if r != 0 {
            // Icône 48 px (taille « très grandes icônes » du système).
            if let Ok(list) = SHGetImageList::<IImageList>(SHIL_EXTRALARGE as i32) {
                if let Ok(h) = list.GetIcon(sfi.iIcon, ILD_TRANSPARENT.0) {
                    let img = icon_to_image(h);
                    let _ = DestroyIcon(h);
                    if img.is_some() {
                        return img;
                    }
                }
            }
        }
        let mut sfi = SHFILEINFOW::default();
        SHGetFileInfoW(
            PCWSTR(p.as_ptr()),
            FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&mut sfi),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        );
        if sfi.hIcon.is_invalid() {
            return None;
        }
        let img = icon_to_image(sfi.hIcon);
        let _ = DestroyIcon(sfi.hIcon);
        img
    }
}

/// `id` est-il une appli du menu Démarrer (qu'on peut donc lancer) ?
pub(crate) fn appli_existe(id: &str) -> bool {
    let p = wide(std::ffi::OsStr::new(&format!("shell:AppsFolder\\{id}")));
    !id.is_empty() && unsafe { SHCreateItemFromParsingName::<_, _, IShellItemImageFactory>(PCWSTR(p.as_ptr()), None) }.is_ok()
}

/// L'icône d'une appli du Store (par son identifiant), celle du menu Démarrer : sa fenêtre,
/// tenue par Windows (ApplicationFrameHost), n'en donne aucune.
pub(crate) fn icone_appli(id: &str) -> Option<Image> {
    let p = wide(std::ffi::OsStr::new(&format!("shell:AppsFolder\\{id}")));
    unsafe {
        let f: IShellItemImageFactory = SHCreateItemFromParsingName(PCWSTR(p.as_ptr()), None).ok()?;
        let bmp = f.GetImage(SIZE { cx: 48, cy: 48 }, SIIGBF_ICONONLY).ok()?;
        let mut bm = BITMAP::default();
        GetObjectW(bmp, std::mem::size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as *mut c_void));
        let (w, h) = (bm.bmWidth, bm.bmHeight.abs());
        let dc = GetDC(HWND::default());
        let px = bitmap_bits(dc, bmp, w, h); // déjà prémultipliée
        ReleaseDC(HWND::default(), dc);
        let _ = DeleteObject(bmp);
        (w > 0 && h > 0 && px.iter().any(|p| p >> 24 != 0)).then_some(Image { w, h, px })
    }
}

unsafe fn bitmap_bits(dc: HDC, bmp: HBITMAP, w: i32, h: i32) -> Vec<u32> {
    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut buf = vec![0u32; (w * h) as usize];
    GetDIBits(dc, bmp, 0, h as u32, Some(buf.as_mut_ptr() as *mut c_void), &mut bmi, DIB_RGB_COLORS);
    buf
}

pub(crate) unsafe fn icon_to_image(h: HICON) -> Option<Image> {
    let mut ii = ICONINFO::default();
    GetIconInfo(h, &mut ii).ok()?;
    let mut bm = BITMAP::default();
    let color = if ii.hbmColor.is_invalid() { ii.hbmMask } else { ii.hbmColor };
    GetObjectW(color, std::mem::size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as *mut c_void));
    let (w, hgt) = (bm.bmWidth, bm.bmHeight);
    let dc = GetDC(HWND::default());
    let mut px = bitmap_bits(dc, color, w, hgt);
    let has_alpha = px.iter().any(|p| p >> 24 != 0);
    if !has_alpha {
        // Vieille icône sans canal alpha : on se sert du masque.
        let mask = bitmap_bits(dc, ii.hbmMask, w, hgt);
        for (p, m) in px.iter_mut().zip(mask) {
            *p = if m & 0x00FF_FFFF != 0 { 0 } else { *p | 0xFF00_0000 };
        }
    } else {
        for p in px.iter_mut() {
            let a = *p >> 24;
            let pm = |sh: u32| (((*p >> sh) & 255) * a / 255) << sh;
            *p = (a << 24) | pm(16) | pm(8) | pm(0);
        }
    }
    ReleaseDC(HWND::default(), dc);
    if !ii.hbmColor.is_invalid() {
        let _ = DeleteObject(ii.hbmColor);
    }
    if !ii.hbmMask.is_invalid() {
        let _ = DeleteObject(ii.hbmMask);
    }
    (w > 0 && hgt > 0).then_some(Image { w, h: hgt, px })
}

// ---------------------------------------------------------------------------
// Démarrage avec Windows (clé Run de l'utilisateur, pas besoin d'admin)

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const VALUE: PCWSTR = w!("Ferrisdesk");

fn with_run_key<R>(f: impl FnOnce(HKEY) -> R) -> Option<R> {
    unsafe {
        let mut hk = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, RUN_KEY, 0, KEY_READ | KEY_WRITE, &mut hk) != ERROR_SUCCESS {
            return None;
        }
        let r = f(hk);
        let _ = RegCloseKey(hk);
        Some(r)
    }
}

/// L'ancienne version se lançait avec Windows sous le nom « Rabat » : si c'est le
/// cas, on remplace cette entrée par celle de Ferrisdesk (même choix de l'utilisateur).
pub fn migrer_demarrage() {
    with_run_key(|hk| unsafe {
        let ancien = w!("Rabat");
        if RegQueryValueExW(hk, ancien, None, None, None, None) == ERROR_SUCCESS {
            let _ = RegDeleteValueW(hk, ancien);
            let exe = std::env::current_exe().unwrap_or_default();
            let cmd = wide(std::ffi::OsStr::new(&format!("\"{}\"", exe.display())));
            let bytes = std::slice::from_raw_parts(cmd.as_ptr() as *const u8, cmd.len() * 2);
            let _ = RegSetValueExW(hk, VALUE, 0, REG_SZ, Some(bytes));
        }
    });
}

pub fn autostart_enabled() -> bool {
    with_run_key(|hk| unsafe { RegQueryValueExW(hk, VALUE, None, None, None, None) == ERROR_SUCCESS }).unwrap_or(false)
}

/// Ferrisdesk se lancera vraiment avec Windows : l'entrée existe, et elle n'a pas été
/// désactivée dans le Gestionnaire des tâches (premier octet impair).
pub fn autostart_actif() -> bool {
    let mut b = [0u8; 12];
    let mut n = b.len() as u32;
    let cle = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run");
    let lu = unsafe { RegGetValueW(HKEY_CURRENT_USER, cle, VALUE, RRF_RT_REG_BINARY, None, Some(b.as_mut_ptr() as *mut c_void), Some(&mut n)) };
    autostart_enabled() && !(lu == ERROR_SUCCESS && b[0] & 1 == 1)
}

pub fn set_autostart(on: bool) {
    with_run_key(|hk| unsafe {
        if on {
            let exe = std::env::current_exe().unwrap_or_default();
            let cmd = wide(std::ffi::OsStr::new(&format!("\"{}\"", exe.display())));
            let bytes = std::slice::from_raw_parts(cmd.as_ptr() as *const u8, cmd.len() * 2);
            let _ = RegSetValueExW(hk, VALUE, 0, REG_SZ, Some(bytes));
        } else {
            let _ = RegDeleteValueW(hk, VALUE);
        }
    });
}

// ---------------------------------------------------------------------------
// Clic droit sur le bureau vide (clé de l'utilisateur, pas besoin d'admin)

const CLE_BUREAU: &str = "Software\\Classes\\DesktopBackground\\Shell\\Ferrisdesk";

/// Ajoute « Réglages de Ferrisdesk » au menu du bureau, ou l'enlève. Réécrit à chaque
/// démarrage, car le programme a pu changer de dossier et l'utilisateur de langue.
pub fn menu_bureau(on: bool) {
    static FAIT: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
    let exe = std::env::current_exe().unwrap_or_default().display().to_string();
    let texte = crate::i18n::tr("Réglages de Ferrisdesk", "Ferrisdesk settings");
    let voulu = if on { format!("{texte}|{exe}") } else { String::new() };
    let Ok(mut fait) = FAIT.lock() else { return };
    if fait.as_deref() == Some(voulu.as_str()) {
        return;
    }
    let cle = |s: &str| wide(std::ffi::OsStr::new(s));
    let ok = unsafe {
        if on {
            let commande = format!("{CLE_BUREAU}\\command");
            [
                (CLE_BUREAU, "MUIVerb", texte.to_string()),
                (CLE_BUREAU, "Icon", format!("\"{exe}\",0")),
                (CLE_BUREAU, "Position", "Bottom".to_string()),
                (commande.as_str(), "", format!("\"{exe}\" --reglages")),
            ]
            .iter()
            .all(|(c, nom, v)| {
                let (c, nom, v) = (cle(c), cle(nom), cle(v));
                RegSetKeyValueW(HKEY_CURRENT_USER, PCWSTR(c.as_ptr()), PCWSTR(nom.as_ptr()), REG_SZ.0, Some(v.as_ptr() as *const c_void), (v.len() * 2) as u32) == ERROR_SUCCESS
            })
        } else {
            let c = cle(CLE_BUREAU);
            let r = RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(c.as_ptr()));
            r == ERROR_SUCCESS || r == windows::Win32::Foundation::ERROR_FILE_NOT_FOUND
        }
    };
    if ok {
        *fait = Some(voulu);
    } else {
        crate::journal::log("Menu du bureau : clé de registre non modifiée");
    }
}

// ---------------------------------------------------------------------------
// Ancien fichier de réglages (lu une seule fois, pour reprendre les valeurs)

pub fn load_setting(key: &str) -> Option<String> {
    let txt = std::fs::read_to_string(app_dir().join("reglages.txt")).ok()?;
    txt.lines().find_map(|l| l.strip_prefix(&format!("{key}=")).map(str::to_string))
}
