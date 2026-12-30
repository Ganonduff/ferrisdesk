//! Ce qui a été copié : textes, images et fichiers, pour l'onglet Presse-papiers de l'îlot.
//!
//! Tout reste en mémoire. Seul ce qu'on épingle va sur le disque (et le reste aussi, si
//! l'option est activée), chiffré avec la clé que Windows garde pour ce compte : un autre
//! compte, ou ce disque dans un autre PC, n'y lit rien.
//!
//! Le presse-papiers est lu dans un fil à part : une grande image prend du temps à compresser.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use windows::core::{w, PCWSTR};
use windows::Graphics::Imaging::*;
use windows::Storage::Streams::{DataReader, DataWriter, InMemoryRandomAccessStream};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPT_INTEGER_BLOB};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::applis::simplifier;
use crate::i18n::tr;
use crate::render::Image;
use crate::{config, journal, stash};

const CF_BITMAP: u32 = 2;
const CF_DIB: u32 = 8;
const CF_UNICODETEXT: u32 = 13;
const CF_HDROP: u32 = 15;
/// Ce qu'on garde, sans compter les épinglées.
pub const MAX: usize = 50;
const MAX_IMAGES: usize = 80 << 20;
const MAX_TEXTE: usize = 1_000_000;
/// Côté des vignettes.
const VIGNETTE: u32 = 96;

#[derive(Clone, PartialEq, Debug)]
pub enum Contenu {
    Texte(Arc<str>),
    /// Fichier PNG entier, et ses dimensions.
    Image(Arc<Vec<u8>>, u32, u32),
    Fichiers(Arc<Vec<PathBuf>>),
}

#[derive(Clone)]
pub struct Copie {
    pub id: u64,
    pub contenu: Contenu,
    /// Secondes depuis 1970.
    pub quand: u64,
    pub epinglee: bool,
    /// Vient d'un outil de capture d'écran.
    pub capture: bool,
    /// L'image en petit, ou l'icône du fichier.
    pub vignette: Option<Arc<Image>>,
    /// Première ligne à montrer, et de quoi chercher.
    pub titre: Arc<str>,
    cherche: Arc<str>,
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Filtre {
    #[default]
    Tout,
    Textes,
    Images,
    Fichiers,
}

/// Sur le disque : la liste, sans les images (chacune a son fichier).
#[derive(Serialize, Deserialize)]
struct Fiche {
    id: u64,
    quand: u64,
    epinglee: bool,
    capture: bool,
    #[serde(default)]
    texte: Option<String>,
    #[serde(default)]
    image: Option<(u32, u32)>,
    #[serde(default)]
    fichiers: Vec<PathBuf>,
}

/// De la plus récente à la plus ancienne.
static COPIES: Mutex<Vec<Copie>> = Mutex::new(Vec::new());
/// Le contenu qu'on a posé nous-mêmes (numéro donné par Windows).
static A_NOUS: AtomicU32 = AtomicU32::new(0);
static DERNIER_ID: AtomicU64 = AtomicU64::new(0);
/// La liste du disque a été relue : on peut l'écrire sans rien perdre.
static LUE: AtomicBool = AtomicBool::new(false);
/// Une lecture, une écriture à la fois.
static LECTURE: Mutex<()> = Mutex::new(());
static ECRITURE: Mutex<()> = Mutex::new(());

fn copies() -> MutexGuard<'static, Vec<Copie>> {
    COPIES.lock().unwrap_or_else(|e| e.into_inner())
}

fn maintenant() -> Duration {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default()
}

fn nouvel_id() -> u64 {
    let t = maintenant().as_millis() as u64;
    let avant = DERNIER_ID.fetch_max(t, Ordering::Relaxed);
    if avant >= t { DERNIER_ID.fetch_add(1, Ordering::Relaxed) + 1 } else { t }
}

impl Copie {
    fn nouvelle(contenu: Contenu, capture: bool, vignette: Option<Arc<Image>>) -> Self {
        let (titre, cherche) = match &contenu {
            Contenu::Texte(t) => {
                let debut: String = t.trim_start().chars().take(400).collect();
                let debut: String = debut.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(160).collect();
                (debut, simplifier(&t.chars().take(20_000).collect::<String>()))
            }
            Contenu::Image(..) => {
                let t = if capture { tr("Capture d'écran", "Screenshot") } else { tr("Image copiée", "Copied image") };
                (t.to_string(), simplifier(t))
            }
            Contenu::Fichiers(f) => {
                let nom = |p: &PathBuf| p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned());
                let tous: Vec<String> = f.iter().map(nom).collect();
                let plus = if tous.len() > 1 { format!("  +{}", tous.len() - 1) } else { String::new() };
                (format!("{}{plus}", tous.first().cloned().unwrap_or_default()), simplifier(&tous.join("\n")))
            }
        };
        Self { id: nouvel_id(), contenu, quand: maintenant().as_secs(), epinglee: false, capture, vignette, titre: titre.into(), cherche: cherche.into() }
    }

    /// Une adresse web, seule.
    pub fn lien(&self) -> Option<&str> {
        let Contenu::Texte(t) = &self.contenu else { return None };
        let t = t.trim();
        let web = ["https://", "http://"].iter().any(|d| t.len() > d.len() && t.get(..d.len()).is_some_and(|x| x.eq_ignore_ascii_case(d)));
        (web && t.len() < 2000 && !t.contains(|c: char| c.is_whitespace() || c.is_control() || c == '"')).then_some(t)
    }

    /// Une couleur écrite « #f80 » ou « #ff8800 ».
    pub fn couleur(&self) -> Option<[u8; 3]> {
        let Contenu::Texte(t) = &self.contenu else { return None };
        let h = t.trim().strip_prefix('#')?;
        if !h.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let v = u32::from_str_radix(h, 16).ok()?;
        match h.len() {
            3 => Some([(v >> 8 & 15) as u8 * 17, (v >> 4 & 15) as u8 * 17, (v & 15) as u8 * 17]),
            6 => Some([(v >> 16) as u8, (v >> 8) as u8, v as u8]),
            _ => None,
        }
    }

    /// Quand, et quoi : « 5 min · 1920 × 1080 ».
    pub fn detail(&self) -> String {
        let quoi = match &self.contenu {
            Contenu::Texte(t) => {
                let n = t.chars().count();
                format!("{n} {}", if n > 1 { tr("caractères", "characters") } else { tr("caractère", "character") })
            }
            Contenu::Image(_, w, h) => format!("{w} × {h}"),
            Contenu::Fichiers(f) => f.first().and_then(|p| p.parent()).map(|p| p.display().to_string()).unwrap_or_default(),
        };
        format!("{} · {quoi}", depuis(maintenant().as_secs().saturating_sub(self.quand)))
    }

    fn convient(&self, f: Filtre) -> bool {
        match f {
            Filtre::Tout => true,
            Filtre::Textes => matches!(self.contenu, Contenu::Texte(_)),
            Filtre::Images => matches!(self.contenu, Contenu::Image(..)),
            Filtre::Fichiers => matches!(self.contenu, Contenu::Fichiers(_)),
        }
    }
}

fn depuis(s: u64) -> String {
    match s {
        0..=59 => tr("à l'instant", "just now").into(),
        60..=3599 => format!("{} min", s / 60),
        3600..=86_399 => format!("{} h", s / 3600),
        _ => format!("{} {}", s / 86_400, tr("j", "d")),
    }
}

/// Ce qui correspond, les épinglées d'abord.
pub fn liste(f: Filtre, cherche: &str) -> Vec<Copie> {
    let mots: Vec<String> = simplifier(cherche).split_whitespace().map(String::from).collect();
    let mut v: Vec<Copie> = copies().iter().filter(|c| c.convient(f) && mots.iter().all(|m| c.cherche.contains(m.as_str()))).cloned().collect();
    v.sort_by_key(|c| !c.epinglee);
    v
}

pub fn une(id: u64) -> Option<Copie> {
    copies().iter().find(|c| c.id == id).cloned()
}

pub fn retirer(id: u64) {
    copies().retain(|c| c.id != id);
    sauver();
}

pub fn epingler(id: u64) {
    if let Some(c) = copies().iter_mut().find(|c| c.id == id) {
        c.epinglee = !c.epinglee;
    }
    sauver();
}

/// Oublie tout, sauf les épinglées.
pub fn vider() {
    copies().retain(|c| c.epinglee);
    sauver();
}

/// Ajoute en tête. Une copie qu'on avait déjà y remonte, et garde son épingle.
fn ajouter(mut n: Copie) -> u64 {
    let mut l = copies();
    if let Some(p) = l.iter().position(|c| c.contenu == n.contenu) {
        let ancienne = l.remove(p);
        (n.id, n.epinglee, n.capture) = (ancienne.id, ancienne.epinglee, ancienne.capture || n.capture);
    }
    let id = n.id;
    l.insert(0, n);
    let (mut nombre, mut octets) = (0, 0);
    l.retain(|c| {
        if c.epinglee {
            return true;
        }
        nombre += 1;
        if let Contenu::Image(p, ..) = &c.contenu {
            octets += p.len();
        }
        // (La dernière reste toujours, même énorme.)
        nombre == 1 || (nombre <= MAX && octets <= MAX_IMAGES)
    });
    id
}

// ---------------------------------------------------------------------------
// Lire le presse-papiers

/// Le presse-papiers a changé : le lit dans un fil à part, puis envoie `msg` à cette fenêtre,
/// avec le numéro de la copie. Rien si elle est à nous, ou marquée confidentielle.
pub fn lire(hwnd: HWND, msg: u32) {
    let h = hwnd.0 as isize;
    std::thread::spawn(move || {
        let _une = LECTURE.lock();
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        if let Some(c) = lue() {
            let id = ajouter(c);
            sauver();
            unsafe {
                let _ = PostMessageW(HWND(h as *mut c_void), msg, WPARAM(id as usize), LPARAM(0));
            }
        }
    });
}

enum Brut {
    Texte(String),
    Png(Vec<u8>),
    Points(Vec<u8>, u32, u32),
    Fichiers(Vec<PathBuf>),
}

fn lue() -> Option<Copie> {
    let (brut, capture) = unsafe {
        // Une autre appli peut l'avoir ouvert un instant.
        let mut essais = 0;
        while OpenClipboard(HWND::default()).is_err() {
            essais += 1;
            if essais > 25 {
                return None;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let b = if A_NOUS.load(Ordering::Relaxed) == GetClipboardSequenceNumber() || confidentiel() { None } else { brut() };
        let auteur = GetClipboardOwner().map(|h| crate::mosaique::programme(h.0 as isize)).unwrap_or_default();
        let _ = CloseClipboard();
        (b?, ["snip", "screenclip", "screensketch", "sharex", "greenshot", "lightshot", "flameshot"].iter().any(|n| auteur.contains(n)))
    };
    match brut {
        Brut::Texte(t) => Some(Copie::nouvelle(Contenu::Texte(t.into()), false, None)),
        Brut::Fichiers(f) => {
            let icone = stash::load_item(f[0].clone()).icon.map(Arc::new);
            Some(Copie::nouvelle(Contenu::Fichiers(Arc::new(f)), false, icone))
        }
        Brut::Png(p) => image(p, capture),
        Brut::Points(b, w, h) => image(en_png(&b, w, h).ok()?, capture),
    }
}

fn image(png: Vec<u8>, capture: bool) -> Option<Copie> {
    let (w, h) = dimensions(&png)?;
    let v = vignette(&png);
    Some(Copie::nouvelle(Contenu::Image(Arc::new(png), w, h), capture, v))
}

/// Les gestionnaires de mots de passe marquent leurs copies pour qu'on ne les garde pas.
unsafe fn confidentiel() -> bool {
    let marque = |nom: PCWSTR| {
        let f = RegisterClipboardFormatW(nom);
        (f != 0 && IsClipboardFormatAvailable(f).is_ok()).then_some(f)
    };
    marque(w!("ExcludeClipboardContentFromMonitorProcessing")).is_some()
        || marque(w!("Clipboard Viewer Ignore")).is_some()
        // (Un nombre : 0 pour « ne pas garder ».)
        || marque(w!("CanIncludeInClipboardHistory")).is_some_and(|f| octets(f).is_none_or(|b| b.iter().take(4).all(|x| *x == 0)))
}

unsafe fn octets(format: u32) -> Option<Vec<u8>> {
    let g = HGLOBAL(GetClipboardData(format).ok()?.0);
    let p = GlobalLock(g) as *const u8;
    if p.is_null() {
        return None;
    }
    let v = std::slice::from_raw_parts(p, GlobalSize(g)).to_vec();
    let _ = GlobalUnlock(g);
    Some(v)
}

unsafe fn brut() -> Option<Brut> {
    let a = |f: u32| f != 0 && IsClipboardFormatAvailable(f).is_ok();
    if a(CF_HDROP) {
        let d = HDROP(GetClipboardData(CF_HDROP).ok()?.0);
        let mut v = Vec::new();
        for i in 0..DragQueryFileW(d, u32::MAX, None).min(500) {
            let mut b = vec![0u16; DragQueryFileW(d, i, None) as usize + 1];
            let n = DragQueryFileW(d, i, Some(&mut b)) as usize;
            v.push(PathBuf::from(String::from_utf16_lossy(&b[..n])));
        }
        return (!v.is_empty()).then_some(Brut::Fichiers(v));
    }
    // (Un tableur donne aussi une image de ses cellules : le texte passe avant.)
    if a(CF_UNICODETEXT) {
        let b = octets(CF_UNICODETEXT)?;
        let t: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|c| *c != 0).take(MAX_TEXTE + 1).collect();
        // Trop long : mieux vaut ne pas le garder que le couper.
        let t = if t.len() > MAX_TEXTE { String::new() } else { String::from_utf16_lossy(&t) };
        return (!t.trim().is_empty()).then_some(Brut::Texte(t));
    }
    let png = RegisterClipboardFormatW(w!("PNG"));
    if a(png) {
        if let Some(b) = octets(png).filter(|b| b.starts_with(b"\x89PNG")) {
            return Some(Brut::Png(b));
        }
    }
    if !a(CF_BITMAP) {
        return None;
    }
    let hb = HBITMAP(GetClipboardData(CF_BITMAP).ok()?.0);
    let mut bm = BITMAP::default();
    GetObjectW(hb, std::mem::size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as *mut c_void));
    let (l, h) = (bm.bmWidth, bm.bmHeight.abs());
    if l <= 0 || h <= 0 || l as i64 * h as i64 > 80_000_000 {
        return None;
    }
    let mut px = vec![0u8; l as usize * h as usize * 4];
    let mut bi = entete(l, -h);
    let dc = GetDC(HWND::default());
    let n = GetDIBits(dc, hb, 0, h as u32, Some(px.as_mut_ptr() as *mut c_void), &mut bi, DIB_RGB_COLORS);
    ReleaseDC(HWND::default(), dc);
    px.chunks_exact_mut(4).for_each(|p| p[3] = 255);
    (n == h).then_some(Brut::Points(px, l as u32, h as u32))
}

/// Image de 32 bits par point (hauteur négative : de haut en bas).
fn entete(w: i32, h: i32) -> BITMAPINFO {
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: h, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() },
        ..Default::default()
    }
}

// ---------------------------------------------------------------------------
// Images (à appeler hors du fil de l'interface)

fn en_png(px: &[u8], w: u32, h: u32) -> windows::core::Result<Vec<u8>> {
    let s = InMemoryRandomAccessStream::new()?;
    let e = BitmapEncoder::CreateAsync(BitmapEncoder::PngEncoderId()?, &s)?.get()?;
    e.SetPixelData(BitmapPixelFormat::Bgra8, BitmapAlphaMode::Ignore, w, h, 96.0, 96.0, px)?;
    e.FlushAsync()?.get()?;
    let n = s.Size()? as u32;
    let r = DataReader::CreateDataReader(&s.GetInputStreamAt(0)?)?;
    r.LoadAsync(n)?.get()?;
    let mut v = vec![0u8; n as usize];
    r.ReadBytes(&mut v)?;
    Ok(v)
}

/// Largeur et hauteur écrites au début d'un PNG.
fn dimensions(png: &[u8]) -> Option<(u32, u32)> {
    let n = |i: usize| png.get(i..i + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]));
    let (w, h) = (n(16)?, n(20)?);
    (png.starts_with(b"\x89PNG") && w > 0 && h > 0 && w as u64 * h as u64 <= 80_000_000).then_some((w, h))
}

/// Les points de l'image (bleu, vert, rouge, opacité prémultipliée), ramenés à cette taille.
fn decoder(png: &[u8], w: u32, h: u32) -> windows::core::Result<Vec<u8>> {
    let s = InMemoryRandomAccessStream::new()?;
    let e = DataWriter::CreateDataWriter(&s)?;
    e.WriteBytes(png)?;
    e.StoreAsync()?.get()?;
    e.FlushAsync()?.get()?;
    s.Seek(0)?;
    let d = BitmapDecoder::CreateAsync(&s)?.get()?;
    let t = BitmapTransform::new()?;
    t.SetScaledWidth(w)?;
    t.SetScaledHeight(h)?;
    t.SetInterpolationMode(BitmapInterpolationMode::Fant)?;
    let p = d.GetPixelDataTransformedAsync(BitmapPixelFormat::Bgra8, BitmapAlphaMode::Premultiplied, &t, ExifOrientationMode::IgnoreExifOrientation, ColorManagementMode::DoNotColorManage)?.get()?;
    Ok(p.DetachPixelData()?.to_vec())
}

/// Le milieu de l'image, en carré.
fn vignette(png: &[u8]) -> Option<Arc<Image>> {
    let (w, h) = dimensions(png)?;
    let e = VIGNETTE as f64 / w.min(h) as f64;
    // (Une image toute en longueur ne doit pas donner une vignette géante.)
    let taille = |n: u32| ((n as f64 * e).round() as u32).clamp(VIGNETTE, VIGNETTE * 40);
    let (vw, vh) = (taille(w), taille(h));
    let b = decoder(png, vw, vh).ok()?;
    let (x0, y0) = ((vw - VIGNETTE) / 2, (vh - VIGNETTE) / 2);
    let mut px = Vec::with_capacity((VIGNETTE * VIGNETTE) as usize);
    for y in y0..y0 + VIGNETTE {
        for x in x0..x0 + VIGNETTE {
            let i = ((y * vw + x) * 4) as usize;
            px.push(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?));
        }
    }
    Some(Arc::new(Image { w: VIGNETTE as i32, h: VIGNETTE as i32, px }))
}

// ---------------------------------------------------------------------------
// Remettre dans le presse-papiers

/// Remplace le contenu du presse-papiers. Vrai si c'est fait.
fn poser(hwnd: HWND, contenu: &[(u32, Vec<u8>)]) -> bool {
    unsafe {
        if OpenClipboard(hwnd).is_err() {
            return false;
        }
        let _ = EmptyClipboard();
        let mut ok = false;
        for (f, b) in contenu {
            let Ok(g) = GlobalAlloc(GMEM_MOVEABLE, b.len().max(1)) else { continue };
            let p = GlobalLock(g) as *mut u8;
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(b.as_ptr(), p, b.len());
                let _ = GlobalUnlock(g);
                ok |= SetClipboardData(*f, HANDLE(g.0)).is_ok();
            }
        }
        let _ = CloseClipboard();
        A_NOUS.store(GetClipboardSequenceNumber(), Ordering::Relaxed);
        ok
    }
}

fn utf16(t: &str) -> Vec<u8> {
    t.encode_utf16().chain(std::iter::once(0)).flat_map(u16::to_le_bytes).collect()
}

/// Remet cette copie dans le presse-papiers, et en tête de liste.
pub fn remettre(hwnd: HWND, id: u64) -> bool {
    let Some(c) = une(id) else { return false };
    let v = match &c.contenu {
        Contenu::Texte(t) => vec![(CF_UNICODETEXT, utf16(t))],
        Contenu::Fichiers(f) => {
            // DROPFILES : où commencent les noms, un point et deux drapeaux (le dernier : UTF-16).
            let mut b: Vec<u8> = [20u32, 0, 0, 0, 1].iter().flat_map(|n| n.to_le_bytes()).collect();
            for p in f.iter() {
                b.extend(utf16(&p.to_string_lossy()));
            }
            b.extend([0, 0]);
            // 1 : copier (coller ne doit pas déplacer les fichiers).
            vec![(CF_HDROP, b), (unsafe { RegisterClipboardFormatW(w!("Preferred DropEffect")) }, 1u32.to_le_bytes().to_vec())]
        }
        Contenu::Image(png, w, h) => {
            let (p, w, h) = (png.clone(), *w, *h);
            let points = std::thread::spawn(move || {
                unsafe {
                    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                }
                decoder(&p, w, h)
            });
            let Ok(Ok(px)) = points.join() else { return false };
            vec![(unsafe { RegisterClipboardFormatW(w!("PNG")) }, png.to_vec()), (CF_DIB, dib(&px, w, h))]
        }
    };
    if !poser(hwnd, &v) {
        return false;
    }
    let mut l = copies();
    if let Some(p) = l.iter().position(|c| c.id == id) {
        let mut c = l.remove(p);
        c.quand = maintenant().as_secs();
        l.insert(0, c);
    }
    drop(l);
    sauver();
    true
}

/// L'image pour les applis qui ne lisent pas le PNG : de bas en haut, sur fond blanc.
fn dib(px: &[u8], w: u32, h: u32) -> Vec<u8> {
    let e = entete(w as i32, h as i32).bmiHeader;
    let mut b = Vec::with_capacity(px.len() + 40);
    b.extend_from_slice(unsafe { std::slice::from_raw_parts(&e as *const _ as *const u8, 40) });
    for l in px.chunks_exact(w as usize * 4).rev() {
        for p in l.chunks_exact(4) {
            let blanc = 255 - p[3];
            b.extend([p[0].saturating_add(blanc), p[1].saturating_add(blanc), p[2].saturating_add(blanc), 255]);
        }
    }
    b
}

// ---------------------------------------------------------------------------
// Sur le disque

fn dossier() -> PathBuf {
    stash::app_dir().join("Copies")
}

/// Les fichiers à glisser ou à ouvrir : ceux copiés, ou l'image écrite dans un vrai fichier.
/// (Elle y reste un jour : l'appli qui la reçoit peut la lire plus tard.)
pub fn fichiers(id: u64) -> Option<Vec<PathBuf>> {
    let c = une(id)?;
    match &c.contenu {
        Contenu::Texte(_) => None,
        Contenu::Fichiers(f) => Some(f.iter().filter(|p| p.exists()).cloned().collect::<Vec<_>>()).filter(|v| !v.is_empty()),
        Contenu::Image(png, ..) => {
            let d = dossier().join("Images");
            std::fs::create_dir_all(&d).ok()?;
            let nom = if c.capture { tr("Capture", "Screenshot") } else { "Image" };
            let p = d.join(format!("{nom} {}.png", c.id));
            if !p.exists() {
                std::fs::write(&p, png.as_slice()).ok()?;
            }
            Some(vec![p])
        }
    }
}

fn chiffrer(b: &[u8], sens: bool) -> Option<Vec<u8>> {
    let e = CRYPT_INTEGER_BLOB { cbData: b.len() as u32, pbData: b.as_ptr() as *mut u8 };
    let mut s = CRYPT_INTEGER_BLOB::default();
    unsafe {
        const SANS_FENETRE: u32 = 1; // CRYPTPROTECT_UI_FORBIDDEN
        if sens {
            CryptProtectData(&e, PCWSTR::null(), None, None, None, SANS_FENETRE, &mut s).ok()?;
        } else {
            CryptUnprotectData(&e, None, None, None, None, SANS_FENETRE, &mut s).ok()?;
        }
        let v = std::slice::from_raw_parts(s.pbData, s.cbData as usize).to_vec();
        let _ = LocalFree(HLOCAL(s.pbData as *mut c_void));
        Some(v)
    }
}

/// D'abord à côté, puis à sa place : une coupure ne laisse pas un fichier à moitié écrit.
fn ecrire(p: &Path, b: &[u8]) -> std::io::Result<()> {
    let t = p.with_extension("tmp");
    std::fs::write(&t, b)?;
    std::fs::rename(&t, p)
}

/// Écrit ce qui doit rester : les épinglées, et le reste si l'option le demande.
fn sauver() {
    if LUE.load(Ordering::Acquire) {
        std::thread::spawn(|| {
            let _une = ECRITURE.lock();
            sauver_ici();
        });
    }
}

fn sauver_ici() {
    if !LUE.load(Ordering::Acquire) {
        return;
    }
    let tout = config::get().presse_garder;
    let l: Vec<Copie> = copies().iter().filter(|c| tout || c.epinglee).cloned().collect();
    let d = dossier();
    if l.is_empty() && !d.join("liste.bin").exists() {
        return;
    }
    let _ = std::fs::create_dir_all(&d);
    let mut gardes = Vec::new();
    let mut fiches = Vec::new();
    for c in &l {
        let mut f = Fiche { id: c.id, quand: c.quand, epinglee: c.epinglee, capture: c.capture, texte: None, image: None, fichiers: Vec::new() };
        match &c.contenu {
            Contenu::Texte(t) => f.texte = Some(t.to_string()),
            Contenu::Fichiers(v) => f.fichiers = v.to_vec(),
            Contenu::Image(png, w, h) => {
                let p = d.join(format!("{}.img", c.id));
                if !p.exists() && !chiffrer(png, true).is_some_and(|b| ecrire(&p, &b).is_ok()) {
                    continue;
                }
                f.image = Some((*w, *h));
                gardes.push(p);
            }
        }
        fiches.push(f);
    }
    let ok = serde_json::to_vec(&fiches).ok().and_then(|j| chiffrer(&j, true)).is_some_and(|b| ecrire(&d.join("liste.bin"), &b).is_ok());
    if !ok {
        return journal::log("Presse-papiers : la liste n'a pas pu être écrite");
    }
    // Les images que plus rien ne cite.
    for p in std::fs::read_dir(&d).into_iter().flatten().flatten().map(|e| e.path()) {
        if p.extension().is_some_and(|e| e == "img") && !gardes.contains(&p) {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// Relit la liste du disque, puis prévient la fenêtre.
pub fn charger(hwnd: HWND, msg: u32) {
    let h = hwnd.0 as isize;
    std::thread::spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        charger_ici();
        unsafe {
            let _ = PostMessageW(HWND(h as *mut c_void), msg, WPARAM(0), LPARAM(0));
        }
    });
}

fn charger_ici() {
    let _une = ECRITURE.lock();
    if LUE.load(Ordering::Acquire) {
        return;
    }
    let d = dossier();
    // Les images données à d'autres applis, la veille ou avant.
    for e in std::fs::read_dir(d.join("Images")).into_iter().flatten().flatten() {
        let vieux = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|t| t.as_secs() > 86_400);
        if vieux {
            let _ = std::fs::remove_file(e.path());
        }
    }
    if let Ok(b) = std::fs::read(d.join("liste.bin")) {
        let Some(fiches) = chiffrer(&b, false).and_then(|j| serde_json::from_slice::<Vec<Fiche>>(&j).ok()) else {
            // D'un autre compte, ou abîmée : mise de côté, avec ses images.
            journal::log("Presse-papiers : liste illisible, mise de côté");
            let _ = std::fs::rename(&d, stash::app_dir().join(format!("Copies illisibles {}", nouvel_id())));
            return LUE.store(true, Ordering::Release);
        };
        let lues: Vec<Copie> = fiches.into_iter().filter_map(|f| relire(&d, f)).collect();
        let mut l = copies();
        for c in lues {
            DERNIER_ID.fetch_max(c.id, Ordering::Relaxed);
            // (Une copie a pu arriver entre-temps.)
            match l.iter_mut().find(|x| x.contenu == c.contenu) {
                Some(x) => x.epinglee |= c.epinglee,
                None => l.push(c),
            }
        }
    }
    LUE.store(true, Ordering::Release);
}

fn relire(d: &Path, f: Fiche) -> Option<Copie> {
    let mut c = if let Some(t) = f.texte {
        Copie::nouvelle(Contenu::Texte(t.into()), false, None)
    } else if f.image.is_some() {
        image(chiffrer(&std::fs::read(d.join(format!("{}.img", f.id))).ok()?, false)?, f.capture)?
    } else {
        // (L'icône attend la première utilisation : un lecteur réseau absent ferait patienter.)
        Copie::nouvelle(Contenu::Fichiers(Arc::new(f.fichiers)), false, None)
    };
    (c.id, c.quand, c.epinglee) = (f.id, f.quand, f.epinglee);
    Some(c)
}

/// L'historique vient d'être désactivé : tout s'oublie, sauf les épinglées, sur le disque.
pub fn arreter() {
    std::thread::spawn(|| {
        let _une = ECRITURE.lock();
        copies().retain(|c| c.epinglee);
        sauver_ici();
        LUE.store(false, Ordering::Release);
        copies().clear();
    });
}

/// Les réglages ont changé : si c'est l'option « garder », le disque suit.
pub fn reglages() {
    static AVANT: AtomicBool = AtomicBool::new(false);
    let g = config::get().presse_garder;
    if AVANT.swap(g, Ordering::Relaxed) != g {
        sauver();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn dessin(w: u32, h: u32, teinte: u8) -> Vec<u8> {
        let mut px = Vec::new();
        for y in 0..h {
            for x in 0..w {
                px.extend([(x * 255 / w) as u8, teinte, (y * 255 / h) as u8, 255]);
            }
        }
        px
    }

    /// Une liste inventée, pour les images de l'interface.
    pub(crate) fn exemples() -> Vec<u64> {
        copies().clear();
        std::thread::spawn(|| {
            let t = |t: &str| ajouter(Copie::nouvelle(Contenu::Texte(t.into()), false, None));
            t("Le rapport est prêt, on se voit jeudi à 14 h pour en parler ?");
            t("#2f7cf6");
            let png = en_png(&dessin(640, 400, 200), 640, 400).unwrap();
            ajouter(image(png, false).unwrap());
            let f = PathBuf::from(r"C:\Windows\notepad.exe");
            let icone = stash::load_item(f.clone()).icon.map(Arc::new);
            ajouter(Copie::nouvelle(Contenu::Fichiers(Arc::new(vec![f.clone(), f])), false, icone));
            t("https://www.rust-lang.org/fr/learn");
            epingler(t("12 rue des Lilas, 2e étage"));
            let png = en_png(&dessin(1920, 1080, 90), 1920, 1080).unwrap();
            ajouter(image(png, true).unwrap());
        })
        .join()
        .unwrap();
        liste(Filtre::Tout, "").iter().map(|c| c.id).collect()
    }

    #[test]
    fn genres() {
        let c = |t: &str| Copie::nouvelle(Contenu::Texte(t.into()), false, None);
        assert_eq!(c(" https://a.fr/x ").lien(), Some("https://a.fr/x"));
        assert!(c("voir https://a.fr").lien().is_none() && c("https://").lien().is_none() && c("été").lien().is_none());
        assert_eq!(c("#f80").couleur(), Some([255, 136, 0]));
        assert_eq!(c("#2F7CF6").couleur(), Some([0x2f, 0x7c, 0xf6]));
        assert!(c("#12").couleur().is_none() && c("#+12345").couleur().is_none());
        assert_eq!(&*c("  a\n\tb  c ").titre, "a b c");
        assert_eq!(depuis(125), "2 min");
        assert!(nouvel_id() < nouvel_id());
    }

    /// Met ce fil dans une station Windows à part, avec son propre presse-papiers : celui de
    /// l'utilisateur n'est pas touché.
    pub(crate) unsafe fn station_a_part() {
        #[link(name = "user32")]
        extern "system" {
            fn CreateWindowStationW(nom: PCWSTR, drapeaux: u32, acces: u32, d: *const c_void) -> isize;
            fn SetProcessWindowStation(h: isize) -> i32;
            fn CreateDesktopW(nom: PCWSTR, a: *const c_void, b: *const c_void, c: u32, acces: u32, d: *const c_void) -> isize;
            fn SetThreadDesktop(h: isize) -> i32;
        }
        assert!(std::env::var("LOCALAPPDATA").unwrap().contains("ferrisdesk-essai"));
        let _ = std::fs::remove_dir_all(dossier());
        let dehors = GetClipboardSequenceNumber();
        let st = CreateWindowStationW(PCWSTR::null(), 0, 0x37F, std::ptr::null());
        assert!(st != 0 && SetProcessWindowStation(st) != 0, "station à part");
        let b = CreateDesktopW(w!("Essai"), std::ptr::null(), std::ptr::null(), 0, 0x1000_0000, std::ptr::null());
        assert!(b != 0 && SetThreadDesktop(b) != 0);
        assert_ne!(GetClipboardSequenceNumber(), dehors, "ce doit être un autre presse-papiers");
    }

    /// Copie comme le ferait une autre appli.
    pub(crate) fn copier_ailleurs(h: HWND, image: bool, t: &str) {
        assert!(poser(h, &if image { vec![(CF_DIB, dib(&dessin(300, 200, 40), 300, 200))] } else { vec![(CF_UNICODETEXT, utf16(t))] }));
        A_NOUS.store(0, Ordering::Relaxed);
    }

    /// Le vrai presse-papiers de Windows, mais dans une station à part : celui de
    /// l'utilisateur n'est pas touché. `cargo test copies_reelles -- --ignored`
    #[test]
    #[ignore]
    fn copies_reelles() {
        use windows::Win32::UI::WindowsAndMessaging::*;
        std::thread::spawn(|| unsafe {
            station_a_part();
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let h = CreateWindowExW(WS_EX_LEFT, w!("STATIC"), w!(""), WS_POPUP, 0, 0, 1, 1, HWND::default(), HMENU::default(), HINSTANCE::default(), None).unwrap();
            charger_ici();
            // Comme une autre appli : ce n'est plus « à nous ».
            let copier = |v: &[(u32, Vec<u8>)]| {
                assert!(poser(h, v));
                A_NOUS.store(0, Ordering::Relaxed);
                lue().map(ajouter)
            };
            let texte = |t: &str| vec![(CF_UNICODETEXT, utf16(t))];
            let a = copier(&texte("Bonjour l'été")).unwrap();
            // Une image, donnée comme le font les applis simples, sans le format PNG.
            let px = dessin(300, 200, 40);
            let i = copier(&[(CF_DIB, dib(&px, 300, 200))]).unwrap();
            let Contenu::Image(png, 300, 200) = une(i).unwrap().contenu else { panic!("pas une image") };
            assert_eq!(decoder(&png, 300, 200).unwrap(), px, "les points sont les mêmes");
            assert_eq!(une(i).unwrap().vignette.unwrap().px.len(), 96 * 96);
            // Des fichiers.
            let mut f: Vec<u8> = [20u32, 0, 0, 0, 1].iter().flat_map(|n| n.to_le_bytes()).collect();
            f.extend(utf16(r"C:\Windows\notepad.exe"));
            f.extend(utf16(r"C:\Windows\été.txt"));
            f.extend([0, 0]);
            let d = copier(&[(CF_HDROP, f)]).unwrap();
            assert_eq!(une(d).unwrap().contenu, Contenu::Fichiers(Arc::new(vec![r"C:\Windows\notepad.exe".into(), r"C:\Windows\été.txt".into()])));
            // Le même texte remonte, sans doublon.
            assert_eq!(copier(&texte("Bonjour l'été")), Some(a));
            assert_eq!(copies().iter().map(|c| c.id).collect::<Vec<_>>(), [a, d, i]);
            // Confidentiel : ignoré. Marqué « à garder » : gardé.
            let f = |n: PCWSTR| RegisterClipboardFormatW(n);
            for (nom, valeur, garde) in [
                (w!("ExcludeClipboardContentFromMonitorProcessing"), 1u32, false),
                (w!("Clipboard Viewer Ignore"), 1, false),
                (w!("CanIncludeInClipboardHistory"), 0, false),
                (w!("CanIncludeInClipboardHistory"), 1, true),
            ] {
                let mut v = texte("secret");
                v.push((f(nom), valeur.to_le_bytes().to_vec()));
                assert_eq!(copier(&v).is_some(), garde);
            }
            retirer(liste(Filtre::Tout, "secret")[0].id);
            // Chercher, sans accents, et filtrer.
            assert_eq!(liste(Filtre::Tout, "ETE bon").iter().map(|c| c.id).collect::<Vec<_>>(), [a]);
            assert_eq!(liste(Filtre::Images, "").len(), 1);
            assert!(liste(Filtre::Images, "bonjour").is_empty());
            // Chacune revient à l'identique, et n'est pas comptée comme une nouvelle copie.
            for id in [i, d, a] {
                let avant = une(id).unwrap().contenu;
                assert!(remettre(h, id));
                assert!(lue().is_none(), "c'est nous");
                A_NOUS.store(0, Ordering::Relaxed);
                assert!(lue().unwrap().contenu == avant);
                assert_eq!(copies()[0].id, id);
            }
            // L'image en vrai fichier, pour la glisser.
            assert_eq!(std::fs::read(&fichiers(i).unwrap()[0]).unwrap(), *png);
            assert!(fichiers(a).is_none());
            // Sur le disque : seulement les épinglées, et illisibles telles quelles.
            let disque = || std::fs::read(dossier().join("liste.bin")).unwrap();
            copies().iter_mut().filter(|c| c.id != d).for_each(|c| c.epinglee = true);
            sauver_ici();
            assert!(!disque().windows(7).any(|w| w == b"Bonjour"));
            let img = std::fs::read(dossier().join(format!("{i}.img"))).unwrap();
            assert!(!img.windows(4).any(|w| w == b"\x89PNG"));
            let relu = || {
                LUE.store(false, Ordering::Release);
                copies().clear();
                charger_ici();
                let mut v: Vec<u64> = copies().iter().map(|c| c.id).collect();
                v.sort();
                v
            };
            assert_eq!(relu(), [a, i]);
            assert!(une(i).unwrap().contenu == Contenu::Image(png, 300, 200) && une(i).unwrap().epinglee);
            // Tout garder, si l'option le demande.
            config::update(|c| c.presse_garder = true);
            let n = copier(&texte("à garder")).unwrap();
            sauver_ici();
            assert_eq!(relu(), [a, i, n]);
            config::update(|c| c.presse_garder = false);
            // Vider garde les épinglées ; en retirer une efface son fichier.
            copies().retain(|c| c.epinglee && c.id != i);
            sauver_ici();
            assert_eq!(relu(), [a]);
            assert!(!dossier().join(format!("{i}.img")).exists());
            // Une liste illisible est mise de côté, pas écrasée.
            std::fs::write(dossier().join("liste.bin"), b"abime").unwrap();
            assert!(relu().is_empty());
            let cote = std::fs::read_dir(stash::app_dir()).unwrap().flatten().find(|e| e.file_name().to_string_lossy().starts_with("Copies illisibles")).unwrap().path();
            assert_eq!(std::fs::read(cote.join("liste.bin")).unwrap(), b"abime");
            let _ = std::fs::remove_dir_all(cote);
            // La limite ne touche pas aux épinglées.
            let p = ajouter(Copie::nouvelle(Contenu::Texte("p".into()), false, None));
            copies()[0].epinglee = true;
            for n in 0..MAX + 10 {
                ajouter(Copie::nouvelle(Contenu::Texte(format!("t{n}").into()), false, None));
            }
            assert!(copies().len() == MAX + 1 && une(p).is_some());
            // Une grande capture : combien de temps ?
            let px = dessin(3840, 2160, 7);
            let t = std::time::Instant::now();
            copier(&[(CF_DIB, dib(&px, 3840, 2160))]).unwrap();
            println!("capture 4K gardée en {} ms", t.elapsed().as_millis());
        })
        .join()
        .unwrap();
    }
}
