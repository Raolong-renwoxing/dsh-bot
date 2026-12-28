use windows_sys::Win32::{
    Foundation::HWND,
    UI::{Input::Ime::*, WindowsAndMessaging::*},
};

pub fn composing(hwnd: HWND) -> bool {
    unsafe {
        let ctx = ImmGetContext(hwnd);
        if ctx.is_null() {
            return false;
        }
        let bytes = ImmGetCompositionStringW(ctx, GCS_COMPSTR, std::ptr::null_mut(), 0);
        ImmReleaseContext(hwnd, ctx);
        bytes > 0
    }
}

pub fn set_text(window: HWND, text: &str) {
    let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
    unsafe { SetWindowTextW(window, wide.as_ptr()) };
}

pub fn text(window: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(window) + 1;
        let mut buf = vec![0u16; len as usize];
        let copied = GetWindowTextW(window, buf.as_mut_ptr(), len);
        String::from_utf16_lossy(&buf[..copied as usize])
    }
}
