//! Avoid a second renderer when the user opens a shortcut again.
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    ptr::null,
};
use windows_sys::Win32::{
    Foundation::*,
    System::Threading::{CreateEventW, SetEvent, WaitForSingleObject},
    UI::WindowsAndMessaging::*,
};

pub struct Instance {
    name: Vec<u16>,
    ready: HANDLE,
}

impl Instance {
    pub fn acquire() -> Option<Self> {
        let mut key = DefaultHasher::new();
        std::env::current_exe().ok().hash(&mut key);
        if std::env::args_os()
            .nth(1)
            .is_some_and(|arg| arg == "--data-dir")
        {
            std::env::args_os().nth(2).hash(&mut key);
        }
        let name: Vec<_> = format!("Local\\ChaoBot-view-{:016x}", key.finish())
            .encode_utf16()
            .chain([0])
            .collect();
        unsafe {
            let ready = CreateEventW(null(), 1, 0, name.as_ptr());
            let existed = !ready.is_null() && GetLastError() == ERROR_ALREADY_EXISTS;
            let instance = Self { name, ready };
            if existed {
                WaitForSingleObject(ready, 3000);
                EnumWindows(Some(reveal), instance.name.as_ptr() as LPARAM);
                return None;
            }
            Some(instance)
        }
    }

    pub fn register(&self, hwnd: HWND) {
        if self.ready.is_null() {
            return;
        }
        unsafe {
            SetPropW(hwnd, self.name.as_ptr(), hwnd);
            SetEvent(self.ready);
        }
    }
}

unsafe extern "system" fn reveal(hwnd: HWND, key: LPARAM) -> i32 {
    unsafe {
        if GetPropW(hwnd, key as *const u16) != hwnd {
            return 1;
        }
        if IsIconic(hwnd) != 0 {
            ShowWindowAsync(hwnd, SW_RESTORE);
        }
        SetForegroundWindow(hwnd);
        0
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        if !self.ready.is_null() {
            unsafe {
                CloseHandle(self.ready);
            }
        }
    }
}
