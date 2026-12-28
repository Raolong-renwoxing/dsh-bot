//! GPUI rows reuse parsed text and mark ranges, including when a window resizes.
use crate::{
    history::{Block, Fence, Kind, Mark},
    view::{Theme, icon},
};
use gpui::{
    AnyElement, App, ClipboardItem, Context, FontStyle, FontWeight, HighlightStyle,
    InteractiveText, SharedString, StrikethroughStyle, StyledText, UnderlineStyle, Window, div,
    prelude::*, px, rgb,
};
use std::{
    rc::Rc,
    time::{Duration, Instant},
};

struct Destination(SharedString, Theme);

impl Render for Destination {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .max_w(px(430.))
            .px_3()
            .py_2()
            .rounded_md()
            .border_1()
            .border_color(rgb(self.1.line))
            .bg(rgb(self.1.glass))
            .text_color(rgb(self.1.ink))
            .text_size(px(12.))
            .child(self.0.clone())
    }
}

fn inline(block: &Block, t: Theme, id: usize) -> AnyElement {
    if block.marks.is_empty() {
        return block.text.clone().into_any_element();
    }
    let mut links = Vec::new();
    let text = StyledText::new(block.text.clone()).with_highlights(block.marks.iter().map(
        |(range, mark)| {
            let mut style = HighlightStyle::default();
            match mark {
                Mark::Strong => style.font_weight = Some(FontWeight::SEMIBOLD),
                Mark::Em => style.font_style = Some(FontStyle::Italic),
                Mark::Strike => {
                    style.color = Some(rgb(t.dim).into());
                    style.strikethrough = Some(StrikethroughStyle {
                        thickness: px(1.),
                        color: None,
                    });
                }
                Mark::Link(url) => {
                    style.color = Some(rgb(t.accent).into());
                    style.underline = Some(UnderlineStyle {
                        thickness: px(1.),
                        ..Default::default()
                    });
                    links.push((range.clone(), url.clone()));
                }
                Mark::Code => {
                    style.color = Some(rgb(t.ink).into());
                    style.background_color = Some(rgb(t.hover).into());
                }
            }
            (range.clone(), style)
        },
    ));
    if links.is_empty() {
        return text.into_any_element();
    }
    let urls: Vec<_> = links.iter().map(|(_, url)| url.clone()).collect();
    InteractiveText::new(("link", id), text)
        .on_click(
            links.iter().map(|(r, _)| r.clone()).collect(),
            move |i, _, cx| {
                cx.stop_propagation();
                cx.open_url(&urls[i]);
            },
        )
        .tooltip(move |i, _, cx| {
            let (_, url) = links.iter().find(|(r, _)| r.contains(&i))?;
            Some(cx.new(|_| Destination(url.clone(), t)).into())
        })
        .into_any_element()
}

#[derive(IntoElement)]
struct CodeHeader {
    fence: Rc<Fence>,
    t: Theme,
    index: usize,
}

impl RenderOnce for CodeHeader {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self { fence, t, index } = self;
        let state = window.use_keyed_state(("copied", Rc::as_ptr(&fence) as usize), cx, |_, _| {
            None::<Instant>
        });
        let copied = state.read(cx).is_some();
        let color = if copied { t.green } else { t.muted };
        div()
            .flex()
            .items_center()
            .justify_between()
            .px(px(14.))
            .py(px(6.))
            .border_b_1()
            .border_color(rgb(t.line))
            .text_size(px(11.5))
            .child(
                div()
                    .font_family("Consolas")
                    .text_color(rgb(t.dim))
                    .child(fence.language.clone()),
            )
            .child(
                div()
                    .id(("copy-code", index))
                    .flex()
                    .items_center()
                    .gap_1()
                    .cursor_pointer()
                    .px(px(6.))
                    .rounded_md()
                    .text_color(rgb(color))
                    .hover(move |s| s.bg(rgb(t.hover)).text_color(rgb(t.ink)))
                    .child(icon(if copied { "check" } else { "copy" }, 12., color))
                    .child(if copied { "已复制" } else { "复制" })
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        cx.write_to_clipboard(ClipboardItem::new_string(fence.copy_text()));
                        let now = Instant::now();
                        state.update(cx, |stamp, cx| {
                            *stamp = Some(now);
                            cx.notify();
                            cx.spawn(async move |weak, cx| {
                                cx.background_executor()
                                    .timer(Duration::from_millis(1800))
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
                    }),
            )
    }
}

pub fn message_block(block: &Block, t: Theme, index: usize) -> AnyElement {
    let body = div()
        .w_full()
        .min_w_0()
        .line_height(px(23.))
        .text_color(rgb(t.body()));
    let content = || inline(block, t, index * 16);
    match block.kind {
        Kind::Body => body.child(content()),
        Kind::Heading(level) => {
            let size = match level {
                1 => 18.,
                2 => 16.,
                3 => 14.6,
                _ => 13.5,
            };
            body.font_weight(FontWeight::SEMIBOLD)
                .text_size(px(size))
                .line_height(px(size * 1.55))
                .text_color(rgb(t.ink))
                .when(!block.continuation, |s| s.pb_1())
                .child(content())
        }
        Kind::Divider => body.py_3().child(div().h(px(1.)).bg(rgb(t.line))),
        Kind::Quote => div()
            .w_full()
            .pl(px(block.indent as f32 * 18.))
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .px(px(14.))
                    .py(px(10.))
                    .rounded_r(px(8.))
                    .border_l(px(3.))
                    .border_color(rgb(t.accent))
                    .bg(rgb(t.card))
                    .text_color(rgb(t.muted))
                    .text_size(px(13.))
                    .line_height(px(21.))
                    .child(content()),
            ),
        Kind::Bullet | Kind::Check(_) | Kind::Order(_) => {
            let marker = match block.kind {
                Kind::Order(n) => div()
                    .font_family("Consolas")
                    .text_color(rgb(t.dim))
                    .child(SharedString::from(format!("{n}."))),
                Kind::Check(done) => div()
                    .size(px(14.))
                    .mt(px(4.))
                    .rounded(px(4.))
                    .border_1()
                    .border_color(rgb(if done { t.accent } else { t.dim }))
                    .when(done, |box_| {
                        box_.bg(rgb(t.accent)).child(icon("check", 11., t.fg))
                    }),
                _ => div()
                    .size(px(5.))
                    .mt(px(9.))
                    .rounded_full()
                    .bg(rgb(t.accent)),
            };
            body.flex()
                .items_start()
                .pl(px(block.indent as f32 * 18.))
                .child(
                    div()
                        .w(px(22.))
                        .h(px(23.))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(!block.continuation, |s| s.child(marker)),
                )
                .child(div().min_w_0().flex_1().child(content()))
        }
        Kind::Code => body
            .bg(rgb(t.code))
            .border_x_1()
            .border_color(rgb(t.line))
            .when(!block.continuation, |s| s.border_t_1().rounded_t(px(10.)))
            .when(block.last, |s| s.border_b_1().rounded_b(px(10.)).pb_3())
            .when_some(block.fence.clone(), |s, fence| {
                s.child(CodeHeader { fence, t, index })
            })
            .child(
                div()
                    .px(px(14.))
                    .when(!block.continuation, |s| s.pt_3())
                    .font_family("Consolas")
                    .text_size(px(12.5))
                    .line_height(px(20.5))
                    .child(content()),
            ),
        Kind::Table(header) => body
            .flex()
            .bg(rgb(t.card))
            .border_x_1()
            .border_b_1()
            .border_color(rgb(t.line))
            .text_size(px(12.5))
            .line_height(px(19.))
            .text_color(rgb(t.muted))
            .when(header, |s| {
                s.bg(rgb(t.hover))
                    .border_t_1()
                    .rounded_t(px(10.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(t.ink))
            })
            .when(block.last, |s| s.rounded_b(px(10.)))
            .children(block.cells.iter().enumerate().map(|(i, cell)| {
                div()
                    .flex_1()
                    .min_w_0()
                    .px(px(if block.cells.len() <= 5 { 14. } else { 4. }))
                    .py_2()
                    .child(inline(cell, t, index * 16 + i))
            })),
    }
    .into_any_element()
}
