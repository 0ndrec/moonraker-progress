//! Small Win32 helpers: single instance, message box, opening URLs, autostart, message loop wake-up.

use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
use windows_sys::Win32::System::Threading::{CreateMutexW, GetCurrentThreadId};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, IDYES, MB_ICONERROR, MB_ICONINFORMATION, MB_ICONQUESTION, MB_SETFOREGROUND,
    MB_YESNO, MSG, MessageBoxW, PostThreadMessageW, SW_SHOWNORMAL, TranslateMessage, WM_APP,
};

const APP_NAME: &str = "MoonrakerProgress";
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// Returns `false` if another instance is already running. The mutex lives until the process exits.
pub fn single_instance() -> bool {
    let name = wide("Local\\MoonrakerProgress.SingleInstance");
    unsafe {
        CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        GetLastError() != ERROR_ALREADY_EXISTS
    }
}

pub fn fatal(msg: &str) -> ! {
    let (t, m) = (wide("Moonraker Progress"), wide(msg));
    unsafe { MessageBoxW(std::ptr::null_mut(), m.as_ptr(), t.as_ptr(), MB_ICONERROR) };
    std::process::exit(1);
}

/// A Yes/No question. Blocks until answered (the message box runs its own message loop).
pub fn ask(msg: &str) -> bool {
    let (t, m) = (wide("Moonraker Progress"), wide(msg));
    unsafe { MessageBoxW(std::ptr::null_mut(), m.as_ptr(), t.as_ptr(), MB_YESNO | MB_ICONQUESTION | MB_SETFOREGROUND) == IDYES }
}

pub fn info(msg: &str) {
    let (t, m) = (wide("Moonraker Progress"), wide(msg));
    unsafe { MessageBoxW(std::ptr::null_mut(), m.as_ptr(), t.as_ptr(), MB_ICONINFORMATION | MB_SETFOREGROUND) };
}

/// Opens a URL or file with its default handler (browser, text editor).
pub fn open(target: &str) {
    let (op, file) = (wide("open"), wide(target));
    unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            op.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
}

pub fn autostart_enabled() -> bool {
    winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
        .open_subkey(RUN_KEY)
        .and_then(|k| k.get_value::<String, _>(APP_NAME))
        .is_ok()
}

/// Adds or removes this exe in HKCU\...\Run.
pub fn set_autostart(on: bool) {
    let hkcu = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER);
    if let Ok((key, _)) = hkcu.create_subkey(RUN_KEY) {
        if on {
            let exe = std::env::current_exe().unwrap_or_default();
            let _ = key.set_value(APP_NAME, &format!("\"{}\"", exe.display()));
        } else {
            let _ = key.delete_value(APP_NAME);
        }
    }
}

/// Wakes the UI thread's message loop from another thread.
#[derive(Clone, Copy)]
pub struct Waker(u32);

impl Waker {
    pub fn for_current_thread() -> Self {
        Waker(unsafe { GetCurrentThreadId() })
    }

    pub fn wake(&self) {
        unsafe { PostThreadMessageW(self.0, WM_APP, 0, 0) };
    }
}

/// Runs the Win32 message loop, calling `after_each` after every message (window messages are
/// dispatched first; wake-ups only trigger the callback). Stops when `after_each` returns `false`.
pub fn run_message_loop(mut after_each: impl FnMut() -> bool) {
    let mut msg: MSG = unsafe { std::mem::zeroed() };
    loop {
        if unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) } <= 0 {
            return;
        }
        if !(msg.hwnd.is_null() && msg.message == WM_APP) {
            unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if !after_each() {
            return;
        }
    }
}
