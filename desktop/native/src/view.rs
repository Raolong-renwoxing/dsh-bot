use crate::scrollbar::Scrollable;
use crate::selection::{SelectableText, SurfaceKey};
use crate::{Chat, Page, Command, Overlay, SendState, api::field, bench};
use gpui::{*,prelude::*};
use serde_json::Value;
use std::{borrow::Cow,path::PathBuf,time::Duration};

pub struct Assets;
impl AssetSource for Assets {
    fn load(&self,path:&str)->gpui::Result<Option<Cow<'static,[u8]>>>{
        Ok(include!(concat!(env!("OUT_DIR"),"/assets.rs")))
    }
    fn list(&self,_:&str)->gpui::Result<Vec<SharedString>>{Ok(vec![])}
}

#[derive(Clone,Copy)]
pub struct Theme {
    dark:bool,
    pub ink:u32,pub muted:u32,pub dim:u32,pub accent:u32,pub line:u32,pub card:u32,pub code:u32,pub glass:u32,pub bg:u32,pub hover:u32,pub amber:u32,pub red:u32,pub green:u32,pub bubble:u32,
    pub side:u32,pub active:u32,pub paper:u32,pub fg:u32,pub violet:u32,
}
impl Theme {
    pub fn new(dark:bool)->Self{
        if dark {
            Self {
                dark, ink:0xf4f1fc, muted:0xc3bed4, dim:0xaaa5c0, accent:0xd6b9ff,
                line:0x374157, card:0x252f43, code:0x121928, glass:0x232c40,
                bg:0x151d2c, hover:0x313d54, active:0x303f60, side:0x1a2236,
                amber:0xffca82, red:0xff9da9, green:0x74dfbe, bubble:0x372c50,
                paper:0x1c2537, fg:0x211730, violet:0xf1b2df,
            }
        } else {
            Self {
                dark, ink:0x211d30, muted:0x514c65, dim:0x645f78, accent:0x6539ab,
                line:0xdee5ef, card:0xeaf0f9, code:0xf0f3fa, glass:0xf8faff,
                bg:0xf4f7fb, hover:0xe1eafa, active:0xdfeaff, side:0xf7f9ff,
                amber:0x874908, red:0xb42e48, green:0x116d59, bubble:0xeee5ff,
                paper:0xffffff, fg:0xffffff, violet:0x974477,
            }
        }
    }
    pub fn body(self)->u32{if self.dark {0xe0e7f4}else{0x28374e}}
    pub fn mist(self)->u32{if self.dark {0x99baff}else{0x265ed9}}
    fn mist_bg(self)->u32{if self.dark {0x273c63}else{0xeaf2ff}}
    pub fn glass_strong(self)->u32{if self.dark {0x263247}else{0xffffff}}
    pub fn input(self)->u32{if self.dark {0x1c2537}else{0xffffff}}
    pub fn amber_bg(self)->u32{if self.dark {0x362b25}else{0xfff6e9}}
    pub fn amber_border(self)->u32{if self.dark {0x725031}else{0xf0d4ac}}
    pub fn green_bg(self)->u32{if self.dark {0x18322f}else{0xe4f6f0}}
    pub fn red_bg(self)->u32{if self.dark {0x3c232f}else{0xffedf1}}
    pub fn red_border(self)->u32{if self.dark {0x703849}else{0xf1bfcc}}
    pub fn accent_bg(self)->u32{if self.dark {0x362b4a}else{0xefe7fc}}
    pub fn bubble_border(self)->u32{if self.dark {0x544269}else{0xdfcff7}}
    pub fn scroll_thumb(self)->u32{if self.dark {0x766d8c}else{0xaca3c1}}
    pub fn amber_solid(self)->u32{if self.dark {0xffc37a}else{0xffbf69}}
    pub fn approval_ink(self)->u32{0x382109}
    pub fn action_hover(self)->u32{if self.dark {0xe4ccff}else{0x532791}}
    pub fn scrim(self)->Rgba{rgba(if self.dark {0x080614a8}else{0x22193559})}
    fn lift(self) -> BoxShadow {
        let color = if self.dark {0x07031152} else {0x49346e17};
        BoxShadow::new(px(0.), px(3.), rgba(color).into()).blur_radius(px(10.)).spread_radius(px(-3.))
    }
    pub fn modal_shadow(self) -> Vec<BoxShadow> {
        let (rim, far, near, y, blur, near_blur) = if self.dark() {
            (0xebdfff1a, 0x080512a8, 0x0805126b, 28., 72., 24.)
        } else {
            (0xffffffbf, 0x32224538, 0x3222451f, 24., 60., 20.)
        };
        vec![
            BoxShadow::new(px(0.), px(1.), rgba(rim).into()).inset(),
            BoxShadow::new(px(0.), px(y), rgba(far).into()).blur_radius(px(blur)).spread_radius(px(-12.)),
            BoxShadow::new(px(0.), px(8.), rgba(near).into()).blur_radius(px(near_blur)).spread_radius(px(-6.)),
        ]
    }
    fn path()->PathBuf{
        let mut args=crate::instance::window_args().into_iter();
        let dir=if args.next().as_deref()==Some(std::ffi::OsStr::new("--data-dir")){
            PathBuf::from(args.next().unwrap_or_default())
        }else{PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("chaobot/ChaoBot/data")};
        dir.join("native-theme.txt")
    }
    pub fn dark(self)->bool{self.dark}
    pub fn load(window:&Window)->Self{
        Self::new(match std::fs::read_to_string(Self::path()).as_deref(){
            Ok("warm-dark")=>true,Ok("warm-light")=>false,_=>matches!(window.appearance(),WindowAppearance::Dark|WindowAppearance::VibrantDark)
        })
    }
    pub fn save(self)->std::io::Result<()>{
        let path=Self::path();std::fs::create_dir_all(path.parent().unwrap())?;
        std::fs::write(path,if self.dark(){"warm-dark"}else{"warm-light"})
    }
}
pub fn clock(stamp:&str)->String{
    use time::{OffsetDateTime,UtcOffset,format_description::well_known::Rfc3339};
    let Ok(date)=OffsetDateTime::parse(stamp,&Rfc3339)else{return String::new()};
    let local=date.to_offset(UtcOffset::local_offset_at(date).unwrap_or(UtcOffset::UTC));
    format!("{:02}:{:02}",local.hour(),local.minute())
}
pub fn icon(name:&'static str,size:f32,color:u32)->Svg{
    svg().path(format!("{name}.svg")).size(px(size)).flex_shrink_0().text_color(rgb(color))
}
pub fn avatar(worker:bool,size:f32,t:Theme)->Div{
    let radius=if size>40.{size/2.}else if size<32.{8.}else{10.};
    let inset=size-2.;
    div().size(px(size)).flex_shrink_0().rounded(px(radius)).border_1().border_color(rgb(if worker{t.bubble_border()}else{t.glass_strong()})).bg(rgb(t.paper)).shadow(vec![t.lift()])
        .child(img(if worker{"penguin-detective.webp"}else{"whale-controller.webp"}).size(px(inset)).rounded(px((radius-1.).max(1.))).m(px(0.)))
}
pub fn row()->Div{div().flex().items_center()}
pub fn col()->Div{div().flex().flex_col()}
pub fn dot(c:u32)->Div{div().size(px(7.)).rounded_full().bg(rgb(c)).flex_shrink_0()}
fn alpha(c:u32,a:u8)->u32{((c&0x00ff_ffff)<<8)|(a as u32)}
pub fn pulse_dot(id:&'static str,c:u32)->AnyElement{
    let ring=div().absolute().left(px(-2.)).top(px(-2.)).size(px(11.)).rounded_full().border_1().border_color(rgb(c)).
        with_animation((ElementId::from(id),"pulse"),Animation::new(Duration::from_millis(1200)).with_max_fps(15.),
            move|el,delta|el.opacity(0.08+(1.-delta)*(1.-delta)*0.50));
    div().relative().size(px(7.)).flex_shrink_0().child(div().size(px(7.)).rounded_full().bg(rgb(c))).child(ring).into_any_element()
}
pub fn label(s:impl Into<SharedString>,size:f32,c:u32)->Div{
    div().text_size(px(size)).line_height(px(size*1.5)).text_color(rgb(c)).child(s.into())
}
pub fn button_base(id:impl Into<ElementId>,t:Theme)->Stateful<Div>{
    row().id(id).gap(px(6.)).px(px(10.)).h(px(32.)).flex_shrink_0().justify_center().cursor_pointer().rounded(px(8.)).text_color(rgb(t.muted)).text_size(px(12.))
        .active(|s|s.opacity(0.78))
}
pub fn button(id:impl Into<ElementId>,t:Theme)->Stateful<Div>{
    button_base(id,t).hover(move|s|s.bg(rgb(t.hover)).text_color(rgb(t.ink)))
}
pub fn animated(id:&'static str,el:Div)->AnyElement{
    el.with_animation(id,Animation::new(Duration::from_millis(160)).with_easing(ease_out_quint()).with_max_fps(45.),
        |el,delta|el.opacity(0.62+delta*0.38).relative().top(px((1.-delta)*4.))).into_any_element()
}
pub fn pill_glass(id:impl Into<ElementId>,t:Theme)->Stateful<Div>{
    button_base(id,t).rounded_full().bg(rgb(t.glass_strong())).border_1().border_color(rgb(t.line)).shadow(vec![t.lift()])
        .hover(move|s|s.bg(rgb(t.accent_bg())).border_color(rgb(t.bubble_border())).text_color(rgb(t.accent)))
}
pub fn chip(text:impl Into<SharedString>,color:u32,bg:u32,size:f32)->Div{
    row().gap(px(5.)).px(px(8.)).py(px(2.)).rounded_full().bg(rgb(bg)).text_color(rgb(color)).text_size(px(size)).line_height(px(size*1.35)).child(text.into())
}

fn block_gap(block:&crate::history::Block)->f32{
    use crate::history::Kind;
    match block.kind{
        Kind::Heading(_)=>12.,Kind::Bullet|Kind::Order(_)|Kind::Check(_)=>4.,Kind::Quote=>10.,Kind::Code=>10.,
        Kind::Table(_)=>if block.continuation{0.}else{10.},Kind::Divider=>8.,Kind::Body=>8.,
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
struct CopyReply{id:String,text:SharedString,t:Theme,view:Entity<Chat>}
impl RenderOnce for CopyReply{
    fn render(self,window:&mut Window,cx:&mut App)->impl IntoElement{
        let Self{id,text,t,view}=self;
        use std::hash::{Hash,Hasher};
        let mut hash=std::collections::hash_map::DefaultHasher::new();
        id.hash(&mut hash);
        let key=hash.finish();
        let state=window.use_keyed_state(("reply-copied",key),cx,|_,_|None::<std::time::Instant>);
        let copied=state.read(cx).is_some();
        let color=if copied{t.green}else{t.muted};
        div().id(("reply-copy",key)).flex().items_center().justify_center().size(px(28.)).flex_shrink_0().
            rounded(px(6.)).cursor_pointer().text_color(rgb(color)).
            hover(move|style|style.bg(rgb(t.hover)).text_color(rgb(t.ink))).
            child(icon(if copied{"check"}else{"copy"},14.,color)).
            on_click(move|_,_,cx|{
                if !crate::selection::copy_text(cx,&text.to_string()){
                    view.update(cx,|this,cx|{this.status="复制失败，请重试".into();cx.notify();});
                    return;
                }
                let now=std::time::Instant::now();
                state.update(cx,|stamp,cx|{
                    *stamp=Some(now);cx.notify();
                    cx.spawn(async move|weak,cx|{
                        cx.background_executor().timer(Duration::from_millis(1500)).await;
                        let _=weak.update(cx,|stamp,cx|{
                            if *stamp==Some(now){*stamp=None;cx.notify()}
                        });
                    }).detach();
                });
            })
    }
}
/// GPUI 0.3's Windows `zoom()` only ever calls SW_MAXIMIZE (no restore), so
/// the titlebar square button toggles via IsZoomed + ShowWindowAsync itself.
fn toggle_zoom(window: &gpui::Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::UI::WindowsAndMessaging::{IsZoomed, ShowWindowAsync, SW_MAXIMIZE, SW_RESTORE};
    if let Ok(handle) = HasWindowHandle::window_handle(window) {
        if let RawWindowHandle::Win32(win32) = handle.as_raw() {
            let hwnd = win32.hwnd.get() as windows_sys::Win32::Foundation::HWND;
            unsafe {
                let cmd = if IsZoomed(hwnd) != 0 { SW_RESTORE } else { SW_MAXIMIZE };
                let _ = ShowWindowAsync(hwnd, cmd);
            }
        }
    }
}

impl Chat{
    pub fn command(&self,id:impl Into<ElementId>,name:&'static str,text:impl Into<SharedString>,cmd:Command,cx:&mut Context<Self>)->Stateful<Div>{
        let t=self.theme;
        button(id,t).when(!name.is_empty(),|b|b.child(icon(name,14.,t.muted))).child(text.into()).on_click(cx.listener(move|this,_,w,cx|this.execute(cmd.clone(),false,w,cx)))
    }
    fn sidebar(&self,width:f32,cx:&mut Context<Self>)->Div{
        let t=self.theme;let count=self.approvals.values().filter(|a|a.status=="pending").count();
        let selected=(self.page==Page::Chat||self.page==Page::Settings&&self.prev==Page::Chat)&&self.session=="chaobot";
        let mut items=col().gap_1();
        let needs:Vec<_>=self.tasks.iter().filter(|task|!task.archived&&!self.dsh_archived(task)&&matches!(task.status.as_str(),"waiting_input"|"waiting_approval")).collect();
        if !needs.is_empty(){
            items=items.child(row().mt_2().mb_1().px_2().justify_between()
                .child(row().gap(px(6.)).child(icon("shield-alert",14.,t.amber)).child(label("需要你处理",11.5,t.amber).font_weight(FontWeight::MEDIUM)))
                .child(label(needs.len().to_string(),11.5,t.amber)));
            for task in needs{
                let owner=self.task_owner(task);
                let cmd=Command::Session(task.id.clone(),owner.unwrap_or(&task.repo_root).to_owned());
                let is_open=self.session==task.id&&self.page==Page::Chat;
                let glyph=if task.status=="waiting_input"{"message-circle"}else{"shield-alert"};
                let status=task.label().to_string();
                let stamp=if task.updated_at.is_empty(){String::new()}else{crate::settings::relative_time(&task.updated_at)};
                items=items.child(row().id(format!("attn-{}",task.id)).w_full().gap(px(10.)).px(px(10.)).py(px(8.)).rounded(px(10.)).cursor_pointer()
                    .when(is_open,|r|r.bg(rgb(t.active))).when(!is_open,|r|r.bg(rgb(t.amber_bg())).border_1().border_color(rgb(t.amber_border())))
                    .hover(move|s|s.bg(rgb(t.hover)))
                    .child(row().size(px(28.)).flex_shrink_0().justify_center().rounded_full().bg(rgb(t.paper)).child(icon(glyph,14.,t.amber)))
                    .child(col().min_w_0().flex_1().gap(px(2.))
                        .child(row().justify_between().gap_2().child(label(task.title.clone(),13.,t.ink).font_weight(FontWeight::MEDIUM).truncate()).child(label(stamp,11.,t.dim).flex_shrink_0()))
                        .child(row().gap(px(6.)).child(label(status,11.,t.amber).font_weight(FontWeight::MEDIUM).flex_shrink_0()).child(label("·",11.,t.dim)).child(label(owner.map(crate::workspaces::leaf).unwrap_or(&task.project_name).to_owned(),11.,t.dim).truncate())))
                    .on_click(cx.listener(move|this,_,window,cx|this.execute(cmd.clone(),false,window,cx))));
            }
        }
        let connected=self.bridge["connected"]==true;
        items=items.child(row().mt_3().mb_1().px_2().justify_between().child(label("工作区",11.5,t.dim).font_weight(FontWeight::MEDIUM))
            .child(button("sync-groups",t).size(px(24.)).px_0().child(icon("refresh-cw",12.,t.dim)).on_click(cx.listener(move|this,_,w,cx|{
                if connected{this.refresh_sessions();}
                else{this.execute(Command::Settings("tools"),false,w,cx);}
            }))));
        let groups=self.groups();
        if groups.is_empty(){
            items=items.child(label("暂无工作区，可在设置中检查 DSH 桥接或默认目录",12.,t.dim).px_2().py_2());
        }
        for (n,crate::workspaces::Group{name,path,qualifier,rows}) in groups.into_iter().enumerate(){
            let collapsed=self.collapsed.contains(&path);
            let key=path.clone();
            let attention=rows.iter().any(|row|matches!(row,crate::workspaces::Row::Task(t) if matches!(t.status.as_str(),"waiting_approval"|"waiting_input")));
            let height=if qualifier.is_some(){44.}else{32.};
            let title=col().min_w_0().child(label(name,13.4,t.ink).font_weight(FontWeight::MEDIUM).truncate())
                .when_some(qualifier,|r,parent|r.child(label(parent,11.,t.dim).truncate().text_ellipsis_middle()));
            let mut group=col().child(row().child(button(("folder",n),t).h(px(height)).flex_1().min_w_0().flex_shrink(1.).justify_start().gap_2()
                .child(icon(if collapsed{"chevron-right"}else{"chevron-down"},13.,t.dim)).child(icon("folder",14.,t.muted)).child(title).when(attention,|r|r.child(dot(t.amber)))
                .on_click(cx.listener(move|this,_,_,cx|{if !this.collapsed.remove(&key){this.collapsed.insert(key.clone());}cx.notify();})))
                .child(self.command(("add",n),"plus","",Command::Session(format!("new:{path}"),path.clone()),cx).size(px(32.)).px_0()));
            if !collapsed {
                let mut sessions=col().gap(px(2.)).ml(px(16.)).mt_1().pl(px(6.)).border_l_1().border_color(rgb(t.line));
                for entry in rows {
                    match entry {
                        crate::workspaces::Row::Task(task)=>{
                            let c=match task.status.as_str(){"running"=>t.green,"waiting_approval"|"waiting_input"=>t.amber,"failed"=>t.red,_=>t.dim};
                            let badge=match task.status.as_str(){"waiting_approval"=>Some("待审批"),"waiting_input"=>Some("等你回答"),_=>None};
                            sessions=sessions.child(self.nav_task(&task.id,&task.title,&path,c,badge,cx));
                        }
                        crate::workspaces::Row::Native(s)=>{
                            sessions=sessions.child(self.nav_task(&format!("dsh:{}",field(s,"id")),field(s,"title"),&path,if s["active"]==true{t.green}else{t.dim},None,cx));
                        }
                    }
                }
                group=group.child(sessions);
            }
            items=items.child(group);
        }
        let configured=self.config["isConfigured"]!=false;
        let issue=self.health["services"].as_array().and_then(|services|services.iter().find(|v|matches!(field(v,"state"),"warning"|"error")&&(v["id"]!="wecom"||self.config["wecom"]["enabled"]==true)));
        col().relative().w(px(width)).h_full().flex_shrink_0().bg(rgb(t.side)).border_r_1().border_color(rgb(t.line))
            .child(img("hologram.svg").absolute().inset_0().size_full().object_fit(ObjectFit::Fill).opacity(if t.dark(){0.09}else{0.68}))
            .child(div().h(px(40.)).px(px(18.)).pt(px(14.)).window_control_area(WindowControlArea::Drag).child(row().w_full().justify_between().items_center().child(label("CHAOBOT",11.5,t.muted).font_weight(FontWeight::SEMIBOLD))
                .when(self.drawer,|r|r.child(button("drawer-close",t).size(px(24.)).px_0().occlude().child(icon("x",14.,t.muted)).on_click(cx.listener(|this,_,_,cx|{this.drawer=false;cx.notify();}))))))
            .child(row().id("master").mx_3().p(px(10.)).gap(px(10.)).rounded(px(12.)).cursor_pointer()
                .when(selected,|b|b.bg(rgb(t.mist_bg())).shadow(vec![t.lift()]))
                .when(!selected,|b|b.hover(move|b|b.bg(rgb(t.glass))))
                .child(avatar(false,36.,t).relative().child(div().absolute().bottom_0().right_0().child(pulse_dot(if count>0{"master-attention"}else{"master-online"},if count>0{t.amber}else{t.green}))))
                .child(col().min_w_0().flex_1().gap(px(2.)).child(row().justify_between().gap_2().child(label("ChaoBot 主管家",13.4,t.ink).font_weight(FontWeight::SEMIBOLD).truncate()).when(count>0,|r|r.child(row().px(px(6.)).rounded_full().bg(rgb(t.amber_bg())).child(label(count.to_string(),11.5,t.amber))))).child(label("交代任务，追问进度",12.1,t.muted).truncate()))
                .on_click(cx.listener(|this,_,_,cx|this.navigate("chaobot","",cx))))
            .child(div().id("workspace-list").flex_1().min_h_0().mt_1().mb_2().px_3().child(items).scrollbar(t))
            .child(col().p_3().gap_2().border_t_1().border_color(rgb(t.line))
                .when(!configured,|b|b.child(self.command("setup","sparkles","待完成 · 初始配置",Command::Settings("wizard"),cx).text_color(rgb(t.amber))))
                .child(row().justify_between().child(self.command("settings","settings","设置",Command::Settings("model"),cx).px(px(12.)).bg(rgb(t.glass)).border_1().border_color(rgb(t.line)))
                    .when(!connected||issue.is_some(),|b|{
                        let (title,tab)=match issue.map(|s|field(s,"id")){Some("model")=>("模型异常","model"),Some("wecom")=>("企微异常","wecom"),_=>("DSH 待连入","tools")};
                        b.child(self.command("health","triangle-alert",title,Command::Settings(tab),cx).px(px(10.)).rounded_full().text_color(rgb(t.amber)).bg(rgb(t.amber_bg())).border_1().border_color(rgb(t.amber_border())))
                    })))
    }
    fn nav_task(&self,id:&str,title:&str,path:&str,c:u32,badge:Option<&str>,cx:&mut Context<Self>)->Stateful<Div>{
        let t=self.theme;
        let selected=self.session==id&&self.page==Page::Chat;
        self.command(format!("entry-{id}"),"","",Command::Session(id.to_string(),path.into()),cx).justify_start().gap_2().h(px(32.)).min_w_0().px(px(8.))
            .when(selected,|b|b.bg(rgb(t.mist_bg())).shadow(vec![t.lift()]).font_weight(FontWeight::MEDIUM))
            .child(dot(c)).child(label(title.to_string(),13.,if selected{t.mist()}else{t.muted}).truncate())
            .when_some(badge,|b,badge|b.child(chip(badge,t.amber,t.amber_bg(),11.)))
    }
    fn header(&self,width:f32,main_width:f32,narrow:bool,cx:&mut Context<Self>)->Div{
        let t=self.theme;let master=(self.page==Page::Chat||self.page==Page::Settings&&self.prev==Page::Chat)&&self.session=="chaobot";
        let compact=main_width<736.;
        let mut controls=row().gap(px(8.));
        // Compact widths drop text labels, never the buttons themselves.
        controls=controls.child(pill_glass("connection",t)
            .when(self.connected,|b|b.bg(rgb(t.glass)))
            .when(!self.connected,|b|b.bg(rgb(t.amber_bg())).border_color(rgb(t.amber_border())).text_color(rgb(t.amber)))
            .child(pulse_dot(if self.connected{"connection-ready"}else{"connection-wait"},if self.connected{t.green}else{t.amber}))
            .when(width>=1280.,|b|b.child(label("127.0.0.1",11.5,t.muted).font_family("Consolas"))).child(icon("refresh-cw",12.,t.muted))
            .on_click(cx.listener(|this,_,w,cx|this.execute(Command::Refresh,false,w,cx))))
        .child(pill_glass("commands",t).child(icon("command",12.,t.muted)).when(!compact,|b|b.child(label("K",11.5,t.muted).font_family("Consolas"))).on_click(cx.listener(|this,_,_,cx|this.prompt(Overlay::Search,cx))));
        controls=controls.child(div().w(px(1.)).h(px(28.)).bg(rgb(t.line)));
        let mut buttons=row();
        for (id,size) in [("minus",14.),("square",13.),("x",15.)]{
            buttons=buttons.child(button_base(id,t).p_0().size(px(32.)).child(icon(id,size,t.muted)).occlude()
                .hover(move|s|s.bg(rgb(if id=="x"{t.red_bg()}else{t.active})))
                .on_click(cx.listener(move|this,_,w,cx|match id{"x"=>this.request_close(w,cx),"minus"=>w.minimize_window(),_=>toggle_zoom(w)})));
        }
        controls=controls.child(buttons);
        let avatar_size=(35.2+width*0.008).clamp(40.,48.);
        div().relative().w_full().flex_shrink_0().h(px(if master{88.}else{52.}))
            .child(div().size_full().window_control_area(WindowControlArea::Drag)
                .bg(linear_gradient(180.,linear_color_stop(rgb(t.accent_bg()),0.),linear_color_stop(rgb(t.bg),1.))))
            .when(narrow,|h|h.child(button("drawer",t).absolute().left_3().top_3().rounded_full().bg(rgb(t.glass)).occlude().child(icon("menu",16.,t.ink)).on_click(cx.listener(|this,_,_,cx|{this.drawer=true;cx.notify()}))))
            .when(master,|h|h.child(col().absolute().top(px(if main_width<560.{22.}else{10.})).left(relative(0.5)).ml(-px(40.)).w(px(80.)).items_center().window_control_area(WindowControlArea::Drag)
                .child(avatar(false,avatar_size,t)).child(label("ChaoBot",11.5,t.ink).font_weight(FontWeight::SEMIBOLD).rounded_full().bg(rgb(t.glass_strong())).border_1().border_color(rgb(t.line)).mt(-px(9.)).px(px(10.)).py(px(1.)).shadow(vec![t.lift()]))))
            .child(controls.occlude().absolute().top_3().right(px(if narrow{10.}else{24.})))
    }

    fn transcript(&self,cx:&mut Context<Self>)->AnyElement{
        let t=self.theme;
        let entity=cx.entity();
        let frame=self.selection.begin_frame();
        let selection=self.selection.clone();
        let transcript=list(self.list.clone(),move|index,_,cx|{
            let chat=entity.read(cx);
            let t=chat.theme;
            let Some((entry,part))=chat.messages.row(index)else{return div().into_any_element()};
            let block=&entry.blocks[part];
            let last=entry.blocks.len()==part+1;
            let user=entry.msg.role=="user";
            let worker=chat.session!="chaobot";
            let msg=&entry.msg;
            // Keep the audit row in the paged history but show its decision just once.
            if let Some((id,status,has_output))=msg.approval_notice() {
                if (part==0 || !has_output) && chat.approvals.get(id).is_some_and(|a|a.status==status)
                    && chat.messages.has_approval(id) {
                    return div().h(px(1.)).into_any_element();
                }
            }
            let arriving = part == 0 && chat.arrival.as_ref().is_some_and(|(id,when)|
                id == &msg.id && when.elapsed() < Duration::from_millis(160));
            if user{
                let mut footer=row().gap(px(6.)).items_center().mt(px(5.)).mr(px(4.));
                if msg.source.as_deref()==Some("wecom"){
                    footer=footer.child(icon("smartphone",12.,t.green)).child(label("来自手机企微",11.5,t.green));
                }
                footer=footer.child(label(clock(&msg.created_at),11.5,t.dim));
                footer=footer.child(CopyReply{id:msg.id.clone(),text:msg.content.clone().into(),t,view:entity.clone()});
                let row=col().w_full().items_end().pt(px(14.)).
                    child(div().max_w(relative(0.82)).px(px(15.)).py(px(10.)).rounded(px(16.)).rounded_br(px(7.)).
                        border_1().border_color(rgb(t.bubble_border())).bg(linear_gradient(110.,
                            linear_color_stop(rgb(t.bubble),0.),linear_color_stop(rgb(t.active),1.))).
                        line_height(px(24.)).child(SelectableText::new(
                            SurfaceKey::new(msg.id.clone(),0,0),
                            block.text.clone(),
                            Vec::new(),
                            Vec::new(),
                            selection.clone(),
                            chat.focus.clone(),
                            frame,
                        ))).
                    child(footer);
                if !arriving {return row.into_any_element();}
                return row.with_animation((ElementId::from("chat-row"),msg.id.clone()),Animation::new(Duration::from_millis(140)).with_easing(ease_out_quint()),
                    |el,delta|el.opacity(0.55+0.45*delta).relative().top(px((1.-delta)*3.))).into_any_element();
            }
            if msg.content.starts_with("已真实派发给 DSH 桌面端：任务")
                && msg.steps.as_ref().is_some_and(|steps| steps.iter().any(|s|s.tool=="dsh_dispatch_or_resume" && s.status=="done"))
                && !msg.content.contains("配置：") && !msg.content.contains("回传文件") {
                return div().h(px(1.)).into_any_element();
            }
            let task=msg.dispatch_task_id.as_deref().and_then(|id|chat.tasks.iter().find(|t|t.id==id));
            let approval=msg.approval_id.as_ref().and_then(|id|chat.approvals.get(id));
            if msg.is_receipt() {
                let mut receipt=row().w_full().pt(px(12.)).pl(px(40.)).gap(px(8.));
                if let Some(task)=task {
                    let (status, color) = match task.status.as_str() {
                        _ if task.needs_review => ("结果待核对",t.amber),
                        "running" if task.dsh_receipt.as_ref().is_some_and(|r|r["reconciling"]==true) => ("正在核对结果",t.mist()),
                        "running" => ("正在处理",t.mist()),
                        "waiting_approval" if !chat.approvals.values().any(|a|a.task==task.id && a.status=="pending") => ("请在 DSH 确认",t.amber),
                        "waiting_approval" | "waiting_input" => (task.label(),t.amber),
                        "paused" | "queued" | "cancelled" => (task.label(),t.muted),
                        "failed" => ("执行失败",t.red),
                        "completed" => ("已完成",t.green),
                        _ => ("已接手",t.muted),
                    };
                    let archived=task.archived||chat.dsh_archived(task);
                    let view=entity.clone();
                    let id=task.id.clone();
                    let header=row().w_full().gap(px(8.)).items_center()
                        .child(dot(if archived{t.dim}else{color}))
                        .child(label(if archived{"已归档"}else{status},12.,if archived{t.muted}else{color}).flex_shrink_0())
                        .child(label(task.project_name.clone(),12.,t.muted).min_w_0().flex_1().truncate())
                        .child(label(task.id.clone(),11.5,t.dim));
                    let mut line=row().id(("receipt",index)).min_w_0().flex_1().gap(px(10.)).px(px(14.)).py(px(12.))
                        .rounded(px(12.)).border_1().border_color(rgb(t.line)).bg(rgb(t.card))
                        .child(col().min_w_0().flex_1().gap(px(6.)).child(header)
                            .child(label(task.title.clone(),13.5,t.ink).truncate())
                            .when(!archived && matches!(task.status.as_str(),"running"|"waiting_input"|"waiting_approval"|"failed"),
                                |c| c.child(label(task.last_output_preview.clone(),12.,t.muted).truncate())));
                    if !archived {
                        line=line.cursor_pointer().hover(move |s|s.bg(rgb(t.hover)))
                            .child(icon("chevron-right",12.,t.dim))
                            .on_click(move|_,w,cx|view.update(cx,|this,cx|this.execute(Command::Session(id.clone(),String::new()),false,w,cx)));
                    }
                    receipt=receipt.child(line);
                } else {
                    receipt=receipt.child(label(msg.content.clone(),12.5,t.muted));
                }
                return receipt.child(label(clock(&msg.created_at),11.5,t.dim).flex_shrink_0()).into_any_element();
            }
            // Consecutive virtual rows share the same bubble and rounded ends.
            let mut body=col().min_w_0().flex_1()
                .when(approval.is_none() && msg.error_card.is_none(), |b| b
                    .max_w(relative(0.91)).px(px(15.)).bg(rgb(t.card))
                    .when(part==0,|b|b.pt(px(11.)).rounded_tl(px(6.)).rounded_tr(px(16.)))
                    .when(last,|b|b.pb(px(8.)).rounded_bl(px(16.)).rounded_br(px(16.))));
            if part==0{
                let mut byline=row().gap(px(8.)).items_center().mb(px(5.))
                    .child(label(if worker{"DSH 桌面端"}else{"ChaoBot"},13.,t.ink).font_weight(FontWeight::SEMIBOLD))
                    .child(label(clock(&msg.created_at),11.5,t.dim));
                if let Some(task)=task.filter(|t|!t.archived&&!chat.dsh_archived(t)){
                    let view=entity.clone();
                    let id=task.id.clone();
                    byline=byline.child(button(("result",index),t).h(px(23.)).px(px(6.)).rounded(px(6.))
                        .child(icon("arrow-up-right",12.,t.mist()))
                        .child(label("查看任务",11.5,t.mist()))
                        .on_click(move|_,w,cx|view.update(cx,|this,cx|this.execute(Command::Session(id.clone(),String::new()),false,w,cx))));
                }
                body=body.child(byline);
            }
            let gap=if part>0&&!block.continuation{block_gap(block)}else{0.};
            if approval.is_none() && (entry.streaming || !msg.content.is_empty()) {
                body=body.when(gap>0.,|b|b.pt(px(gap))).child(crate::prose::message_block(block,t,index,&msg.id,part,&selection,&chat.focus,frame));
            }
            if last&&entry.streaming{
                let cursor=div().w(px(2.)).h(px(15.)).rounded_full().bg(rgb(t.accent)).
                    with_animation(("stream-cursor",index),Animation::new(Duration::from_millis(900)).repeat().with_max_fps(24.),
                        |el,delta|el.opacity(0.25+0.75*(delta*std::f32::consts::PI).sin().abs()));
                body=body.child(row().h(px(16.)).items_center().pt(px(2.)).child(cursor));
            }
            if last&&!entry.streaming{
                let mut actions=row().w_full().flex_wrap().gap(px(4.)).mt(px(5.));
                let mut panels=Vec::new();
                let toggle=|name:&'static str,open:bool|{
                    let key=format!("{name}:{}",msg.id);
                    let view=entity.clone();
                    button((name,index),t).h(px(28.)).px(px(9.)).gap(px(6.)).rounded(px(8.))
                        .when(open,|el|el.bg(rgb(t.mist_bg())))
                        .on_click(move|_,_,cx|view.update(cx,|this,cx|{
                            if !this.expanded.remove(&key){this.expanded.insert(key.clone());}
                            this.list.remeasure_items(index..index+1);
                            cx.notify();
                        }))
                };
                let arrow=|open|icon(if open{"chevron-down"}else{"chevron-right"},12.,if open{t.mist()}else{t.dim});
                let panel=||col().w_full().min_w_0().gap(px(8.)).mt(px(6.)).px(px(12.)).py(px(10.))
                    .rounded(px(9.)).border_1().border_color(rgb(t.line)).bg(rgb(t.paper));
                if let Some(steps)=msg.steps.as_ref().filter(|steps|!steps.is_empty()){
                    let open=chat.expanded.contains(&format!("steps:{}",msg.id));
                    let status=StepStatus::most_severe(steps);
                    let (symbol,title,color)=status.display(t);
                    let caption=if status==StepStatus::Done{format!("已完成 {} 步",steps.len())}else{format!("{} 步 · {title}",steps.len())};
                    actions=actions.child(toggle("steps",open)
                        .child(icon(symbol,13.,color))
                        .child(label(caption,12.,if open{t.mist()}else if status==StepStatus::Done{t.muted}else{color}))
                        .child(arrow(open)));
                    if open{
                        let mut list=panel();
                        for step in steps{
                            let status=StepStatus::of(step);
                            let (symbol,title,color)=status.display(t);
                            let duration=step.duration_ms.filter(|_|status==StepStatus::Done);
                            list=list.child(row().w_full().items_start().gap(px(8.))
                                .child(div().mt(px(3.)).child(icon(symbol,13.,color)))
                                .child(label(step.label(),12.5,t.body()).min_w_0().flex_1())
                                .child(label(duration.map(elapsed_label).unwrap_or_else(||title.into()),11.5,
                                    if status==StepStatus::Done{t.dim}else{color}).flex_shrink_0()));
                        }
                        panels.push(list);
                    }
                }
                if approval.is_none() && !msg.content.trim().is_empty(){
                    actions=actions.child(CopyReply{id:msg.id.clone(),text:msg.content.clone().into(),t,view:entity.clone()});
                }
                body=body.child(actions).children(panels.into_iter().enumerate().map(|(n,panel)|{
                    panel.with_animation(format!("panel-{}-{n}",msg.id),Animation::new(Duration::from_millis(140)).with_easing(ease_out_quint()),
                        |el,delta|el.opacity(0.45+0.55*delta).relative().top(px((1.-delta)*3.)))
                }));
                if let Some(a)=approval {
                    body=body.child(crate::pages::approval(
                        a,t,entity.clone(),format!("inline-{index}"),
                        chat.approval_notes.get(&a.id).map(String::as_str).unwrap_or_default(),
                        chat.editing_note.as_deref()==Some(a.id.as_str()),chat.edit.clone(),chat.busy,
                    ));
                }
                if let Some(error)=&msg.error_card{
                    let fix=entity.clone();
                    let tab=match field(error,"fixTab"){"tools"=>"tools","wecom"=>"wecom","safety"=>"safety",_=>"model"};
                    body=body.child(col().w_full().mt(px(10.)).p(px(14.)).gap(px(12.)).rounded(px(12.)).
                        border_1().border_color(rgb(t.red_border())).bg(rgb(t.red_bg())).
                        child(row().items_start().gap(px(12.)).
                            child(icon("triangle-alert",20.,t.red)).
                            child(col().min_w_0().flex_1().gap(px(2.)).
                                child(label(field(error,"title").to_string(),14.,t.ink).font_weight(FontWeight::MEDIUM)).
                                child(label(field(error,"reason").to_string(),12.5,t.muted).line_height(px(20.))))).
                        child(row().child(button(("fix",index),t).h(px(36.)).px(px(14.)).rounded_full().
                            border_1().border_color(rgb(t.red_border())).bg(rgb(t.red_bg())).text_color(rgb(t.red)).
                            child(field(error,"fixLabel").to_string()).child(icon("arrow-up-right",14.,t.red)).
                            on_click(move|_,window,cx|fix.update(cx,|this,cx|this.execute(Command::Settings(tab),false,window,cx))))));
                }
            }
            if (last&&(entry.truncated||entry.expanded))||(part==0&&entry.expanded&&!last){
                let view=entity.clone();let id=msg.id.clone();
                body=body.child(button(("expand",index),t).child(if entry.truncated{"展开完整消息"}else{"收起"}).text_color(rgb(t.accent))
                    .on_click(move|_,_,cx|view.update(cx,|this,cx|{this.messages.toggle(&id,&this.list);cx.notify();})));
            }
            let row=div().flex().items_start().w_full().pt(px(if part==0{16.}else{0.})).when(last,|d|d.pb(px(5.))).
                child(div().w(px(40.)).flex_shrink_0().pt(px(1.)).when(part==0,|d|d.child(avatar(worker,28.,t)))).child(body);
            if !arriving {return row.into_any_element();}
            row.with_animation((ElementId::from("chat-row"),msg.id.clone()),Animation::new(Duration::from_millis(140)).with_easing(ease_out_quint()),
                |el,delta|el.opacity(0.55+0.45*delta).relative().top(px((1.-delta)*3.))).into_any_element()
        }).min_h_0().flex_1().w_full();
        col().relative().w_full().flex_1().min_h_0().child(crate::scrollbar::transcript(transcript,&self.list,t))
            .when(!self.messages.is_empty(),|d|d
                .child(div().absolute().top_0().left_0().right_0().h(px(18.)).bg(linear_gradient(180.,
                    linear_color_stop(rgba(alpha(t.bg,0xf2)),0.),linear_color_stop(rgba(alpha(t.bg,0)),1.))))
                .child(div().absolute().bottom_0().left_0().right_0().h(px(24.)).bg(linear_gradient(180.,
                    linear_color_stop(rgba(alpha(t.bg,0)),0.),linear_color_stop(rgba(alpha(t.bg,0xf2)),1.)))))
            .into_any_element()
    }

    fn send_issue(&self, reason: &str, unknown: bool, can_send: bool, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let reason = reason.trim();
        let advice = lock_advice(reason);
        let (title, summary, color, edge, bg) = if unknown {
            ("送达未知", "先核对会话，避免重复发送", t.amber, t.amber_border(), t.amber_bg())
        } else {
            ("未发送", advice.unwrap_or_else(|| rejected_summary(reason)), t.red, t.red_border(), t.red_bg())
        };
        let details = !reason.is_empty() && reason != summary;
        let open = details && self.expanded.contains("send-details");
        let mut actions = row().flex_shrink_0().gap(px(4.));
        if details {
            actions = actions.child(button("send-details", t).h(px(28.)).px(px(7.))
                .child(if open { "收起" } else { "详情" })
                .child(icon(if open { "chevron-down" } else { "chevron-right" }, 12., t.muted))
                .on_click(cx.listener(|this, _, _, cx| {
                    if !this.expanded.remove("send-details") {
                        this.expanded.insert("send-details".into());
                    }
                    cx.notify();
                })));
        }
        let action = button("send-action", t).h(px(28.)).px(px(10.)).rounded(px(8.))
            .bg(rgb(t.input())).border_1().border_color(rgb(edge)).text_color(rgb(color));
        if unknown {
            actions = actions.child(action.child(icon("refresh-cw", 13., color)).child("核对状态")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.send_states.insert(this.session.clone(), SendState::Idle);
                    this.execute(Command::Refresh, false, window, cx);
                })));
        } else if advice.is_some() {
            actions = actions.child(action.child(icon("copy", 13., color)).child("复制草稿")
                .on_click(cx.listener(|this, _, _, cx| {
                    let draft = crate::editor::text(this.input.hwnd);
                    if !draft.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(draft));
                        this.status = "已复制草稿，重启后可粘贴发送".into();
                        cx.notify();
                    }
                })));
        } else if can_send {
            actions = actions.child(action.child(icon("rotate-ccw", 13., color)).child("重新发送")
                .on_click(cx.listener(|this, _, _, cx| this.submit(cx))));
        }
        col().w_full().px(px(12.)).py(px(7.)).gap(px(6.)).rounded(px(10.))
            .border_1().border_color(rgb(edge)).bg(rgb(bg))
            .child(row().w_full().gap(px(8.))
                .child(icon("triangle-alert", 14., color))
                .child(label(title, 12.5, color).font_weight(FontWeight::SEMIBOLD).flex_shrink_0())
                .child(label(summary.to_owned(), 12., t.body()).min_w_0().flex_1())
                .child(actions))
            .when(open, |pane| pane.child(div().id("send-reason").max_h(px(96.)).w_full()
                .pl(px(22.)).pr(px(12.)).child(label(reason.to_owned(), 12., t.muted)).scrollbar(t)))
    }

    fn composer(&self,cx:&mut Context<Self>)->Div{
        let t=self.theme;let master=self.session=="chaobot";
        let input=self.input.clone();let measure=self.measured;
        let (filled,lines)=input.layout();
        let blocked=self.blocked();let can_send=self.connected&&!self.sending&&!blocked&&!self.gap&&filled;
        let state=self.send_state();
        let streaming=self.messages.is_streaming();
        let root=field(&self.config["tools"],"defaultRepoRoot");
        let workspace=if master {
            crate::workspaces::caption(&self.bridge,root)
        } else if let Some(task)=self.active() {
            self.task_owner(task)
                .map(|p|crate::workspaces::caption(&self.bridge,p)).unwrap_or_else(||task.project_name.clone())
        } else {crate::workspaces::caption(&self.bridge,&self.workspace)};
        let target=if master{if workspace.is_empty(){"主管家".to_string()}else{format!("主管家 · 默认工作区 {workspace}")}}else{format!("DSH · {workspace}")};
        let archived=self.active().is_some_and(|t|t.archived||self.dsh_archived(t))
            || self.session.strip_prefix("dsh:").is_some_and(|id|crate::workspaces::archived(&self.bridge,id));
        let hint=if archived{"会话已归档，恢复后可继续发送"}else if blocked{"等待处理，可先写草稿"}else if master{"给 ChaoBot 发消息…"}else{"继续对话…"};
        let mut permission=self.options["permission"].as_str().filter(|value|!matches!(value.to_ascii_lowercase().as_str(),""|"auto"|"default")).map(str::to_owned);
        if permission.is_none() {
            if let Some(preset_id)=self.session.strip_prefix("dsh:") {
                if let Some(session)=self.sessions.iter().find(|s|field(s,"id")==preset_id) {
                    let preset=field(session,"permissionPreset");
                    if !preset.is_empty()&&!matches!(preset.to_ascii_lowercase().as_str(),"auto"|"default"){permission=Some(preset.to_string());}
                }
            }
        }
        let model_label={
            let wanted_model=self.options["model"].as_str().unwrap_or_default();
            let wanted_provider=self.options["provider"].as_str().unwrap_or_default();
            let mut found=String::new();
            for provider in self.catalog["models"].as_array().into_iter().flatten() {
                let models=provider["models"].as_array().into_iter().flatten();
                for m in models {
                    if m["id"].as_str()==Some(wanted_model)&&(wanted_provider.is_empty()||provider["id"].as_str()==Some(wanted_provider)) {
                        found=field(m,"name").to_string();
                        break;
                    }
                }
                if !found.is_empty(){break;}
            }
            let label=if found.is_empty() { if wanted_model.is_empty(){"参数".to_string()}else{wanted_model.to_string()} } else {found};
            if label.chars().count()>18 {format!("{}…",label.chars().take(17).collect::<String>())}else{label}
        };
        let mut stack=col().w_full().mb(px(18.)).mt(px(8.)).gap(px(8.)).flex_shrink_0();
        match &state {
            SendState::Rejected(reason)=>stack=stack.child(self.send_issue(reason,false,can_send,cx)),
            SendState::Unknown(reason)=>stack=stack.child(self.send_issue(reason,true,can_send,cx)),
            SendState::Blocked(message)=>{
                stack=stack.child(row().w_full().items_start().gap(px(6.))
                    .px(px(12.)).py(px(8.)).rounded(px(10.)).border_1().border_color(rgb(t.amber_border())).bg(rgb(t.amber_bg()))
                    .child(div().mt(px(2.)).child(icon("shield-alert",14.,t.amber)))
                    .child(label(message.clone(),12.,t.amber).min_w_0().flex_1()));
            }
            _=>{}
        }
        let boxed=col().w_full().p(px(12.)).gap(px(8.)).bg(rgb(t.input())).border_1()
            .border_color(rgb(if filled{t.mist()}else{t.bubble_border()})).rounded(px(16.)).shadow(vec![t.lift()]).flex_shrink_0()
            .child(div().mx(px(4.)).mt(px(4.)).child(canvas(|_,_,_|(),move|bounds,_,window,_|{
                input.place(bounds,window.scale_factor(),t,t.input(),hint);
                if measure{bench::painted();}
            }).w_full().h(px((lines*23).clamp(23,136) as f32))))
            .child(row().gap(px(8.)).items_center().child(row().gap(px(6.)).h(px(28.)).px(px(10.)).max_w(relative(0.65)).rounded_full().bg(rgb(t.card)).border_1().border_color(rgb(t.line)).child(dot(if master{t.accent}else{t.violet})).child(label(target,12.,t.ink).truncate()))
                .when(!master,|r|r.child(button("options",t).child(icon("sliders-horizontal",14.,t.muted)).child(model_label).on_click(cx.listener(|this,_,_,cx|{this.request("options","GET","/api/dsh/options",Value::Null);this.prompt(Overlay::Options,cx);}))))
                .when_some(permission,|r,permission|r.child(chip(format!("权限：{permission}"),t.amber,t.amber_bg(),11.)))
                .child(div().flex_1())
                .when(self.sending||matches!(state,SendState::Sending),|r|r.child(row().gap(px(5.)).child(icon("loader-circle",13.,t.muted)).child(label("正在发送…",12.,t.muted))))
                .when(!self.sending&&!matches!(state,SendState::Sending)&&streaming,|r|r.child(row().gap(px(5.)).child(icon("loader-circle",13.,t.accent)).child(label("生成中…",12.,t.accent))))
                .when(!self.sending&&!streaming,|r|r.when(matches!(state,SendState::Received(_)|SendState::Started(_)),|r|{
                    let accepted=match &state{SendState::Received(label)|SendState::Started(label)=>label.as_str(),_=>""};
                    let accepted=if accepted.chars().count()>28{
                        format!("{}…",accepted.chars().take(27).collect::<String>())
                    }else{
                        accepted.to_string()
                    };
                    r.child(row().flex_shrink_0().gap(px(5.)).child(icon("check",13.,t.green)).child(label(accepted,12.,t.green)))
                }).when(!matches!(state,SendState::Received(_)|SendState::Started(_)),|r|r.child(label(
                    if matches!(&state,SendState::Rejected(reason) if lock_advice(reason).is_some()){"退出前请复制草稿"}
                    else if matches!(state,SendState::Rejected(_)|SendState::Unknown(_)){"草稿已保留"}
                    else if blocked{"草稿模式"}
                    else if !self.connected{"等待连接"}
                    else if !filled{"Enter 发送 · Shift+Enter 换行"}
                    else{"Enter 发送"},11.5,t.dim))))
                .child(row().id("send").size(px(36.)).flex_shrink_0().rounded_full().justify_center().bg(rgb(if can_send{t.accent}else{t.card})).child(icon("arrow-up",18.,if can_send{t.fg}else{t.dim}))
                    .when(can_send,|b|b.cursor_pointer().shadow(vec![t.lift()]).hover(move|s|s.bg(rgb(t.action_hover()))).active(|s|s.opacity(0.78)).on_click(cx.listener(|this,_,_,cx|this.submit(cx))))));
        stack.child(boxed)
    }
    fn welcome(&self,cx:&mut Context<Self>)->Div{
        let t=self.theme;let master=self.session=="chaobot";
        let mut examples=row().justify_center().flex_wrap().gap_2().mt_4();
        let prompts:&[(&str,&str)]=if master{&[("查看 DSH 当前运行的会话","我的 dsh 当前有哪些运行的会话"),("让 DSH 补全缓存层单测","让 DSH 帮我给缓存模块补齐边界单元测试，确认全部通过后汇报结果"),("让 DSH 分析昨晚 502 日志","让 DSH 聚合昨晚的网关 502 报错并给出根因与修复建议")]}else{&[("检查当前工作区 git 状态","检查当前工作区的 git 状态、未提交变更和最近提交摘要"),("梳理核心模块并建议改进","梳理当前工作区的核心模块结构，指出潜在风险或可简化的地方")]};
        for (i,&(title,prompt)) in prompts.iter().enumerate(){
            examples=examples.child(button(("prompt",i),t).h(px(36.)).rounded_full().bg(rgb(t.glass_strong())).shadow(vec![t.lift()])
                .child(dot(t.violet)).child(title).on_click(cx.listener(move|this,_,_,_|{crate::editor::set_text(this.input.hwnd,prompt);this.input.focus();})));
        }
        col().min_h_0().w_full().flex_1().items_center().justify_center().gap_2()
            .child(label(if master{"今天想做什么？"}else{"开始新的 DSH 会话"},23.,t.ink).font_weight(FontWeight::SEMIBOLD))
            .child(label(if master{"一句话交代任务，或直接追问当前进展。".to_string()}else if self.workspace.is_empty(){"在当前工作区交代任务。".to_string()}else{format!("在 {} 开始新会话 · {}",self.workspace.rsplit(['\\','/']).next().unwrap_or(&self.workspace),self.workspace)},14.6,t.muted))
            .child(examples).child(label("点击示例仅填入输入框，确认目标后再发送",12.,t.dim))
    }
}
impl Render for Chat {
    fn render(&mut self,window:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        let width=f32::from(window.viewport_size().width);
        let narrow=width<768.;let side=(width*0.20).clamp(212.,272.);
        let t=self.theme;
        let show=self.page==Page::Chat&&self.overlay.is_none()&&!self.drawer;
        if !show{self.input.visible(false);}
        let main_width=width-if narrow{0.}else{side};
        let mut main=col().flex_1().h_full().min_w_0().items_center().child(self.header(width,main_width,narrow,cx));
        let page=if self.page==Page::Settings{self.prev}else{self.page};
        match page{
            Page::Today=>main=main.child(self.today(main_width,cx)),
            Page::Routines=>main=main.child(self.routines_view(cx)),
            _=>{
                let viewport_height=f32::from(window.viewport_size().height);
                let mut stream=col().w_full().max_w(px(800.)).h_full().min_h_0().relative();
                if self.session!="chaobot"{stream=stream.child(self.task_header(cx));}
                if self.tab!="对话"{stream=stream.child(self.detail_view(viewport_height,cx));}
                else if self.messages.is_empty()&&self.connected&&self.active().is_none(){stream=stream.child(self.welcome(cx));}
                else{
                    if self.active().is_some(){stream=stream.child(self.task_cues(cx));}
                    if self.cursor.is_some()&&self.list.logical_scroll_top().item_ix==0{
                        stream=stream.child(button("older",t).child(if self.loading{"加载中…"}else{"加载更早消息"}).on_click(cx.listener(|this,_,_,cx|this.earlier(cx))));
                    }
                    if !self.connected&&self.messages.is_empty(){
                        stream=stream.child(col().w_full().gap(px(10.)).pt(px(18.)).px_2()
                            .child(label("正在同步…",12.5,t.muted))
                            .child(div().w(relative(0.62)).h(px(16.)).rounded(px(8.)).bg(rgb(t.card)))
                            .child(div().w(relative(0.82)).h(px(16.)).rounded(px(8.)).bg(rgb(t.card)))
                            .child(div().w(relative(0.45)).h(px(16.)).rounded(px(8.)).bg(rgb(t.card))));
                    }
                    stream=stream.child(self.transcript(cx));
                    if self.session=="chaobot"{
                        let pending:Vec<_>=self.approvals.values().filter(|a|a.status=="pending"&&!self.messages.has_approval(&a.id)).cloned().collect();
                        if !pending.is_empty(){
                            let mut holder=col().id("pinned-approvals").w_full().max_h(px(270.)).pt(px(4.));
                            for item in &pending{
                                holder=holder.child(crate::pages::approval(
                                    item,t,cx.entity(),format!("pinned-{}",item.id),
                                    self.approval_notes.get(&item.id).map(String::as_str).unwrap_or_default(),
                                    self.editing_note.as_deref()==Some(item.id.as_str()),self.edit.clone(),self.busy,
                                ));
                            }
                            stream=stream.child(holder.scrollbar(t));
                        }
                    }
                    if self.gap || !self.messages.at_bottom(&self.list){
                        stream=stream.child(button("latest",t).bg(rgb(t.glass)).rounded_full().absolute().bottom(px(125.)).right_3().child(icon("arrow-down",14.,t.accent)).child(if self.gap{"同步最新"}else{"回到底部"}).on_click(cx.listener(|this,_,_,cx|{
                            if this.gap{this.switch(this.session.clone(),cx)}else{this.list.set_follow_mode(FollowMode::Tail);cx.notify();}
                        })));
                    }
                }
                if show{stream=stream.child(self.composer(cx));}else{stream=stream.child(div().h(px(115.)).flex_shrink_0());}
                main=main.child(row().w_full().flex_1().min_h_0().justify_center().px(px((width*0.025).clamp(12.,24.))).child(stream));
            }
        }
        let mut root=row().relative().size_full().overflow_hidden().font_family("Microsoft YaHei").text_size(px((11.84+width*0.002).clamp(13.,16.))).line_height(px(22.)).text_color(rgb(t.ink)).bg(rgb(t.bg))
            .on_mouse_down(MouseButton::Left,cx.listener(|this,_,_,cx|{
                if this.selection.has_menu(){this.selection.close_menu();cx.notify();}
            }))
            .track_focus(&self.focus).on_key_down(cx.listener(|this,e:&KeyDownEvent,w,cx|{
                let k=&e.keystroke;
                if k.key=="c"&&k.modifiers.control {
                    if let Some(text)=this.selection.selected_text() {
                        if crate::selection::copy_text(cx,&text) { this.status.clear(); }
                        else { this.status="复制失败，请重试".into(); }
                        cx.stop_propagation();
                        return;
                    }
                }
                if k.key=="escape"{this.key(27,w,cx)}else if k.key=="k"&&k.modifiers.control{this.key(75,w,cx)}
            }))
            .when(!narrow,|r|r.child(self.sidebar(side,cx))).child(main);
        if self.drawer{
            root=root.child(div().id("drawer-shade").absolute().inset_0().occlude().bg(t.scrim()).on_click(cx.listener(|this,_,_,cx|this.close(cx))))
                .child(div().absolute().left_0().top_0().h_full().occlude().child(self.sidebar(264.,cx)));
        }
        if self.page==Page::Settings{root=root.child(div().absolute().inset_0().occlude().child(self.settings_view(cx)));}
        if let Some(layer)=&self.overlay{
            if matches!(layer,Overlay::Field(..)){
                // A nested scroll pane may consume the bubble event. Commit
                // the Win32 edit before the pane moves and clips its canvas.
                let chat = cx.weak_entity();
                root = root.child(canvas(|_, _, _| (), move |_, _, window, _| {
                    window.on_mouse_event(move |_: &ScrollEvent, phase, _, cx| {
                        if phase.capture() {
                            let _ = chat.update(cx, |this, cx| {
                                if matches!(this.overlay, Some(Overlay::Field(..))) {
                                    this.accept_field(cx);
                                }
                            });
                        }
                    });
                }).absolute());
            }else{root=root.child(self.layer(layer,cx));}
        }
        if let Some((position,text))=self.selection.menu(){
            let viewport=window.viewport_size();
            let left=f32::from(position.x).clamp(8.,(f32::from(viewport.width)-184.).max(8.));
            let top=(f32::from(position.y)+4.).min((f32::from(viewport.height)-82.).max(8.));
            root=root.child(col().id("selection-menu").occlude().absolute().left(px(left)).top(px(top)).w(px(176.)).p(px(4.)).gap(px(2.))
                .rounded(px(10.)).bg(rgb(t.glass_strong())).border_1().border_color(rgb(t.line)).shadow(t.modal_shadow())
                .child(row().id("copy-selection").h(px(32.)).px(px(8.)).gap_2().rounded(px(6.)).cursor_pointer().text_color(rgb(t.ink))
                    .hover(move|s|s.bg(rgb(t.hover))).child(icon("copy",14.,t.muted)).child("复制选中内容")
                    .on_mouse_down(MouseButton::Left,|_,_,cx|cx.stop_propagation())
                    .on_click(cx.listener(move|this,_,_,cx|{
                        this.selection.close_menu();
                        this.status=if crate::selection::copy_text(cx,&text){String::new()}else{"复制失败，请重试".into()};
                        cx.notify();
                    })))
                .child(row().id("cancel-selection").h(px(32.)).px(px(8.)).gap_2().rounded(px(6.)).cursor_pointer().text_color(rgb(t.muted))
                    .hover(move|s|s.bg(rgb(t.hover))).child(icon("x",14.,t.muted)).child("取消选择")
                    .on_mouse_down(MouseButton::Left,|_,_,cx|cx.stop_propagation())
                    .on_click(cx.listener(move|this,_,_,cx|{
                        this.selection.clear();
                        cx.notify();
                    }))));
        }
        if !self.status.is_empty() && self.page!=Page::Settings{
            root=root.child(row().id("notice").absolute().bottom(px(if show{124.}else{16.})).right_4().max_w(relative(0.82)).bg(rgb(t.glass)).border_1().border_color(rgb(t.line)).rounded_lg().px_3().py_2().gap_2().child(label(self.status.clone(),12.,t.amber)).child(icon("x",14.,t.dim)).cursor_pointer().on_click(cx.listener(|this,_,_,cx|{this.status.clear();cx.notify()})));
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
        let step=|status:&str|Step{status:status.into(),..Step::default()};
        let steps = ["running", "blocked", "error", "done"].map(step);
        assert_eq!(StepStatus::most_severe(&steps), StepStatus::Error);
        assert_eq!(StepStatus::of(&step("ok")), StepStatus::Done);
        assert_eq!(StepStatus::of(&step("")), StepStatus::Unknown);
        assert_eq!(elapsed_label(0), "<1 ms");
        assert_eq!(elapsed_label(184), "184 ms");
        assert_eq!(elapsed_label(1320), "1.3 s");
    }
}
