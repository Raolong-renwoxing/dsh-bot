use crate::scrollbar::Scrollable;
use crate::{Chat,Command,Overlay,view::*,api::field,feed::{Approval,Task}};
use gpui::{prelude::*,*};
use serde_json::{Value,json};

fn tone_colors(t: Theme, tone: &str) -> (u32, u32) {
    match tone {
        "amber" => (t.amber, t.amber_bg()),
        "green" => (t.green, t.green_bg()),
        "red" => (t.red, t.red_bg()),
        "accent" => (t.accent, t.accent_bg()),
        _ => (t.muted, t.hover),
    }
}

/// Detail-page copy action with a 1.5s "已复制" confirmation (same pattern
/// as the reply copy button in view.rs).
#[derive(IntoElement)]
struct CopyButton {
    id: &'static str,
    text: String,
    label: &'static str,
    icon_only: bool,
    pill: bool,
    t: Theme,
}

impl RenderOnce for CopyButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self { id, text, label, icon_only, pill, t } = self;
        use std::hash::{Hash, Hasher};
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        id.hash(&mut hash);
        let state = window.use_keyed_state(("detail-copied", hash.finish()), cx, |_, _| None::<std::time::Instant>);
        let copied = state.read(cx).is_some();
        let color = if copied { t.green } else { t.muted };
        let mut el = if pill {
            button(id, t).h(px(30.)).px(px(10.)).rounded_full().border_1().border_color(rgb(t.line)).bg(rgb(t.input()))
        } else if icon_only {
            button(id, t).size(px(32.)).p_0().rounded(px(8.)).border_1().border_color(rgb(t.line)).bg(rgb(t.input()))
        } else {
            button(id, t)
        };
        el = el.child(icon(if copied { "check" } else { "copy" }, if icon_only { 14. } else { 13. }, color));
        if !icon_only {
            el = el.child(if copied { "已复制" } else { label });
        }
        el.on_click(move |_, _, cx| {
            if !crate::selection::copy_text(cx, &text) { return; }
            let now = std::time::Instant::now();
            state.update(cx, |stamp, cx| {
                *stamp = Some(now);
                cx.notify();
                cx.spawn(async move |weak, cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(1500))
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

fn section_heading(icon_name: &'static str, title: &'static str, icon_color: u32, t: Theme) -> Div {
    row().gap(px(8.)).items_center()
        .child(icon(icon_name, 16., icon_color))
        .child(label(title, 16., t.ink).font_weight(FontWeight::MEDIUM))
}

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
        return row().w_full().flex_wrap().gap(px(8.))
            .child(icon("shield-alert",14.,color))
            .child(label(a.action_label.clone(),12.5,t.body()))
            .child(label(result,12.5,color))
            .when(!note.is_empty(),|r| r.child(label(note.to_string(),12.,t.muted)))
            .into_any_element();
    }
    let (status_text, status_color, status_bg, border) = ("需要确认", t.amber, t.amber_bg(), t.amber_border());
    let mut panel = col()
        .w_full()
        .mt(px(10.))
        .p(px(14.))
        .gap(px(10.))
        .rounded(px(12.))
        .border_1()
        .border_color(rgb(border))
        .bg(rgb(status_bg));

    let task = a.task.clone();
    let jump_entity = entity.clone();
    let mut top_left = row().gap(px(8.)).flex_wrap().items_center()
        .child(chip(
            format!("{status_text} · {}", a.action_label),
            status_color,
            t.glass_strong(),
            12.,
        ).border_1().border_color(rgb(border)));
    if a.task != "chaobot" {
        top_left = top_left.child(
            button(format!("{key}-jump"), t).h(px(26.)).px(px(4.))
                .text_color(rgb(t.muted)).child("进入任务")
                .on_click(move |_, window, cx| {
                    jump_entity.update(cx, |this, cx| {
                        this.execute(Command::Session(task.clone(), String::new()), false, window, cx)
                    })
                }),
        );
    }
    let time = clock(a.created_at.as_deref().unwrap_or_default());
    let mut header = row().w_full().flex_wrap().items_center().justify_between().gap(px(8.)).child(top_left);
    if !time.is_empty() {
        header = header.child(label(time, 11.5, t.dim).font_family("Consolas"));
    }
    panel = panel.child(header);

    let mut target = row().gap(px(8.)).flex_wrap().items_center()
        .child(icon("folder-git", 14., t.muted))
        .child(label(a.target_path.clone(), 12., t.muted).font_family("Consolas").min_w_0().flex_1());
    if let Some(branch) = a.branch_name.as_deref().filter(|b| !b.is_empty()) {
        target = target.child(chip(format!("分支 {branch}"), t.muted, t.card, 11.5));
    }
    let detail = col().w_full().min_w_0().gap(px(8.)).p(px(12.)).rounded(px(10.)).border_1().border_color(rgb(t.line)).bg(rgb(t.input()))
        .child(target)
        .child(
            row().w_full().min_w_0().gap(px(8.)).items_start()
                .child(icon("terminal", 14., t.amber))
                .child(label(a.command_preview.clone(), 12.5, t.ink).font_family("Consolas").min_w_0().flex_1()),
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
            .child(label(text, 12.5, if note.is_empty() { t.dim } else { t.ink }))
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
        .when(!busy, |b| b.hover(move |s| s.bg(rgb(t.red_bg())).border_color(rgb(t.red_border()))))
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
        .when(!busy, |b| b.hover(move |s| s.border_color(rgb(t.amber)).shadow_sm()))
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
    let state_key=format!("approval-state-{}-{}-{}",a.id,a.status,a.execution.as_deref().unwrap_or(""));
    panel.with_animation(state_key,Animation::new(std::time::Duration::from_millis(150)).with_easing(ease_out_quint()),
        |el,delta|el.opacity(0.65+0.35*delta)).into_any_element()
}

pub fn task_card(
    task: &Task,
    owner: Option<&str>,
    t: Theme,
    entity: Entity<Chat>,
    key: String,
    has_local_approval: bool,
) -> Stateful<Div> {
    let status = if task.needs_review {
        ("待核对", "amber")
    } else if task.status == "running" && task.dsh_receipt.as_ref().is_some_and(|r| r["reconciling"] == true) {
        ("自动核对中", "accent")
    } else {
        (
            match task.status.as_str() {
                "queued" => "排队中",
                "running" => "执行中",
                "waiting_input" => "等你回答",
                "waiting_approval" => "待审批",
                "paused" => "已暂停",
                "completed" => "已完成",
                "cancelled" => "已取消",
                "failed" => "异常中断",
                other => other,
            },
            match task.status.as_str() {
                "queued" => "accent",
                "running" | "completed" => "green",
                "failed" => "red",
                "paused" | "cancelled" => "muted",
                _ => "amber",
            },
        )
    };
    let (fg, bg) = tone_colors(t, status.1);
    let subtitle = match task.status.as_str() {
        "waiting_approval" if has_local_approval => "需要在 ChaoBot 确认本地审批卡片".to_string(),
        "waiting_approval" => "请在 DSH 桌面端处理审批（企微不会放行）".to_string(),
        "waiting_input" if task.dsh_receipt.as_ref().is_some_and(|r| r["reconciling"] == true) => {
            "原连接已结束，请在 DSH 桌面端回答".to_string()
        }
        "waiting_input" => "等待回答：可在企微原聊天或 DSH 桌面端直接回复".to_string(),
        _ => {
            if !task.last_output_preview.is_empty() {
                crate::history::visible_reply(&task.last_output_preview)
            } else if let Some(diff) = task.diff_summary.as_ref().filter(|d| !d.is_empty()) {
                diff.clone()
            } else {
                owner.unwrap_or(&task.repo_root).to_string()
            }
        }
    };
    let id = task.id.clone();
    let mut meta = row().gap(px(10.)).flex_wrap().items_center();
    if let Some(diff) = task.diff_summary.as_ref().filter(|d| !d.is_empty()) {
        meta = meta.child(label(diff.clone(), 11., t.dim).font_family("Consolas"));
    }
    if let Some(branch) = task.branch_name.as_ref().filter(|b| !b.is_empty()) {
        meta = meta.child(
            row().gap(px(4.)).items_center()
                .child(icon("git-branch", 12., t.dim))
                .child(label(branch.clone(), 11., t.dim).font_family("Consolas")),
        );
    }
    let has_meta = task.diff_summary.as_ref().is_some_and(|d| !d.is_empty())
        || task.branch_name.as_ref().is_some_and(|b| !b.is_empty());
    row()
        .id(format!("task-card-{key}"))
        .w_full()
        .mt(px(10.))
        .px(px(14.))
        .py(px(12.))
        .gap(px(12.))
        .items_center()
        .rounded(px(12.))
        .border_1()
        .border_color(rgb(t.line))
        .bg(rgb(t.glass_strong()))
        .cursor_pointer()
        .hover(move |style| style.bg(rgb(t.hover)).border_color(rgb(t.bubble_border())))
        .child(avatar(true, 28., t))
        .child(
            col().min_w_0().flex_1().gap(px(4.))
                .child(
                    row().gap(px(8.)).flex_wrap().items_center()
                        .child(label(task.title.clone(), 14., t.ink).font_weight(FontWeight::MEDIUM))
                        .child(chip(format!("{} · {}", owner.map(crate::workspaces::leaf).unwrap_or(&task.project_name), task.id), t.violet, t.accent_bg(), 11.).font_family("Consolas")),
                )
                .child(label(subtitle, 12., t.muted).min_w_0())
                .when(has_meta, |col| col.child(meta)),
        )
        .child(
            row().flex_shrink_0().gap(px(8.)).items_center()
                .child(
                    row().gap(px(5.)).px(px(9.)).py(px(4.)).rounded_full().bg(rgb(bg))
                        .child(dot(fg))
                        .child(label(status.0.to_string(), 12., fg).font_weight(FontWeight::MEDIUM)),
                )
                .child(icon("chevron-right", 16., t.dim)),
        )
        .on_click(move |_, window, cx| {
            entity.update(cx, |this, cx| {
                this.execute(Command::Session(id.clone(), String::new()), false, window, cx)
            });
        })
}

impl Chat{
    pub fn field_value(&self,key:&str)->String{self.fields.get(key).cloned().unwrap_or_default()}
    pub fn field(
        &self, key: &str, hint: &str, secret: bool, suffix: Option<Stateful<Div>>, cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let key = key.to_string();
        let hint = hint.to_string();
        let editing = matches!(&self.overlay, Some(Overlay::Field(current, ..)) if current == &key);
        // The Win32 child window always paints above GPUI. Give the action its
        // own space inside the border, outside the native editor's rectangle.
        let mut frame = row().id(format!("field-{key}")).w_full().min_w_0().h(px(37.))
            .pl(px(11.)).pr(px(if suffix.is_some() { 5. } else { 11. })).gap(px(6.))
            .rounded(px(8.)).bg(rgb(t.paper)).border_1().overflow_hidden()
            .border_color(rgb(if editing { t.accent } else { t.line }))
            .when(!editing, |field| field.hover(move |s| s.border_color(rgb(t.bubble_border()))));
        if editing {
            let edit = self.edit.clone();
            frame = frame.on_mouse_down_out(cx.listener(|this, _, _, cx| this.accept_field(cx)))
                .child(canvas(|_, _, _| (), move |bounds, _, w, _| {
                    let clip = w.content_mask().bounds;
                    if bounds.top() >= clip.top() && bounds.bottom() <= clip.bottom() {
                        edit.place(bounds, w.scale_factor(), t, t.paper, &hint);
                    } else {
                        edit.visible(false);
                    }
                }).flex_1().min_w_0().h(px(23.)));
        } else {
            let value = self.field_value(&key);
            let empty = value.is_empty();
            let text = if empty { hint } else if secret { "••••••••••••".into() } else { value };
            frame = frame.cursor_text()
                .child(label(text, 13., if empty { t.dim } else { t.ink }).flex_1().min_w_0().truncate())
                .on_click(cx.listener(move |this, _, _, cx| this.prompt(Overlay::Field(key.clone(), secret), cx)));
        }
        frame.children(suffix).into_any_element()
    }
    fn single_edit(&self,hint:String)->Div{
        let t=self.theme;let edit=self.edit.clone();
        div().flex_1().min_w_0().h(px(24.)).child(canvas(|_,_,_|(),move|bounds,_,w,_|edit.place(bounds,w.scale_factor(),t,t.glass,&hint)).size_full())
    }
    pub fn layer(&self,layer:&Overlay,cx:&mut Context<Self>)->Div{
        let t=self.theme;
        let cancel=|cx:&mut Context<Self>|button("cancel-layer",t).child("取消").on_click(cx.listener(|this,_,_,cx|this.close(cx)));
        let mut panel=col().relative().occlude().w(px(560.)).max_w(relative(0.93)).max_h(relative(0.80)).rounded(px(14.)).overflow_hidden().bg(rgb(t.glass)).border_1().border_color(rgb(t.line)).shadow(t.modal_shadow());
        match layer{
            Overlay::Search=>{
                let mut choices=col().id("choices").min_h_0().max_h(px(456.)).px_2().pb_2();
                let mut group="";
                let items=self.choices();
                if items.is_empty(){
                    choices=choices.child(row().w_full().py(px(36.)).justify_center().child(label("没有匹配的会话或命令",13.,t.muted)));
                }
                for (i,item) in items.into_iter().enumerate(){
                    let first=group!=item.0;group=item.0;
                    let selected=i==self.selected;
                    let image=if matches!(item.1,"whale"|"penguin"){avatar(item.1=="penguin",28.,t)}
                        else{row().size(px(28.)).flex_shrink_0().bg(rgb(if selected{t.glass_strong()}else{t.card})).rounded(px(7.)).justify_center().child(icon(item.1,15.,if selected{t.accent}else{t.muted}))};
                    choices=choices.child(col().flex_shrink_0().when(first,|c|c.child(label(item.0,11.5,t.dim).font_weight(FontWeight::MEDIUM).pl(px(10.)).pt(px(10.)).pb(px(4.)))).child(
                        row().id(("choice",i)).gap(px(12.)).min_h(px(40.)).py(px(6.)).px(px(10.)).rounded(px(8.)).cursor_pointer()
                            .when(selected,|b|b.bg(rgb(t.active))).when(!selected,|b|b.hover(move|s|s.bg(rgb(t.hover))))
                            .child(image).child(col().min_w_0().flex_1().child(label(item.2,13.5,if selected{t.accent}else{t.ink}).font_weight(FontWeight::MEDIUM).truncate()).child(label(item.3,12.,t.muted).truncate()))
                            .on_click(cx.listener(move|this,_,w,cx|this.execute(item.4.clone(),false,w,cx)))));
                }
                let scroll = self.menu_scroll.clone();
                panel=panel.child(row().h(px(48.)).flex_shrink_0().gap_3().px_4().border_b_1().border_color(rgb(t.line))
                    .child(icon("search",16.,t.accent))
                    .child(self.single_edit("搜索会话、选择工作区新建，或打开设置…".into()))
                    .child(row().id("search-cancel").h(px(22.)).px(px(6.)).rounded(px(5.)).border_1().border_color(rgb(t.line)).bg(rgb(t.card)).cursor_pointer()
                        .hover(move|s|s.bg(rgb(t.hover)).border_color(rgb(t.bubble_border())))
                        .child(label("ESC",10.5,t.dim).font_family("Consolas"))
                        .on_click(cx.listener(|this,_,_,cx|this.close(cx)))))
                    .child(choices.scrollbar_with(&self.menu_scroll,t))
                    // Ignore the trailing pb_2 when the last command is fully visible.
                    .child(canvas(|_, _, _| (), move |bounds, _, window, _| {
                        if scroll.max_offset().y + scroll.offset().y > window.rem_size() * 0.5 + px(0.5) {
                            window.paint_quad(fill(bounds, linear_gradient(180.,
                                linear_color_stop(rgba(t.glass << 8), 0.),
                                linear_color_stop(rgb(t.glass), 1.))));
                        }
                    }).absolute().left_0().right(px(8.)).bottom_0().h(px(28.)));
            }
            Overlay::Field(..)=>unreachable!("inline fields are painted by the form"),
            Overlay::Confirm(text,command)=>{
                let cmd=command.clone();
                panel=panel.p_4().gap_4().child(div().id("confirm-content").max_h(px(260.)).child(label(text.clone(),14.,t.ink)).scrollbar(t))
                    .child(row().gap_2().justify_end().child(cancel(cx)).child(button_base("confirm",t).bg(rgb(t.red)).text_color(rgb(t.paper)).hover(|s|s.shadow_sm()).child("确认操作").on_click(cx.listener(move|this,_,w,cx|this.execute(cmd.clone(),true,w,cx)))));
            }
            Overlay::Options=>panel=panel.p_4().gap_3().child(self.option_list(cx)).child(button_base("close-opts",t).child("完成").bg(rgb(t.accent)).text_color(rgb(t.fg)).hover(move|s|s.bg(rgb(t.action_hover()))).on_click(cx.listener(|this,_,_,cx|this.close(cx)))),
        }
        col().absolute().inset_0().occlude().items_center().when(matches!(layer,Overlay::Search),|el|el.pt(relative(0.064))).when(!matches!(layer,Overlay::Search),|el|el.justify_center())
            .child(div().id("dismiss").absolute().inset_0().bg(t.scrim()).on_click(cx.listener(|this,_,_,cx|this.close(cx))))
            .child(animated("layer",panel))
    }
    fn option_list(&self,cx:&mut Context<Self>)->AnyElement{
        let t=self.theme;
        let mut body=col().id("opt-list").min_h_0().gap_2().child(label("DSH 会话参数",16.,t.ink));
        let mut groups=vec![("模型","model",vec![]),("推理强度","reasoningEffort",vec![]),("权限","permission",vec![]),("智能体团队","agentTeams",vec![("开启".to_string(),json!(true)),("关闭".to_string(),json!(false))])];
        for provider in self.catalog["models"].as_array().into_iter().flatten(){
            for m in provider["models"].as_array().into_iter().flatten(){
                groups[0].2.push((format!("{} · {}",field(provider,"name"),field(m,"name")),json!({"provider":provider["id"],"model":m["id"]})));
                if m["id"]==self.options["model"] && provider["id"]==self.options["provider"]{
                    for e in m["reasoning"]["efforts"].as_array().into_iter().flatten(){groups[1].2.push((field(e,"name").into(),e["id"].clone()));}
                }
            }
        }
        for p in self.catalog["permissions"].as_array().into_iter().flatten(){groups[2].2.push((field(p,"name").into(),p["value"].clone()));}
        if groups[0].2.is_empty(){body=body.child(label("未取得模型列表，请检查 DSH 桥接连接。",12.,t.amber));}
        for (title,key,mut opts) in groups{
            body=body.child(label(title,12.,t.muted));
            let mut choices=row().gap_1().flex_wrap().flex_shrink_0();
            opts.insert(0,("跟随会话".into(),Value::Null));
            for (i,(name,value)) in opts.into_iter().enumerate(){
                let active=if key=="model"{self.options["model"]==value["model"]&&self.options["provider"]==value["provider"]}else{self.options[key]==value};
                let choice=button_base(format!("{key}-{i}"),t).child(name)
                    .when(active,|b|b.bg(rgb(t.active)).text_color(rgb(t.accent)))
                    .when(!active,|b|b.hover(move|s|s.bg(rgb(t.hover)).text_color(rgb(t.ink))));
                choices=choices.child(choice.on_click(cx.listener(move|this,_,_,cx|{
                    if this.options.is_null(){this.options=json!({});}
                    if key=="model"{
                        this.options["model"]=value["model"].clone();this.options["provider"]=value["provider"].clone();this.options["reasoningEffort"]=Value::Null;
                    }else{this.options[key]=value.clone();}
                    this.options.as_object_mut().unwrap().retain(|_,v|!v.is_null());cx.notify();
                })));
            }
            body=body.child(choices);
        }
        body.scrollbar(t)
    }
    pub fn today(&self, main_width: f32, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let pending: Vec<_> = self.approvals.values().filter(|a| a.status == "pending").collect();
        let pending_ids: std::collections::HashSet<&str> =
            pending.iter().map(|a| a.task.as_str()).collect();
        let tasks: Vec<_> = self.tasks.iter().filter(|task| !task.archived && !self.dsh_archived(task)).collect();
        let latency = self.health["services"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|service| service["id"] == "daemon")
            .and_then(|service| service["latencyMs"].as_u64())
            .map(|value| format!("{value} ms"))
            .unwrap_or_else(|| "—".into());

        let columns = if main_width < 544. { 2 } else { 4 };
        let tiles = [
            ("待审批拦截", pending.len().to_string(), if pending.is_empty() { t.ink } else { t.amber }, false),
            ("今日活跃任务", tasks.len().to_string(), t.ink, false),
            ("已完成交付", tasks.iter().filter(|task| task.status == "completed").count().to_string(), t.green, false),
            ("本机回环延迟", latency, t.ink, true),
        ];
        let mut grid = col().w_full().gap(px(12.));
        for group in tiles.chunks(columns) {
            let mut line = row().w_full().gap(px(12.)).items_stretch();
            for (title, value, color, mono) in group {
                line = line.child(
                    col().flex_1().min_w_0().px(px(14.)).py(px(12.)).rounded(px(12.))
                        .border_1().border_color(rgb(t.line)).bg(rgb(t.glass_strong()))
                        .child(
                            label(value.clone(), 22., *color)
                                .font_weight(FontWeight::MEDIUM)
                                .when(*mono, |text| text.font_family("Consolas")),
                        )
                        .child(label(*title, 12., t.muted)),
                );
            }
            grid = grid.child(line);
        }

        let diagnosis = self.command(
            "diagnosis",
            "terminal",
            "查看守护进程与日志",
            Command::Settings("tools"),
            cx,
        )
        .h(px(36.))
        .px(px(14.))
        .rounded_full()
        .border_1()
        .border_color(rgb(t.line))
        .bg(rgb(t.glass_strong()));
        let mut body = col().w_full().max_w(px(832.)).gap(px(24.)).pb(px(54.))
            .child(
                row().w_full().flex_wrap().items_end().justify_between().gap(px(12.))
                    .child(
                        col().gap(px(4.))
                            .child(label("今日总览", 22., t.ink).font_weight(FontWeight::MEDIUM))
                            .child(label(
                                "所有 Worker 进展、待你确认的高风险拦截与例行巡检，一页看清。",
                                13.5,
                                t.muted,
                            )),
                    )
                    .child(diagnosis),
            )
            .child(grid);

        let mut approval_section = col().gap(px(10.))
            .child(
                row().w_full().justify_between().flex_wrap().items_center().gap(px(8.))
                    .child(section_heading("shield-alert", "等待你审批", t.amber, t))
                    .child(label(
                        if pending.is_empty() {
                            "暂无待审批项".to_string()
                        } else {
                            format!("{} 项高风险操作等待决策", pending.len())
                        },
                        12.,
                        t.dim,
                    ).font_family("Consolas")),
            );
        if pending.is_empty() {
            approval_section = approval_section.child(
                row().w_full().gap(px(10.)).items_center().px(px(16.)).py(px(16.))
                    .rounded(px(12.)).border_1().border_color(rgb(t.line)).bg(rgb(t.card))
                    .child(icon("circle-check", 16., t.green))
                    .child(label(
                        "当前没有挂起的高风险操作，所有常规任务均在安全沙箱内平稳运行。",
                        13.,
                        t.muted,
                    )),
            );
        }
        for item in &pending {
            approval_section = approval_section.child(approval(
                item,
                t,
                cx.entity(),
                format!("today-{}", item.id),
                self.approval_notes.get(&item.id).map(String::as_str).unwrap_or_default(),
                self.editing_note.as_deref() == Some(item.id.as_str()),
                self.edit.clone(),
                self.busy,
            ));
        }
        body = body.child(approval_section);

        let mut task_section = col().gap(px(10.))
            .child(
                row().w_full().justify_between().flex_wrap().items_center().gap(px(8.))
                    .child(section_heading("sparkles", "今日任务卡片", t.accent, t))
                    .child(label("点击任意卡片直达会话", 12., t.dim)),
            );
        if tasks.is_empty() {
            task_section = task_section.child(
                row().w_full().px(px(16.)).py(px(16.)).rounded(px(12.)).border_1()
                    .border_color(rgb(t.line)).bg(rgb(t.card))
                    .child(label("今天还没有活跃任务。", 13., t.muted)),
            );
        }
        for task in tasks {
            task_section = task_section.child(task_card(
                task,
                self.task_owner(task),
                t,
                cx.entity(),
                format!("today-{}", task.id),
                pending_ids.contains(task.id.as_str()),
            ));
        }
        body = body.child(task_section);

        let mut timeline = col().w_full().gap(px(10.))
            .child(section_heading("clock", "动态时间线", t.muted, t));
        let mut feed = col().w_full().rounded(px(12.)).border_1().border_color(rgb(t.line)).bg(rgb(t.card)).overflow_hidden();
        if self.activities.is_empty() {
            feed = feed.child(div().px(px(16.)).py(px(16.)).child(label("暂无动态", 13., t.dim)));
        } else {
            let count = self.activities.len();
            for (index, activity) in self.activities.iter().enumerate() {
                let target = if field(activity, "sessionId").is_empty() {
                    "chaobot".to_string()
                } else {
                    field(activity, "sessionId").to_string()
                };
                let line = row().w_full().gap(px(12.)).items_start().px(px(16.)).py(px(14.))
                    .when(index + 1 < count, |row| row.border_b_1().border_color(rgb(t.line)))
                    .child(avatar(false, 28., t))
                    .child(
                        col().min_w_0().flex_1().gap(px(2.))
                            .child(label(field(activity, "title").to_string(), 13.5, t.ink).font_weight(FontWeight::MEDIUM))
                            .child(label(field(activity, "detail").to_string(), 12., t.muted)),
                    )
                    .child(
                        row().flex_shrink_0().gap(px(10.)).items_center()
                            .when(!field(activity, "sessionId").is_empty(), |row| {
                                row.child(
                                    button(("activity-open", index), t)
                                        .h(px(28.))
                                        .px(px(6.))
                                        .text_color(rgb(t.accent))
                                        .child("查看")
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.execute(Command::Session(target.clone(), String::new()), false, window, cx)
                                        })),
                                )
                            })
                            .child(label(clock(field(activity, "timestamp")), 11.5, t.dim).font_family("Consolas")),
                    );
                feed = feed.child(line);
            }
        }
        timeline = timeline.child(feed);
        body = body.child(timeline);
        div()
            .id("today")
            .w_full()
            .flex_1()
            .min_h_0()
            .px(px((main_width * 0.025).clamp(12., 24.)))
            .pt(px(12.))
            .child(animated("today-page", body.mx_auto()))
            .scrollbar(t)
    }

    pub fn task_header(&self,cx:&mut Context<Self>)->Div{
        let t=self.theme;
        let active=self.active();
        let dsh_session=self.session.strip_prefix("dsh:").and_then(|id|self.sessions.iter().find(|session|session["id"].as_str()==Some(id)));
        let owner=active.and_then(|a|self.task_owner(a));
        let name=active.map(|a|a.title.as_str()).or_else(||dsh_session.map(|s|field(s,"title"))).unwrap_or_else(||{
            match self.session.strip_prefix("dsh:") {
                Some(id) if crate::workspaces::archived(&self.bridge,id)=>"已归档会话",
                Some(_)=>"DSH 会话",
                None=>"新会话",
            }
        });
        let mut title_line=row().min_w_0().gap(px(8.)).flex_wrap().items_center().overflow_hidden()
            .child(label(name.to_string(),14.5,t.ink).font_weight(FontWeight::MEDIUM).min_w_0().truncate());
        if let Some(task)=active{
            let tracking=task.dsh_receipt.as_ref().is_some_and(|v|v["reconciling"]==true);
            let (status,tone)=if task.needs_review{("待核对","amber")}else if tracking&&task.status=="running"{("自动核对中","accent")}else{
                (task.label(),match task.status.as_str(){"queued"=>"accent","running"|"completed"=>"green","failed"=>"red","paused"|"cancelled"=>"muted",_=>"amber"})
            };
            let (fg,bg)=tone_colors(t,tone);
            let status_chip=chip(status,fg,bg,11.).font_weight(FontWeight::MEDIUM).with_animation(
                format!("task-status-{}-{status}",task.id),Animation::new(std::time::Duration::from_millis(200)).with_easing(ease_out_quint()),
                |el,delta|el.opacity(0.52+0.48*delta).relative().top(px((1.-delta)*2.)));
            title_line=title_line
                .child(chip(owner.map(crate::workspaces::leaf).unwrap_or(&task.project_name).to_owned(),t.violet,t.hover,11.))
                .child(status_chip);
        }else if let Some(session)=dsh_session{
            let permission=field(session,"permissionPreset");
            if !permission.is_empty()&&!matches!(permission.to_ascii_lowercase().as_str(),"auto"|"default"){
                title_line=title_line.child(chip(format!("权限：{permission}"),t.amber,t.amber_bg(),11.).font_family("Consolas"));
            }
        }else if !self.workspace.is_empty(){
            title_line=title_line.child(chip(
                self.workspace.rsplit(['\\','/']).next().unwrap_or(&self.workspace).to_string(),
                t.violet,t.hover,11.
            ));
        }
        let mut path_line=row().min_w_0().gap(px(8.)).items_center().overflow_hidden();
        if let Some(task)=active{
            let path=task.worktree_path.as_deref().or(owner).unwrap_or(
                if task.working_dir.is_empty(){&task.repo_root}else{&task.working_dir}).to_owned();
            path_line=path_line.child(label(path,11.5,t.dim).font_family("Consolas").min_w_0().truncate().text_ellipsis_middle());
            if let Some(branch)=task.branch_name.as_ref().filter(|branch|!branch.is_empty()){
                path_line=path_line.child(row().flex_shrink_0().gap(px(4.)).items_center()
                    .child(icon("git-branch",12.,t.dim))
                    .child(label(branch.clone(),11.5,t.dim).font_family("Consolas")));
            }
        }else if !self.workspace.is_empty(){
            path_line=path_line.child(label(self.workspace.clone(),11.5,t.dim).font_family("Consolas").min_w_0().truncate().text_ellipsis_middle());
        }
        let identity=row().flex_1().min_w_0().overflow_hidden().gap(px(8.)).items_center()
            .child(button("task-back",t).size(px(32.)).p_0().rounded(px(8.)).border_1().border_color(rgb(t.line)).bg(rgb(t.card))
                .child(icon("arrow-left",16.,t.muted))
                .on_click(cx.listener(|this,_,window,cx|this.execute(Command::Session("chaobot".into(),"".into()),false,window,cx))))
            .child(avatar(true,28.,t))
            .child(col().min_w_0().flex_1().overflow_hidden().gap(px(3.)).child(title_line).when(active.is_some()||!self.workspace.is_empty(),|col|col.child(path_line)));

        let native=active.and_then(|task|task.native_session_id.as_deref()).or_else(||self.session.strip_prefix("dsh:"));
        let mut tabs=row().h(px(34.)).p(px(2.)).gap(px(1.)).flex_shrink_0().rounded_full().border_1().border_color(rgb(t.line)).bg(rgb(t.card));
        for (index,tab) in ["对话","变更","终端","会话记录"].into_iter().enumerate(){
            if tab=="会话记录"&&native.is_none()||active.is_none()&&tab!="会话记录"{continue;}
            let id=if tab=="会话记录"{native.unwrap_or_default().to_string()}else{self.session.clone()};
            let selected=self.tab==tab;
            tabs=tabs.child(button_base(("worker-subview",index),t).h(px(26.)).px(px(8.)).rounded_full().gap(px(4.))
                .when(selected,|button|button.bg(rgb(t.active)).text_color(rgb(t.accent)).font_weight(FontWeight::MEDIUM))
                .when(!selected,|button|button.hover(move|style|style.bg(rgb(t.hover)).text_color(rgb(t.ink))))
                .child(icon(match tab{"对话"=>"message-circle","变更"=>"file-diff","终端"=>"terminal",_=>"clipboard-check"},13.,if selected{t.accent}else{t.muted}))
                .child(tab)
                .on_click(cx.listener(move|this,_,_,cx|this.load_detail(tab,&id,cx))));
        }
        let mut area=col().w_full().gap(px(10.)).pt(px(8.)).pb(px(8.)).flex_shrink_0()
            .child(row().w_full().gap(px(12.)).items_center().justify_between().child(identity).when(active.is_some()||native.is_some(),|row|row.child(tabs)))
            .child(div().w_full().h(px(1.)).bg(rgb(t.line)));

        if let Some(task)=active{
            let ap=self.approvals.values().find(|a|a.task==task.id&&a.status=="pending");
            let local=task.attempt_id.as_deref().is_some_and(|s|s.starts_with("apr-"));
            let tracking=task.dsh_receipt.as_ref().is_some_and(|v|v["reconciling"]==true);
            let mut commands:Vec<(&str,&str,&str)>=Vec::new();
            if task.needs_review{commands.push(("acknowledge","check","已核对"))}
            if !local && !task.archived && !self.dsh_archived(task) && !task.needs_review && ap.is_none(){
                match task.status.as_str(){
                    "paused"=>commands.push(("resume","play","重新执行")),
                    "cancelled"|"failed"=>commands.push(("retry","rotate-ccw","重试")),
                    "queued"|"running"|"waiting_input"|"waiting_approval"=>commands.push(("cancel","x",if tracking{"停止核对"}else{"取消任务"})),
                    _=>{}
                }
            }
            if task.archived{commands.push(("unarchive","archive","移回活跃"))}
            else if !task.needs_review&&ap.is_none()&&!matches!(task.status.as_str(),"running"|"queued"){commands.push(("archive","archive","归档"))}
            if task.worktree_path.is_some()&&!self.blocked(){commands.push(("cleanup_worktree","trash-2","清理工作树"))}
            if !commands.is_empty(){
                let mut controls=row().w_full().gap(px(6.)).flex_wrap();
                for (action,glyph,title) in commands{
                    let command=Command::Task(task.id.clone(),action,task.attempt_id.clone());
                    controls=controls.child(button(format!("task-action-{action}"),t).h(px(30.)).px(px(10.)).rounded(px(8.)).border_1().border_color(rgb(t.line)).bg(rgb(t.card))
                        .when(action=="cancel",|b|b.text_color(rgb(t.red)))
                        .child(icon(glyph,13.,if action=="cancel"{t.red}else{t.muted})).child(title)
                        .on_click(cx.listener(move|this,_,window,cx|this.execute(command.clone(),false,window,cx))));
                }
                area=area.child(controls);
            }
        }
        area
    }

    pub fn task_cues(&self,cx:&mut Context<Self>)->AnyElement{
        let t=self.theme;
        let Some(task)=self.active() else{return div().into_any_element()};
        let local_approval=self.approvals.values().find(|a|a.task==task.id&&a.status=="pending");
        let tracking=task.dsh_receipt.as_ref().is_some_and(|receipt|receipt["reconciling"]==true);
        let mut cues=col().id("task-cues").w_full().flex_shrink_0().gap(px(10.)).pb(px(10.));
        if tracking&&task.status=="running"{
            cues=cues.child(col().w_full().gap(px(4.)).p(px(12.)).rounded(px(12.)).bg(rgb(t.card)).border_1().border_color(rgb(t.line))
                .child(label("正在核对原任务的执行结果",13.,t.body()))
                .child(label("自动核对期间不会重发指令。停止核对只会停止本机跟踪。",11.5,t.dim)));
        }
        if task.needs_review{
            let id=task.id.clone();
            let attempt=task.attempt_id.clone();
            let recheck_id=task.id.clone();
            let recheck_attempt=task.attempt_id.clone();
            let can_recheck=task.dsh_receipt.as_ref().is_some_and(|receipt|{
                receipt["proof"].is_null()
                    && receipt["requestId"].as_str().is_some_and(|request|!request.is_empty())
                    && receipt["sessionId"].as_str()==task.native_session_id.as_deref()
            });
            let path=if task.working_dir.is_empty(){task.repo_root.as_str()}else{task.working_dir.as_str()};
            cues=cues.child(col().w_full().gap(px(8.)).p(px(14.)).rounded(px(14.)).border_1().border_color(rgb(t.amber_border())).bg(rgb(t.amber_bg()))
                .child(label("执行结果待核对",13.5,t.amber).font_weight(FontWeight::BOLD))
                .child(label(format!("请先核对原会话 {} 和工作区 {path} 的实际变更。确认后可手动指定后续步骤，不会自动重试。",
                    task.native_session_id.as_deref().unwrap_or("pending")),13.,t.body()).line_height(px(21.)))
                .child(row().gap(px(8.)).flex_wrap().child(button("acknowledge",t).h(px(32.)).px(px(12.)).rounded(px(8.)).border_1().border_color(rgb(t.amber_border())).bg(rgb(t.card)).text_color(rgb(t.amber))
                    .child("已核对，解除暂停").on_click(cx.listener(move|this,_,window,cx|this.execute(Command::Task(id.clone(),"acknowledge",attempt.clone()),false,window,cx))))
                    .when(can_recheck,|actions|actions.child(button("recheck",t).h(px(32.)).px(px(12.)).rounded(px(8.)).border_1().border_color(rgb(t.mist())).bg(rgb(t.card)).text_color(rgb(t.mist()))
                        .child(icon("refresh-cw",12.,t.mist())).child("重新核对结果")
                        .on_click(cx.listener(move|this,_,window,cx|this.execute(Command::Task(recheck_id.clone(),"recheck",recheck_attempt.clone()),false,window,cx)))))));
        }
        if task.status=="waiting_approval"&&local_approval.is_none(){
            cues=cues.child(col().w_full().gap(px(8.)).p(px(14.)).rounded(px(14.)).border_1().border_color(rgb(t.amber_border())).bg(rgb(t.amber_bg()))
                .child(row().w_full().flex_wrap().justify_between().gap(px(8.))
                    .child(row().gap(px(8.)).child(icon("shield-alert",16.,t.amber)).child(label("等待 DSH 桌面端处理审批",13.,t.amber).font_weight(FontWeight::MEDIUM)))
                    .child(button("refresh-approval",t).h(px(28.)).px(px(10.)).rounded_full().border_1().border_color(rgb(t.amber_border()))
                        .bg(rgb(t.input())).text_color(rgb(t.amber)).child(icon("refresh-cw",12.,t.amber)).child("刷新状态")
                        .on_click(cx.listener(|this,_,window,cx|this.execute(Command::Refresh,false,window,cx)))))
                .child(label("请在 DSH 核对请求。企微和这里的回复不会放行操作。",12.5,t.body()).line_height(px(20.))));
        }
        if task.status=="waiting_input"{
            cues=cues.child(col().w_full().gap(px(8.)).p(px(14.)).rounded(px(14.)).border_1().border_color(rgb(t.amber_border())).bg(rgb(t.amber_bg()))
                .child(row().w_full().flex_wrap().justify_between().gap(px(8.))
                    .child(row().gap(px(8.)).child(icon("message-circle",16.,t.amber)).child(label("等你回答",13.,t.amber).font_weight(FontWeight::MEDIUM)))
                    .child(button("refresh-question",t).h(px(28.)).px(px(10.)).rounded_full().border_1().border_color(rgb(t.amber_border()))
                        .bg(rgb(t.input())).text_color(rgb(t.amber)).child(icon("refresh-cw",12.,t.amber)).child("刷新状态")
                        .on_click(cx.listener(|this,_,window,cx|this.execute(Command::Refresh,false,window,cx)))))
                .child(label(if tracking{"原连接已结束，请在 DSH 桌面端回答。ChaoBot 将继续核对原任务。"}else{"普通问题可在企微原聊天或 DSH 桌面端回答，回答后原任务将继续执行。"},12.5,t.body()).line_height(px(20.))));
        }
        if let Some(approval_item)=local_approval.filter(|approval|!self.messages.has_approval(&approval.id)){
            cues=cues.child(div().id("task-approval").max_h(px(300.)).child(approval(
                approval_item,t,cx.entity(),"task-inline".into(),
                self.approval_notes.get(&approval_item.id).map(String::as_str).unwrap_or_default(),
                self.editing_note.as_deref()==Some(approval_item.id.as_str()),self.edit.clone(),self.busy,
            )).scrollbar(t));
        }
        let has_diff=task.diff_patch.as_ref().is_some_and(|text|!text.is_empty())||task.diff_deferred||task.diff_summary.as_ref().is_some_and(|text|!text.is_empty());
        let has_delivery=task.status=="completed"&&(has_diff||!task.output_files.is_empty());
        if has_delivery{
            let diff_id=task.id.clone();
            let preview=task.diff_summary.clone().filter(|s|!s.is_empty()).unwrap_or_else(||
                if task.output_files.is_empty(){"工作区有变更".into()}else{format!("已生成 {} 个文件",task.output_files.len())});
            let mut buttons=row().flex_wrap().gap(px(6.));
            if has_diff{
                buttons=buttons.child(button("delivery-diff",t).h(px(28.)).px(px(10.)).rounded_full().border_1().border_color(rgb(t.line)).bg(rgb(t.card)).text_color(rgb(t.muted))
                    .child(icon("file-diff",13.,t.muted)).child("查看变更")
                    .on_click(cx.listener(move|this,_,_,cx|this.load_detail("变更",&diff_id,cx))));
            }
            if task.terminal_tail.as_ref().is_some_and(|rows|!rows.is_empty()){
                let terminal_id=task.id.clone();
                buttons=buttons.child(button("delivery-terminal",t).h(px(28.)).px(px(10.)).rounded_full().border_1().border_color(rgb(t.line)).bg(rgb(t.card)).text_color(rgb(t.muted))
                    .child(icon("terminal",13.,t.muted)).child("查看终端")
                    .on_click(cx.listener(move|this,_,_,cx|this.load_detail("终端",&terminal_id,cx))));
            }
            let mut card=col().w_full().gap(px(8.)).px(px(16.)).py(px(13.)).rounded(px(14.)).border_1().border_color(rgb(t.line)).bg(rgb(t.card))
                .child(row().w_full().flex_wrap().justify_between().gap(px(8.))
                    .child(col().min_w_0().flex_1().gap(px(2.)).child(label("交付摘要",11.5,t.green).font_weight(FontWeight::MEDIUM)).child(label(preview,13.,t.ink)))
                    .child(buttons));
            if !task.output_files.is_empty(){
                let mut files=row().w_full().flex_wrap().gap(px(6.));
                for file in &task.output_files{
                    files=files.child(row().gap(px(5.)).px(px(8.)).py(px(3.)).rounded(px(6.)).border_1().border_color(rgb(t.line)).bg(rgb(t.code))
                        .child(icon("file-text",12.,t.accent)).child(label(file.clone(),11.,t.ink).font_family("Consolas")));
                }
                card=card.child(div().w_full().h(px(1.)).bg(rgb(t.line))).child(files);
            }
            cues=cues.child(card);
        }
        if let Some(error)=task.error_message.as_ref().filter(|error|!error.is_empty()){
            if !task.needs_review{
                cues=cues.child(row().w_full().gap(px(10.)).items_start().p(px(13.)).rounded(px(12.)).border_1().border_color(rgb(t.red_border())).bg(rgb(t.red_bg()))
                    .child(icon("triangle-alert",16.,t.red)).child(label(error.clone(),12.5,t.red).line_height(px(20.)).min_w_0().flex_1()));
            }
        }
        if self.messages.is_empty()&&!has_delivery&&!task.title.is_empty(){
            let empty_preview=if !task.last_output_preview.is_empty(){
                task.last_output_preview.as_str()
            }else if !task.last_prompt.is_empty(){
                task.last_prompt.as_str()
            }else{
                "暂无对话消息，在下方继续提问即可。"
            };
            cues=cues.child(col().w_full().gap(px(4.)).p(px(16.)).rounded(px(14.)).border_1().border_color(rgb(t.line)).bg(rgb(t.card)).items_center()
                .child(label(task.title.clone(),14.,t.ink).font_weight(FontWeight::MEDIUM))
                .child(label(crate::history::visible_reply(empty_preview),12.5,t.muted)));
        }
        cues.into_any_element()
    }

    fn detail_heading(&self,icon_name:&'static str,title:&str,subtitle:&str,right:impl IntoElement)->Div{
        let t=self.theme;
        row().w_full().flex_wrap().justify_between().gap(px(12.)).pb(px(12.)).border_b_1().border_color(rgb(t.line))
            .child(row().min_w_0().flex_1().gap(px(10.)).items_start()
                .child(icon(icon_name,19.,t.accent))
                .child(col().min_w_0().flex_1().gap(px(2.)).child(label(title.to_owned(),15.,t.ink).font_weight(FontWeight::MEDIUM))
                    .child(label(subtitle.to_owned(),11.5,t.muted).font_family("Consolas"))))
            .child(right)
    }

    pub fn detail_view(&self,height:f32,cx:&mut Context<Self>)->AnyElement{
        let t=self.theme;
        let active=self.active();
        let native=active.and_then(|task|task.native_session_id.as_deref()).or_else(||self.session.strip_prefix("dsh:")).unwrap_or_default().to_string();
        let mut panel=col().w_full().min_w_0().gap(px(12.)).p(px(18.)).rounded(px(14.)).border_1().border_color(rgb(t.line)).bg(rgb(t.card));
        match self.tab{
            "变更"=>{
                let summary=active.and_then(|task|task.diff_summary.as_deref()).filter(|text|!text.is_empty()).unwrap_or("当前暂无代码文件变更").to_string();
                let status=if self.detail_loading{"正在读取…"}else if !self.detail_error.is_empty(){"加载失败"}else if self.detail.is_empty(){"无变更"}else{"已读取"};
                let copy=self.detail.clone();
                let mut right=row().gap(px(8.));
                if !self.detail.is_empty(){
                    right=right.child(CopyButton{id:"copy-diff",text:copy,label:"复制",icon_only:false,pill:true,t});
                }
                right=right.child(chip(status,t.muted,t.hover,11.).font_family("Consolas"));
                panel=panel.child(self.detail_heading("file-diff","工作区代码变更摘要",&summary,right));
                if self.detail_loading{
                    panel=panel.child(row().w_full().justify_center().gap(px(8.)).py(px(36.))
                        .child(icon("loader-circle",16.,t.accent)).child(label("正在读取变更…",13.,t.muted)));
                }else if !self.detail_error.is_empty(){
                    let id=self.session.clone();
                    panel=panel.child(col().w_full().items_center().gap(px(10.)).py(px(28.))
                        .child(label(self.detail_error.clone(),13.,t.amber))
                        .child(button("retry-diff",t).border_1().border_color(rgb(t.line)).bg(rgb(t.input())).child(icon("refresh-cw",13.,t.muted)).child("重新加载")
                            .on_click(cx.listener(move|this,_,_,cx|this.load_detail("变更",&id,cx)))));
                }else if self.detail.is_empty(){
                    panel=panel.child(col().w_full().items_center().py(px(42.))
                        .child(label("该任务为只读分析或尚未生成 diff 补丁。",13.,t.dim)));
                }else{
                    let mut code=col().id("diff-code").w_full().max_h(px((height*0.62).clamp(260.,560.)))
                        .p(px(7.)).rounded(px(10.)).border_1().border_color(rgb(t.line)).bg(rgb(t.code));
                    for line in self.detail.lines().take(2000){
                        let added=line.starts_with('+')&&!line.starts_with("+++");
                        let removed=line.starts_with('-')&&!line.starts_with("---");
                        let hunk=line.starts_with("@@");
                        let (color,bg)=if added{(t.green,t.green_bg())}else if removed{(t.red,t.red_bg())}else if hunk{(t.accent,t.accent_bg())}else{(t.muted,t.code)};
                        code=code.child(row().w_full().px(px(8.)).py(px(2.)).rounded(px(4.)).bg(rgb(bg))
                            .child(label(if line.is_empty(){" ".to_string()}else{line.to_string()},12.5,color).font_family("Consolas").line_height(px(19.))));
                    }
                    panel=panel.child(code.scrollbar(t));
                    if self.detail.lines().nth(2000).is_some(){
                        panel=panel.child(label("预览前 2000 行；复制可取得完整 diff。",11.5,t.amber));
                    }
                }
            }
            "终端"=>{
                let state=if active.is_some_and(|task|task.status=="running"){t.green}else{t.muted};
                panel=panel.child(self.detail_heading("terminal","只读输出日志",&format!("native_session: {native}"),
                    row().gap(px(8.)).child(dot(state)).child(label("只读输出日志",11.5,t.dim).font_family("Consolas"))));
                let rows=active.and_then(|task|task.terminal_tail.clone()).filter(|rows|!rows.is_empty()).unwrap_or_else(||vec!["等待本机输出…".into()]);
                let copy=rows.join("\n");
                let mut code=col().id("terminal-tail").w_full().gap(px(1.)).max_h(px((height*0.62).clamp(260.,560.)))
                    .p(px(14.)).rounded(px(10.)).border_1().border_color(rgb(t.line)).bg(rgb(t.code));
                for line in rows{
                    code=code.child(label(line.replace('\t',"    "),12.5,t.body()).font_family("Consolas").line_height(px(20.)));
                }
                panel=panel.child(code.scrollbar(t)).child(row().justify_end().child(CopyButton{id:"copy-terminal",text:copy,label:"复制日志",icon_only:false,pill:false,t}));
            }
            _=>{
                let running=self.sessions.iter().any(|session|session["id"].as_str()==Some(native.as_str())&&session["active"]==true);
                let copy=self.detail.clone();
                let refresh_id=native.clone();
                let mut controls=row().gap(px(6.));
                if !self.detail.is_empty(){
                    controls=controls.child(CopyButton{id:"copy-transcript",text:copy,label:"",icon_only:true,pill:false,t});
                }
                controls=controls.child(button("refresh-transcript",t).size(px(32.)).p_0().rounded(px(8.)).border_1().border_color(rgb(t.line)).bg(rgb(t.input()))
                    .child(icon("refresh-cw",14.,t.muted)).on_click(cx.listener(move|this,_,_,cx|this.load_detail("会话记录",&refresh_id,cx))));
                panel=panel.child(row().w_full().flex_wrap().justify_between().gap(px(8.))
                    .when(running,|container|container.child(crate::view::row().gap(px(8.)).child(dot(t.green)).child(label("DSH 正在运行此会话",12.,t.muted))))
                    .when(!running,|container|container.child(label("DSH 会话记录",13.,t.muted).font_weight(FontWeight::MEDIUM)))
                    .child(controls));
                if self.detail_loading{
                    panel=panel.child(row().w_full().justify_center().gap(px(8.)).py(px(42.))
                        .child(icon("loader-circle",16.,t.accent)).child(label("正在读取 DSH 会话记录…",13.,t.muted)));
                }else if !self.detail_error.is_empty(){
                    let id=native.clone();
                    panel=panel.child(col().w_full().items_center().gap(px(10.)).py(px(32.))
                        .child(label(self.detail_error.clone(),13.,t.amber))
                        .child(button("retry-transcript",t).border_1().border_color(rgb(t.line)).bg(rgb(t.input())).child(icon("refresh-cw",13.,t.muted)).child("重试")
                            .on_click(cx.listener(move|this,_,_,cx|this.load_detail("会话记录",&id,cx)))));
                }else if !self.detail_messages.is_empty(){
                    let total=self.detail_messages.len();
                    let floor=total.saturating_sub(500);
                    if floor>0{panel=panel.child(label(format!("仅显示最近 500 条，共 {total} 条；复制可获取完整记录。"),11.5,t.amber));}
                    let mut messages=col().w_full().gap(px(18.)).pt(px(2.));
                    let frame=self.selection.begin_frame();
                    let selection=self.selection.clone();
                    for (index,(role,content,blocks)) in self.detail_messages.iter().enumerate().skip(floor){
                        let user=role=="user";
                        let role_label=if user{"你"}else if role=="assistant"{"DSH 桌面端"}else{"系统"};
                        if user{
                            messages=messages.child(col().w_full().items_end().gap(px(5.))
                                .child(label(role_label,11.5,t.dim))
                                .child(div().max_w(relative(0.85)).px(px(13.)).py(px(9.)).rounded(px(12.)).border_1().border_color(rgb(t.bubble_border())).bg(rgb(t.bubble))
                                    .line_height(px(22.)).child(content.clone())));
                        }else{
                            let mut body=col().w_full().min_w_0().gap(px(6.));
                            for (part,block) in blocks.iter().enumerate(){
                                body=body.child(crate::prose::message_block(block,t,index*32+part,&format!("detail-{index}"),part,&selection,&self.focus,frame));
                            }
                            messages=messages.child(col().w_full().gap(px(5.)).child(label(role_label,11.5,t.dim)).child(body));
                        }
                    }
                    panel=panel.child(messages);
                }else if !self.detail.trim().is_empty(){
                    let blocks=crate::history::layout(&self.detail);
                    let mut body=col().w_full().gap(px(8.));
                    let frame=self.selection.begin_frame();
                    for (part,block) in blocks.iter().enumerate(){body=body.child(crate::prose::message_block(block,t,part,"detail-current",part,&self.selection,&self.focus,frame));}
                    panel=panel.child(body);
                }else{
                    panel=panel.child(col().w_full().items_center().py(px(42.)).child(label("这段 DSH 历史中暂无可显示的文字消息。",13.,t.dim)));
                }
            }
        }
        div().id("detail").flex_1().min_h_0().w_full().pb(px(16.)).child(panel).scrollbar(t)
    }
}
