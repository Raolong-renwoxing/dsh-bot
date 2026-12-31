use crate::scrollbar::Scrollable;
use crate::selection::{SelectableText, SurfaceKey};
use crate::{Chat, Command, Overlay, Page, SendState, api::field, bench};
use gpui::{prelude::*, *};
use std::{borrow::Cow, path::PathBuf, time::Duration};

pub struct Assets;
impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(include!(concat!(env!("OUT_DIR"), "/assets.rs")))
    }
    fn list(&self, _: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(vec![])
    }
}

#[derive(Clone, Copy)]
pub struct Theme {
    dark: bool,
    pub ink: u32,
    pub muted: u32,
    pub dim: u32,
    pub accent: u32,
    pub line: u32,
    pub card: u32,
    pub code: u32,
    pub glass: u32,
    pub bg: u32,
    pub hover: u32,
    pub amber: u32,
    pub red: u32,
    pub green: u32,
    pub bubble: u32,
    pub active: u32,
    pub paper: u32,
    pub fg: u32,
}
impl Theme {
    pub fn new(dark: bool) -> Self {
        if dark {
            Self {
                dark,
                ink: 0xf4f1fc,
                muted: 0xc3bed4,
                dim: 0xaaa5c0,
                accent: 0xd6b9ff,
                line: 0x374157,
                card: 0x252f43,
                code: 0x121928,
                glass: 0x232c40,
                bg: 0x151d2c,
                hover: 0x313d54,
                active: 0x303f60,
                amber: 0xffca82,
                red: 0xff9da9,
                green: 0x74dfbe,
                bubble: 0x372c50,
                paper: 0x1c2537,
                fg: 0x211730,
            }
        } else {
            Self {
                dark,
                ink: 0x211d30,
                muted: 0x514c65,
                dim: 0x645f78,
                accent: 0x6539ab,
                line: 0xdee5ef,
                card: 0xeaf0f9,
                code: 0xf0f3fa,
                glass: 0xf8faff,
                bg: 0xf4f7fb,
                hover: 0xe1eafa,
                active: 0xdfeaff,
                amber: 0x874908,
                red: 0xb42e48,
                green: 0x116d59,
                bubble: 0xeee5ff,
                paper: 0xffffff,
                fg: 0xffffff,
            }
        }
    }
    pub fn body(self) -> u32 {
        if self.dark { 0xe0e7f4 } else { 0x28374e }
    }
    pub fn mist(self) -> u32 {
        if self.dark { 0x99baff } else { 0x265ed9 }
    }
    fn mist_bg(self) -> u32 {
        if self.dark { 0x273c63 } else { 0xeaf2ff }
    }
    pub fn glass_strong(self) -> u32 {
        if self.dark { 0x263247 } else { 0xffffff }
    }
    pub fn input(self) -> u32 {
        if self.dark { 0x1c2537 } else { 0xffffff }
    }
    pub fn amber_bg(self) -> u32 {
        if self.dark { 0x362b25 } else { 0xfff6e9 }
    }
    pub fn amber_border(self) -> u32 {
        if self.dark { 0x725031 } else { 0xf0d4ac }
    }
    pub fn green_bg(self) -> u32 {
        if self.dark { 0x18322f } else { 0xe4f6f0 }
    }
    pub fn red_bg(self) -> u32 {
        if self.dark { 0x3c232f } else { 0xffedf1 }
    }
    pub fn red_border(self) -> u32 {
        if self.dark { 0x703849 } else { 0xf1bfcc }
    }
    pub fn accent_bg(self) -> u32 {
        if self.dark { 0x362b4a } else { 0xefe7fc }
    }
    pub fn bubble_border(self) -> u32 {
        if self.dark { 0x544269 } else { 0xdfcff7 }
    }
    pub fn scroll_thumb(self) -> u32 {
        if self.dark { 0x766d8c } else { 0xaca3c1 }
    }
    pub fn amber_solid(self) -> u32 {
        if self.dark { 0xffc37a } else { 0xffbf69 }
    }
    pub fn approval_ink(self) -> u32 {
        0x382109
    }
    pub fn action_hover(self) -> u32 {
        if self.dark { 0xe4ccff } else { 0x532791 }
    }
    pub fn scrim(self) -> Rgba {
        rgba(if self.dark { 0x080614a8 } else { 0x22193559 })
    }
    fn lift(self) -> BoxShadow {
        let color = if self.dark { 0x07031152 } else { 0x49346e17 };
        BoxShadow::new(px(0.), px(3.), rgba(color).into())
            .blur_radius(px(10.))
            .spread_radius(px(-3.))
    }
    pub fn modal_shadow(self) -> Vec<BoxShadow> {
        let (rim, far, near, y, blur, near_blur) = if self.dark() {
            (0xebdfff1a, 0x080512a8, 0x0805126b, 28., 72., 24.)
        } else {
            (0xffffffbf, 0x32224538, 0x3222451f, 24., 60., 20.)
        };
        vec![
            BoxShadow::new(px(0.), px(1.), rgba(rim).into()).inset(),
            BoxShadow::new(px(0.), px(y), rgba(far).into())
                .blur_radius(px(blur))
                .spread_radius(px(-12.)),
            BoxShadow::new(px(0.), px(8.), rgba(near).into())
                .blur_radius(px(near_blur))
                .spread_radius(px(-6.)),
        ]
    }
    fn path() -> PathBuf {
        let mut args = crate::instance::window_args().into_iter();
        let dir = if args.next().as_deref() == Some(std::ffi::OsStr::new("--data-dir")) {
            PathBuf::from(args.next().unwrap_or_default())
        } else {
            PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default())
                .join("chaobot/ChaoBot/data")
        };
        dir.join("native-theme.txt")
    }
    pub fn dark(self) -> bool {
        self.dark
    }
    pub fn load(window: &Window) -> Self {
        Self::new(match std::fs::read_to_string(Self::path()).as_deref() {
            Ok("warm-dark") => true,
            Ok("warm-light") => false,
            _ => matches!(
                window.appearance(),
                WindowAppearance::Dark | WindowAppearance::VibrantDark
            ),
        })
    }
    pub fn save(self) -> std::io::Result<()> {
        let path = Self::path();
        std::fs::create_dir_all(path.parent().unwrap())?;
        std::fs::write(path, if self.dark() { "warm-dark" } else { "warm-light" })
    }
}

pub fn clock(stamp: &str) -> String {
    use time::{OffsetDateTime, UtcOffset, format_description::well_known::Rfc3339};
    let Ok(date) = OffsetDateTime::parse(stamp, &Rfc3339) else {
        return String::new();
    };
    let local = date.to_offset(UtcOffset::local_offset_at(date).unwrap_or(UtcOffset::UTC));
    format!("{:02}:{:02}", local.hour(), local.minute())
}

pub fn icon(name: &'static str, size: f32, color: u32) -> Svg {
    svg()
        .path(format!("{name}.svg"))
        .size(px(size))
        .flex_shrink_0()
        .text_color(rgb(color))
}

pub fn avatar(worker: bool, size: f32, t: Theme) -> Div {
    let radius = if size > 40. {
        size / 2.
    } else if size < 32. {
        8.
    } else {
        10.
    };
    let inset = size - 2.;
    div()
        .size(px(size))
        .flex_shrink_0()
        .rounded(px(radius))
        .border_1()
        .border_color(rgb(if worker {
            t.bubble_border()
        } else {
            t.glass_strong()
        }))
        .bg(rgb(t.paper))
        .shadow(vec![t.lift()])
        .child(
            img(if worker {
                "penguin-detective.webp"
            } else {
                "whale-controller.webp"
            })
            .size(px(inset))
            .rounded(px((radius - 1.).max(1.)))
            .m(px(0.)),
        )
}

pub fn row() -> Div {
    div().flex().items_center()
}
pub fn col() -> Div {
    div().flex().flex_col()
}
pub fn dot(c: u32) -> Div {
    div().size(px(7.)).rounded_full().bg(rgb(c)).flex_shrink_0()
}
fn alpha(c: u32, a: u8) -> u32 {
    ((c & 0x00ff_ffff) << 8) | (a as u32)
}
pub fn pulse_dot(id: &'static str, c: u32) -> AnyElement {
    let ring = div()
        .absolute()
        .left(px(-2.))
        .top(px(-2.))
        .size(px(11.))
        .rounded_full()
        .border_1()
        .border_color(rgb(c))
        .with_animation(
            (ElementId::from(id), "pulse"),
            Animation::new(Duration::from_millis(1200)).with_max_fps(15.),
            move |el, delta| el.opacity(0.08 + (1. - delta) * (1. - delta) * 0.50),
        );
    div()
        .relative()
        .size(px(7.))
        .flex_shrink_0()
        .child(div().size(px(7.)).rounded_full().bg(rgb(c)))
        .child(ring)
        .into_any_element()
}
pub fn label(s: impl Into<SharedString>, size: f32, c: u32) -> Div {
    div()
        .text_size(px(size))
        .line_height(px(size * 1.5))
        .text_color(rgb(c))
        .child(s.into())
}
pub fn button_base(id: impl Into<ElementId>, t: Theme) -> Stateful<Div> {
    row()
        .id(id)
        .gap(px(6.))
        .px(px(10.))
        .h(px(32.))
        .flex_shrink_0()
        .justify_center()
        .cursor_pointer()
        .rounded(px(8.))
        .text_color(rgb(t.muted))
        .text_size(px(12.))
        .active(|s| s.opacity(0.78))
}
pub fn button(id: impl Into<ElementId>, t: Theme) -> Stateful<Div> {
    button_base(id, t).hover(move |s| s.bg(rgb(t.hover)).text_color(rgb(t.ink)))
}
pub fn animated(id: &'static str, el: Div) -> AnyElement {
    el.with_animation(
        id,
        Animation::new(Duration::from_millis(160))
            .with_easing(ease_out_quint())
            .with_max_fps(45.),
        |el, delta| {
            el.opacity(0.62 + delta * 0.38)
                .relative()
                .top(px((1. - delta) * 4.))
        },
    )
    .into_any_element()
}
pub fn pill_glass(id: impl Into<ElementId>, t: Theme) -> Stateful<Div> {
    button_base(id, t)
        .rounded_full()
        .bg(rgb(t.glass_strong()))
        .border_1()
        .border_color(rgb(t.line))
        .shadow(vec![t.lift()])
        .hover(move |s| {
            s.bg(rgb(t.accent_bg()))
                .border_color(rgb(t.bubble_border()))
                .text_color(rgb(t.accent))
        })
}
pub fn chip(text: impl Into<SharedString>, color: u32, bg: u32, size: f32) -> Div {
    row()
        .gap(px(5.))
        .px(px(8.))
        .py(px(2.))
        .rounded_full()
        .bg(rgb(bg))
        .text_color(rgb(color))
        .text_size(px(size))
        .line_height(px(size * 1.35))
        .child(text.into())
}

fn block_gap(block: &crate::history::Block) -> f32 {
    use crate::history::Kind;
    match block.kind {
        Kind::Heading(_) => 12.,
        Kind::Bullet | Kind::Order(_) | Kind::Check(_) => 4.,
        Kind::Quote => 10.,
        Kind::Code => 10.,
        Kind::Table(_) => {
            if block.continuation {
                0.
            } else {
                10.
            }
        }
        Kind::Divider => 8.,
        Kind::Body => 8.,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum StepStatus {
    Done,
    Running,
    Pending,
    Unknown,
    Blocked,
    Error,
}

impl StepStatus {
    fn of(step: &crate::feed::Step) -> Self {
        match step.status.as_str() {
            "done" | "ok" => Self::Done,
            "running" => Self::Running,
            "pending" => Self::Pending,
            "blocked" => Self::Blocked,
            "error" | "failed" => Self::Error,
            _ => Self::Unknown,
        }
    }

    fn most_severe(steps: &[crate::feed::Step]) -> Self {
        steps.iter().map(Self::of).max().unwrap_or(Self::Unknown)
    }

    fn display(self, t: Theme) -> (&'static str, &'static str, u32) {
        match self {
            Self::Done => ("circle-check", "已完成", t.green),
            Self::Running => ("loader-circle", "执行中", t.accent),
            Self::Pending => ("shield-alert", "待确认", t.amber),
            Self::Unknown => ("triangle-alert", "待核对", t.amber),
            Self::Blocked => ("shield-alert", "已拦截", t.amber),
            Self::Error => ("triangle-alert", "有错误", t.red),
        }
    }
}

fn elapsed_label(ms: u64) -> String {
    match ms {
        0 => "<1 ms".into(),
        1..=999 => format!("{ms} ms"),
        _ => format!("{:.1} s", ms as f64 / 1000.),
    }
}

fn lock_advice(reason: &str) -> Option<&'static str> {
    let reason = reason.trim();
    if reason.contains("无权访问任务状态锁")
        || (reason.contains("任务状态锁") && reason.contains("(os error 5)"))
    {
        Some("请检查数据目录的读写权限，再重启 ChaoBot")
    } else if reason.contains("任务状态锁已被占用") || reason.contains("无法独占任务状态锁") {
        Some("请退出其他 ChaoBot 实例，再重启应用")
    } else if reason.contains("任务状态锁") {
        Some("请检查数据目录，再重启 ChaoBot")
    } else {
        None
    }
}

fn rejected_summary(reason: &str) -> &str {
    let reason = reason.trim();
    if reason.is_empty() {
        "后台未接收消息，请稍后重试"
    } else if reason.contains(['\r', '\n']) || reason.chars().count() > 40 {
        "请查看详情，排除问题后重试"
    } else {
        reason
    }
}

#[derive(IntoElement)]
struct CopyReply {
    id: String,
    text: SharedString,
    t: Theme,
    view: Entity<Chat>,
}
impl RenderOnce for CopyReply {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self { id, text, t, view } = self;
        use std::hash::{Hash, Hasher};
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        id.hash(&mut hash);
        let key = hash.finish();
        let state =
            window.use_keyed_state(("reply-copied", key), cx, |_, _| None::<std::time::Instant>);
        let copied = state.read(cx).is_some();
        let color = if copied { t.green } else { t.muted };
        div()
            .id(("reply-copy", key))
            .flex()
            .items_center()
            .justify_center()
            .size(px(28.))
            .flex_shrink_0()
            .rounded(px(6.))
            .cursor_pointer()
            .text_color(rgb(color))
            .hover(move |style| style.bg(rgb(t.hover)).text_color(rgb(t.ink)))
            .child(icon(if copied { "check" } else { "copy" }, 14., color))
            .on_click(move |_, _, cx| {
                if !crate::selection::copy_text(cx, &text.to_string()) {
                    view.update(cx, |this, cx| {
                        this.status = "复制失败，请重试".into();
                        cx.notify();
                    });
                    return;
                }
                let now = std::time::Instant::now();
                state.update(cx, |stamp, cx| {
                    *stamp = Some(now);
                    cx.notify();
                    cx.spawn(async move |weak, cx| {
                        cx.background_executor()
                            .timer(Duration::from_millis(1500))
                            .await;
                        let _ = weak.update(cx, |stamp, cx| {
                            if *stamp == Some(now) {
                                *stamp = None;
                                cx.notify()
                            }
                        });
                    })
                    .detach();
                });
            })
    }
}

fn toggle_zoom(window: &gpui::Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        IsZoomed, SW_MAXIMIZE, SW_RESTORE, ShowWindowAsync,
    };
    if let Ok(handle) = HasWindowHandle::window_handle(window) {
        if let RawWindowHandle::Win32(win32) = handle.as_raw() {
            let hwnd = win32.hwnd.get() as windows_sys::Win32::Foundation::HWND;
            unsafe {
                let cmd = if IsZoomed(hwnd) != 0 {
                    SW_RESTORE
                } else {
                    SW_MAXIMIZE
                };
                let _ = ShowWindowAsync(hwnd, cmd);
            }
        }
    }
}

impl Chat {
    fn status_badge(&self) -> Option<(&'static str, &'static str, &'static str)> {
        let configured = self.config["isConfigured"] != false;
        let connected = self.bridge["connected"] == true;
        let issue = self.health["services"].as_array().and_then(|services| {
            services.iter().find(|v| {
                matches!(field(v, "state"), "warning" | "error")
                    && (v["id"] != "wecom" || self.config["wecom"]["enabled"] == true)
            })
        });
        if !configured {
            Some(("待配置", "sparkles", "wizard"))
        } else if !connected {
            Some(("DSH 断开", "triangle-alert", "tools"))
        } else {
            match issue.map(|s| field(s, "id")) {
                Some("model") => Some(("模型异常", "triangle-alert", "model")),
                Some("wecom") => Some(("企微异常", "triangle-alert", "wecom")),
                Some(_) => Some(("连接异常", "triangle-alert", "tools")),
                None => None,
            }
        }
    }

    fn header(&self, width: f32, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let compact = width < 480.;
        let badge = self.status_badge();
        let left = row()
            .gap(px(6.))
            .occlude()
            .child(
                pill_glass("settings", t)
                    .size(px(30.))
                    .px_0()
                    .child(icon("settings", 14., t.muted))
                    .on_click(cx.listener(|this, _, w, cx| {
                        this.execute(Command::Settings("model"), false, w, cx)
                    })),
            )
            .when_some(badge, |r, (text, glyph, tab)| {
                r.child(
                    pill_glass("health", t)
                        .h(px(28.))
                        .px(px(if compact { 7. } else { 9. }))
                        .gap(px(4.))
                        .bg(rgb(t.amber_bg()))
                        .border_color(rgb(t.amber_border()))
                        .text_color(rgb(t.amber))
                        .child(icon(glyph, 12., t.amber))
                        .when(!compact, |b| b.child(label(text, 11., t.amber)))
                        .on_click(cx.listener(move |this, _, w, cx| {
                            this.execute(Command::Settings(tab), false, w, cx)
                        })),
                )
            });

        let mut win_buttons = row();
        for (id, size) in [("minus", 13.), ("square", 12.), ("x", 14.)] {
            win_buttons = win_buttons.child(
                button_base(id, t)
                    .p_0()
                    .size(px(28.))
                    .child(icon(id, size, t.muted))
                    .occlude()
                    .hover(move |s| s.bg(rgb(if id == "x" { t.red_bg() } else { t.active })))
                    .on_click(cx.listener(move |this, _, w, cx| match id {
                        "x" => this.request_close(w, cx),
                        "minus" => w.minimize_window(),
                        _ => toggle_zoom(w),
                    })),
            );
        }

        let right = row()
            .gap(px(5.))
            .occlude()
            .child(
                pill_glass("connection", t)
                    .h(px(28.))
                    .px(px(8.))
                    .gap(px(5.))
                    .when(self.connected, |b| b.bg(rgb(t.glass)))
                    .when(!self.connected, |b| {
                        b.bg(rgb(t.amber_bg()))
                            .border_color(rgb(t.amber_border()))
                            .text_color(rgb(t.amber))
                    })
                    .child(pulse_dot(
                        if self.connected {
                            "connection-ready"
                        } else {
                            "connection-wait"
                        },
                        if self.connected { t.green } else { t.amber },
                    ))
                    .child(icon("refresh-cw", 12., t.muted))
                    .on_click(cx.listener(|this, _, w, cx| {
                        this.execute(Command::Refresh, false, w, cx)
                    })),
            )
            .child(
                pill_glass("theme-toggle", t)
                    .size(px(28.))
                    .px_0()
                    .child(icon(
                        if t.dark() { "sun" } else { "moon" },
                        13.,
                        t.muted,
                    ))
                    .on_click(cx.listener(|this, _, w, cx| {
                        this.execute(Command::Theme, false, w, cx)
                    })),
            )
            .child(
                pill_glass("commands", t)
                    .h(px(28.))
                    .px(px(7.))
                    .child(icon("command", 12., t.muted))
                    .on_click(cx.listener(|this, _, _, cx| this.prompt(Overlay::Search, cx))),
            )
            .child(div().w(px(1.)).h(px(20.)).bg(rgb(t.line)))
            .child(win_buttons);

        let show_center = width >= 430.;
        let center_text = if width >= 500. { Some("ChaoBot") } else { None };
        div()
            .relative()
            .w_full()
            .flex_shrink_0()
            .h(px(54.))
            .border_b_1()
            .border_color(rgb(t.line))
            .child(
                div().size_full().window_control_area(WindowControlArea::Drag).bg(
                    linear_gradient(
                        180.,
                        linear_color_stop(rgb(t.accent_bg()), 0.),
                        linear_color_stop(rgb(t.bg), 1.),
                    ),
                ),
            )
            .child(
                row()
                    .absolute()
                    .inset_0()
                    .px(px(10.))
                    .gap(px(8.))
                    .justify_between()
                    .items_center()
                    .child(left)
                    .when(show_center, |r| {
                        r.child(
                            row()
                                .flex_1()
                                .min_w_0()
                                .justify_center()
                                .gap(px(6.))
                                .items_center()
                                .window_control_area(WindowControlArea::Drag)
                                .child(avatar(false, 26., t))
                                .when_some(center_text, |c, text| {
                                    c.child(
                                        label(text, 12.5, t.ink)
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .truncate(),
                                    )
                                }),
                        )
                    })
                    .child(right),
            )
    }

    fn transcript(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let entity = cx.entity();
        let frame = self.selection.begin_frame();
        let selection = self.selection.clone();
        let transcript = list(self.list.clone(), move |index, _, cx| {
            let chat = entity.read(cx);
            let t = chat.theme;
            let Some((entry, part)) = chat.messages.row(index) else {
                return div().into_any_element();
            };
            let block = &entry.blocks[part];
            let last = entry.blocks.len() == part + 1;
            let user = entry.msg.role == "user";
            let msg = &entry.msg;
            if let Some((id, status, has_output)) = msg.approval_notice() {
                if (part == 0 || !has_output)
                    && chat.approvals.get(id).is_some_and(|a| a.status == status)
                    && chat.messages.has_approval(id)
                {
                    return div().h(px(1.)).into_any_element();
                }
            }
            let arriving = part == 0
                && chat
                    .arrival
                    .as_ref()
                    .is_some_and(|(id, when)| id == &msg.id && when.elapsed() < Duration::from_millis(160));
            if user {
                let mut footer = row().gap(px(6.)).items_center().mt(px(5.)).mr(px(4.));
                if msg.source.as_deref() == Some("wecom") {
                    footer = footer
                        .child(icon("smartphone", 12., t.green))
                        .child(label("来自手机企微", 11.5, t.green));
                }
                footer = footer.child(label(clock(&msg.created_at), 11.5, t.dim));
                footer = footer.child(CopyReply {
                    id: msg.id.clone(),
                    text: msg.content.clone().into(),
                    t,
                    view: entity.clone(),
                });
                let row = col()
                    .w_full()
                    .items_end()
                    .pt(px(14.))
                    .child(
                        div()
                            .max_w(relative(0.86))
                            .px(px(14.))
                            .py(px(10.))
                            .rounded(px(16.))
                            .rounded_br(px(7.))
                            .border_1()
                            .border_color(rgb(t.bubble_border()))
                            .bg(linear_gradient(
                                110.,
                                linear_color_stop(rgb(t.bubble), 0.),
                                linear_color_stop(rgb(t.active), 1.),
                            ))
                            .line_height(px(23.))
                            .child(SelectableText::new(
                                SurfaceKey::new(msg.id.clone(), 0, 0),
                                block.text.clone(),
                                Vec::new(),
                                Vec::new(),
                                selection.clone(),
                                chat.focus.clone(),
                                frame,
                            )),
                    )
                    .child(footer);
                if !arriving {
                    return row.into_any_element();
                }
                return row
                    .with_animation(
                        (ElementId::from("chat-row"), msg.id.clone()),
                        Animation::new(Duration::from_millis(140)).with_easing(ease_out_quint()),
                        |el, delta| {
                            el.opacity(0.55 + 0.45 * delta)
                                .relative()
                                .top(px((1. - delta) * 3.))
                        },
                    )
                    .into_any_element();
            }
            if (msg.content.starts_with("已登记任务 `")
                || msg.content.starts_with("已真实派发给 DSH 桌面端：任务"))
                && msg
                    .steps
                    .as_ref()
                    .is_some_and(|steps| {
                        steps
                            .iter()
                            .any(|s| s.tool == "dsh_dispatch_or_resume" && s.status == "done")
                    })
                && !msg.content.contains("配置：")
                && !msg.content.contains("回传文件")
            {
                return div().h(px(1.)).into_any_element();
            }
            let task = msg
                .dispatch_task_id
                .as_deref()
                .and_then(|id| chat.tasks.iter().find(|t| t.id == id));
            let approval = msg.approval_id.as_ref().and_then(|id| chat.approvals.get(id));
            if msg.is_receipt() {
                let mut receipt = row().w_full().pt(px(10.)).pl(px(36.)).gap(px(8.));
                if let Some(task) = task {
                    let archived = task.archived || chat.dsh_archived(task);
                    let has_local_approval = chat
                        .approvals
                        .values()
                        .any(|a| a.task == task.id && a.status == "pending");
                    let (has_receipt, accepted, reconciling) = match task.dsh_receipt.as_ref() {
                        Some(r) => (true, r["accepted"] == true, r["reconciling"] == true),
                        None => (false, false, false),
                    };
                    let ds = chaobot_desktop_lib::task_display_state(
                        &task.status,
                        archived,
                        task.needs_review,
                        task.attempt_id.as_deref().unwrap_or_default(),
                        has_receipt,
                        accepted,
                        task.dsh_receipt.as_ref().is_some_and(|r| r["started"] == true),
                        reconciling,
                        has_local_approval,
                    );
                    let color = match ds.tone {
                        chaobot_desktop_lib::TaskStatusTone::Muted => t.muted,
                        chaobot_desktop_lib::TaskStatusTone::Mist => t.mist(),
                        chaobot_desktop_lib::TaskStatusTone::Amber => t.amber,
                        chaobot_desktop_lib::TaskStatusTone::Green => t.green,
                        chaobot_desktop_lib::TaskStatusTone::Red => t.red,
                    };
                    let status = ds.label;
                    let header = row()
                        .w_full()
                        .gap(px(6.))
                        .items_center()
                        .child(dot(if archived { t.dim } else { color }))
                        .child(label(status, 12., color).flex_shrink_0())
                        .child(
                            label(task.project_name.clone(), 12., t.muted)
                                .min_w_0()
                                .flex_1()
                                .truncate(),
                        )
                        .child(label(task.id.clone(), 11., t.dim));
                    let detail_text = if !task.last_output_preview.trim().is_empty() {
                        task.last_output_preview.clone()
                    } else {
                        ds.next_step.to_owned()
                    };
                    let mut card = col()
                        .min_w_0()
                        .flex_1()
                        .gap(px(6.))
                        .px(px(12.))
                        .py(px(10.))
                        .rounded(px(12.))
                        .border_1()
                        .border_color(rgb(if task.needs_review && !archived {
                            t.amber_border()
                        } else {
                            t.line
                        }))
                        .bg(rgb(if task.needs_review && !archived {
                            t.amber_bg()
                        } else {
                            t.card
                        }))
                        .child(header)
                        .child(label(task.title.clone(), 13., t.ink).truncate())
                        .when(
                            !archived
                                && !detail_text.is_empty()
                                && (task.needs_review
                                    || matches!(
                                        task.status.as_str(),
                                        "running" | "waiting_input" | "waiting_approval" | "failed"
                                    )),
                            |c| c.child(label(detail_text, 12., t.muted).truncate()),
                        );
                    if task.needs_review && !archived {
                        let ack_id = task.id.clone();
                        let ack_attempt = task.attempt_id.clone();
                        let ack_view = entity.clone();
                        let can_recheck = task.dsh_receipt.as_ref().is_some_and(|receipt| {
                            receipt["proof"].is_null()
                                && receipt["requestId"]
                                    .as_str()
                                    .is_some_and(|request| !request.is_empty())
                                && receipt["sessionId"].as_str() == task.native_session_id.as_deref()
                        });
                        let mut actions = row().gap(px(6.)).flex_wrap().pt(px(2.)).child(
                            button(("ack", index), t)
                                .h(px(28.))
                                .px(px(10.))
                                .rounded(px(7.))
                                .border_1()
                                .border_color(rgb(t.amber_border()))
                                .bg(rgb(t.input()))
                                .text_color(rgb(t.amber))
                                .child("已核对")
                                .on_click(move |_, w, cx| {
                                    ack_view.update(cx, |this, cx| {
                                        this.execute(
                                            Command::Task(
                                                ack_id.clone(),
                                                "acknowledge",
                                                ack_attempt.clone(),
                                            ),
                                            false,
                                            w,
                                            cx,
                                        )
                                    })
                                }),
                        );
                        if can_recheck {
                            let rec_id = task.id.clone();
                            let rec_attempt = task.attempt_id.clone();
                            let rec_view = entity.clone();
                            actions = actions.child(
                                button(("recheck", index), t)
                                    .h(px(28.))
                                    .px(px(10.))
                                    .rounded(px(7.))
                                    .border_1()
                                    .border_color(rgb(t.mist()))
                                    .bg(rgb(t.input()))
                                    .text_color(rgb(t.mist()))
                                    .child(icon("refresh-cw", 12., t.mist()))
                                    .child("重新核对")
                                    .on_click(move |_, w, cx| {
                                        rec_view.update(cx, |this, cx| {
                                            this.execute(
                                                Command::Task(
                                                    rec_id.clone(),
                                                    "recheck",
                                                    rec_attempt.clone(),
                                                ),
                                                false,
                                                w,
                                                cx,
                                            )
                                        })
                                    }),
                            );
                        }
                        card = card.child(actions);
                    }
                    receipt = receipt.child(card);
                } else {
                    receipt = receipt.child(label(msg.content.clone(), 12.5, t.muted));
                }
                return receipt
                    .child(label(clock(&msg.created_at), 11., t.dim).flex_shrink_0())
                    .into_any_element();
            }
            let mut body = col().min_w_0().flex_1().when(
                approval.is_none() && msg.error_card.is_none(),
                |b| {
                    b.max_w(relative(0.92))
                        .px(px(13.))
                        .bg(rgb(t.card))
                        .when(part == 0, |b| {
                            b.pt(px(10.)).rounded_tl(px(6.)).rounded_tr(px(16.))
                        })
                        .when(last, |b| {
                            b.pb(px(8.)).rounded_bl(px(16.)).rounded_br(px(16.))
                        })
                },
            );
            if part == 0 {
                body = body.child(
                    row()
                        .gap(px(8.))
                        .items_center()
                        .mb(px(5.))
                        .child(label("ChaoBot", 13., t.ink).font_weight(FontWeight::SEMIBOLD))
                        .child(label(clock(&msg.created_at), 11.5, t.dim)),
                );
            }
            let gap = if part > 0 && !block.continuation {
                block_gap(block)
            } else {
                0.
            };
            if approval.is_none() && (entry.streaming || !msg.content.is_empty()) {
                body = body.when(gap > 0., |b| b.pt(px(gap))).child(
                    crate::prose::message_block(
                        block,
                        t,
                        index,
                        &msg.id,
                        part,
                        &selection,
                        &chat.focus,
                        frame,
                    ),
                );
            }
            if last && entry.streaming {
                let cursor = div()
                    .w(px(2.))
                    .h(px(15.))
                    .rounded_full()
                    .bg(rgb(t.accent))
                    .with_animation(
                        ("stream-cursor", index),
                        Animation::new(Duration::from_millis(900))
                            .repeat()
                            .with_max_fps(24.),
                        |el, delta| el.opacity(0.25 + 0.75 * (delta * std::f32::consts::PI).sin().abs()),
                    );
                body = body.child(row().h(px(16.)).items_center().pt(px(2.)).child(cursor));
            }
            if last && !entry.streaming {
                let mut actions = row().w_full().flex_wrap().gap(px(4.)).mt(px(5.));
                let mut panels = Vec::new();
                let toggle = |name: &'static str, open: bool| {
                    let key = format!("{name}:{}", msg.id);
                    let view = entity.clone();
                    button((name, index), t)
                        .h(px(28.))
                        .px(px(9.))
                        .gap(px(6.))
                        .rounded(px(8.))
                        .when(open, |el| el.bg(rgb(t.mist_bg())))
                        .on_click(move |_, _, cx| {
                            view.update(cx, |this, cx| {
                                if !this.expanded.remove(&key) {
                                    this.expanded.insert(key.clone());
                                }
                                this.list.remeasure_items(index..index + 1);
                                cx.notify();
                            })
                        })
                };
                let arrow = |open| {
                    icon(
                        if open { "chevron-down" } else { "chevron-right" },
                        12.,
                        if open { t.mist() } else { t.dim },
                    )
                };
                let panel = || {
                    col()
                        .w_full()
                        .min_w_0()
                        .gap(px(8.))
                        .mt(px(6.))
                        .px(px(12.))
                        .py(px(10.))
                        .rounded(px(9.))
                        .border_1()
                        .border_color(rgb(t.line))
                        .bg(rgb(t.paper))
                };
                if let Some(steps) = msg.steps.as_ref().filter(|steps| !steps.is_empty()) {
                    let open = chat.expanded.contains(&format!("steps:{}", msg.id));
                    let status = StepStatus::most_severe(steps);
                    let (symbol, title, color) = status.display(t);
                    let caption = if status == StepStatus::Done {
                        format!("已完成 {} 步", steps.len())
                    } else {
                        format!("{} 步 · {title}", steps.len())
                    };
                    actions = actions.child(
                        toggle("steps", open)
                            .child(icon(symbol, 13., color))
                            .child(label(
                                caption,
                                12.,
                                if open {
                                    t.mist()
                                } else if status == StepStatus::Done {
                                    t.muted
                                } else {
                                    color
                                },
                            ))
                            .child(arrow(open)),
                    );
                    if open {
                        let mut list = panel();
                        for step in steps {
                            let status = StepStatus::of(step);
                            let (symbol, title, color) = status.display(t);
                            let duration = step.duration_ms.filter(|_| status == StepStatus::Done);
                            list = list.child(
                                row()
                                    .w_full()
                                    .items_start()
                                    .gap(px(8.))
                                    .child(div().mt(px(3.)).child(icon(symbol, 13., color)))
                                    .child(label(step.label(), 12.5, t.body()).min_w_0().flex_1())
                                    .child(
                                        label(
                                            duration
                                                .map(elapsed_label)
                                                .unwrap_or_else(|| title.into()),
                                            11.5,
                                            if status == StepStatus::Done {
                                                t.dim
                                            } else {
                                                color
                                            },
                                        )
                                        .flex_shrink_0(),
                                    ),
                            );
                        }
                        panels.push(list);
                    }
                }
                if approval.is_none() && !msg.content.trim().is_empty() {
                    actions = actions.child(CopyReply {
                        id: msg.id.clone(),
                        text: msg.content.clone().into(),
                        t,
                        view: entity.clone(),
                    });
                }
                body = body.child(actions).children(panels.into_iter().enumerate().map(
                    |(n, panel)| {
                        panel.with_animation(
                            format!("panel-{}-{n}", msg.id),
                            Animation::new(Duration::from_millis(140))
                                .with_easing(ease_out_quint()),
                            |el, delta| {
                                el.opacity(0.45 + 0.55 * delta)
                                    .relative()
                                    .top(px((1. - delta) * 3.))
                            },
                        )
                    },
                ));
                if let Some(a) = approval {
                    body = body.child(crate::pages::approval(
                        a,
                        t,
                        entity.clone(),
                        format!("inline-{index}"),
                        chat.approval_notes
                            .get(&a.id)
                            .map(String::as_str)
                            .unwrap_or_default(),
                        chat.editing_note.as_deref() == Some(a.id.as_str()),
                        chat.edit.clone(),
                        chat.busy,
                    ));
                }
                if let Some(error) = &msg.error_card {
                    let fix = entity.clone();
                    let tab = match field(error, "fixTab") {
                        "tools" => "tools",
                        "wecom" => "wecom",
                        "safety" => "safety",
                        _ => "model",
                    };
                    body = body.child(
                        col()
                            .w_full()
                            .mt(px(10.))
                            .p(px(14.))
                            .gap(px(12.))
                            .rounded(px(12.))
                            .border_1()
                            .border_color(rgb(t.red_border()))
                            .bg(rgb(t.red_bg()))
                            .child(
                                row()
                                    .items_start()
                                    .gap(px(12.))
                                    .child(icon("triangle-alert", 20., t.red))
                                    .child(
                                        col()
                                            .min_w_0()
                                            .flex_1()
                                            .gap(px(2.))
                                            .child(
                                                label(
                                                    field(error, "title").to_string(),
                                                    14.,
                                                    t.ink,
                                                )
                                                .font_weight(FontWeight::MEDIUM),
                                            )
                                            .child(
                                                label(
                                                    field(error, "reason").to_string(),
                                                    12.5,
                                                    t.muted,
                                                )
                                                .line_height(px(20.)),
                                            ),
                                    ),
                            )
                            .child(
                                row().child(
                                    button(("fix", index), t)
                                        .h(px(36.))
                                        .px(px(14.))
                                        .rounded_full()
                                        .border_1()
                                        .border_color(rgb(t.red_border()))
                                        .bg(rgb(t.red_bg()))
                                        .text_color(rgb(t.red))
                                        .child(field(error, "fixLabel").to_string())
                                        .child(icon("arrow-up-right", 14., t.red))
                                        .on_click(move |_, window, cx| {
                                            fix.update(cx, |this, cx| {
                                                this.execute(
                                                    Command::Settings(tab),
                                                    false,
                                                    window,
                                                    cx,
                                                )
                                            })
                                        }),
                                ),
                            ),
                    );
                }
            }
            if (last && (entry.truncated || entry.expanded))
                || (part == 0 && entry.expanded && !last)
            {
                let view = entity.clone();
                let id = msg.id.clone();
                body = body.child(
                    button(("expand", index), t)
                        .child(if entry.truncated {
                            "展开完整消息"
                        } else {
                            "收起"
                        })
                        .text_color(rgb(t.accent))
                        .on_click(move |_, _, cx| {
                            view.update(cx, |this, cx| {
                                this.messages.toggle(&id, &this.list);
                                cx.notify();
                            })
                        }),
                );
            }
            let row = div()
                .flex()
                .items_start()
                .w_full()
                .pt(px(if part == 0 { 16. } else { 0. }))
                .when(last, |d| d.pb(px(5.)))
                .child(
                    div()
                        .w(px(36.))
                        .flex_shrink_0()
                        .pt(px(1.))
                        .when(part == 0, |d| d.child(avatar(false, 26., t))),
                )
                .child(body);
            if !arriving {
                return row.into_any_element();
            }
            row.with_animation(
                (ElementId::from("chat-row"), msg.id.clone()),
                Animation::new(Duration::from_millis(140)).with_easing(ease_out_quint()),
                |el, delta| {
                    el.opacity(0.55 + 0.45 * delta)
                        .relative()
                        .top(px((1. - delta) * 3.))
                },
            )
            .into_any_element()
        })
        .min_h_0()
        .flex_1()
        .w_full();
        col()
            .relative()
            .w_full()
            .flex_1()
            .min_h_0()
            .child(crate::scrollbar::transcript(transcript, &self.list, t))
            .when(!self.messages.is_empty(), |d| {
                d.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .h(px(16.))
                        .bg(linear_gradient(
                            180.,
                            linear_color_stop(rgba(alpha(t.bg, 0xf2)), 0.),
                            linear_color_stop(rgba(alpha(t.bg, 0)), 1.),
                        )),
                )
                .child(
                    div()
                        .absolute()
                        .bottom_0()
                        .left_0()
                        .right_0()
                        .h(px(20.))
                        .bg(linear_gradient(
                            180.,
                            linear_color_stop(rgba(alpha(t.bg, 0)), 0.),
                            linear_color_stop(rgba(alpha(t.bg, 0xf2)), 1.),
                        )),
                )
            })
            .into_any_element()
    }

    fn send_issue(
        &self,
        reason: &str,
        unknown: bool,
        can_send: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = self.theme;
        let reason = reason.trim();
        let advice = lock_advice(reason);
        let (title, summary, color, edge, bg) = if unknown {
            (
                "送达未知",
                "先核对会话，避免重复发送",
                t.amber,
                t.amber_border(),
                t.amber_bg(),
            )
        } else {
            (
                "未发送",
                advice.unwrap_or_else(|| rejected_summary(reason)),
                t.red,
                t.red_border(),
                t.red_bg(),
            )
        };
        let details = !reason.is_empty() && reason != summary;
        let open = details && self.expanded.contains("send-details");
        let mut actions = row().flex_shrink_0().gap(px(4.));
        if details {
            actions = actions.child(
                button("send-details", t)
                    .h(px(28.))
                    .px(px(7.))
                    .child(if open { "收起" } else { "详情" })
                    .child(icon(
                        if open { "chevron-down" } else { "chevron-right" },
                        12.,
                        t.muted,
                    ))
                    .on_click(cx.listener(|this, _, _, cx| {
                        if !this.expanded.remove("send-details") {
                            this.expanded.insert("send-details".into());
                        }
                        cx.notify();
                    })),
            );
        }
        let action = button("send-action", t)
            .h(px(28.))
            .px(px(10.))
            .rounded(px(8.))
            .bg(rgb(t.input()))
            .border_1()
            .border_color(rgb(edge))
            .text_color(rgb(color));
        if unknown {
            actions = actions.child(
                action
                    .child(icon("refresh-cw", 13., color))
                    .child("核对状态")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.send_state = SendState::Idle;
                        this.execute(Command::Refresh, false, window, cx);
                    })),
            );
        } else if advice.is_some() {
            actions = actions.child(
                action
                    .child(icon("copy", 13., color))
                    .child("复制草稿")
                    .on_click(cx.listener(|this, _, _, cx| {
                        let draft = crate::editor::text(this.input.hwnd);
                        if !draft.is_empty() {
                            cx.write_to_clipboard(ClipboardItem::new_string(draft));
                            this.status = "已复制草稿，重启后可粘贴发送".into();
                            cx.notify();
                        }
                    })),
            );
        } else if can_send {
            actions = actions.child(
                action
                    .child(icon("rotate-ccw", 13., color))
                    .child("重新发送")
                    .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
            );
        }
        col()
            .w_full()
            .px(px(12.))
            .py(px(7.))
            .gap(px(6.))
            .rounded(px(10.))
            .border_1()
            .border_color(rgb(edge))
            .bg(rgb(bg))
            .child(
                row()
                    .w_full()
                    .gap(px(8.))
                    .child(icon("triangle-alert", 14., color))
                    .child(
                        label(title, 12.5, color)
                            .font_weight(FontWeight::SEMIBOLD)
                            .flex_shrink_0(),
                    )
                    .child(label(summary.to_owned(), 12., t.body()).min_w_0().flex_1())
                    .child(actions),
            )
            .when(open, |pane| {
                pane.child(
                    div()
                        .id("send-reason")
                        .max_h(px(96.))
                        .w_full()
                        .pl(px(22.))
                        .pr(px(12.))
                        .child(label(reason.to_owned(), 12., t.muted))
                        .scrollbar(t),
                )
            })
    }

    fn composer(&self, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let input = self.input.clone();
        let measure = self.measured;
        let (filled, lines) = input.layout();
        let can_send = self.connected && !self.sending && !self.gap && filled;
        let state = &self.send_state;
        let streaming = self.messages.is_streaming();
        let mut stack = col()
            .w_full()
            .mb(px(14.))
            .mt(px(8.))
            .gap(px(8.))
            .flex_shrink_0();
        match state {
            SendState::Rejected(reason) => {
                stack = stack.child(self.send_issue(reason, false, can_send, cx))
            }
            SendState::Unknown(reason) => {
                stack = stack.child(self.send_issue(reason, true, can_send, cx))
            }
            SendState::Blocked(message) => {
                stack = stack.child(
                    row()
                        .w_full()
                        .items_start()
                        .gap(px(6.))
                        .px(px(12.))
                        .py(px(8.))
                        .rounded(px(10.))
                        .border_1()
                        .border_color(rgb(t.amber_border()))
                        .bg(rgb(t.amber_bg()))
                        .child(div().mt(px(2.)).child(icon("shield-alert", 14., t.amber)))
                        .child(label(message.clone(), 12., t.amber).min_w_0().flex_1()),
                );
            }
            _ => {}
        }
        let hint_text = if matches!(state, SendState::Rejected(reason) if lock_advice(reason).is_some())
        {
            "退出前请复制草稿"
        } else if matches!(state, SendState::Rejected(_) | SendState::Unknown(_)) {
            "草稿已保留"
        } else if !self.connected {
            "等待连接"
        } else if !filled {
            "Enter 发送 · Shift+Enter 换行"
        } else {
            "Enter 发送"
        };
        let boxed = col()
            .w_full()
            .p(px(11.))
            .gap(px(8.))
            .bg(rgb(t.input()))
            .border_1()
            .border_color(rgb(if filled {
                t.mist()
            } else {
                t.bubble_border()
            }))
            .rounded(px(16.))
            .shadow(vec![t.lift()])
            .flex_shrink_0()
            .child(
                div().mx(px(4.)).mt(px(3.)).child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, _, window, _| {
                            input.place(bounds, window.scale_factor(), t, t.input(), "给 ChaoBot 发消息…");
                            if measure {
                                bench::painted();
                            }
                        },
                    )
                    .w_full()
                    .h(px((lines * 23).clamp(23, 136) as f32)),
                ),
            )
            .child(
                row()
                    .gap(px(8.))
                    .items_center()
                    .child(
                        div().flex_1().min_w_0().child(
                            if self.sending || matches!(state, SendState::Sending) {
                                row()
                                    .gap(px(5.))
                                    .child(icon("loader-circle", 13., t.muted))
                                    .child(label("正在发送…", 12., t.muted))
                            } else if streaming {
                                row()
                                    .gap(px(5.))
                                    .child(icon("loader-circle", 13., t.accent))
                                    .child(label("生成中…", 12., t.accent))
                            } else if matches!(state, SendState::Received(_) | SendState::Started(_))
                            {
                                let accepted = match state {
                                    SendState::Received(label) | SendState::Started(label) => {
                                        label.as_str()
                                    }
                                    _ => "",
                                };
                                row()
                                    .flex_shrink_0()
                                    .gap(px(5.))
                                    .child(icon("check", 13., t.green))
                                    .child(label(accepted.to_string(), 12., t.green))
                            } else {
                                row().child(label(hint_text, 11.5, t.dim).truncate())
                            },
                        ),
                    )
                    .child(
                        row()
                            .id("send")
                            .size(px(34.))
                            .flex_shrink_0()
                            .rounded_full()
                            .justify_center()
                            .bg(rgb(if can_send { t.accent } else { t.card }))
                            .child(icon("arrow-up", 17., if can_send { t.fg } else { t.dim }))
                            .when(can_send, |b| {
                                b.cursor_pointer()
                                    .shadow(vec![t.lift()])
                                    .hover(move |s| s.bg(rgb(t.action_hover())))
                                    .active(|s| s.opacity(0.78))
                                    .on_click(cx.listener(|this, _, _, cx| this.submit(cx)))
                            }),
                    ),
            );
        stack.child(boxed)
    }

    fn welcome(&self, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let prompts: &[(&str, &str)] = &[
            ("查看 DSH 当前运行的会话", "我的 dsh 当前有哪些运行的会话"),
            (
                "让 DSH 补全缓存层单测",
                "让 DSH 帮我给缓存模块补齐边界单元测试，确认全部通过后汇报结果",
            ),
            (
                "让 DSH 分析昨晚 502 日志",
                "让 DSH 聚合昨晚的网关 502 报错并给出根因与修复建议",
            ),
        ];
        let mut examples = col().w_full().max_w(px(340.)).gap(px(8.)).mt(px(14.));
        for (i, &(title, prompt)) in prompts.iter().enumerate() {
            examples = examples.child(
                button(("prompt", i), t)
                    .w_full()
                    .h(px(36.))
                    .px(px(14.))
                    .justify_start()
                    .rounded_full()
                    .bg(rgb(t.glass_strong()))
                    .border_1()
                    .border_color(rgb(t.line))
                    .shadow(vec![t.lift()])
                    .child(div().size(px(6.)).rounded_full().bg(rgb(t.accent)))
                    .child(label(title, 12.5, t.ink).truncate())
                    .on_click(cx.listener(move |this, _, _, _| {
                        crate::editor::set_text(this.input.hwnd, prompt);
                        this.input.focus();
                    })),
            );
        }
        col()
            .min_h_0()
            .w_full()
            .flex_1()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .child(avatar(false, 48., t))
            .child(label("今天想做什么？", 20., t.ink).font_weight(FontWeight::SEMIBOLD))
            .child(label("一句话交代任务，或直接追问 DSH 进展。", 13.5, t.muted))
            .child(examples)
            .child(label("点击示例仅填入输入框，确认后再发送", 11.5, t.dim))
    }
}

impl Render for Chat {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = f32::from(window.viewport_size().width);
        let t = self.theme;
        let show = self.page == Page::Chat && self.overlay.is_none();
        if !show {
            self.input.visible(false);
        }

        let mut stream = col().w_full().max_w(px(760.)).h_full().min_h_0().relative();
        if self.messages.is_empty() && self.connected {
            stream = stream.child(self.welcome(cx));
        } else {
            if self.cursor.is_some() && self.list.logical_scroll_top().item_ix == 0 {
                stream = stream.child(
                    button("older", t)
                        .child(if self.loading {
                            "加载中…"
                        } else {
                            "加载更早消息"
                        })
                        .on_click(cx.listener(|this, _, _, cx| this.earlier(cx))),
                );
            }
            if !self.connected && self.messages.is_empty() {
                stream = stream.child(
                    col()
                        .w_full()
                        .gap(px(10.))
                        .pt(px(18.))
                        .px_2()
                        .child(label("正在同步…", 12.5, t.muted))
                        .child(div().w(relative(0.62)).h(px(16.)).rounded(px(8.)).bg(rgb(t.card)))
                        .child(div().w(relative(0.82)).h(px(16.)).rounded(px(8.)).bg(rgb(t.card)))
                        .child(div().w(relative(0.45)).h(px(16.)).rounded(px(8.)).bg(rgb(t.card))),
                );
            }
            stream = stream.child(self.transcript(cx));
            let pending: Vec<_> = self
                .approvals
                .values()
                .filter(|a| a.status == "pending" && !self.messages.has_approval(&a.id))
                .cloned()
                .collect();
            if !pending.is_empty() {
                let mut holder = col().id("pinned-approvals").w_full().max_h(px(270.)).pt(px(4.));
                for item in &pending {
                    holder = holder.child(crate::pages::approval(
                        item,
                        t,
                        cx.entity(),
                        format!("pinned-{}", item.id),
                        self.approval_notes
                            .get(&item.id)
                            .map(String::as_str)
                            .unwrap_or_default(),
                        self.editing_note.as_deref() == Some(item.id.as_str()),
                        self.edit.clone(),
                        self.busy,
                    ));
                }
                stream = stream.child(holder.scrollbar(t));
            }
            if self.gap || !self.messages.at_bottom(&self.list) {
                stream = stream.child(
                    button("latest", t)
                        .bg(rgb(t.glass))
                        .rounded_full()
                        .absolute()
                        .bottom(px(116.))
                        .right_2()
                        .child(icon("arrow-down", 14., t.accent))
                        .child(if self.gap { "同步最新" } else { "回到底部" })
                        .on_click(cx.listener(|this, _, _, cx| {
                            if this.gap {
                                this.reload(cx)
                            } else {
                                this.list.set_follow_mode(FollowMode::Tail);
                                cx.notify();
                            }
                        })),
                );
            }
        }
        if show {
            stream = stream.child(self.composer(cx));
        } else {
            stream = stream.child(div().h(px(110.)).flex_shrink_0());
        }

        let main = col()
            .flex_1()
            .size_full()
            .min_w_0()
            .items_center()
            .child(self.header(width, cx))
            .child(
                row()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .justify_center()
                    .px(px((width * 0.03).clamp(12., 22.)))
                    .child(stream),
            );

        let mut root = div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .overflow_hidden()
            .font_family("Microsoft YaHei")
            .text_size(px((12.8 + width * 0.002).clamp(13., 15.)))
            .line_height(px(22.))
            .text_color(rgb(t.ink))
            .bg(rgb(t.bg))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.selection.has_menu() {
                        this.selection.close_menu();
                        cx.notify();
                    }
                }),
            )
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, w, cx| {
                let k = &e.keystroke;
                if k.key == "c" && k.modifiers.control {
                    if let Some(text) = this.selection.selected_text() {
                        if crate::selection::copy_text(cx, &text) {
                            this.status.clear();
                        } else {
                            this.status = "复制失败，请重试".into();
                        }
                        cx.stop_propagation();
                        return;
                    }
                }
                if k.key == "escape" {
                    this.key(27, w, cx)
                } else if k.key == "k" && k.modifiers.control {
                    this.key(75, w, cx)
                }
            }))
            .child(main);

        if self.page == Page::Settings {
            root = root.child(
                div()
                    .absolute()
                    .inset_0()
                    .occlude()
                    .child(self.settings_view(cx)),
            );
        }
        if let Some(layer) = &self.overlay {
            if matches!(layer, Overlay::Field(..)) {
                let chat = cx.weak_entity();
                root = root.child(
                    canvas(
                        |_, _, _| (),
                        move |_, _, window, _| {
                            window.on_mouse_event(move |_: &ScrollEvent, phase, _, cx| {
                                if phase.capture() {
                                    let _ = chat.update(cx, |this, cx| {
                                        if matches!(this.overlay, Some(Overlay::Field(..))) {
                                            this.accept_field(cx);
                                        }
                                    });
                                }
                            });
                        },
                    )
                    .absolute(),
                );
            } else {
                root = root.child(self.layer(layer, cx));
            }
        }
        if let Some((position, text)) = self.selection.menu() {
            let viewport = window.viewport_size();
            let left = f32::from(position.x).clamp(8., (f32::from(viewport.width) - 184.).max(8.));
            let top = (f32::from(position.y) + 4.).min((f32::from(viewport.height) - 82.).max(8.));
            root = root.child(
                col()
                    .id("selection-menu")
                    .occlude()
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .w(px(176.))
                    .p(px(4.))
                    .gap(px(2.))
                    .rounded(px(10.))
                    .bg(rgb(t.glass_strong()))
                    .border_1()
                    .border_color(rgb(t.line))
                    .shadow(t.modal_shadow())
                    .child(
                        row()
                            .id("copy-selection")
                            .h(px(32.))
                            .px(px(8.))
                            .gap_2()
                            .rounded(px(6.))
                            .cursor_pointer()
                            .text_color(rgb(t.ink))
                            .hover(move |s| s.bg(rgb(t.hover)))
                            .child(icon("copy", 14., t.muted))
                            .child("复制选中内容")
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.selection.close_menu();
                                this.status = if crate::selection::copy_text(cx, &text) {
                                    String::new()
                                } else {
                                    "复制失败，请重试".into()
                                };
                                cx.notify();
                            })),
                    )
                    .child(
                        row()
                            .id("cancel-selection")
                            .h(px(32.))
                            .px(px(8.))
                            .gap_2()
                            .rounded(px(6.))
                            .cursor_pointer()
                            .text_color(rgb(t.muted))
                            .hover(move |s| s.bg(rgb(t.hover)))
                            .child(icon("x", 14., t.muted))
                            .child("取消选择")
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.selection.clear();
                                cx.notify();
                            })),
                    ),
            );
        }
        if !self.status.is_empty() && self.page != Page::Settings {
            root = root.child(
                row()
                    .id("notice")
                    .absolute()
                    .bottom(px(if show { 116. } else { 16. }))
                    .right_3()
                    .max_w(relative(0.88))
                    .bg(rgb(t.glass))
                    .border_1()
                    .border_color(rgb(t.line))
                    .rounded_lg()
                    .px_3()
                    .py_2()
                    .gap_2()
                    .child(label(self.status.clone(), 12., t.amber))
                    .child(icon("x", 14., t.dim))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.status.clear();
                        cx.notify()
                    })),
            );
        }
        root
    }
}

#[cfg(test)]
mod tests {
    use super::{StepStatus, elapsed_label, lock_advice, rejected_summary};
    use crate::feed::Step;

    #[test]
    fn lock_notice_separates_access_problems_from_live_instances() {
        let old = r"无法打开任务状态锁 C:\Users\test\state.lock，请检查其他实例或目录权限：拒绝访问。 (os error 5)";
        let denied = lock_advice(old).unwrap();
        assert!(denied.contains("权限"));
        assert!(!denied.contains("Users"));
        assert_eq!(lock_advice("无权访问任务状态锁"), Some(denied));
        assert!(lock_advice("任务状态锁已被占用").unwrap().contains("其他"));
        assert!(lock_advice("无法打开任务状态锁").unwrap().contains("重启"));
        assert_eq!(lock_advice("请先选择工作区"), None);
    }

    #[test]
    fn compact_notice_preserves_short_reasons_and_hides_raw_logs() {
        assert_eq!(rejected_summary(" 请先选择工作区 "), "请先选择工作区");
        assert!(rejected_summary("请求失败\n内部路径").contains("详情"));
        assert!(rejected_summary(&"错误".repeat(30)).contains("详情"));
        assert!(!rejected_summary("").is_empty());
    }

    #[test]
    fn collapsed_steps_prioritize_failures_and_keep_subsecond_timings() {
        let step = |status: &str| Step {
            status: status.into(),
            ..Step::default()
        };
        let steps = ["running", "blocked", "error", "done"].map(step);
        assert_eq!(StepStatus::most_severe(&steps), StepStatus::Error);
        assert_eq!(StepStatus::of(&step("ok")), StepStatus::Done);
        assert_eq!(StepStatus::of(&step("")), StepStatus::Unknown);
        assert_eq!(elapsed_label(0), "<1 ms");
        assert_eq!(elapsed_label(184), "184 ms");
        assert_eq!(elapsed_label(1320), "1.3 s");
    }
}
