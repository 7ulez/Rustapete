//! Fenster hinter die Desktop-Symbole hängen und verdeckte Monitore erkennen.
use crate::win::{self, Monitor};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const CLASS: PCWSTR = w!("omawall.wallpaper");

pub struct Host {
    parent: HWND,
    /// Ab Windows 11 24H2 liegen die Symbole als Kind direkt in Progman.
    icons_in_progman: Option<HWND>,
}

unsafe extern "system" fn find_worker(window: HWND, data: LPARAM) -> BOOL {
    if FindWindowExW(window, None, w!("SHELLDLL_DefView"), None).is_ok() {
        if let Ok(worker) = FindWindowExW(None, window, w!("WorkerW"), None) {
            *(data.0 as *mut HWND) = worker;
            return FALSE;
        }
    }
    TRUE
}

impl Host {
    pub fn find() -> Option<Host> {
        unsafe {
            let progman = FindWindowW(w!("Progman"), None).ok()?;
            // Undokumentiert, aber seit Jahren üblich: Explorer legt die Wallpaper-Ebene an.
            let mut result = 0usize;
            SendMessageTimeoutW(progman, 0x052C, WPARAM(0xD), LPARAM(1), SMTO_NORMAL, 1000, Some(&mut result));
            if let Ok(icons) = FindWindowExW(progman, None, w!("SHELLDLL_DefView"), None) {
                return Some(Host { parent: progman, icons_in_progman: Some(icons) });
            }
            let mut worker = HWND::default();
            let _ = EnumWindows(Some(find_worker), LPARAM(&mut worker as *mut _ as isize));
            let parent = if worker.is_invalid() { progman } else { worker };
            Some(Host { parent, icons_in_progman: None })
        }
    }

    pub fn create_window(&self, monitor: &Monitor) -> windows::core::Result<HWND> {
        win::register_class(CLASS, Some(window_proc));
        unsafe {
            let layered = if self.icons_in_progman.is_some() { WS_EX_LAYERED } else { WINDOW_EX_STYLE(0) };
            let window = CreateWindowExW(
                layered | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                CLASS,
                w!("omawall"),
                WS_POPUP,
                monitor.rect.left,
                monitor.rect.top,
                monitor.width(),
                monitor.height(),
                None,
                None,
                win::instance(),
                None,
            )?;
            if layered.0 != 0 {
                SetLayeredWindowAttributes(window, COLORREF(0), 255, LWA_ALPHA)?;
            }
            SetWindowLongPtrW(window, GWL_STYLE, (WS_CHILD | WS_CLIPSIBLINGS).0 as isize);
            SetParent(window, self.parent)?;
            let mut origin = POINT { x: monitor.rect.left, y: monitor.rect.top };
            let _ = ScreenToClient(self.parent, &mut origin);
            // Direkt unter die Symbole, über das Windows-Hintergrundbild.
            let after = self.icons_in_progman.unwrap_or(HWND_TOP);
            SetWindowPos(
                window,
                after,
                origin.x,
                origin.y,
                monitor.width(),
                monitor.height(),
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )?;
            Ok(window)
        }
    }

    pub fn alive(&self) -> bool {
        unsafe { IsWindow(self.parent).as_bool() }
    }
}

unsafe extern "system" fn window_proc(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let _ = ValidateRect(window, None);
            LRESULT(0)
        }
        _ => DefWindowProcW(window, message, wparam, lparam),
    }
}

struct Coverage<'a> {
    monitors: &'a [Monitor],
    covered: Vec<bool>,
}

unsafe extern "system" fn coverage_proc(window: HWND, data: LPARAM) -> BOOL {
    let coverage = &mut *(data.0 as *mut Coverage);
    if !IsWindowVisible(window).as_bool() || IsIconic(window).as_bool() {
        return TRUE;
    }
    let mut cloaked = 0u32;
    let _ = DwmGetWindowAttribute(window, DWMWA_CLOAKED, &mut cloaked as *mut _ as *mut _, 4);
    let ex = GetWindowLongPtrW(window, GWL_EXSTYLE) as u32;
    if cloaked != 0 || ex & (WS_EX_TRANSPARENT.0 | WS_EX_TOOLWINDOW.0) != 0 {
        return TRUE;
    }
    let mut class = [0u16; 32];
    let len = GetClassNameW(window, &mut class) as usize;
    let class = String::from_utf16_lossy(&class[..len]);
    if class == "Progman" || class == "WorkerW" {
        return TRUE;
    }
    let mut rect = RECT::default();
    if GetWindowRect(window, &mut rect).is_err() {
        return TRUE;
    }
    let maximized = IsZoomed(window).as_bool();
    let handle = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
    for (i, monitor) in coverage.monitors.iter().enumerate() {
        let m = &monitor.rect;
        let fills = rect.left <= m.left && rect.top <= m.top && rect.right >= m.right && rect.bottom >= m.bottom;
        let center = POINT { x: (m.left + m.right) / 2, y: (m.top + m.bottom) / 2 };
        if fills || (maximized && MonitorFromPoint(center, MONITOR_DEFAULTTONEAREST) == handle) {
            coverage.covered[i] = true;
        }
    }
    TRUE
}

/// Je Monitor: wird er von einem maximierten oder Vollbild-Fenster verdeckt?
pub fn covered(monitors: &[Monitor]) -> Vec<bool> {
    let mut coverage = Coverage { monitors, covered: vec![false; monitors.len()] };
    unsafe {
        let _ = EnumWindows(Some(coverage_proc), LPARAM(&mut coverage as *mut _ as isize));
    }
    coverage.covered
}
