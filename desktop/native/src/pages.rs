use crate::scrollbar::Scrollable;
use crate::{Chat, Command, Overlay, feed::Approval, view::*};
use gpui::{prelude::*, *};

pub fn approval(
    a: &Approval,
    t: Theme,
    entity: Entity<Chat>,
    key: String,
    note: &str,
    editing: bool,
    edit: std::rc::Rc<crate::input::Input>,
    busy: bool,
) -> AnyElement {
    if a.status != "pending" {
        let (result, color) = match (a.status.as_str(), a.execution.as_deref()) {
            ("approved", Some("running")) => ("已同意，执行中", t.mist()),
            ("approved", Some("succeeded")) => ("执行成功", t.green),
            ("approved", Some("failed")) => ("执行失败，请核对实际变更", t.red),
            ("approved", Some("unknown")) => ("结果待核对，未自动重试", t.amber),
            ("approved", _) => ("已同意", t.green),
            ("rejected", _) => ("已拒绝，未执行", t.muted),
            _ => ("请核对审批状态", t.amber),
        };
        let note = a.note.as_deref().unwrap_or(note);
        return row()
            .w_full()
            .flex_wrap()
            .gap(px(8.))
            .child(icon("shield-alert", 14., color))
            .child(label(a.action_label.clone(), 12.5, t.body()))
            .child(label(result, 12.5, color))
            .when(!note.is_empty(), |r| {
                r.child(label(note.to_string(), 12., t.muted))
            })
            .into_any_element();
    }
    let (status_text, status_color, status_bg, border) =
        ("需要确认", t.amber, t.amber_bg(), t.amber_border());
    let mut panel = col()
        .w_full()
        .mt(px(10.))
        .p(px(14.))
        .gap(px(10.))
        .rounded(px(12.))
        .border_1()
        .border_color(rgb(border))
        .bg(rgb(status_bg));

    let top_left = row().gap(px(8.)).flex_wrap().items_center().child(
        chip(
            format!("{status_text} · {}", a.action_label),
            status_color,
            t.glass_strong(),
            12.,
        )
        .border_1()
        .border_color(rgb(border)),
    );
    let time = clock(a.created_at.as_deref().unwrap_or_default());
    let mut header = row()
        .w_full()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .child(top_left);
    if !time.is_empty() {
        header = header.child(label(time, 11.5, t.dim).font_family("Consolas"));
    }
    panel = panel.child(header);

    let mut target = row()
        .gap(px(8.))
        .flex_wrap()
        .items_center()
        .child(icon("folder-git", 14., t.muted))
        .child(
            label(a.target_path.clone(), 12., t.muted)
                .font_family("Consolas")
                .min_w_0()
                .flex_1(),
        );
    if let Some(branch) = a.branch_name.as_deref().filter(|b| !b.is_empty()) {
        target = target.child(chip(format!("分支 {branch}"), t.muted, t.card, 11.5));
    }
    let detail = col()
        .w_full()
        .min_w_0()
        .gap(px(8.))
        .p(px(12.))
        .rounded(px(10.))
        .border_1()
        .border_color(rgb(t.line))
        .bg(rgb(t.input()))
        .child(target)
        .child(
            row()
                .w_full()
                .min_w_0()
                .gap(px(8.))
                .items_start()
                .child(icon("terminal", 14., t.amber))
                .child(
                    label(a.command_preview.clone(), 12.5, t.ink)
                        .font_family("Consolas")
                        .min_w_0()
                        .flex_1(),
                ),
        );
    panel = panel.child(detail);
    panel = panel.child(label(a.impact_summary.clone(), 13., t.body()).line_height(px(21.)));

    let note_box = if editing {
        let edit_place = edit.clone();
        let finish_entity = entity.clone();
        div()
            .id(format!("note-editing-{}", a.id))
            .w_full()
            .h(px(36.))
            .px(px(10.))
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(t.amber))
            .bg(rgb(t.input()))
            .on_mouse_down_out(move |_, _, cx| {
                finish_entity.update(cx, |this, cx| {
                    this.finish_note();
                    cx.notify();
                });
            })
            .child(
                canvas(|_, _, _| (), move |bounds, _, window, _| {
                    edit_place.place(
                        bounds,
                        window.scale_factor(),
                        t,
                        t.input(),
                        "可选备注（记入本地审计日志，留空直接决定）",
                    );
                })
                .w_full()
                .h(px(22.)),
            )
    } else {
        let note_id = a.id.clone();
        let note_entity = entity.clone();
        let text: SharedString = if note.is_empty() {
            "可选备注（记入本地审计日志，留空直接决定）".into()
        } else {
            note.to_owned().into()
        };
        row()
            .id(format!("note-{}", a.id))
            .w_full()
            .h(px(36.))
            .px(px(10.))
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(t.line))
            .bg(rgb(t.input()))
            .cursor_text()
            .hover(move |style| style.border_color(rgb(t.amber_border())))
            .child(label(
                text,
                12.5,
                if note.is_empty() { t.dim } else { t.ink },
            ))
            .on_click(move |_, _, cx| {
                note_entity.update(cx, |this, cx| this.edit_note(note_id.clone(), cx));
            })
    };
    panel = panel.child(note_box);

    let reject_id = a.id.clone();
    let reject_entity = entity.clone();
    let reject_btn = button_base(format!("{key}-reject"), t)
        .flex_1()
        .h(px(40.))
        .justify_center()
        .rounded(px(8.))
        .border_1()
        .border_color(rgb(t.line))
        .bg(rgb(t.paper))
        .text_color(rgb(t.ink))
        .when(!busy, |b| {
            b.hover(move |s| s.bg(rgb(t.red_bg())).border_color(rgb(t.red_border())))
        })
        .when(busy, |b| b.opacity(0.55).cursor_default())
        .child(icon("x", 16., t.ink))
        .child(if busy { "处理中…" } else { "拒绝" })
        .on_click(move |_, window, cx| {
            reject_entity.update(cx, |this, cx| {
                if this.busy {
                    return;
                }
                this.execute(
                    Command::Decide(reject_id.clone(), "rejected"),
                    false,
                    window,
                    cx,
                )
            })
        });
    let approve_id = a.id.clone();
    let approve_entity = entity.clone();
    let approve_btn = button_base(format!("{key}-approve"), t)
        .flex_1()
        .h(px(40.))
        .justify_center()
        .rounded(px(8.))
        .border_1()
        .border_color(rgb(t.amber_border()))
        .bg(rgb(t.amber_solid()))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(t.approval_ink()))
        .when(!busy, |b| {
            b.hover(move |s| s.border_color(rgb(t.amber)).shadow_sm())
        })
        .when(busy, |b| b.opacity(0.55).cursor_default())
        .child(icon("check", 16., t.approval_ink()))
        .child(if busy { "处理中…" } else { "同意执行" })
        .on_click(move |_, window, cx| {
            approve_entity.update(cx, |this, cx| {
                if this.busy {
                    return;
                }
                this.execute(
                    Command::Decide(approve_id.clone(), "approved"),
                    false,
                    window,
                    cx,
                )
            })
        });
    panel = panel.child(row().w_full().gap(px(10.)).child(reject_btn).child(approve_btn));
    let state_key = format!(
        "approval-state-{}-{}-{}",
        a.id,
        a.status,
        a.execution.as_deref().unwrap_or("")
    );
    panel
        .with_animation(
            state_key,
            Animation::new(std::time::Duration::from_millis(150)).with_easing(ease_out_quint()),
            |el, delta| el.opacity(0.65 + 0.35 * delta),
        )
        .into_any_element()
}

impl Chat {
    pub fn field_value(&self, key: &str) -> String {
        self.fields.get(key).cloned().unwrap_or_default()
    }

    pub fn field(
        &self,
        key: &str,
        hint: &str,
        secret: bool,
        suffix: Option<Stateful<Div>>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let key = key.to_string();
        let hint = hint.to_string();
        let editing = matches!(&self.overlay, Some(Overlay::Field(current, ..)) if current == &key);
        // The Win32 child window always paints above GPUI. Give the action its
        // own space inside the border, outside the native editor's rectangle.
        let mut frame = row()
            .id(format!("field-{key}"))
            .w_full()
            .min_w_0()
            .h(px(37.))
            .pl(px(11.))
            .pr(px(if suffix.is_some() { 5. } else { 11. }))
            .gap(px(6.))
            .rounded(px(8.))
            .bg(rgb(t.paper))
            .border_1()
            .overflow_hidden()
            .border_color(rgb(if editing { t.accent } else { t.line }))
            .when(!editing, |field| {
                field.hover(move |s| s.border_color(rgb(t.bubble_border())))
            });
        if editing {
            let edit = self.edit.clone();
            frame = frame
                .on_mouse_down_out(cx.listener(|this, _, _, cx| this.accept_field(cx)))
                .child(
                    canvas(|_, _, _| (), move |bounds, _, w, _| {
                        let clip = w.content_mask().bounds;
                        if bounds.top() >= clip.top() && bounds.bottom() <= clip.bottom() {
                            edit.place(bounds, w.scale_factor(), t, t.paper, &hint);
                        } else {
                            edit.visible(false);
                        }
                    })
                    .flex_1()
                    .min_w_0()
                    .h(px(23.)),
                );
        } else {
            let value = self.field_value(&key);
            let empty = value.is_empty();
            let text = if empty {
                hint
            } else if secret {
                "••••••••••••".into()
            } else {
                value
            };
            frame = frame
                .cursor_text()
                .child(
                    label(text, 13., if empty { t.dim } else { t.ink })
                        .flex_1()
                        .min_w_0()
                        .truncate(),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.prompt(Overlay::Field(key.clone(), secret), cx)
                }));
        }
        frame.children(suffix).into_any_element()
    }

    fn single_edit(&self, hint: String) -> Div {
        let t = self.theme;
        let edit = self.edit.clone();
        div()
            .flex_1()
            .min_w_0()
            .h(px(24.))
            .child(
                canvas(|_, _, _| (), move |bounds, _, w, _| {
                    edit.place(bounds, w.scale_factor(), t, t.glass, &hint)
                })
                .size_full(),
            )
    }

    pub fn layer(&self, layer: &Overlay, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let cancel = |cx: &mut Context<Self>| {
            button("cancel-layer", t)
                .child("取消")
                .on_click(cx.listener(|this, _, _, cx| this.close(cx)))
        };
        let mut panel = col()
            .relative()
            .occlude()
            .w(px(460.))
            .max_w(relative(0.93))
            .max_h(relative(0.80))
            .rounded(px(14.))
            .overflow_hidden()
            .bg(rgb(t.glass))
            .border_1()
            .border_color(rgb(t.line))
            .shadow(t.modal_shadow());
        match layer {
            Overlay::Search => {
                let mut choices = col().id("choices").min_h_0().max_h(px(456.)).px_2().pb_2();
                let mut group = "";
                let items = self.choices();
                if items.is_empty() {
                    choices = choices.child(
                        row()
                            .w_full()
                            .py(px(36.))
                            .justify_center()
                            .child(label("没有匹配的命令", 13., t.muted)),
                    );
                }
                for (i, item) in items.into_iter().enumerate() {
                    let first = group != item.0;
                    group = item.0;
                    let selected = i == self.selected;
                    let image = row()
                        .size(px(28.))
                        .flex_shrink_0()
                        .bg(rgb(if selected { t.glass_strong() } else { t.card }))
                        .rounded(px(7.))
                        .justify_center()
                        .child(icon(item.1, 15., if selected { t.accent } else { t.muted }));
                    choices = choices.child(
                        col()
                            .flex_shrink_0()
                            .when(first, |c| {
                                c.child(
                                    label(item.0, 11.5, t.dim)
                                        .font_weight(FontWeight::MEDIUM)
                                        .pl(px(10.))
                                        .pt(px(10.))
                                        .pb(px(4.)),
                                )
                            })
                            .child(
                                row()
                                    .id(("choice", i))
                                    .gap(px(12.))
                                    .min_h(px(40.))
                                    .py(px(6.))
                                    .px(px(10.))
                                    .rounded(px(8.))
                                    .cursor_pointer()
                                    .when(selected, |b| b.bg(rgb(t.active)))
                                    .when(!selected, |b| b.hover(move |s| s.bg(rgb(t.hover))))
                                    .child(image)
                                    .child(
                                        col()
                                            .min_w_0()
                                            .flex_1()
                                            .child(
                                                label(
                                                    item.2,
                                                    13.5,
                                                    if selected { t.accent } else { t.ink },
                                                )
                                                .font_weight(FontWeight::MEDIUM)
                                                .truncate(),
                                            )
                                            .child(label(item.3, 12., t.muted).truncate()),
                                    )
                                    .on_click(cx.listener(move |this, _, w, cx| {
                                        this.execute(item.4.clone(), false, w, cx)
                                    })),
                            ),
                    );
                }
                let scroll = self.menu_scroll.clone();
                panel = panel
                    .child(
                        row()
                            .h(px(48.))
                            .flex_shrink_0()
                            .gap_3()
                            .px_4()
                            .border_b_1()
                            .border_color(rgb(t.line))
                            .child(icon("search", 16., t.accent))
                            .child(self.single_edit("搜索设置、主题或系统命令…".into()))
                            .child(
                                row()
                                    .id("search-cancel")
                                    .h(px(22.))
                                    .px(px(6.))
                                    .rounded(px(5.))
                                    .border_1()
                                    .border_color(rgb(t.line))
                                    .bg(rgb(t.card))
                                    .cursor_pointer()
                                    .hover(move |s| {
                                        s.bg(rgb(t.hover)).border_color(rgb(t.bubble_border()))
                                    })
                                    .child(label("ESC", 10.5, t.dim).font_family("Consolas"))
                                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                            ),
                    )
                    .child(choices.scrollbar_with(&self.menu_scroll, t))
                    .child(
                        canvas(|_, _, _| (), move |bounds, _, window, _| {
                            if scroll.max_offset().y + scroll.offset().y
                                > window.rem_size() * 0.5 + px(0.5)
                            {
                                window.paint_quad(fill(
                                    bounds,
                                    linear_gradient(
                                        180.,
                                        linear_color_stop(rgba(t.glass << 8), 0.),
                                        linear_color_stop(rgb(t.glass), 1.),
                                    ),
                                ));
                            }
                        })
                        .absolute()
                        .left_0()
                        .right(px(8.))
                        .bottom_0()
                        .h(px(28.)),
                    );
            }
            Overlay::Field(..) => unreachable!("inline fields are painted by the form"),
            Overlay::Confirm(text, command) => {
                let cmd = command.clone();
                panel = panel
                    .p_4()
                    .gap_4()
                    .child(
                        div()
                            .id("confirm-content")
                            .max_h(px(260.))
                            .child(label(text.clone(), 14., t.ink))
                            .scrollbar(t),
                    )
                    .child(
                        row()
                            .gap_2()
                            .justify_end()
                            .child(cancel(cx))
                            .child(
                                button_base("confirm", t)
                                    .bg(rgb(t.red))
                                    .text_color(rgb(t.paper))
                                    .hover(|s| s.shadow_sm())
                                    .child("确认操作")
                                    .on_click(cx.listener(move |this, _, w, cx| {
                                        this.execute(cmd.clone(), true, w, cx)
                                    })),
                            ),
                    );
            }
        }
        col()
            .absolute()
            .inset_0()
            .occlude()
            .items_center()
            .when(matches!(layer, Overlay::Search), |el| el.pt(relative(0.064)))
            .when(!matches!(layer, Overlay::Search), |el| el.justify_center())
            .child(
                div()
                    .id("dismiss")
                    .absolute()
                    .inset_0()
                    .bg(t.scrim())
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
            )
            .child(animated("layer", panel))
    }
}
