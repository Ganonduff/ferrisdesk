//! Demandes d'administrateur (« Voulez-vous autoriser cette application… »).
//!
//! Si le programme qui demande n'est pas devant, Windows ne montre pas la question : il
//! laisse une petite fenêtre réduite qui clignote dans la barre des tâches. Quand le dock
//! remplace cette barre, on ne la voit plus. On la met donc devant, comme un clic dans la
//! barre : c'est ensuite Windows qui affiche la vraie question, et toi qui réponds.
//!
//! Même chose pour la fenêtre du programme une fois autorisé, qui s'ouvre parfois derrière.

use std::time::{Duration, Instant};

use windows::core::PCWSTR;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{SendInput, INPUT, INPUT_MOUSE};
use windows::Win32::UI::WindowsAndMessaging::*;

const CLASSE: &str = "$$$Secure UAP Dummy Window Class For Interim Dialog";

/// La demande qui attend sur le bureau, s'il y en a une.
fn en_attente() -> Option<HWND> {
    let c: Vec<u16> = CLASSE.encode_utf16().chain([0]).collect();
    unsafe { FindWindowW(PCWSTR(c.as_ptr()), PCWSTR::null()) }.ok().filter(|h| !h.is_invalid())
}

fn mettre_devant(h: HWND) {
    unsafe {
        // Windows n'accepte que d'un programme qui vient d'agir sur l'entrée (voir dock::activate).
        SendInput(&[INPUT { r#type: INPUT_MOUSE, ..Default::default() }], std::mem::size_of::<INPUT>() as i32);
        // La fenêtre appartient au système : on ne peut pas lui parler, seulement y basculer.
        SwitchToThisWindow(h, true);
    }
}

/// La question de Windows est-elle à l'écran ? Elle s'affiche sur un bureau à part, comme
/// l'écran verrouillé : on reconnaît le programme qui la pose.
fn question_affichee() -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::*;
    unsafe {
        if !GetForegroundWindow().is_invalid() {
            return false;
        }
        let Ok(l) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return false };
        let mut p = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut trouve = false;
        let mut suite = Process32FirstW(l, &mut p).is_ok();
        while suite && !trouve {
            let n = p.szExeFile.iter().position(|c| *c == 0).unwrap_or(0);
            trouve = String::from_utf16_lossy(&p.szExeFile[..n]).eq_ignore_ascii_case("consent.exe");
            suite = Process32NextW(l, &mut p).is_ok();
        }
        let _ = CloseHandle(l);
        trouve
    }
}

/// La fenêtre arrivée depuis `avant`, et si elle est déjà devant.
fn arrivee(avant: &[HWND]) -> Option<(HWND, bool)> {
    let devant = unsafe { GetForegroundWindow() };
    let neuves: Vec<HWND> = crate::dock::app_windows().into_iter().filter(|h| !avant.contains(h)).collect();
    neuves.iter().find(|h| **h == devant).or(neuves.first()).map(|h| (*h, *h == devant))
}

/// Surveille les demandes, tant que Ferrisdesk tourne. Chaque fenêtre n'est mise devant
/// qu'une fois : si tu en sors, elle ne revient pas te déranger.
pub fn surveiller() {
    std::thread::spawn(|| {
        let mut vue = 0isize;
        loop {
            std::thread::sleep(Duration::from_millis(300));
            let h = en_attente();
            let id = h.map(|h| h.0 as isize).unwrap_or(0);
            if let Some(h) = h.filter(|h| id != vue && unsafe { GetForegroundWindow() } != *h) {
                mettre_devant(h);
                crate::journal::log("Demande d'administrateur en attente : mise devant");
            }
            vue = id;
            if question_affichee() {
                apres_reponse();
            }
        }
    });
}

/// Après la réponse, le programme autorisé n'a plus le droit de passer devant : sa fenêtre
/// s'ouvre souvent derrière les autres. On y met la première qui arrive.
fn apres_reponse() {
    let avant = crate::dock::app_windows();
    while question_affichee() {
        std::thread::sleep(Duration::from_millis(200));
    }
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(20) && !question_affichee() {
        std::thread::sleep(Duration::from_millis(250));
        if arrivee(&avant).is_none() {
            continue;
        }
        // Un instant pour passer devant toute seule.
        std::thread::sleep(Duration::from_millis(350));
        if let Some((h, false)) = arrivee(&avant) {
            mettre_devant(h);
            crate::journal::log("Fenêtre ouverte derrière après une demande d'administrateur : mise devant");
        }
        return;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Une fenêtre d'un autre programme, ouverte derrière, est repérée et mise devant.
    /// `cargo test fenetre_derriere_reelle -- --ignored --nocapture` (3 s)
    #[test]
    #[ignore]
    fn fenetre_derriere_reelle() {
        unsafe {
            let depart = GetForegroundWindow();
            let avant = crate::dock::app_windows();
            // Sans activer : elle s'ouvre derrière.
            let script = "Add-Type -AssemblyName System.Windows.Forms; Add-Type -ReferencedAssemblies System.Windows.Forms 'public class F : System.Windows.Forms.Form { protected override bool ShowWithoutActivation { get { return true; } } }'; $f = New-Object F; $f.Text = 'Essai Ferrisdesk'; $f.Width = 260; $f.Height = 120; $t = New-Object System.Windows.Forms.Timer; $t.Interval = 6000; $t.Add_Tick({ $f.Close() }); $t.Start(); [System.Windows.Forms.Application]::Run($f)";
            let mut p = std::process::Command::new("powershell.exe").args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", script]).spawn().unwrap();
            let t = Instant::now();
            let vue = loop {
                if let Some(v) = arrivee(&avant).filter(|v| crate::dock::win_title(v.0) == "Essai Ferrisdesk") {
                    break v;
                }
                assert!(t.elapsed() < Duration::from_secs(15), "jamais apparue");
                std::thread::sleep(Duration::from_millis(50));
            };
            std::thread::sleep(Duration::from_millis(400));
            let derriere = GetForegroundWindow() != vue.0;
            mettre_devant(vue.0);
            std::thread::sleep(Duration::from_millis(400));
            let devant = GetForegroundWindow() == vue.0;
            let _ = p.kill();
            crate::dock::activate(depart);
            println!("ouverte derrière : {derriere}, puis devant : {devant}");
            assert!(derriere && devant);
        }
    }

    /// Un programme en arrière-plan demande les droits d'administrateur pendant qu'une autre
    /// fenêtre est devant : la demande reste cachée, puis on la met devant. Répondre « Non ».
    /// `cargo test demande_admin_reelle -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn demande_admin_reelle() {
        use windows::core::w;
        unsafe {
            // Lancé avant que la fenêtre passe devant : il n'a pas le droit d'y passer lui-même.
            let mut fond = std::process::Command::new("powershell.exe").args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", "Start-Sleep 3; try { Start-Process regedit.exe -Verb RunAs -ErrorAction Stop } catch {}"]).spawn().unwrap();
            let h = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST, w!("STATIC"), w!("Essai Ferrisdesk"), WS_POPUP | WS_VISIBLE | WS_BORDER, 300, 300, 260, 60, HWND::default(), HMENU::default(), None, None).unwrap();
            let t = Instant::now();
            let (mut avant, mut mise) = (String::new(), false);
            while t.elapsed() < Duration::from_secs(40) {
                let mut m = MSG::default();
                while PeekMessageW(&mut m, HWND::default(), 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&m);
                }
                if t.elapsed() < Duration::from_secs(3) {
                    crate::dock::activate(h);
                    let _ = LockSetForegroundWindow(LSFW_LOCK);
                }
                std::thread::sleep(Duration::from_millis(50));
                let a = en_attente();
                let e = match a {
                    Some(a) => format!("en attente, visible {}, réduite {}, devant {}", IsWindowVisible(a).as_bool(), IsIconic(a).as_bool(), GetForegroundWindow() == a),
                    None => format!("rien en attente, {}", if GetForegroundWindow().is_invalid() { "écran sécurisé" } else { "bureau normal" }),
                };
                if e != avant {
                    println!("{:.1} s : {e}", t.elapsed().as_secs_f32());
                    avant = e;
                }
                // Laissée cachée jusqu'à 7 s pour le constat.
                if let Some(a) = a.filter(|_| !mise && t.elapsed() > Duration::from_secs(7)) {
                    mettre_devant(a);
                    mise = true;
                    println!("{:.1} s : mise devant", t.elapsed().as_secs_f32());
                }
                if t.elapsed() > Duration::from_secs(5) && fond.try_wait().is_ok_and(|r| r.is_some()) {
                    break; // répondu
                }
            }
            let _ = DestroyWindow(h);
            let _ = fond.kill();
        }
    }
}
