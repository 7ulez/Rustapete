//! Kleine Win32-Helfer: Ereigniswarteschlange, Einzelinstanz, Monitore.
use std::cell::RefCell;
use std::collections::VecDeque;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::{RegisterRawInputDevices, RAWINPUTDEVICE, RIDEV_INPUTSINK, RIDEV_REMOVE};
use windows::Win32::UI::WindowsAndMessaging::*;

pub const CONTROLLER_CLASS: PCWSTR = w!("omawall.controller");

/// Fensterprozeduren legen nur Ereignisse ab, die Hauptschleife arbeitet sie ab.
pub enum Event {
    Command(String),
    Hotkey(i32),
    TrayMenu,
    TrayOpen,
    DisplayChanged,
    ExplorerRestarted,
    PickerKey(u16),
    PickerChar(char),
    PickerClick(i32, i32),
    PickerWheel(i32),
    PickerMenu(i32, i32),
    PickerPaint,
    PickerDeactivated,
}

thread_local! {
    static EVENTS: RefCell<VecDeque<Event>> = const { RefCell::new(VecDeque::new()) };
}

pub fn push(event: Event) {
    EVENTS.with(|q| q.borrow_mut().push_back(event));
}

pub fn pop() -> Option<Event> {
    EVENTS.with(|q| q.borrow_mut().pop_front())
}

pub fn instance() -> HINSTANCE {
    unsafe { GetModuleHandleW(None).map(|m| m.into()).unwrap_or_default() }
}

pub fn register_class(name: PCWSTR, proc_: WNDPROC) {
    unsafe {
        let class = WNDCLASSW {
            lpfnWndProc: proc_,
            hInstance: instance(),
            lpszClassName: name,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&class);
    }
}

pub struct InstanceGuard(HANDLE);

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

pub fn single_instance() -> Option<InstanceGuard> {
    unsafe {
        let handle = CreateMutexW(None, false, w!("Local\\omawall.single")).ok()?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = CloseHandle(handle);
            return None;
        }
        Some(InstanceGuard(handle))
    }
}

pub fn send_to_running(command: &str) {
    unsafe {
        let Ok(target) = FindWindowW(CONTROLLER_CLASS, None) else { return };
        let mut pid = 0;
        GetWindowThreadProcessId(target, Some(&mut pid));
        // Damit die laufende Instanz den Picker nach vorne holen darf.
        let _ = AllowSetForegroundWindow(pid);
        let bytes = command.as_bytes();
        let data = COPYDATASTRUCT {
            dwData: 1,
            cbData: bytes.len() as u32,
            lpData: bytes.as_ptr() as *mut _,
        };
        SendMessageW(target, WM_COPYDATA, WPARAM(0), LPARAM(&data as *const _ as isize));
    }
}

pub fn message_box(text: &str) {
    unsafe {
        MessageBoxW(None, &HSTRING::from(text), w!("omawall"), MB_OK | MB_ICONERROR);
    }
}

#[derive(Clone)]
pub struct Monitor {
    pub name: String,
    pub rect: RECT,
    pub primary: bool,
    pub scale: f32,
}

impl Monitor {
    pub fn width(&self) -> i32 {
        self.rect.right - self.rect.left
    }
    pub fn height(&self) -> i32 {
        self.rect.bottom - self.rect.top
    }
}

unsafe extern "system" fn monitor_proc(monitor: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
    let list = &mut *(data.0 as *mut Vec<Monitor>);
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    if GetMonitorInfoW(monitor, &mut info.monitorInfo).as_bool() {
        let len = info.szDevice.iter().position(|&c| c == 0).unwrap_or(info.szDevice.len());
        let (mut dpi_x, mut dpi_y) = (96, 96);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
        list.push(Monitor {
            name: String::from_utf16_lossy(&info.szDevice[..len]),
            rect: info.monitorInfo.rcMonitor,
            primary: info.monitorInfo.dwFlags & 1 != 0, // MONITORINFOF_PRIMARY
            scale: dpi_x as f32 / 96.0,
        });
    }
    TRUE
}

pub fn monitors() -> Vec<Monitor> {
    let mut list: Vec<Monitor> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(monitor_proc), LPARAM(&mut list as *mut _ as isize));
    }
    list.sort_by_key(|m| !m.primary);
    list
}

pub fn cursor() -> Option<POINT> {
    let mut point = POINT::default();
    unsafe { GetCursorPos(&mut point).ok()? };
    Some(point)
}

/// Mausbewegungen wecken die Hauptschleife, auch wenn andere Programme vorn sind.
/// So kostet Parallax bei ruhender Maus nichts.
pub fn watch_mouse(window: HWND, on: bool) {
    let device = RAWINPUTDEVICE {
        usUsagePage: 1,
        usUsage: 2,
        dwFlags: if on { RIDEV_INPUTSINK } else { RIDEV_REMOVE },
        hwndTarget: if on { window } else { HWND::default() },
    };
    unsafe {
        let _ = RegisterRawInputDevices(&[device], std::mem::size_of::<RAWINPUTDEVICE>() as u32);
    }
}

/// Index des Monitors unter dem Mauszeiger.
pub fn monitor_under_cursor(list: &[Monitor]) -> usize {
    let mut point = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut point);
    }
    list.iter()
        .position(|m| unsafe { PtInRect(&m.rect, point).as_bool() })
        .unwrap_or(0)
}
