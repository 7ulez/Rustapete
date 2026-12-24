//! Steuerfenster, globale Hotkeys, Tray-Symbol und Autostart.
use crate::win::{self, Event, CONTROLLER_CLASS};
use std::sync::atomic::{AtomicU32, Ordering};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const WM_TRAY: u32 = WM_APP + 2;
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

pub const HOTKEY_PICKER: i32 = 1;
pub const HOTKEY_NEXT: i32 = 2;
pub const HOTKEY_PREV: i32 = 3;
pub const HOTKEY_RANDOM: i32 = 4;

pub fn controller() -> windows::core::Result<HWND> {
    win::register_class(CONTROLLER_CLASS, Some(window_proc));
    unsafe {
        TASKBAR_CREATED.store(RegisterWindowMessageW(w!("TaskbarCreated")), Ordering::Relaxed);
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            CONTROLLER_CLASS,
            w!("omawall"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            win::instance(),
            None,
        )
    }
}

unsafe extern "system" fn window_proc(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        WM_HOTKEY => win::push(Event::Hotkey(wparam.0 as i32)),
        WM_DISPLAYCHANGE => win::push(Event::DisplayChanged),
        WM_COPYDATA => {
            let data = &*(lparam.0 as *const COPYDATASTRUCT);
            if data.dwData == 1 && !data.lpData.is_null() {
                let bytes = std::slice::from_raw_parts(data.lpData as *const u8, data.cbData as usize);
                win::push(Event::Command(String::from_utf8_lossy(bytes).into_owned()));
            }
            return LRESULT(1);
        }
        WM_TRAY => match lparam.0 as u32 {
            WM_LBUTTONUP => win::push(Event::TrayOpen),
            WM_RBUTTONUP | WM_CONTEXTMENU => win::push(Event::TrayMenu),
            _ => {}
        },
        m if m == TASKBAR_CREATED.load(Ordering::Relaxed) && m != 0 => win::push(Event::ExplorerRestarted),
        _ => return DefWindowProcW(window, message, wparam, lparam),
    }
    LRESULT(0)
}

/// "Ctrl+Alt+Space" → Modifikatoren und virtueller Tastencode.
fn parse(text: &str) -> Option<(HOT_KEY_MODIFIERS, u32)> {
    let mut modifiers = MOD_NOREPEAT;
    let mut key = None;
    for part in text.split('+').map(|p| p.trim().to_ascii_lowercase()) {
        match part.as_str() {
            "ctrl" | "strg" => modifiers |= MOD_CONTROL,
            "alt" => modifiers |= MOD_ALT,
            "shift" => modifiers |= MOD_SHIFT,
            "win" | "super" => modifiers |= MOD_WIN,
            "space" => key = Some(VK_SPACE.0 as u32),
            "left" => key = Some(VK_LEFT.0 as u32),
            "right" => key = Some(VK_RIGHT.0 as u32),
            "up" => key = Some(VK_UP.0 as u32),
            "down" => key = Some(VK_DOWN.0 as u32),
            p if p.len() == 1 && p.as_bytes()[0].is_ascii_alphanumeric() => {
                key = Some(p.as_bytes()[0].to_ascii_uppercase() as u32)
            }
            p => {
                let n: u32 = p.strip_prefix('f')?.parse().ok()?;
                if !(1..=24).contains(&n) {
                    return None;
                }
                key = Some(VK_F1.0 as u32 + n - 1);
            }
        }
    }
    Some((modifiers, key?))
}

pub fn register_hotkeys(window: HWND, hotkeys: &[(i32, &str)]) {
    for &(id, text) in hotkeys {
        unsafe {
            let _ = UnregisterHotKey(window, id);
            if text.is_empty() {
                continue;
            }
            match parse(text) {
                Some((modifiers, key)) => {
                    if RegisterHotKey(window, id, modifiers, key).is_err() {
                        crate::config::log(&format!("Hotkey {text} ist schon belegt"));
                    }
                }
                None => crate::config::log(&format!("Hotkey {text} nicht verstanden")),
            }
        }
    }
}

/// Symbol als BGRA: drei schräge Neonstreifen wie in der Auswahl, im mittleren Sonne und Berge.
fn icon_pixels(n: usize) -> Vec<u8> {
    // In der Einheit 32 gedacht und je Bildpunkt aus 8 × 8 Proben gemittelt.
    const SAMPLES: usize = 8;
    let mix = |a: [f32; 3], b: [f32; 3], t: f32| std::array::from_fn::<f32, 3, _>(|i| a[i] + (b[i] - a[i]) * t.clamp(0.0, 1.0));
    let rgb = |c: u32| [(c >> 16 & 255) as f32, (c >> 8 & 255) as f32, (c & 255) as f32];
    // Farbe an einer Stelle, `None` = durchsichtig.
    let paint = |x: f32, y: f32| -> Option<[f32; 3]> {
        // Links, rechts, oben, unten; nach rechts geneigt.
        let lean = (16.0 - y) * 0.16;
        let strip = |left: f32, right: f32, top: f32| {
            let (u, v) = (x - lean, (y - top) / (32.0 - 2.0 * top));
            (u >= left && u < right && (0.0..1.0).contains(&v)).then_some(((u - left) / (right - left), v))
        };
        if let Some((u, v)) = strip(9.2, 22.8, 0.6) {
            let sky = if v < 0.5 { mix(rgb(0x5b2bff), rgb(0xff2f92), v / 0.5) } else { mix(rgb(0xff2f92), rgb(0xffa02e), (v - 0.5) / 0.25) };
            let sun = ((u - 0.5) * 13.6).powi(2) + ((v - 0.40) * 30.8).powi(2) < 22.0;
            let ridge = 0.66 + (0.16 - (u - 0.30).abs() * 0.55).max(0.0) * -0.9 + (0.20 - (u - 0.78).abs() * 0.7).max(0.0) * -0.5;
            return Some(if v > ridge { mix(rgb(0x2a1266), rgb(0x0d0624), (v - ridge) / 0.35) } else if sun { rgb(0xfff3c4) } else { sky });
        }
        if let Some((_, v)) = strip(2.6, 7.6, 4.6) {
            return Some(mix(rgb(0x2ff3ff), rgb(0x2f6bff), v));
        }
        strip(24.4, 29.4, 4.6).map(|(_, v)| mix(rgb(0xffd84a), rgb(0xff5a36), v))
    };
    let mut pixels = Vec::with_capacity(n * n * 4);
    for y in 0..n {
        for x in 0..n {
            let (mut sum, mut hits) = ([0.0f32; 3], 0.0f32);
            for k in 0..SAMPLES * SAMPLES {
                let at = |cell: usize, sub: usize| (cell as f32 + (sub as f32 + 0.5) / SAMPLES as f32) * 32.0 / n as f32;
                if let Some(c) = paint(at(x, k % SAMPLES), at(y, k / SAMPLES)) {
                    (0..3).for_each(|i| sum[i] += c[i]);
                    hits += 1.0;
                }
            }
            let channel = |i: usize| (sum[i] / hits.max(1.0)).round() as u8;
            pixels.extend([channel(2), channel(1), channel(0), (hits * 255.0 / (SAMPLES * SAMPLES) as f32).round() as u8]);
        }
    }
    pixels
}

fn icon() -> HICON {
    // Genau die Größe, die Windows im Infobereich braucht; sonst wird es unscharf.
    let n = unsafe { GetSystemMetrics(SM_CXSMICON) }.clamp(16, 64);
    let pixels = icon_pixels(n as usize);
    // Zeilen der Maske sind auf 16 Bit aufgefüllt.
    let mask = vec![0u8; ((n + 15) / 16 * 2 * n) as usize];
    unsafe { CreateIcon(win::instance(), n, n, 1, 32, mask.as_ptr(), pixels.as_ptr()).unwrap_or_default() }
}

fn tray_data(window: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uID: 1,
        ..Default::default()
    }
}

pub fn add_tray(window: HWND) {
    let mut data = tray_data(window);
    data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    data.uCallbackMessage = WM_TRAY;
    data.hIcon = icon();
    for (to, from) in data.szTip.iter_mut().zip("omawall – Hintergrund wechseln".encode_utf16()) {
        *to = from;
    }
    unsafe {
        let _ = Shell_NotifyIconW(NIM_ADD, &data);
    }
}

pub fn remove_tray(window: HWND) {
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &tray_data(window));
    }
}

/// Tray-Menü anzeigen; liefert den gewählten Befehl.
pub fn tray_menu(window: HWND, hotkeys: [&str; 4], parallax: bool, span: bool, ambient: bool) -> Option<&'static str> {
    let [pick, next, prev, random] = hotkeys;
    let entries: [(&str, String); 15] = [
        ("pick", format!("Auswählen…\t{pick}")),
        ("online", "Mehr Wallpaper (online)…".into()),
        ("animated", "Animierte Wallpaper (online)…".into()),
        ("next", format!("Nächstes\t{next}")),
        ("prev", format!("Voriges\t{prev}")),
        ("random", format!("Zufällig\t{random}")),
        ("", String::new()),
        ("parallax", "Parallax-Effekt".into()),
        ("span", "Über alle Monitore strecken".into()),
        ("ambient", "Umgebungslicht (Farben des Hauptmonitors)".into()),
        ("folder", "Bilderordner öffnen".into()),
        ("settings", "Einstellungen bearbeiten".into()),
        ("reload", "Einstellungen neu laden".into()),
        ("autostart", "Mit Windows starten".into()),
        ("quit", "Beenden".into()),
    ];
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        for (i, (command, label)) in entries.iter().enumerate() {
            if command.is_empty() {
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                continue;
            }
            let on = match *command {
                "autostart" => autostart_enabled(),
                "parallax" => parallax,
                "span" => span,
                "ambient" => ambient,
                _ => false,
            };
            let checked = if on { MF_CHECKED } else { MF_UNCHECKED };
            let _ = AppendMenuW(menu, MF_STRING | checked, i + 1, &HSTRING::from(label.as_str()));
        }
        let mut point = POINT::default();
        let _ = GetCursorPos(&mut point);
        let _ = SetForegroundWindow(window);
        let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, point.x, point.y, 0, window, None);
        let _ = DestroyMenu(menu);
        let index = chosen.0.checked_sub(1)?;
        entries.get(index as usize).map(|e| e.0)
    }
}

/// Dateien oder Ordner in den Papierkorb; `false`, wenn Windows es (noch) nicht zulässt.
pub fn recycle(paths: &[std::path::PathBuf]) -> bool {
    use std::os::windows::ffi::OsStrExt;
    let mut list: Vec<u16> = Vec::new();
    for path in paths.iter().filter(|p| p.exists()) {
        list.extend(path.as_os_str().encode_wide().chain([0]));
    }
    if list.is_empty() {
        return true;
    }
    list.push(0);
    // Ohne Papierkorb (Netzlaufwerk) fragt Windows vor dem endgültigen Löschen nach.
    let flags = FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING | FOF_SILENT | FOF_NOERRORUI;
    let mut job = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(list.as_ptr()),
        fFlags: flags.0 as u16,
        ..Default::default()
    };
    unsafe { SHFileOperationW(&mut job) == 0 && !job.fAnyOperationsAborted.as_bool() }
}

pub fn open(path: &std::path::Path) {
    unsafe {
        ShellExecuteW(None, w!("open"), &HSTRING::from(path.as_os_str()), None, None, SW_SHOWNORMAL);
    }
}

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");

pub fn autostart_enabled() -> bool {
    unsafe {
        RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, w!("omawall"), RRF_RT_REG_SZ, None, None, None) == ERROR_SUCCESS
    }
}

pub fn set_autostart(enabled: bool) {
    unsafe {
        if !enabled {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, w!("omawall"));
            return;
        }
        let Ok(exe) = std::env::current_exe() else { return };
        let value: Vec<u16> = format!("\"{}\"", exe.display()).encode_utf16().chain([0]).collect();
        let _ = RegSetKeyValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            w!("omawall"),
            REG_SZ.0,
            Some(value.as_ptr() as *const _),
            (value.len() * 2) as u32,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_has_three_strips() {
        for n in [16usize, 20, 24, 32, 256] {
            let pixels = icon_pixels(n);
            let alpha = |x: usize, y: usize| pixels[(y * n + x) * 4 + 3];
            assert_eq!(pixels.len(), n * n * 4);
            assert_eq!((alpha(0, 0), alpha(n / 2, n / 2)), (0, 255));
            assert!(alpha(n * 5 / 32, n / 2) > 200 && alpha(n * 27 / 32, n / 2) > 200);
            // Zum Ansehen: Ordner in OMAWALL_ICON.
            if let Some(folder) = std::env::var_os("OMAWALL_ICON") {
                let rgba: Vec<u8> = pixels.chunks(4).flat_map(|p| [p[2], p[1], p[0], p[3]]).collect();
                image::save_buffer(std::path::Path::new(&folder).join(format!("icon{n}.png")), &rgba, n as u32, n as u32, image::ColorType::Rgba8).unwrap();
            }
        }
    }
}
