#![windows_subsystem = "windows"]

#[path = "../../native-common/client.rs"]
mod client;
mod delivery;
#[path = "../../native-common/editor.rs"]
mod editor;
#[path = "../../native-common/instance.rs"]
mod instance;
#[path = "../../native-common/probe.rs"]
mod probe;
use editor::{composing, set_text, text};
#[cfg(test)]
mod tests;

use std::{
    ptr::{null, null_mut},
    sync::mpsc,
    thread,
};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::{EM_SETREADONLY, EM_SETSEL},
            HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2},
            Input::KeyboardAndMouse::{EnableWindow, GetKeyState, SetFocus, VK_CONTROL, VK_RETURN},
            WindowsAndMessaging::*,
        },
    },
};

const DRAFT: i32 = 101;
const STATUS: i32 = 102;
const SEND: i32 = 103;
const SUBMIT: u32 = WM_APP + 1;
const CLOSE: u32 = WM_APP + 2;

unsafe extern "system" fn dialog(hwnd: HWND, msg: u32, w: WPARAM, _: LPARAM) -> isize {
    let command = match msg {
        WM_INITDIALOG => return 1,
        WM_COMMAND if w == SEND as usize => SUBMIT,
        WM_COMMAND if w == IDCANCEL as usize => CLOSE,
        WM_CLOSE => CLOSE,
        _ => return 0,
    };
    PostMessageW(hwnd, command, 0, 0);
    1
}

struct Panel {
    window: HWND,
    draft: HWND,
    status: HWND,
    send: HWND,
    port: u16,
    pending: Option<mpsc::Receiver<Result<(), String>>>,
}

impl Panel {
    fn create(port: u16) -> std::io::Result<Self> {
        unsafe {
            let window = CreateDialogParamW(
                GetModuleHandleW(null()),
                w!("QUICK"),
                null_mut(),
                Some(dialog),
                0,
            );
            if window.is_null() {
                return Err(std::io::Error::last_os_error());
            }
            Ok(Self {
                window,
                draft: GetDlgItem(window, DRAFT),
                status: GetDlgItem(window, STATUS),
                send: GetDlgItem(window, SEND),
                port,
                pending: None,
            })
        }
    }

    fn submit(&mut self) {
        if self.pending.is_some() || composing(self.draft) {
            return;
        }
        let content = text(self.draft);
        if content.trim().is_empty() {
            set_text(self.status, "请先输入消息。");
            unsafe { SetFocus(self.draft) };
            return;
        }

        let (tx, rx) = mpsc::channel();
        let port = self.port;
        let window = self.window as usize;
        let worker = thread::Builder::new().spawn(move || {
            let _ = tx.send(delivery::submit(port, "chaobot", &content));
            unsafe { PostMessageW(window as HWND, WM_NULL, 0, 0) };
        });
        if worker.is_err() {
            set_text(self.status, "无法启动发送线程，消息尚未发出。");
            return;
        }
        self.pending = Some(rx);
        unsafe {
            EnableWindow(self.send, 0);
            SendMessageW(self.draft, EM_SETREADONLY, 1, 0);
        }
        set_text(self.status, "正在发送，请稍候。");
    }

    fn check_receipt(&mut self) {
        let Some(rx) = &self.pending else { return };
        match rx.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                set_text(self.status, "请到主窗口核对是否送达。")
            }
            Ok(Err(message)) => set_text(self.status, &message),
            Ok(Ok(())) => {
                set_text(self.draft, "");
                set_text(self.status, "主控已接收。请到主窗口查看进度和审批。");
            }
        }
        self.pending = None;
        unsafe {
            SendMessageW(self.draft, EM_SETREADONLY, 0, 0);
            EnableWindow(self.send, 1);
            SetFocus(self.draft);
        }
    }

    fn dispatch(&mut self, msg: &MSG) -> bool {
        match msg.message {
            CLOSE if msg.hwnd == self.window => return self.pending.is_some(),
            SUBMIT if msg.hwnd == self.window => self.submit(),
            WM_KEYDOWN
                if msg.hwnd == self.draft
                    && msg.wParam == b'A' as usize
                    && unsafe { GetKeyState(VK_CONTROL as i32) } < 0
                    && !composing(self.draft) =>
            {
                unsafe { SendMessageW(self.draft, EM_SETSEL, 0, -1) };
            }
            WM_KEYDOWN
                if msg.hwnd == self.draft
                    && msg.wParam == VK_RETURN as usize
                    && unsafe { GetKeyState(VK_CONTROL as i32) } < 0
                    && !composing(self.draft) =>
            {
                if msg.lParam & (1 << 30) == 0 {
                    self.submit();
                }
            }
            _ => unsafe {
                if IsDialogMessageW(self.window, msg) == 0 {
                    TranslateMessage(msg);
                    DispatchMessageW(msg);
                }
            },
        }
        self.check_receipt();
        true
    }
}

impl Drop for Panel {
    fn drop(&mut self) {
        unsafe { DestroyWindow(self.window) };
    }
}

fn main() {
    let Some(instance) = instance::Instance::acquire() else {
        return;
    };
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let Ok(mut panel) = Panel::create(8787) else {
        unsafe {
            MessageBoxW(
                null_mut(),
                w!("无法打开快捷输入窗口。"),
                w!("ChaoBot"),
                MB_ICONERROR,
            )
        };
        return;
    };
    unsafe {
        let test = probe::enabled();
        ShowWindow(panel.window, if test { SW_SHOWNOACTIVATE } else { SW_SHOW });
        instance.register(panel.window);
        if test {
            windows_sys::Win32::Graphics::Gdi::UpdateWindow(panel.window);
            probe::ready(panel.draft, 0);
            assert_ne!(SetTimer(panel.window, 42, 500, None), 0);
        } else {
            SetFocus(panel.draft);
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            if test && msg.hwnd == panel.window && msg.message == WM_TIMER && msg.wParam == 42 {
                probe::sample(panel.draft);
                break;
            }
            if !panel.dispatch(&msg) {
                break;
            }
        }
    }
}
