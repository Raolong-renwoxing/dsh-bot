//! Opt-in counters for the disposable profile used by scripts/verify-native.mjs.
use crate::editor;
use std::time::Instant;
use windows_sys::Win32::{
    Foundation::HWND,
    Graphics::Gdi::UpdateWindow,
    System::{ProcessStatus::*, Threading::GetCurrentProcess},
    UI::{Controls::EM_SETSEL, Input::KeyboardAndMouse::GetFocus, WindowsAndMessaging::*},
};

pub fn enabled() -> bool {
    let args = crate::instance::window_args();
    args.first().is_some_and(|a| a == "--data-dir")
        && args.get(2).is_some_and(|a| a == "--probe")
}

pub fn ready(hwnd: HWND, rows: usize) {
    unsafe {
        assert_ne!(IsWindowVisible(hwnd), 0);
        UpdateWindow(hwnd);
    }
    assert!(editor::text(hwnd).is_empty());
    println!("READY {rows}");
}

pub fn counters() -> PROCESS_MEMORY_COUNTERS_EX {
    unsafe {
        let mut m = PROCESS_MEMORY_COUNTERS_EX::default();
        m.cb = size_of_val(&m) as u32;
        assert_ne!(
            K32GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut m).cast(), m.cb),
            0
        );
        m
    }
}

pub const DRAFT: &str = "中文输入响应测试快速输入连续编辑选择换行恢复";

pub struct Typing {
    memory: PROCESS_MEMORY_COUNTERS_EX,
    focused: bool,
    foreground: bool,
    sent: Vec<u128>,
    micros: Vec<u128>,
    intervals: Vec<u128>,
    previous: Option<Instant>,
}

impl Typing {
    pub fn new() -> Self {
        Self {
            memory: counters(),
            focused: true,
            foreground: true,
            sent: Vec::with_capacity(22),
            micros: Vec::with_capacity(22),
            intervals: Vec::with_capacity(22),
            previous: None,
        }
    }

    // Only exercise our own edit control. No desktop key injection or submission.
    pub fn insert(&mut self, hwnd: HWND, ch: char) {
        unsafe {
            self.focused &= GetFocus() == hwnd;
            self.foreground &= GetForegroundWindow() == GetAncestor(hwnd, GA_ROOT);
            let start = Instant::now();
            SendMessageW(hwnd, WM_CHAR, ch as usize, 1);
            self.sent.push(start.elapsed().as_micros());
            UpdateWindow(hwnd);
            self.micros.push(start.elapsed().as_micros());
            if let Some(previous) = self.previous.replace(start) {
                self.intervals
                    .push(start.duration_since(previous).as_micros());
            }
        }
    }

    pub fn finish(self, hwnd: HWND) {
        let Self {
            memory,
            focused,
            foreground,
            sent,
            micros,
            intervals,
            ..
        } = self;
        unsafe {
            assert_eq!(editor::text(hwnd), DRAFT);
            SendMessageW(hwnd, EM_SETSEL, 0, 2);
            SendMessageW(hwnd, WM_CHAR, '新' as usize, 1);
            assert!(editor::text(hwnd).starts_with("新输入"));
            editor::set_text(hwnd, "");
            println!(
                "{}",
                serde_json::json!({
                    "privateBytes":memory.PrivateUsage, "workingSet":memory.WorkingSetSize,
                    "peakWorkingSet":memory.PeakWorkingSetSize, "editMicros":micros,
                    "firstSendMicros":sent.first(), "sendMicros":sent,
                    "focused":focused, "foreground":foreground, "keyIntervals":intervals
                })
            );
        }
    }
}

pub fn sample(hwnd: HWND) {
    let mut typing = Typing::new();
    for ch in DRAFT.chars() {
        typing.insert(hwnd, ch);
    }
    typing.finish(hwnd);
}
