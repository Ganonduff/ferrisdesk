//! Ce que l'îlot affiche du système : le morceau en cours (avec sa pochette),
//! le volume et la batterie.
//!
//! Le morceau est lu par l'API « contrôles multimédias » de Windows (la même que
//! le panneau du volume) dans un fil à part, pour ne jamais figer l'interface.

use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapDecoder, BitmapPixelFormat};
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSessionManager as Manager, GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Storage::Streams::{Buffer, DataReader};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{eMultimedia, eRender, IMMDeviceEnumerator, MMDeviceEnumerator};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::render::Image;

#[derive(Clone, Default)]
pub struct Media {
    pub title: String,
    pub artist: String,
    pub playing: bool,
    /// Pochette (partagée, pour ne pas la recopier à chaque image).
    pub art: Option<Arc<Image>>,
}

impl Media {
    pub fn present(&self) -> bool {
        !self.title.is_empty()
    }
}

pub enum Cmd {
    PlayPause,
    Next,
    Prev,
}

fn state() -> &'static Mutex<Media> {
    static S: OnceLock<Mutex<Media>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(Media::default()))
}

fn sender() -> &'static Mutex<Option<Sender<Cmd>>> {
    static S: OnceLock<Mutex<Option<Sender<Cmd>>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(None))
}

/// Le morceau en cours (copie).
pub fn current() -> Media {
    state().lock().map(|m| m.clone()).unwrap_or_default()
}

/// Envoie une commande au lecteur en cours (lecture/pause, suivant, précédent).
pub fn send(cmd: Cmd) {
    if let Ok(s) = sender().lock() {
        if let Some(s) = s.as_ref() {
            let _ = s.send(cmd);
        }
    }
}

static NOTIFY: AtomicIsize = AtomicIsize::new(0);
static NOTIFY_MSG: AtomicU32 = AtomicU32::new(0);

/// Lance le fil qui suit le morceau en cours (une seule fois). `notify` reçoit
/// `msg` à chaque changement ; un nouvel appel change seulement la fenêtre prévenue.
pub fn start(notify: HWND, msg: u32) {
    NOTIFY.store(notify.0 as isize, Ordering::Relaxed);
    NOTIFY_MSG.store(msg, Ordering::Relaxed);
    let (tx, rx) = channel();
    if let Ok(mut s) = sender().lock() {
        if s.is_some() {
            return;
        }
        *s = Some(tx);
    }
    std::thread::spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        run(rx);
    });
}

fn run(rx: Receiver<Cmd>) {
    let mut mgr: Option<Manager> = None;
    let mut last_key = String::new();
    loop {
        let cmd = rx.recv_timeout(Duration::from_millis(800));
        if matches!(cmd, Err(std::sync::mpsc::RecvTimeoutError::Disconnected)) {
            return;
        }
        if mgr.is_none() {
            mgr = Manager::RequestAsync().and_then(|op| op.get()).ok();
        }
        let Some(m) = &mgr else { continue };
        let session = m.GetCurrentSession().ok();
        if let (Ok(cmd), Some(sess)) = (cmd, &session) {
            let _ = match cmd {
                Cmd::PlayPause => sess.TryTogglePlayPauseAsync().and_then(|o| o.get()),
                Cmd::Next => sess.TrySkipNextAsync().and_then(|o| o.get()),
                Cmd::Prev => sess.TrySkipPreviousAsync().and_then(|o| o.get()),
            };
            std::thread::sleep(Duration::from_millis(150));
        }

        let mut info = Media::default();
        if let Some(sess) = &session {
            if let Ok(props) = sess.TryGetMediaPropertiesAsync().and_then(|o| o.get()) {
                info.title = props.Title().map(|t| t.to_string()).unwrap_or_default();
                info.artist = props.Artist().map(|t| t.to_string()).unwrap_or_default();
                let key = format!("{}\u{1}{}", info.title, info.artist);
                // La pochette ne se relit que quand le morceau change.
                if key != last_key {
                    info.art = props.Thumbnail().ok().and_then(|t| decode_art(&t)).map(Arc::new);
                    last_key = key;
                } else {
                    info.art = state().lock().ok().and_then(|s| s.art.clone());
                }
            }
            info.playing = sess.GetPlaybackInfo().and_then(|p| p.PlaybackStatus()).map(|s| s == Status::Playing).unwrap_or(false);
        } else {
            last_key.clear();
        }

        let changed = {
            let Ok(mut s) = state().lock() else { continue };
            let changed = s.title != info.title || s.artist != info.artist || s.playing != info.playing || s.art.is_some() != info.art.is_some();
            *s = info;
            changed
        };
        if changed {
            let h = HWND(NOTIFY.load(Ordering::Relaxed) as *mut _);
            unsafe {
                let _ = PostMessageW(h, NOTIFY_MSG.load(Ordering::Relaxed), WPARAM(0), LPARAM(0));
            }
        }
    }
}

/// Décode la pochette (PNG/JPEG) en image BGRA prémultipliée.
pub(crate) fn decode_art(r: &windows::Storage::Streams::IRandomAccessStreamReference) -> Option<Image> {
    let stream = r.OpenReadAsync().ok()?.get().ok()?;
    let dec = BitmapDecoder::CreateAsync(&stream).ok()?.get().ok()?;
    let sb = dec.GetSoftwareBitmapConvertedAsync(BitmapPixelFormat::Bgra8, BitmapAlphaMode::Premultiplied).ok()?.get().ok()?;
    let (w, h) = (sb.PixelWidth().ok()?, sb.PixelHeight().ok()?);
    if w <= 0 || h <= 0 || w > 4096 || h > 4096 {
        return None;
    }
    let len = (w * h * 4) as u32;
    let buf = Buffer::Create(len).ok()?;
    sb.CopyToBuffer(&buf).ok()?;
    let reader = DataReader::FromBuffer(&buf).ok()?;
    let mut bytes = vec![0u8; len as usize];
    reader.ReadBytes(&mut bytes).ok()?;
    let px = bytes.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
    Some(Image { w, h, px })
}

// ---------------------------------------------------------------------------
// Volume

/// La sortie par défaut. La demander à Windows est long : elle est gardée trois secondes.
fn endpoint() -> Option<IAudioEndpointVolume> {
    use std::mem::ManuallyDrop;
    use std::time::Instant;
    // (Jamais rendue à la toute fin du fil : COM n'y est plus.)
    thread_local!(static SORTIE: std::cell::RefCell<Option<(Instant, ManuallyDrop<IAudioEndpointVolume>)>> = const { std::cell::RefCell::new(None) });
    SORTIE.with(|s| {
        let mut s = s.borrow_mut();
        if let Some((t, v)) = &*s {
            if t.elapsed() < Duration::from_secs(3) {
                return Some(IAudioEndpointVolume::clone(v));
            }
        }
        if let Some((_, v)) = s.take() {
            drop(ManuallyDrop::into_inner(v));
        }
        let v = ouvrir_sortie()?;
        *s = Some((Instant::now(), ManuallyDrop::new(v.clone())));
        Some(v)
    })
}

fn ouvrir_sortie() -> Option<IAudioEndpointVolume> {
    unsafe {
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let dev = en.GetDefaultAudioEndpoint(eRender, eMultimedia).ok()?;
        dev.Activate(CLSCTX_ALL, None).ok()
    }
}

/// Volume de la sortie par défaut (0 à 1) et sourdine.
pub fn volume() -> Option<(f32, bool)> {
    let v = endpoint()?;
    unsafe { Some((v.GetMasterVolumeLevelScalar().ok()?, v.GetMute().ok()?.as_bool())) }
}

pub fn set_volume(level: f32) {
    if let Some(v) = endpoint() {
        unsafe {
            let _ = v.SetMasterVolumeLevelScalar(level.clamp(0.0, 1.0), std::ptr::null());
            if level > 0.0 {
                let _ = v.SetMute(false, std::ptr::null());
            }
        }
    }
}

pub fn toggle_mute() {
    if let Some(v) = endpoint() {
        unsafe {
            let m = v.GetMute().map(|b| b.as_bool()).unwrap_or(false);
            let _ = v.SetMute(!m, std::ptr::null());
        }
    }
}

// ---------------------------------------------------------------------------
// Volume de chaque appli (mélangeur)

use windows::core::Interface;
use windows::Win32::Media::Audio::{AudioSessionStateExpired, IAudioSessionControl2, IAudioSessionManager2, ISimpleAudioVolume};

/// Une appli qui a du son : son programme (vide = sons du système), son volume.
#[derive(Clone, Debug, PartialEq)]
pub struct Appli {
    pub exe: String,
    pub volume: f32,
    pub muet: bool,
}

fn exe_du_pid(pid: u32) -> Option<String> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::*;
    unsafe {
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 512];
        let mut n = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, windows::core::PWSTR(buf.as_mut_ptr()), &mut n).is_ok();
        let _ = CloseHandle(p);
        ok.then(|| String::from_utf16_lossy(&buf[..n as usize]))
    }
}

fn sessions() -> windows::core::Result<Vec<(String, ISimpleAudioVolume)>> {
    unsafe {
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let mgr: IAudioSessionManager2 = en.GetDefaultAudioEndpoint(eRender, eMultimedia)?.Activate(CLSCTX_ALL, None)?;
        let list = mgr.GetSessionEnumerator()?;
        let mut out = Vec::new();
        for i in 0..list.GetCount()? {
            let Ok(c) = list.GetSession(i).and_then(|c| c.cast::<IAudioSessionControl2>()) else { continue };
            if c.GetState().is_ok_and(|s| s == AudioSessionStateExpired) {
                continue;
            }
            let pid = c.GetProcessId().unwrap_or(0);
            let exe = if pid == 0 { Some(String::new()) } else { exe_du_pid(pid) };
            if let (Some(exe), Ok(v)) = (exe, c.cast::<ISimpleAudioVolume>()) {
                out.push((exe, v));
            }
        }
        Ok(out)
    }
}

/// Les applis qui ont du son, une ligne par programme.
pub fn applis() -> Vec<Appli> {
    let mut out: Vec<Appli> = Vec::new();
    for (exe, v) in sessions().unwrap_or_default() {
        if out.iter().any(|a| a.exe == exe) {
            continue;
        }
        let (volume, muet) = unsafe { (v.GetMasterVolume().unwrap_or(1.0), v.GetMute().map(|m| m.as_bool()).unwrap_or(false)) };
        out.push(Appli { exe, volume, muet });
    }
    out
}

/// Règle le volume d'une appli (toutes ses sessions), ou coupe / remet son son.
pub fn regler_appli(exe: &str, volume: Option<f32>, muet: bool) {
    for (_, v) in sessions().unwrap_or_default().into_iter().filter(|s| s.0 == exe) {
        unsafe {
            if let Some(x) = volume {
                let _ = v.SetMasterVolume(x.clamp(0.0, 1.0), std::ptr::null());
            }
            let _ = v.SetMute(muet, std::ptr::null());
        }
    }
}

/// Prévient l'îlot qu'une donnée affichée a changé (morceau, météo).
pub fn prevenir() {
    let h = HWND(NOTIFY.load(Ordering::Relaxed) as *mut _);
    if !h.is_invalid() {
        unsafe {
            let _ = PostMessageW(h, NOTIFY_MSG.load(Ordering::Relaxed), WPARAM(0), LPARAM(0));
        }
    }
}

// ---------------------------------------------------------------------------
// Batterie

/// Pourcentage et branchement sur secteur, ou `None` sans batterie.
pub fn battery() -> Option<(u8, bool)> {
    let mut st = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut st).ok()? };
    if st.BatteryFlag & 128 != 0 || st.BatteryLifePercent > 100 {
        return None;
    }
    Some((st.BatteryLifePercent, st.ACLineStatus == 1))
}
