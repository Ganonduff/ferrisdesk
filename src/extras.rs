//! Les extras de l'îlot, sans dessin : minuteur / Pomodoro / chronomètre,
//! étagère de fichiers, historique du presse-papiers et contrôles rapides
//! (Wi-Fi, Bluetooth, mode sombre, luminosité, verrouillage, capture).

use std::collections::VecDeque;
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::stash;

// ---------------------------------------------------------------------------
// Minuteur, Pomodoro, chronomètre

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    Minuteur,
    Pomodoro,
    Chrono,
}

#[derive(Clone, Debug)]
pub struct Timer {
    pub mode: Mode,
    pub running: bool,
    /// Temps écoulé avant la dernière reprise.
    acc: Duration,
    since: Instant,
    /// Durée totale (minuteur et phase de Pomodoro).
    pub total: Duration,
    /// Pomodoro : vrai pendant la concentration, faux pendant la pause.
    pub focus: bool,
    pub rounds: u32,
}

/// Ce qui vient de se passer au dernier `update`.
pub enum TimerEvent {
    Finished,
    PhaseChanged,
}

impl Timer {
    pub fn countdown(minutes: u32) -> Self {
        Self { mode: Mode::Minuteur, running: true, acc: Duration::ZERO, since: Instant::now(), total: Duration::from_secs(minutes as u64 * 60), focus: true, rounds: 0 }
    }

    pub fn pomodoro(work: u32) -> Self {
        Self { mode: Mode::Pomodoro, ..Self::countdown(work) }
    }

    pub fn chrono() -> Self {
        Self { mode: Mode::Chrono, ..Self::countdown(0) }
    }

    pub fn elapsed(&self) -> Duration {
        if self.running {
            self.acc + self.since.elapsed()
        } else {
            self.acc
        }
    }

    pub fn remaining(&self) -> Duration {
        self.total.saturating_sub(self.elapsed())
    }

    /// Avancement de 0 à 1 (le chronomètre fait un tour par minute).
    pub fn progress(&self) -> f32 {
        match self.mode {
            Mode::Chrono => (self.elapsed().as_secs_f32() % 60.0) / 60.0,
            _ if self.total.is_zero() => 1.0,
            _ => (self.elapsed().as_secs_f32() / self.total.as_secs_f32()).min(1.0),
        }
    }

    pub fn toggle_pause(&mut self) {
        if self.running {
            self.acc += self.since.elapsed();
            self.running = false;
        } else {
            self.since = Instant::now();
            self.running = true;
        }
    }

    pub fn add_minute(&mut self) {
        self.total += Duration::from_secs(60);
    }

    /// Vérifie la fin d'un compte à rebours. Le Pomodoro enchaîne seul ses phases.
    pub fn update(&mut self, work: u32, pause: u32) -> Option<TimerEvent> {
        if self.mode == Mode::Chrono || !self.running || self.remaining() > Duration::ZERO {
            return None;
        }
        if self.mode == Mode::Pomodoro {
            if self.focus {
                self.rounds += 1;
            }
            self.focus = !self.focus;
            let m = if self.focus { work } else { pause };
            self.total = Duration::from_secs(m as u64 * 60);
            self.acc = Duration::ZERO;
            self.since = Instant::now();
            return Some(TimerEvent::PhaseChanged);
        }
        self.running = false;
        self.acc = self.total;
        Some(TimerEvent::Finished)
    }

    /// Texte du temps : restant (compte à rebours) ou écoulé (chronomètre).
    pub fn text(&self, tenths: bool) -> String {
        let d = if self.mode == Mode::Chrono { self.elapsed() } else { self.remaining() + Duration::from_millis(999) };
        let s = d.as_secs();
        let base = if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{:02}:{:02}", s / 60, s % 60) };
        if tenths && self.mode == Mode::Chrono {
            format!("{base}.{}", d.subsec_millis() / 100)
        } else {
            base
        }
    }
}

/// Petit son de fin (celui des notifications de Windows).
pub fn chime() {
    use windows::Win32::Media::Audio::{PlaySoundW, SND_ALIAS, SND_ASYNC};
    unsafe {
        let _ = PlaySoundW(w!("SystemNotification"), None, SND_ALIAS | SND_ASYNC);
    }
}

// ---------------------------------------------------------------------------
// Étagère : des fichiers mis de côté (seulement leur chemin, pas de copie).

fn shelf_path() -> PathBuf {
    stash::app_dir().join("etagere.json")
}

pub fn shelf_load() -> Vec<PathBuf> {
    let v: Vec<PathBuf> = std::fs::read_to_string(shelf_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    v.into_iter().filter(|p| p.exists()).collect()
}

pub fn shelf_save(v: &[PathBuf]) {
    let _ = std::fs::create_dir_all(stash::app_dir());
    if let Ok(t) = serde_json::to_string_pretty(v) {
        let _ = std::fs::write(shelf_path(), t);
    }
}

// ---------------------------------------------------------------------------
// Presse-papiers : les derniers textes copiés, gardés en mémoire seulement.

const CLIP_MAX: usize = 12;
const CF_UNICODETEXT: u32 = 13;

fn clip_hist() -> &'static Mutex<VecDeque<String>> {
    static H: OnceLock<Mutex<VecDeque<String>>> = OnceLock::new();
    H.get_or_init(|| Mutex::new(VecDeque::new()))
}

/// Texte qu'on vient de remettre soi-même dans le presse-papiers (à ne pas recompter).
fn own_set() -> &'static Mutex<Option<String>> {
    static S: OnceLock<Mutex<Option<String>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(None))
}

pub fn clip_list() -> Vec<String> {
    clip_hist().lock().map(|h| h.iter().cloned().collect()).unwrap_or_default()
}

pub fn clip_clear() {
    if let Ok(mut h) = clip_hist().lock() {
        h.clear();
    }
}

/// Lit le presse-papiers après un changement. Renvoie vrai si un nouveau texte
/// a été ajouté. Les gestionnaires de mots de passe marquent leurs copies pour
/// qu'on ne les garde pas : on respecte ce marquage.
pub fn clip_changed(hwnd: HWND) -> bool {
    unsafe {
        let excl = RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing"));
        if excl != 0 && IsClipboardFormatAvailable(excl).is_ok() {
            return false;
        }
        let hist_off = RegisterClipboardFormatW(w!("CanIncludeInClipboardHistory"));
        if hist_off != 0 && IsClipboardFormatAvailable(hist_off).is_ok() {
            return false; // marqué « ne pas garder dans l'historique »
        }
        if IsClipboardFormatAvailable(CF_UNICODETEXT).is_err() || OpenClipboard(hwnd).is_err() {
            return false;
        }
        let mut text = String::new();
        if let Ok(h) = GetClipboardData(CF_UNICODETEXT) {
            let p = GlobalLock(HGLOBAL(h.0)) as *const u16;
            if !p.is_null() {
                let mut n = 0;
                while *p.add(n) != 0 && n < 100_000 {
                    n += 1;
                }
                text = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
                let _ = GlobalUnlock(HGLOBAL(h.0));
            }
        }
        let _ = CloseClipboard();
        let text = text.trim().to_string();
        if text.is_empty() {
            return false;
        }
        if own_set().lock().ok().and_then(|mut s| s.take()).is_some_and(|s| s == text) {
            return false;
        }
        let Ok(mut h) = clip_hist().lock() else { return false };
        h.retain(|t| *t != text);
        h.push_front(text);
        h.truncate(CLIP_MAX);
        true
    }
}

/// Texte actuellement dans le presse-papiers.
pub fn clipboard_text(hwnd: HWND) -> Option<String> {
    unsafe {
        if IsClipboardFormatAvailable(CF_UNICODETEXT).is_err() || OpenClipboard(hwnd).is_err() {
            return None;
        }
        let mut text = None;
        if let Ok(h) = GetClipboardData(CF_UNICODETEXT) {
            let p = GlobalLock(HGLOBAL(h.0)) as *const u16;
            if !p.is_null() {
                let mut n = 0;
                while *p.add(n) != 0 && n < 100_000 {
                    n += 1;
                }
                text = Some(String::from_utf16_lossy(std::slice::from_raw_parts(p, n)));
                let _ = GlobalUnlock(HGLOBAL(h.0));
            }
        }
        let _ = CloseClipboard();
        text.map(|t| t.trim().to_string())
    }
}

/// Remet un texte de l'historique dans le presse-papiers (et en tête de liste).
pub fn clip_copy(hwnd: HWND, i: usize) {
    if let Some(text) = clip_hist().lock().ok().and_then(|h| h.get(i).cloned()) {
        copier(hwnd, text);
    }
}

pub fn copier(hwnd: HWND, text: String) {
    unsafe {
        if OpenClipboard(hwnd).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        if let Ok(g) = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2) {
            let p = GlobalLock(g) as *mut u16;
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(wide.as_ptr(), p, wide.len());
                let _ = GlobalUnlock(g);
                if let Ok(mut s) = own_set().lock() {
                    *s = Some(text.clone());
                }
                let _ = SetClipboardData(CF_UNICODETEXT, HANDLE(g.0));
            }
        }
        let _ = CloseClipboard();
    }
    if let Ok(mut h) = clip_hist().lock() {
        h.retain(|t| *t != text);
        h.push_front(text);
    }
}

// ---------------------------------------------------------------------------
// Contrôles rapides

#[derive(Clone, Copy, Default, Debug)]
pub struct Controls {
    pub wifi: Option<bool>,
    pub bluetooth: Option<bool>,
    /// Luminosité de l'écran principal (0 à 100), si l'écran l'accepte (DDC/CI).
    pub brightness: Option<u32>,
}

fn controls_cell() -> &'static Mutex<Controls> {
    static C: OnceLock<Mutex<Controls>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(Controls::default()))
}

pub fn controls() -> Controls {
    controls_cell().lock().map(|c| *c).unwrap_or_default()
}

/// Relit l'état du Wi-Fi, du Bluetooth et de la luminosité, dans un fil à part
/// (ces appels peuvent prendre un moment), puis prévient `notify`.
pub fn controls_refresh(notify: HWND, msg: u32) {
    let h = notify.0 as isize;
    std::thread::spawn(move || {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let (wifi, bluetooth) = radios_state();
        let brightness = brightness_get();
        if let Ok(mut c) = controls_cell().lock() {
            *c = Controls { wifi, bluetooth, brightness };
        }
        unsafe {
            let _ = PostMessageW(HWND(h as *mut c_void), msg, WPARAM(0), LPARAM(0));
        }
    });
}

fn radios_state() -> (Option<bool>, Option<bool>) {
    use windows::Devices::Radios::{Radio, RadioKind, RadioState};
    let mut out = (None, None);
    let Ok(list) = Radio::GetRadiosAsync().and_then(|o| o.get()) else { return out };
    for r in list {
        let on = r.State().map(|s| s == RadioState::On).unwrap_or(false);
        match r.Kind() {
            Ok(RadioKind::WiFi) => out.0 = Some(on),
            Ok(RadioKind::Bluetooth) => out.1 = Some(on),
            _ => {}
        }
    }
    out
}

/// Allume ou éteint le Wi-Fi (`wifi = true`) ou le Bluetooth, puis relit l'état.
pub fn toggle_radio(wifi: bool, notify: HWND, msg: u32) {
    let h = notify.0 as isize;
    std::thread::spawn(move || {
        use windows::Devices::Radios::{Radio, RadioKind, RadioState};
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let _ = Radio::RequestAccessAsync().and_then(|o| o.get());
        if let Ok(list) = Radio::GetRadiosAsync().and_then(|o| o.get()) {
            let want = if wifi { RadioKind::WiFi } else { RadioKind::Bluetooth };
            for r in list {
                if r.Kind().ok() == Some(want) {
                    let on = r.State().map(|s| s == RadioState::On).unwrap_or(false);
                    let _ = r.SetStateAsync(if on { RadioState::Off } else { RadioState::On }).and_then(|o| o.get());
                }
            }
        }
        controls_refresh(HWND(h as *mut c_void), msg);
    });
}

fn with_physical_monitor<R>(f: impl FnOnce(HANDLE) -> Option<R>) -> Option<R> {
    use windows::Win32::Devices::Display::*;
    use windows::Win32::Graphics::Gdi::{MonitorFromPoint, MONITOR_DEFAULTTOPRIMARY};
    unsafe {
        let mon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut n = 0u32;
        GetNumberOfPhysicalMonitorsFromHMONITOR(mon, &mut n).ok()?;
        if n == 0 {
            return None;
        }
        let mut list = vec![PHYSICAL_MONITOR::default(); n as usize];
        GetPhysicalMonitorsFromHMONITOR(mon, &mut list).ok()?;
        let r = f(list[0].hPhysicalMonitor);
        let _ = DestroyPhysicalMonitors(&list);
        r
    }
}

fn brightness_get() -> Option<u32> {
    use windows::Win32::Devices::Display::GetMonitorBrightness;
    with_physical_monitor(|h| unsafe {
        let (mut min, mut cur, mut max) = (0u32, 0u32, 0u32);
        if GetMonitorBrightness(h, &mut min, &mut cur, &mut max) == 0 || max <= min {
            return None;
        }
        Some((cur - min) * 100 / (max - min))
    })
}

/// Change la luminosité (0 à 100) dans un fil à part : le DDC/CI est lent.
pub fn brightness_set(v: u32) {
    if let Ok(mut c) = controls_cell().lock() {
        c.brightness = Some(v);
    }
    static BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if BUSY.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return; // un réglage est déjà en cours ; la prochaine valeur suivra
    }
    std::thread::spawn(move || {
        use windows::Win32::Devices::Display::{GetMonitorBrightness, SetMonitorBrightness};
        loop {
            let target = controls().brightness.unwrap_or(v);
            with_physical_monitor(|h| unsafe {
                let (mut min, mut cur, mut max) = (0u32, 0u32, 0u32);
                if GetMonitorBrightness(h, &mut min, &mut cur, &mut max) != 0 && max > min {
                    SetMonitorBrightness(h, min + (max - min) * target / 100);
                }
                Some(())
            });
            if controls().brightness.unwrap_or(target) == target {
                break;
            }
        }
        BUSY.store(false, std::sync::atomic::Ordering::Relaxed);
    });
}

const PERSONALIZE: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");

pub fn dark_mode() -> bool {
    let mut v: u32 = 1;
    let mut sz = 4u32;
    unsafe {
        let _ = RegGetValueW(HKEY_CURRENT_USER, PERSONALIZE, w!("AppsUseLightTheme"), RRF_RT_REG_DWORD, None, Some(&mut v as *mut u32 as *mut c_void), Some(&mut sz));
    }
    v == 0
}

/// Bascule Windows entre mode clair et mode sombre.
pub fn toggle_dark_mode() {
    let light: u32 = if dark_mode() { 1 } else { 0 };
    unsafe {
        let mut key = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, PERSONALIZE, 0, KEY_SET_VALUE, &mut key).is_ok() {
            let bytes = light.to_le_bytes();
            let _ = RegSetValueExW(key, w!("AppsUseLightTheme"), 0, REG_DWORD, Some(&bytes));
            let _ = RegSetValueExW(key, w!("SystemUsesLightTheme"), 0, REG_DWORD, Some(&bytes));
            let _ = RegCloseKey(key);
        }
        // Prévient toutes les fenêtres (barre des tâches, Explorateur, applis).
        let _ = SendMessageTimeoutW(HWND_BROADCAST, WM_SETTINGCHANGE, WPARAM(0), LPARAM(w!("ImmersiveColorSet").0 as isize), SMTO_ABORTIFHUNG, 200, None);
    }
}

/// Appuie sur une combinaison de touches (ex. Win + D), comme au clavier.
/// Un menu est-il ouvert à l'écran (le nôtre ou celui d'une appli) ? L'îlot et le dock ne
/// doivent alors pas repasser au-dessus de tout : ils le cacheraient.
pub fn menu_ouvert() -> bool {
    if crate::menu::ouvert() {
        return true;
    }
    let mut h = HWND::default();
    unsafe {
        while let Ok(n) = FindWindowExW(HWND::default(), h, w!("#32768"), PCWSTR::null()) {
            if IsWindowVisible(n).as_bool() {
                return true;
            }
            h = n;
        }
    }
    false
}

pub fn keys(combo: &[u16]) {
    use windows::Win32::UI::Input::KeyboardAndMouse::*;
    let mut v: Vec<INPUT> = Vec::new();
    let key = |vk: u16, up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(vk), dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) }, ..Default::default() } },
    };
    for &k in combo {
        v.push(key(k, false));
    }
    for &k in combo.iter().rev() {
        v.push(key(k, true));
    }
    unsafe {
        SendInput(&v, std::mem::size_of::<INPUT>() as i32);
    }
}

/// Lance un programme, ou ouvre une adresse.
pub fn run(file: &str) {
    crate::bureau::ouvrir(file, "");
}

pub fn lock_pc() {
    unsafe {
        let _ = windows::Win32::System::Shutdown::LockWorkStation();
    }
}

pub fn open_uri(uri: PCWSTR) {
    unsafe {
        ShellExecuteW(HWND::default(), w!("open"), uri, PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
    }
}
