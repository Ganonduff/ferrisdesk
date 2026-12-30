//! Agenda du widget calendrier : dates (sans bibliothèque externe) et lecture
//! d'un calendrier .ics, depuis un fichier ou un lien (Google Agenda, Outlook...).
//!
//! Le lien est relu toutes les 30 minutes dans un fil à part ; la dernière copie
//! est gardée sur le disque pour fonctionner hors ligne.

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, SYSTEMTIME, WPARAM};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Time::SystemTimeToTzSpecificLocalTime;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::{config, stash};

// ---------------------------------------------------------------------------
// Dates : un jour = nombre de jours depuis le 1er janvier 1970.

pub fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y } as i64;
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

pub fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    ((if m <= 2 { y + 1 } else { y }) as i32, m, d)
}

/// Jour de la semaine, lundi = 0.
pub fn weekday(days: i64) -> u32 {
    ((days + 3).rem_euclid(7)) as u32
}

pub fn days_in_month(y: i32, m: u32) -> u32 {
    let next = if m == 12 { days_from_civil(y + 1, 1, 1) } else { days_from_civil(y, m + 1, 1) };
    (next - days_from_civil(y, m, 1)) as u32
}

/// Aujourd'hui (jours) et l'heure locale.
pub fn today() -> (i64, u32, u32) {
    let t = unsafe { GetLocalTime() };
    (days_from_civil(t.wYear as i32, t.wMonth as u32, t.wDay as u32), t.wHour as u32, t.wMinute as u32)
}

// ---------------------------------------------------------------------------
// Événements

#[derive(Clone, Debug)]
pub struct Event {
    pub day: i64,
    /// Heure de début (heure, minute), ou `None` pour toute la journée.
    pub time: Option<(u32, u32)>,
    pub title: String,
}

#[derive(Clone, Debug)]
struct Rule {
    freq: String,
    interval: i64,
    until: Option<i64>,
    count: Option<u32>,
}

#[derive(Clone, Debug)]
struct Raw {
    day: i64,
    time: Option<(u32, u32)>,
    title: String,
    rule: Option<Rule>,
}

/// Lit une date .ics : 20261224, 20261219T090000 ou 20261219T090000Z (UTC).
fn parse_dt(v: &str) -> Option<(i64, Option<(u32, u32)>)> {
    let v = v.trim();
    if v.len() < 8 {
        return None;
    }
    let y: i32 = v[0..4].parse().ok()?;
    let m: u32 = v[4..6].parse().ok()?;
    let d: u32 = v[6..8].parse().ok()?;
    if v.len() < 15 || v.as_bytes()[8] != b'T' {
        return Some((days_from_civil(y, m, d), None));
    }
    let hh: u32 = v[9..11].parse().ok()?;
    let mm: u32 = v[11..13].parse().ok()?;
    if v.ends_with('Z') {
        // UTC → heure locale (avec l'heure d'été).
        let utc = SYSTEMTIME { wYear: y as u16, wMonth: m as u16, wDay: d as u16, wHour: hh as u16, wMinute: mm as u16, ..Default::default() };
        let mut local = SYSTEMTIME::default();
        if unsafe { SystemTimeToTzSpecificLocalTime(None, &utc, &mut local) }.is_ok() {
            return Some((days_from_civil(local.wYear as i32, local.wMonth as u32, local.wDay as u32), Some((local.wHour as u32, local.wMinute as u32))));
        }
    }
    Some((days_from_civil(y, m, d), Some((hh, mm))))
}

fn unescape(s: &str) -> String {
    s.replace("\\n", " ").replace("\\N", " ").replace("\\,", ",").replace("\\;", ";").replace("\\\\", "\\")
}

fn parse(text: &str) -> Vec<Raw> {
    // Les lignes longues sont repliées : une ligne qui commence par une espace continue la précédente.
    let mut lines: Vec<String> = Vec::new();
    for l in text.lines() {
        if (l.starts_with(' ') || l.starts_with('\t')) && !lines.is_empty() {
            let last = lines.len() - 1;
            lines[last].push_str(&l[1..]);
        } else {
            lines.push(l.to_string());
        }
    }
    let mut out = Vec::new();
    let mut cur: Option<(Option<(i64, Option<(u32, u32)>)>, String, Option<Rule>, bool)> = None;
    for l in lines {
        if l == "BEGIN:VEVENT" {
            cur = Some((None, String::new(), None, false));
            continue;
        }
        if l == "END:VEVENT" {
            if let Some((Some((day, time)), title, rule, cancelled)) = cur.take() {
                if !cancelled {
                    out.push(Raw { day, time, title, rule });
                }
            }
            continue;
        }
        let Some(ev) = cur.as_mut() else { continue };
        let Some((key, val)) = l.split_once(':') else { continue };
        let name = key.split(';').next().unwrap_or("");
        match name {
            "DTSTART" => ev.0 = parse_dt(val),
            "SUMMARY" => ev.1 = unescape(val),
            "STATUS" if val.trim() == "CANCELLED" => ev.3 = true,
            "RRULE" => {
                let mut r = Rule { freq: String::new(), interval: 1, until: None, count: None };
                for part in val.split(';') {
                    if let Some((k, v)) = part.split_once('=') {
                        match k {
                            "FREQ" => r.freq = v.to_string(),
                            "INTERVAL" => r.interval = v.parse().unwrap_or(1).max(1),
                            "UNTIL" => r.until = parse_dt(v).map(|x| x.0),
                            "COUNT" => r.count = v.parse().ok(),
                            _ => {}
                        }
                    }
                }
                ev.2 = Some(r);
            }
            _ => {}
        }
    }
    out
}

/// Ajoute `n` mois à un jour (en gardant le même quantième si possible).
fn add_months(day: i64, n: i64) -> i64 {
    let (y, m, d) = civil_from_days(day);
    let total = y as i64 * 12 + (m as i64 - 1) + n;
    let (ny, nm) = ((total.div_euclid(12)) as i32, (total.rem_euclid(12) + 1) as u32);
    days_from_civil(ny, nm, d.min(days_in_month(ny, nm)))
}

/// Toutes les occurrences entre `from` et `to` (jours inclus).
fn expand(raws: &[Raw], from: i64, to: i64) -> Vec<Event> {
    let mut out = Vec::new();
    for r in raws {
        let ev = |day: i64| Event { day, time: r.time, title: r.title.clone() };
        let Some(rule) = &r.rule else {
            if r.day >= from && r.day <= to {
                out.push(ev(r.day));
            }
            continue;
        };
        let mut day = r.day;
        let mut n = 0u32;
        for _ in 0..2000 {
            if day > to || rule.until.is_some_and(|u| day > u) || rule.count.is_some_and(|c| n >= c) {
                break;
            }
            if day >= from {
                out.push(ev(day));
            }
            n += 1;
            day = match rule.freq.as_str() {
                "DAILY" => day + rule.interval,
                "WEEKLY" => day + 7 * rule.interval,
                "MONTHLY" => add_months(r.day, n as i64 * rule.interval),
                "YEARLY" => add_months(r.day, 12 * n as i64 * rule.interval),
                _ => break,
            };
        }
    }
    out.sort_by_key(|e| (e.day, e.time));
    out
}

// ---------------------------------------------------------------------------
// Source et mise à jour

fn cache_path() -> PathBuf {
    stash::app_dir().join("agenda.ics")
}

fn raws() -> &'static Mutex<Vec<Raw>> {
    static R: OnceLock<Mutex<Vec<Raw>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(std::fs::read_to_string(cache_path()).map(|t| parse(&t)).unwrap_or_default()))
}

fn last_fetch() -> &'static Mutex<Option<Instant>> {
    static L: OnceLock<Mutex<Option<Instant>>> = OnceLock::new();
    L.get_or_init(|| Mutex::new(None))
}

/// État de la dernière lecture, pour l'afficher dans les réglages.
pub fn status() -> &'static Mutex<String> {
    static S: OnceLock<Mutex<String>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(String::new()))
}

/// Événements entre deux jours.
pub fn events(from: i64, to: i64) -> Vec<Event> {
    raws().lock().map(|r| expand(&r, from, to)).unwrap_or_default()
}

/// Un rendez-vous inventé demain, pour les rendus.
#[cfg(test)]
pub(crate) fn exemple() {
    let (_, m, j) = civil_from_days(today().0 + 1);
    let a = civil_from_days(today().0 + 1).0;
    *raws().lock().unwrap() = parse(&format!("BEGIN:VCALENDAR\nBEGIN:VEVENT\nDTSTART:{a:04}{m:02}{j:02}T143000\nSUMMARY:Dentiste\nEND:VEVENT\nEND:VCALENDAR"));
}

#[cfg(test)]
pub(crate) fn vider() {
    raws().lock().unwrap().clear();
}

/// Relit la source si elle est vieille de plus de 30 minutes (ou si `force`).
/// `notify` reçoit `msg` quand c'est fait.
pub fn refresh(force: bool, notify: HWND, msg: u32) {
    let src = config::get().agenda_source.clone();
    if src.trim().is_empty() {
        return;
    }
    if let Ok(mut l) = last_fetch().lock() {
        if !force && l.is_some_and(|t| t.elapsed() < Duration::from_secs(30 * 60)) {
            return;
        }
        *l = Some(Instant::now());
    }
    let h = notify.0 as isize;
    std::thread::spawn(move || {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let text = if src.starts_with("http://") || src.starts_with("https://") || src.starts_with("webcal://") {
            let url = src.replacen("webcal://", "https://", 1);
            download(&url)
        } else {
            std::fs::read_to_string(&src).ok()
        };
        let msg_status = match &text {
            Some(t) if t.contains("BEGIN:VCALENDAR") => {
                let list = parse(t);
                let n = list.len();
                let _ = std::fs::write(cache_path(), t);
                if let Ok(mut r) = raws().lock() {
                    *r = list;
                }
                format!("{n} {}", crate::i18n::tr("événements lus", "events read"))
            }
            Some(_) => crate::i18n::tr("Ce n'est pas un calendrier .ics", "This is not an .ics calendar").to_string(),
            None => crate::i18n::tr("Impossible de lire le calendrier", "Could not read the calendar").to_string(),
        };
        if let Ok(mut s) = status().lock() {
            *s = msg_status;
        }
        unsafe {
            let _ = PostMessageW(HWND(h as *mut _), msg, WPARAM(0), LPARAM(0));
        }
    });
}

/// (https ?, serveur, port, chemin avec ses paramètres).
fn decouper(url: &str) -> Option<(bool, &str, u16, String)> {
    let url = url.trim().split('#').next()?;
    let (protocole, reste) = url.split_once("://")?;
    let https = protocole.eq_ignore_ascii_case("https");
    if !https && !protocole.eq_ignore_ascii_case("http") {
        return None;
    }
    let (serveur, chemin) = reste.split_at(reste.find(['/', '?']).unwrap_or(reste.len()));
    let (hote, port) = match serveur.rsplit_once(':') {
        Some((h, p)) => (h, p.parse().ok()?),
        None => (serveur, if https { 443 } else { 80 }),
    };
    let chemin = if chemin.starts_with('/') { chemin.to_string() } else { format!("/{chemin}") };
    (!hote.is_empty()).then_some((https, hote, port, chemin))
}

/// Lit une page de texte (http ou https). Par WinHTTP : le `HttpClient` de WinRT refuse
/// certains serveurs au certificat pourtant valide (api.open-meteo.com, erreur 0x80072F8F).
pub fn download(url: &str) -> Option<String> {
    use std::ffi::c_void;
    use windows::core::{w, HSTRING};
    use windows::Win32::Networking::WinHttp::*;

    /// Poignée refermée toute seule.
    struct H(*mut c_void);
    impl Drop for H {
        fn drop(&mut self) {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
    let ouvrir = |h: *mut c_void| (!h.is_null()).then_some(H(h));

    let (https, hote, port, chemin) = decouper(url)?;
    unsafe {
        let s = ouvrir(WinHttpOpen(w!("Ferrisdesk"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, None, None, 0))?;
        WinHttpSetTimeouts(s.0, 10_000, 10_000, 15_000, 15_000).ok()?;
        let c = ouvrir(WinHttpConnect(s.0, &HSTRING::from(hote), port, 0))?;
        let drapeaux = if https { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
        let r = ouvrir(WinHttpOpenRequest(c.0, w!("GET"), &HSTRING::from(chemin), None, None, std::ptr::null(), drapeaux))?;
        WinHttpSendRequest(r.0, None, None, 0, 0, 0).ok()?;
        WinHttpReceiveResponse(r.0, std::ptr::null_mut()).ok()?;
        let (mut code, mut n) = (0u32, 4u32);
        WinHttpQueryHeaders(r.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, None, Some(&mut code as *mut u32 as *mut c_void), &mut n, std::ptr::null_mut()).ok()?;
        if !(200..300).contains(&code) {
            return None;
        }
        let mut corps = Vec::new();
        let mut bloc = [0u8; 16 * 1024];
        loop {
            let mut lu = 0u32;
            WinHttpReadData(r.0, bloc.as_mut_ptr() as *mut c_void, bloc.len() as u32, &mut lu).ok()?;
            if lu == 0 {
                break;
            }
            corps.extend_from_slice(&bloc[..lu as usize]);
            if corps.len() > 30_000_000 {
                return None;
            }
        }
        Some(String::from_utf8_lossy(&corps).into_owned())
    }
}

/// Oublie l'agenda (source retirée).
pub fn clear() {
    if let Ok(mut r) = raws().lock() {
        r.clear();
    }
    let _ = std::fs::remove_file(cache_path());
    if let Ok(mut s) = status().lock() {
        s.clear();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn adresses() {
        use super::decouper;
        assert_eq!(decouper("https://a.fr/b?c=d#e"), Some((true, "a.fr", 443, "/b?c=d".into())));
        assert_eq!(decouper("http://a.fr:8080"), Some((false, "a.fr", 8080, "/".into())));
        assert_eq!(decouper("https://a.fr?x=1"), Some((true, "a.fr", 443, "/?x=1".into())));
        assert_eq!(decouper("ftp://a.fr/"), None);
        assert_eq!(decouper("https:///x"), None);
    }
}
