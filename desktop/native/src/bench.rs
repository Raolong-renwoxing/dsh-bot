use crate::{Chat, probe};
use gpui::{Context, Window, px};
use std::time::{Duration, Instant};
use windows_sys::Win32::{
    Foundation::FILETIME,
    System::Threading::{GetCurrentProcess, GetProcessTimes},
};

pub fn flag(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| v == "1")
}

pub fn stage(name: &str) {
    if probe::enabled() && flag("CHAOBOT_STAGES") {
        eprintln!(
            "{} {:.2} MiB",
            name,
            probe::counters().PrivateUsage as f64 / 1048576.
        );
    }
}

thread_local! {
    static FIRST_PAINT: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    static PAINT: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
}

// The composer canvas follows the message list in paint order. This measures
// application work up to that point, not the GPU or compositor's presentation.
pub fn painted() {
    PAINT.with(|t| t.set(Some(Instant::now())));
    if FIRST_PAINT.with(|first| first.replace(false)) {
        println!("PAINT");
    }
}

pub fn active() -> bool {
    !probe::enabled() || flag("CHAOBOT_ACTIVE")
}

fn cpu_us() -> u64 {
    let [mut start, mut stop, mut kernel, mut user] = [FILETIME::default(); 4];
    unsafe {
        assert_ne!(
            GetProcessTimes(
                GetCurrentProcess(),
                &mut start,
                &mut stop,
                &mut kernel,
                &mut user
            ),
            0
        );
    }
    let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) + u64::from(t.dwLowDateTime);
    (ticks(kernel) + ticks(user)) / 10
}

pub fn measure(window: &mut Window, cx: &mut Context<Chat>) {
    cx.on_next_frame(window, |this, window, cx| {
        stage("ready");
        if let Some(specs) = window.gpu_specs() {
            println!("SOFTWARE {}", specs.is_software_emulated);
        }
        probe::ready(this.input.hwnd, this.messages.len());
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(if flag("CHAOBOT_IDLE") {
                    10000
                } else {
                    500
                }))
                .await;
            if flag("CHAOBOT_PACED") {
                let mut typing = probe::Typing::new();
                for (index, ch) in probe::DRAFT.chars().enumerate() {
                    if index > 0 {
                        cx.background_executor()
                            .timer(Duration::from_millis(50))
                            .await;
                    }
                    if this
                        .update_in(cx, |this, _, _| typing.insert(this.input.hwnd, ch))
                        .is_err()
                    {
                        return;
                    }
                }
                let _ = this.update_in(cx, |this, _, _| typing.finish(this.input.hwnd));
            } else {
                let _ = this.update_in(cx, |this, _, _| probe::sample(this.input.hwnd));
            }
            let _ = this.update_in(cx, |this, window, cx| {
                stage("sample");
                finish(this, window, cx);
            });
        })
        .detach();
    });
}

fn finish(chat: &mut Chat, window: &mut Window, cx: &mut Context<Chat>) {
    if !flag("CHAOBOT_SCROLL") {
        return window.remove_window();
    }

    // Start both layouts at the first expanded block, after the tail has settled.
    let first = chat.messages.last_start();
    assert!(
        chat.list.item_count() > first + 60,
        "long fixture must be expanded"
    );
    chat.list.scroll_to(gpui::ListOffset {
        item_ix: first,
        offset_in_item: px(0.),
    });
    cx.notify();
    cx.on_next_frame(window, move |_, window, cx| {
        cx.on_next_frame(window, move |chat, window, cx| {
            let cycles = std::env::var("CHAOBOT_CYCLES")
                .ok()
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(1)
                .clamp(1, 30);
            let frames = 120 * cycles;
            Run {
                frames,
                intervals: Vec::with_capacity(frames),
                paint: Vec::with_capacity(frames),
                private_samples: vec![probe::counters().PrivateUsage],
                active: 0,
                moved: 0,
                cpu: cpu_us(),
            }
            .step(chat, window, cx);
        });
    });
}

struct Run {
    frames: usize,
    intervals: Vec<u128>,
    moved: usize,
    active: usize,
    paint: Vec<u128>,
    private_samples: Vec<usize>,
    cpu: u64,
}

impl Run {
    fn step(mut self, chat: &mut Chat, window: &mut Window, cx: &mut Context<Chat>) {
        PAINT.with(|t| t.set(None));
        let start = Instant::now();
        let before = chat.list.logical_scroll_top();
        chat.list.scroll_by(px(if self.intervals.len() % 120 < 60 {
            72.
        } else {
            -72.
        }));
        cx.notify();
        cx.on_next_frame(window, move |chat, window, cx| {
            self.intervals.push(start.elapsed().as_micros());
            if let Some(end) = PAINT.with(|t| t.take()) {
                self.paint.push(end.duration_since(start).as_micros());
            }
            self.active += usize::from(window.is_window_active());
            let after = chat.list.logical_scroll_top();
            if before.item_ix != after.item_ix || before.offset_in_item != after.offset_in_item {
                self.moved += 1;
            }
            if self.intervals.len().is_multiple_of(12) {
                self.private_samples.push(probe::counters().PrivateUsage);
            }
            if self.intervals.len() < self.frames {
                self.step(chat, window, cx);
            } else {
                let memory = probe::counters();
                println!("{}", serde_json::json!({
                    "privateSamples": self.private_samples,
                    "viewWidth": f32::from(window.viewport_size().width),
                    "viewHeight": f32::from(window.viewport_size().height),
                    "scale": window.scale_factor(),
                    "paint": self.paint, "active": self.active, "intervals": self.intervals, "moved": self.moved,
                    "cpuMicros": cpu_us() - self.cpu, "privateBytes": memory.PrivateUsage,
                    "workingSet": memory.WorkingSetSize, "peakWorkingSet": memory.PeakWorkingSetSize
                }));
                window.remove_window();
            }
        });
    }
}
