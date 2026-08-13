use crate::model::PlatformEvent;
#[cfg(windows)]
use crate::model::{ScreenPoint, SelectionContext, WorkArea};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver},
    Arc, Mutex,
};
#[cfg(windows)]
use std::sync::{
    atomic::AtomicU32,
    mpsc::{Sender, SyncSender},
};
use std::thread::{self, JoinHandle};

#[derive(Clone)]
pub struct RepaintHandle {
    context: Arc<Mutex<Option<eframe::egui::Context>>>,
}

impl RepaintHandle {
    pub fn new() -> Self {
        Self {
            context: Arc::new(Mutex::new(None)),
        }
    }

    pub fn set_context(&self, context: eframe::egui::Context) {
        if let Ok(mut current) = self.context.lock() {
            *current = Some(context);
        }
    }

    pub fn request(&self) {
        let context = self
            .context
            .lock()
            .ok()
            .and_then(|current| current.clone());
        if let Some(context) = context {
            context.request_repaint();
        }
    }
}

impl Default for RepaintHandle {
    fn default() -> Self {
        Self::new()
    }
}

pub enum StartOutcome {
    Started(PlatformRuntime),
    AlreadyRunning,
}

pub struct PlatformRuntime {
    pub events: Receiver<PlatformEvent>,
    pub repaint: RepaintHandle,
    shutdown: Option<ShutdownHandle>,
    join: Option<JoinHandle<()>>,
    #[cfg(windows)]
    instance_guard: Option<InstanceGuard>,
}

impl PlatformRuntime {
    pub fn set_context(&self, context: eframe::egui::Context) {
        self.repaint.set_context(context);
    }
}

impl Drop for PlatformRuntime {
    fn drop(&mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            shutdown.signal();
        }
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
        #[cfg(windows)]
        {
            let _ = self.instance_guard.take();
        }
    }
}

#[cfg(windows)]
fn request_thread_shutdown(thread_id: &AtomicU32) {
    let id = thread_id.load(Ordering::Acquire);
    if id != 0 {
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::PostThreadMessageW(
                id,
                WM_QUIT,
                windows::Win32::Foundation::WPARAM(0),
                windows::Win32::Foundation::LPARAM(0),
            );
        }
    }
}

struct ShutdownHandle {
    #[cfg(windows)]
    thread_id: Arc<AtomicU32>,
    sent: AtomicBool,
}

impl ShutdownHandle {
    fn signal(&self) {
        if self.sent.swap(true, Ordering::AcqRel) {
            return;
        }
        #[cfg(windows)]
        request_thread_shutdown(&self.thread_id);
    }
}

#[cfg(windows)]
const CLASS_NAME: windows::core::PCWSTR = windows::core::w!("GitCursorMenuEguiHelper");
#[cfg(windows)]
const MUTEX_NAME: windows::core::PCWSTR =
    windows::core::w!("Local\\GitCursorMenuEgui.SingleInstance");
#[cfg(windows)]
const WM_APP_SHOW: u32 = 0x8000 + 1;
#[cfg(windows)]
const WM_APP_TRAY: u32 = 0x8000 + 2;
#[cfg(windows)]
const WM_APP_HELPER: u32 = 0x8000 + 3;
#[cfg(windows)]
const WM_QUIT: u32 = 0x0012;
#[cfg(windows)]
const WM_NCCREATE: u32 = 0x0081;
#[cfg(windows)]
const WM_CLOSE: u32 = 0x0010;
#[cfg(windows)]
const WM_DESTROY: u32 = 0x0002;
#[cfg(windows)]
const WM_HOTKEY: u32 = 0x0312;
#[cfg(windows)]
const WM_CONTEXTMENU: u32 = 0x007b;
#[cfg(windows)]
const WM_LBUTTONUP: u32 = 0x0202;
#[cfg(windows)]
const WM_RBUTTONUP: u32 = 0x0205;
#[cfg(windows)]
const WM_NULL: u32 = 0x0000;
#[cfg(windows)]
const HOTKEY_ID: i32 = 9;
#[cfg(windows)]
const TRAY_ID: u32 = 1;
#[cfg(windows)]
const TRAY_OPEN_ID: u32 = 1;
#[cfg(windows)]
const TRAY_ABOUT_ID: u32 = 2;
#[cfg(windows)]
const TRAY_EXIT_ID: u32 = 3;
#[cfg(windows)]
const NIN_SELECT: u32 = 0x0400;
#[cfg(windows)]
const NIN_KEYSELECT: u32 = 0x0401;
#[cfg(windows)]
const NIN_POPUPOPEN: u32 = 0x0406;
#[cfg(windows)]
const NIN_POPUPCLOSE: u32 = 0x0407;

#[cfg(windows)]
struct InstanceGuard(windows::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl Drop for InstanceGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

#[cfg(windows)]
pub fn start() -> Result<StartOutcome, String> {
    use windows::Win32::Foundation::{GetLastError, LPARAM, WPARAM, ERROR_ALREADY_EXISTS};
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW};

    let mutex = unsafe { CreateMutexW(None, true, MUTEX_NAME) }
        .map_err(|error| format!("Could not create the single-instance mutex: {error}"))?;
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(mutex);
        }
        for _ in 0..50 {
            if let Ok(hwnd) = unsafe { FindWindowW(CLASS_NAME, None) } {
                unsafe {
                    let _ = PostMessageW(Some(hwnd), WM_APP_SHOW, WPARAM(0), LPARAM(0));
                }
                break;
            }
            thread::sleep(std::time::Duration::from_millis(10));
        }
        return Ok(StartOutcome::AlreadyRunning);
    }

    let (event_tx, event_rx) = mpsc::channel();
    let repaint = RepaintHandle::new();
    let thread_id = Arc::new(AtomicU32::new(0));
    let thread_id_for_worker = thread_id.clone();
    let repaint_for_worker = repaint.clone();
    let (ready_tx, ready_rx) = mpsc::sync_channel(1);
    let join = match thread::Builder::new()
        .name("git-cursor-menu-win32".into())
        .spawn(move || {
            let result = helper_main(
                event_tx,
                repaint_for_worker,
                thread_id_for_worker,
                ready_tx.clone(),
            );
            if let Err(error) = result {
                let _ = ready_tx.send(Err(error));
            }
        })
    {
        Ok(join) => join,
        Err(error) => {
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(mutex);
            }
            return Err(format!("Could not start the Windows helper thread: {error}"));
        }
    };

    let ready = match ready_rx.recv_timeout(std::time::Duration::from_secs(5)) {
        Ok(ready) => ready,
        Err(error) => {
            request_thread_shutdown(&thread_id);
            let _ = join.join();
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(mutex);
            }
            return Err(format!(
                "The Windows helper thread did not start in time: {error}"
            ));
        }
    };
    if let Err(error) = ready {
        let _ = join.join();
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(mutex);
        }
        return Err(error);
    }

    Ok(StartOutcome::Started(PlatformRuntime {
        events: event_rx,
        repaint,
        shutdown: Some(ShutdownHandle {
            thread_id,
            sent: AtomicBool::new(false),
        }),
        join: Some(join),
        instance_guard: Some(InstanceGuard(mutex)),
    }))
}

#[cfg(not(windows))]
pub fn start() -> Result<StartOutcome, String> {
    let (_event_tx, event_rx) = mpsc::channel();
    Ok(StartOutcome::Started(PlatformRuntime {
        events: event_rx,
        repaint: RepaintHandle::new(),
        shutdown: Some(ShutdownHandle {
            sent: AtomicBool::new(false),
        }),
        join: None,
    }))
}

#[cfg(windows)]
struct HelperState {
    hwnd: windows::Win32::Foundation::HWND,
    events: Sender<PlatformEvent>,
    repaint: RepaintHandle,
    icon: windows::Win32::UI::WindowsAndMessaging::HICON,
    taskbar_message: u32,
    tray_added: bool,
    hotkey_registered: bool,
}

#[cfg(windows)]
fn helper_main(
    events: Sender<PlatformEvent>,
    repaint: RepaintHandle,
    thread_id: Arc<AtomicU32>,
    ready: SyncSender<Result<(), String>>,
) -> Result<u32, String> {
    use std::ffi::c_void;
    use std::mem::size_of;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::HINSTANCE;
    use windows::Win32::Graphics::Gdi::HBRUSH;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, DispatchMessageW, GetMessageW,
        LoadCursorW, LoadIconW, RegisterClassExW, RegisterWindowMessageW, ShowWindow,
        TranslateMessage, UnregisterClassW, WNDCLASSEXW, IDC_ARROW, IDI_APPLICATION, SW_HIDE,
        WINDOW_EX_STYLE, WINDOW_STYLE,
    };

    let hmodule = unsafe { GetModuleHandleW(None) }
        .map_err(|error| format!("Could not obtain the module handle: {error}"))?;
    let hinstance = HINSTANCE(hmodule.0);
    let icon = unsafe {
        LoadIconW(Some(hinstance), PCWSTR(1 as *const u16))
            .or_else(|_| LoadIconW(None, IDI_APPLICATION))
            .map_err(|error| format!("Could not load the application icon: {error}"))?
    };
    let cursor = unsafe {
        LoadCursorW(None, IDC_ARROW)
            .map_err(|error| format!("Could not load the arrow cursor: {error}"))?
    };
    let taskbar_message =
        unsafe { RegisterWindowMessageW(windows::core::w!("TaskbarCreated")) };
    let class = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(window_proc),
        hInstance: hinstance,
        hIcon: icon,
        hIconSm: icon,
        hCursor: cursor,
        hbrBackground: HBRUSH::default(),
        lpszClassName: CLASS_NAME,
        ..Default::default()
    };
    let atom = unsafe { RegisterClassExW(&class) };
    if atom == 0 {
        return Err("Could not register the Windows helper window class.".into());
    }

    let state = Box::new(HelperState {
        hwnd: windows::Win32::Foundation::HWND::default(),
        events,
        repaint,
        icon,
        taskbar_message,
        tray_added: false,
        hotkey_registered: false,
    });
    let state_ptr = Box::into_raw(state);
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0x0000_0080 | 0x0800_0000),
            CLASS_NAME,
            windows::core::w!("Git Cursor Menu"),
            WINDOW_STYLE(0),
            0,
            0,
            1,
            1,
            None,
            None,
            Some(hinstance),
            Some(state_ptr.cast::<c_void>() as *const c_void),
        )
        .map_err(|error| {
            unsafe {
                let _ = UnregisterClassW(CLASS_NAME, Some(hinstance));
            }
            drop(Box::from_raw(state_ptr));
            format!("Could not create the Windows helper window: {error}")
        })?
    };
    unsafe {
        (*state_ptr).hwnd = hwnd;
        let _ = ShowWindow(hwnd, SW_HIDE);
    }

    let current_thread_id = unsafe { windows::Win32::System::Threading::GetCurrentThreadId() };
    thread_id.store(current_thread_id, Ordering::Release);
    let state = unsafe { &mut *state_ptr };
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        RegisterHotKey, MOD_ALT, MOD_NOREPEAT, VK_9,
    };
    state.hotkey_registered = unsafe {
        RegisterHotKey(
            Some(hwnd),
            HOTKEY_ID,
            MOD_ALT | MOD_NOREPEAT,
            VK_9.0 as u32,
        )
        .is_ok()
    };
    if !state.hotkey_registered {
        send_event(
            state,
            PlatformEvent::HotkeyUnavailable(
                "Alt+9 is already registered by another application.".into(),
            ),
        );
    }
    state.tray_added = add_tray_icon(hwnd, icon);
    if !state.tray_added {
        unsafe {
            let _ = DestroyWindow(hwnd);
            let _ = UnregisterClassW(CLASS_NAME, Some(hinstance));
            drop(Box::from_raw(state_ptr));
        }
        return Err("Could not add the Git Cursor Menu tray icon.".into());
    }

    let _ = ready.send(Ok(()));
    let mut message = windows::Win32::UI::WindowsAndMessaging::MSG::default();
    loop {
        let result = unsafe { GetMessageW(&mut message, None, 0, 0) }.0;
        if result <= 0 {
            break;
        }
        unsafe {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }

    let state = unsafe { &mut *state_ptr };
    if state.tray_added {
        delete_tray_icon(state.hwnd);
        state.tray_added = false;
    }
    if state.hotkey_registered {
        use windows::Win32::UI::Input::KeyboardAndMouse::UnregisterHotKey;
        unsafe {
            let _ = UnregisterHotKey(Some(state.hwnd), HOTKEY_ID);
        }
        state.hotkey_registered = false;
    }
    unsafe {
        let _ = DestroyWindow(state.hwnd);
        let _ = UnregisterClassW(CLASS_NAME, Some(hinstance));
        drop(Box::from_raw(state_ptr));
    }
    Ok(current_thread_id)
}

#[cfg(windows)]
fn send_event(state: &HelperState, event: PlatformEvent) {
    if state.events.send(event).is_ok() {
        state.repaint.request();
    }
}

#[cfg(windows)]
unsafe extern "system" fn window_proc(
    hwnd: windows::Win32::Foundation::HWND,
    message: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use std::ffi::c_void;
    use windows::Win32::UI::WindowsAndMessaging::{
        DefWindowProcW, GetWindowLongPtrW, SetWindowLongPtrW, CREATESTRUCTW, GWLP_USERDATA,
    };

    if message == WM_NCCREATE {
        let create = unsafe { &*(lparam.0 as *const CREATESTRUCTW) };
        unsafe {
            SetWindowLongPtrW(
                hwnd,
                GWLP_USERDATA,
                create.lpCreateParams as *const c_void as isize,
            );
        }
    }

    let state_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
    if state_ptr == 0 {
        return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
    }
    let state = unsafe { &mut *(state_ptr as *mut HelperState) };

    if message == state.taskbar_message {
        state.tray_added = add_tray_icon(hwnd, state.icon);
        send_event(state, PlatformEvent::TaskbarCreated);
        return windows::Win32::Foundation::LRESULT(0);
    }
    match message {
        WM_APP_SHOW => {
            open_palette(state, false);
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_HOTKEY => {
            if wparam.0 as i32 == HOTKEY_ID {
                open_palette(state, true);
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_APP_TRAY => {
            // NOTIFYICON_VERSION_4 stores the notification code in LOWORD(lParam).
            handle_tray_message(state, (lparam.0 as u32) & 0xffff);
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_CLOSE | WM_APP_HELPER => {
            unsafe {
                windows::Win32::UI::WindowsAndMessaging::PostQuitMessage(0);
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_DESTROY => {
            unsafe {
                windows::Win32::UI::WindowsAndMessaging::PostQuitMessage(0);
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

#[cfg(windows)]
fn open_palette(state: &HelperState, toggle: bool) {
    let (cursor, work_area) = screen_snapshot();
    let selection = selection_for_foreground();
    let event = if toggle {
        PlatformEvent::TogglePalette {
            cursor,
            work_area,
            selection,
        }
    } else {
        PlatformEvent::ShowPalette {
            cursor,
            work_area,
            selection,
        }
    };
    send_event(state, event);
}

#[cfg(windows)]
fn handle_tray_message(state: &HelperState, event: u32) {
    match event {
        WM_CONTEXTMENU | WM_RBUTTONUP | NIN_POPUPOPEN => show_tray_menu(state),
        WM_LBUTTONUP | NIN_SELECT | NIN_KEYSELECT => open_palette(state, false),
        NIN_POPUPCLOSE => {}
        _ => {}
    }
}

#[cfg(windows)]
fn show_tray_menu(state: &HelperState) {
    use windows::Win32::Foundation::{LPARAM, POINT, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, PostMessageW,
        SetForegroundWindow, TrackPopupMenuEx, MF_STRING, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    };

    let Ok(menu) = (unsafe { CreatePopupMenu() }) else {
        return;
    };
    let about = windows::core::w!("About Git Cursor Menu");
    let open = windows::core::w!("Open menu");
    let exit = windows::core::w!("Exit");
    unsafe {
        let _ = AppendMenuW(menu, MF_STRING, TRAY_OPEN_ID as usize, open);
        let _ = AppendMenuW(menu, MF_STRING, TRAY_ABOUT_ID as usize, about);
        let _ = AppendMenuW(menu, MF_STRING, TRAY_EXIT_ID as usize, exit);
        let mut point = POINT::default();
        let _ = GetCursorPos(&mut point);
        let _ = SetForegroundWindow(state.hwnd);
        let flags = TPM_RETURNCMD.0 | TPM_RIGHTBUTTON.0;
        let command = TrackPopupMenuEx(menu, flags, point.x, point.y, state.hwnd, None).0;
        let _ = PostMessageW(Some(state.hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        if command as u32 == TRAY_OPEN_ID {
            open_palette(state, false);
        } else if command as u32 == TRAY_ABOUT_ID {
            let (cursor, work_area) = screen_snapshot();
            send_event(state, PlatformEvent::About { cursor, work_area });
        } else if command as u32 == TRAY_EXIT_ID {
            send_event(state, PlatformEvent::ExitRequested);
        }
        let notify = tray_data(state.hwnd, state.icon);
        let _ = windows::Win32::UI::Shell::Shell_NotifyIconW(
            windows::Win32::UI::Shell::NIM_SETFOCUS,
            &notify,
        );
    }
}

#[cfg(windows)]
fn add_tray_icon(
    hwnd: windows::Win32::Foundation::HWND,
    icon: windows::Win32::UI::WindowsAndMessaging::HICON,
) -> bool {
    unsafe {
        let mut data = tray_data(hwnd, icon);
        if !windows::Win32::UI::Shell::Shell_NotifyIconW(
            windows::Win32::UI::Shell::NIM_ADD,
            &data,
        )
        .as_bool()
        {
            return false;
        }
        data.Anonymous.uVersion = 4;
        let _ = windows::Win32::UI::Shell::Shell_NotifyIconW(
            windows::Win32::UI::Shell::NIM_SETVERSION,
            &data,
        );
        true
    }
}

#[cfg(windows)]
fn delete_tray_icon(hwnd: windows::Win32::Foundation::HWND) {
    unsafe {
        let data = tray_data(hwnd, windows::Win32::UI::WindowsAndMessaging::HICON::default());
        let _ = windows::Win32::UI::Shell::Shell_NotifyIconW(
            windows::Win32::UI::Shell::NIM_DELETE,
            &data,
        );
    }
}

#[cfg(windows)]
fn tray_data(
    hwnd: windows::Win32::Foundation::HWND,
    icon: windows::Win32::UI::WindowsAndMessaging::HICON,
) -> windows::Win32::UI::Shell::NOTIFYICONDATAW {
    use std::mem::size_of;
    let mut data = windows::Win32::UI::Shell::NOTIFYICONDATAW::default();
    data.cbSize = size_of::<windows::Win32::UI::Shell::NOTIFYICONDATAW>() as u32;
    data.hWnd = hwnd;
    data.uID = TRAY_ID;
    data.uFlags = windows::Win32::UI::Shell::NIF_MESSAGE
        | windows::Win32::UI::Shell::NIF_ICON
        | windows::Win32::UI::Shell::NIF_TIP;
    data.uCallbackMessage = WM_APP_TRAY;
    data.hIcon = icon;
    let tip: Vec<u16> = "Git Cursor Menu • Alt+9"
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let length = tip.len().min(data.szTip.len());
    data.szTip[..length].copy_from_slice(&tip[..length]);
    data
}

#[cfg(windows)]
fn screen_snapshot() -> (ScreenPoint, WorkArea) {
    use std::mem::size_of;
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    };
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

    unsafe {
        let mut point = POINT::default();
        let _ = GetCursorPos(&mut point);
        let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let _ = GetMonitorInfoW(monitor, &mut info);
        let mut dpi_x = 96_u32;
        let mut dpi_y = 96_u32;
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
        (
            ScreenPoint {
                x: point.x,
                y: point.y,
            },
            WorkArea {
                left: info.rcWork.left,
                top: info.rcWork.top,
                right: info.rcWork.right,
                bottom: info.rcWork.bottom,
                dpi_scale: dpi_x.max(dpi_y) as f32 / 96.0,
            },
        )
    }
}

#[cfg(windows)]
fn selection_for_foreground() -> Option<SelectionContext> {
    use std::ffi::c_void;
    use windows::core::Interface;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_LOCAL_SERVER,
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
    };
    use windows::Win32::System::Variant::VARIANT;
    use windows::Win32::UI::Shell::{
        IShellFolderViewDual, IShellWindows, IWebBrowserApp, ShellWindows,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetAncestor, GetForegroundWindow, GA_ROOT,
    };

    unsafe {
        if CoInitializeEx(
            None,
            COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE,
        )
        .is_err()
        {
            return None;
        }
        let result = (|| {
            let foreground = GetAncestor(GetForegroundWindow(), GA_ROOT);
            let windows: IShellWindows =
                CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER).ok()?;
            let count = windows.Count().ok()?;
            for index in 0..count {
                let index_variant = VARIANT::from(index);
                let Ok(dispatch) = windows.Item(&index_variant) else {
                    continue;
                };
                let Ok(browser) = dispatch.cast::<IWebBrowserApp>() else {
                    continue;
                };
                let Ok(browser_handle) = browser.HWND() else {
                    continue;
                };
                let browser_hwnd = HWND(browser_handle as *mut c_void);
                if GetAncestor(browser_hwnd, GA_ROOT) != foreground {
                    continue;
                }
                let Ok(document) = browser.Document() else {
                    continue;
                };
                let Ok(view) = document.cast::<IShellFolderViewDual>() else {
                    continue;
                };
                let Ok(selected) = view.SelectedItems() else {
                    continue;
                };
                let Ok(selected_count) = selected.Count() else {
                    continue;
                };
                for selected_index in 0..selected_count {
                    let item_variant = VARIANT::from(selected_index);
                    let Ok(item) = selected.Item(&item_variant) else {
                        continue;
                    };
                    let Ok(is_file_system) = item.IsFileSystem() else {
                        continue;
                    };
                    if !is_file_system.as_bool() {
                        continue;
                    }
                    let Ok(path) = item.Path() else {
                        continue;
                    };
                    let path = path.to_string();
                    let path = std::path::PathBuf::from(path);
                    if path.is_absolute() {
                        return Some(SelectionContext::from_path(path));
                    }
                }
            }
            None
        })();
        CoUninitialize();
        result
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires an interactive Windows shell/tray session"]
    fn named_mutex_allows_only_one_runtime() {
        let first = match start().expect("first platform runtime should start") {
            StartOutcome::Started(runtime) => runtime,
            StartOutcome::AlreadyRunning => {
                panic!("the test process unexpectedly found an existing instance")
            }
        };
        let second = start().expect("second start should be handled cleanly");
        assert!(matches!(second, StartOutcome::AlreadyRunning));
        drop(first);
    }
}
