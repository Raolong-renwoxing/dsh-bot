//! Native Windows tray and message loop.
use super::Host;
use std::{
    io,
    ptr::null_mut,
    sync::{Arc, OnceLock},
};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{Shell::*, WindowsAndMessaging::*},
    },
};

static HOST: OnceLock<Arc<Host>> = OnceLock::new();
const CALLBACK: u32 = WM_APP + 10;
const SUMMARY: u32 = WM_APP + 11;
const RETRY: usize = 1;

fn icon(hwnd: HWND, operation: u32, host: &Host) -> io::Result<()> {
    let mut data = NOTIFYICONDATAW::default();
    data.cbSize = std::mem::size_of_val(&data) as u32;
    data.hWnd = hwnd;
    data.uID = 1;
    if operation != NIM_DELETE {
        let counts = host.summary.lock().unwrap();
        let text = format!(
            "ChaoBot · {} 项待审批 · {} 个任务运行中",
            counts.pending, counts.running
        );
        drop(counts);
        data.uFlags = NIF_TIP;
        for (dst, src) in data.szTip.iter_mut().zip(text.encode_utf16()) {
            *dst = src;
        }
        if operation == NIM_ADD {
            data.uFlags |= NIF_ICON | NIF_MESSAGE;
            data.uCallbackMessage = CALLBACK;
            unsafe {
                data.hIcon = LoadIconW(GetModuleHandleW(null_mut()), IDI_APPLICATION);
                if data.hIcon.is_null() {
                    data.hIcon = LoadIconW(null_mut(), IDI_APPLICATION);
                }
            }
        }
    }
    if unsafe { Shell_NotifyIconW(operation, &data) } == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

// Unpackaged Windows installations can reject WinRT toasts. Reuse the
// existing tray icon and the same deduplicated milestone in that case.
pub(super) fn balloon(host: &Host, title: &str, body: &str) -> io::Result<()> {
    fn copy_text(dst: &mut [u16], text: &str) {
        let mut offset = 0;
        for ch in text.chars() {
            if offset + ch.len_utf16() >= dst.len() {
                break;
            }
            offset += ch.encode_utf16(&mut dst[offset..]).len();
        }
    }
    let mut data = NOTIFYICONDATAW::default();
    data.cbSize = std::mem::size_of_val(&data) as u32;
    data.hWnd = host.hwnd as HWND;
    data.uID = 1;
    data.uFlags = NIF_INFO;
    data.dwInfoFlags = NIIF_INFO | NIIF_RESPECT_QUIET_TIME;
    copy_text(&mut data.szInfoTitle, title);
    copy_text(&mut data.szInfo, body);
    if unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn refresh(hwnd: HWND, host: &Host) {
    let ok = icon(hwnd, NIM_MODIFY, host)
        .or_else(|_| icon(hwnd, NIM_ADD, host))
        .is_ok();
    host.tray_ready
        .store(ok, std::sync::atomic::Ordering::Release);
    if ok {
        unsafe {
            KillTimer(hwnd, RETRY);
        }
    } else {
        // Explorer may still be starting. Retry at low frequency until available.
        unsafe {
            SetTimer(hwnd, RETRY, 30000, None);
        }
    }
}

fn menu(hwnd: HWND, host: &Host) {
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        AppendMenuW(menu, MF_STRING, 1, w!("打开 ChaoBot 主窗口"));
        AppendMenuW(menu, MF_STRING, 4, w!("快捷输入"));
        AppendMenuW(menu, MF_SEPARATOR, 0, null_mut());
        AppendMenuW(menu, MF_STRING, 3, w!("退出 ChaoBot 和后台"));
        let mut p = POINT::default();
        GetCursorPos(&mut p);
        SetForegroundWindow(hwnd);
        let action = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            p.x,
            p.y,
            0,
            hwnd,
            null_mut(),
        );
        DestroyMenu(menu);
        PostMessageW(hwnd, WM_NULL, 0, 0);
        match action {
            1 => host.open(None),
            3 => host.quit(),
            4 => {
                if let Err(error) = host.profile.spawn("--quick-window", &[]) {
                    eprintln!("无法启动快捷输入：{error}");
                }
            }
            _ => {}
        }
    }
}

unsafe extern "system" fn dispatch(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let Some(host) = HOST.get() else {
        return DefWindowProcW(hwnd, msg, w, l);
    };
    match msg {
        CALLBACK if matches!(l as u32, WM_LBUTTONUP | NIN_BALLOONUSERCLICK) => host.open(None),
        CALLBACK if l as u32 == WM_RBUTTONUP => menu(hwnd, host),
        WM_TIMER if w == RETRY => refresh(hwnd, host),
        SUMMARY => refresh(hwnd, host),
        WM_CLOSE => {
            DestroyWindow(hwnd);
        }
        WM_DESTROY => {
            let _ = icon(hwnd, NIM_DELETE, host);
            PostQuitMessage(0);
        }
        _ if host.taskbar_created != 0 && msg == host.taskbar_created => refresh(hwnd, host),
        _ => return DefWindowProcW(hwnd, msg, w, l),
    }
    0
}

impl Host {
    pub fn quit(&self) {
        if self.attach.available_permits() == 0 {
            let _ = self.profile.close_window();
        }
        unsafe {
            PostMessageW(self.hwnd as HWND, WM_CLOSE, 0, 0);
        }
    }
    pub fn refresh(&self) {
        unsafe {
            PostMessageW(self.hwnd as HWND, SUMMARY, 0, 0);
        }
    }
}

pub fn create() -> io::Result<(usize, u32)> {
    unsafe {
        let class = WNDCLASSW {
            lpfnWndProc: Some(dispatch),
            hInstance: GetModuleHandleW(null_mut()),
            lpszClassName: w!("ChaoBot.Resident"),
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return Err(io::Error::last_os_error());
        }
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class.lpszClassName,
            w!("ChaoBot"),
            0,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            class.hInstance,
            null_mut(),
        );
        if hwnd.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok((hwnd as usize, RegisterWindowMessageW(w!("TaskbarCreated"))))
    }
}

pub fn register(host: &Arc<Host>) {
    let hwnd = host.hwnd as HWND;
    let _ = HOST.set(host.clone());
    match icon(hwnd, NIM_ADD, host) {
        Ok(()) => host
            .tray_ready
            .store(true, std::sync::atomic::Ordering::Release),
        Err(error) => {
            eprintln!("托盘注册失败：{error}");
            refresh(hwnd, host);
        }
    }
}

pub fn run() -> io::Result<()> {
    unsafe {
        let mut msg = MSG::default();
        loop {
            match GetMessageW(&mut msg, null_mut(), 0, 0) {
                -1 => return Err(io::Error::last_os_error()),
                0 => return Ok(()),
                _ => {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
    }
}
