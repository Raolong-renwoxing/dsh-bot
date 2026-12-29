use crate::scrollbar::Scrollable;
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
    pub ink:u32,pub muted:u32,pub dim:u32,pub accent:u32,pub line:u32,pub card:u32,pub code:u32,pub glass:u32,pub bg:u32,pub hover:u32,pub amber:u32,pub red:u32,pub green:u32,pub bubble:u32,
    pub side:u32,pub active:u32,pub paper:u32,pub fg:u32,pub violet:u32,
}
impl Theme {
    pub fn new(dark:bool)->Self{
        if dark {Self{ink:0xe7e5dc,muted:0xa09f97,dim:0x7c7c74,accent:0x7fb696,line:0x2e302b,card:0x1d1e1b,code:0x121411,glass:0x222521,bg:0x161815,hover:0x2d3029,amber:0xdfb262,red:0xdf7d77,green:0x6ec294,bubble:0x232b23,side:0x191c18,active:0x32342f,paper:0x141613,fg:0x111914,violet:0xa994c9}}
        else {Self{ink:0x262b24,muted:0x686b62,dim:0x898b82,accent:0x3d7a5a,line:0xd5d5cb,card:0xe8e6db,code:0xe4e0d3,glass:0xf6f4ed,bg:0xefece2,hover:0xdedcd1,amber:0xa86f18,red:0xbe4d47,green:0x2f7d55,bubble:0xdae0d6,side:0xe9e6db,active:0xd2d0c5,paper:0xfcfbf4,fg:0xf7f6f0,violet:0x6e5796}}
    }
    pub fn body(self)->u32{if self.dark(){0xd6d4cc}else{0x363a33}}
    pub fn glass_strong(self)->u32{if self.dark(){0x242823}else{0xf9f7f1}}
    pub fn input(self)->u32{if self.dark(){0x161815}else{0xfbfaf5}}
    pub fn amber_bg(self)->u32{if self.dark(){0x2e2a1f}else{0xf0e6d4}}
    pub fn amber_border(self)->u32{if self.dark(){0x665333}else{0xdbc19a}}
    pub fn green_bg(self)->u32{if self.dark(){0x1d2c23}else{0xe3eee6}}
    pub fn green_border(self)->u32{if self.dark(){0x355c43}else{0xb8d4c0}}
    pub fn red_bg(self)->u32{if self.dark(){0x31201e}else{0xf4e1dc}}
    pub fn red_border(self)->u32{if self.dark(){0x65413e}else{0xdbb3ae}}
    pub fn accent_bg(self)->u32{if self.dark(){0x202d25}else{0xe0ece4}}
    pub fn bubble_border(self)->u32{if self.dark(){0x3d5949}else{0xb5d2c0}}
    pub fn amber_solid(self)->u32{if self.dark(){0xd4a34c}else{0xc28220}}
    /// Match the two depth layers and top highlight in styles/tokens.css.
    pub fn modal_shadow(self) -> Vec<BoxShadow> {
        let (rim, far, near, y, blur, near_blur) = if self.dark() {
            (0xebe8dc12, 0x080a08c7, 0x080a0880, 28., 72., 24.)
        } else {
            (0xffffffa6, 0x232a2238, 0x232a221a, 24., 60., 20.)
        };
        vec![
            BoxShadow::new(px(0.), px(1.), rgba(rim).into()).inset(),
            BoxShadow::new(px(0.), px(y), rgba(far).into()).blur_radius(px(blur)).spread_radius(px(-12.)),
            BoxShadow::new(px(0.), px(8.), rgba(near).into()).blur_radius(px(near_blur)).spread_radius(px(-6.)),
        ]
    }
    fn path()->PathBuf{
        let mut args=std::env::args_os().skip(1);
        let dir=if args.next().as_deref()==Some(std::ffi::OsStr::new("--data-dir")){
            PathBuf::from(args.next().unwrap_or_default())
        }else{PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("chaobot/ChaoBot/data")};
        dir.join("native-theme.txt")
    }
    pub fn dark(self)->bool{self.bg==0x161815}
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
    div().size(px(size)).flex_shrink_0().rounded(px(radius)).border_1().border_color(rgb(if worker{t.violet}else{t.accent})).bg(rgb(0xf5efe2))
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
pub fn button(id:impl Into<ElementId>,t:Theme)->Stateful<Div>{
    row().id(id).gap(px(6.)).px(px(10.)).h(px(32.)).flex_shrink_0().justify_center().cursor_pointer().rounded(px(8.)).text_color(rgb(t.muted)).text_size(px(12.)).
        hover(move|s|s.bg(rgb(t.hover)).text_color(rgb(t.ink))).active(move|s|s.opacity(0.72))
}
pub fn animated(id:&'static str,el:Div)->AnyElement{
    el.with_animation(id,Animation::new(Duration::from_millis(160)).with_easing(ease_out_quint()).with_max_fps(45.),
        |el,delta|el.opacity(0.62+delta*0.38).relative().top(px((1.-delta)*4.))).into_any_element()
}
pub fn pill_glass(id:impl Into<ElementId>,t:Theme)->Stateful<Div>{
    row().id(id).justify_center().gap(px(6.)).h(px(32.)).px(px(10.)).rounded_full().bg(rgb(t.glass_strong())).border_1().border_color(rgb(t.line)).shadow_sm().text_color(rgb(t.muted)).text_size(px(12.)).cursor_pointer().
        hover(move|s|s.bg(rgb(t.active)).text_color(rgb(t.ink))).active(move|s|s.opacity(0.72))
}
pub fn chip(text:impl Into<SharedString>,color:u32,bg:u32,size:f32)->Div{
    row().gap(px(5.)).px(px(8.)).py(px(2.)).rounded_full().bg(rgb(bg)).text_color(rgb(color)).text_size(px(size)).line_height(px(size*1.35)).child(text.into())
}

fn block_gap(block:&crate::history::Block)->f32{
    use crate::history::Kind;
    match block.kind{
        Kind::Heading(_)=>12.,Kind::Bullet|Kind::Order(_)|Kind::Check(_)=>3.,Kind::Quote=>10.,Kind::Code=>10.,
        Kind::Table(_)=>if block.continuation{0.}else{10.},Kind::Divider=>8.,Kind::Body=>8.,
    }
}

#[derive(IntoElement)]
struct CopyReply{id:String,text:SharedString,t:Theme}
impl RenderOnce for CopyReply{
    fn render(self,window:&mut Window,cx:&mut App)->impl IntoElement{
        let Self{id,text,t}=self;
        use std::hash::{Hash,Hasher};
        let mut hash=std::collections::hash_map::DefaultHasher::new();
        id.hash(&mut hash);
        let key=hash.finish();
        let state=window.use_keyed_state(("reply-copied",key),cx,|_,_|None::<std::time::Instant>);
        let copied=state.read(cx).is_some();
        let color=if copied{t.green}else{t.muted};
        div().id(("reply-copy",key)).flex().items_center().justify_center().size(px(28.)).
            rounded(px(6.)).cursor_pointer().text_color(rgb(color)).
            hover(move|style|style.bg(rgb(t.hover)).text_color(rgb(t.ink))).
            child(icon(if copied{"check"}else{"copy"},14.,color)).
            on_click(move|_,_,cx|{
                cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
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
        let needs:Vec<_>=self.tasks.iter().filter(|task|!task.archived&&matches!(task.status.as_str(),"waiting_input"|"waiting_approval")).collect();
        if !needs.is_empty(){
            items=items.child(row().mt_2().mb_1().px_2().justify_between()
                .child(row().gap(px(6.)).child(icon("shield-alert",14.,t.amber)).child(label("需要你处理",11.5,t.amber).font_weight(FontWeight::MEDIUM)))
                .child(label(needs.len().to_string(),11.5,t.amber)));
            for task in needs{
                let cmd=Command::Session(task.id.clone(),task.repo_root.clone());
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
                        .child(row().gap(px(6.)).child(label(status,11.,t.amber).font_weight(FontWeight::MEDIUM).flex_shrink_0()).child(label("·",11.,t.dim)).child(label(task.project_name.clone(),11.,t.dim).truncate())))
                    .on_click(cx.listener(move|this,_,window,cx|this.execute(cmd.clone(),false,window,cx))));
            }
        }
        let connected=self.bridge["connected"]==true;
        items=items.child(row().mt_3().mb_1().px_2().justify_between().child(label("工作区",11.5,t.dim).font_weight(FontWeight::MEDIUM))
            .child(button("sync-groups",t).size(px(24.)).px_0().child(icon("refresh-cw",12.,t.dim)).on_click(cx.listener(move|this,_,w,cx|{
                if connected{this.request("sessions","GET","/api/dsh/sessions",Value::Null);}
                else{this.execute(Command::Settings("tools"),false,w,cx);}
            }))));
        let groups=self.groups();
        if groups.is_empty(){
            items=items.child(label("暂无工作区，可在设置中检查 DSH 桥接或默认目录",12.,t.dim).px_2().py_2());
        }
        for (n,(name,path)) in groups.into_iter().enumerate(){
            let collapsed=self.collapsed.contains(&path);
            let key=path.clone();
            let attention=self.tasks.iter().any(|task|!task.archived&&task.repo_root.eq_ignore_ascii_case(&path)&&matches!(task.status.as_str(),"waiting_approval"|"waiting_input"));
            let mut group=col().child(row().child(button(("folder",n),t).flex_1().min_w_0().flex_shrink(1.).justify_start().gap_2()
                .child(icon(if collapsed{"chevron-right"}else{"chevron-down"},13.,t.dim)).child(icon("folder",14.,t.muted)).child(label(name,13.4,t.ink).font_weight(FontWeight::MEDIUM).truncate()).when(attention,|r|r.child(dot(t.amber)))
                .on_click(cx.listener(move|this,_,_,cx|{if !this.collapsed.remove(&key){this.collapsed.insert(key.clone());}cx.notify();})))
                .child(self.command(("add",n),"plus","",Command::Session(format!("new:{path}"),path.clone()),cx).size(px(32.)).px_0()));
            if !collapsed {
                let mut sessions=col().gap(px(2.)).ml(px(16.)).mt_1().pl(px(6.)).border_l_1().border_color(rgb(t.line));
                for task in self.tasks.iter().filter(|task|!task.archived&&task.repo_root.eq_ignore_ascii_case(&path)){
                    let c=match task.status.as_str(){"completed"|"running"=>t.green,"waiting_approval"|"waiting_input"=>t.amber,"failed"=>t.red,_=>t.dim};
                    let badge=match task.status.as_str(){"waiting_approval"=>Some("待审批"),"waiting_input"=>Some("等你回答"),_=>None};
                    sessions=sessions.child(self.nav_task(&task.id,&task.title,&path,c,badge,cx));
                }
                for s in self.sessions.iter().filter(|s|field(s,"cwd").eq_ignore_ascii_case(&path)){
                    sessions=sessions.child(self.nav_task(&format!("dsh:{}",field(s,"id")),field(s,"title"),&path,if s["active"]==true{t.green}else{t.dim},None,cx));
                }
                group=group.child(sessions);
            }
            items=items.child(group);
        }
        let configured=self.config["isConfigured"]!=false;
        let issue=self.health["services"].as_array().and_then(|services|services.iter().find(|v|matches!(field(v,"state"),"warning"|"error")&&(v["id"]!="wecom"||self.config["wecom"]["enabled"]==true)));
        col().w(px(width)).h_full().flex_shrink_0().bg(rgb(t.side)).border_r_1().border_color(rgb(t.line))
            .child(div().h(px(40.)).px(px(18.)).pt(px(14.)).window_control_area(WindowControlArea::Drag).child(row().w_full().justify_between().items_center().child(label("CHAOBOT",11.5,t.dim).font_weight(FontWeight::MEDIUM))
                .when(self.drawer,|r|r.child(button("drawer-close",t).size(px(24.)).px_0().occlude().child(icon("x",14.,t.muted)).on_click(cx.listener(|this,_,_,cx|{this.drawer=false;cx.notify();}))))))
            .child(row().id("master").mx_3().p(px(10.)).gap(px(10.)).rounded(px(12.)).cursor_pointer()
                .when(selected,|b|b.bg(rgb(t.active))).when(!selected,|b|b.hover(move|b|b.bg(rgb(t.hover))))
                .child(avatar(false,36.,t).relative().child(div().absolute().bottom_0().right_0().child(pulse_dot(if count>0{"master-attention"}else{"master-online"},if count>0{t.amber}else{t.green}))))
                .child(col().min_w_0().flex_1().gap(px(2.)).child(row().justify_between().gap_2().child(label("ChaoBot 主管家",13.4,t.ink).font_weight(FontWeight::MEDIUM).truncate()).when(count>0,|r|r.child(row().px(px(6.)).rounded_full().bg(rgb(t.amber_bg())).child(label(count.to_string(),11.5,t.amber))))).child(label("自然语言交代任务与追问",12.1,t.muted).truncate()))
                .on_click(cx.listener(|this,_,_,cx|this.navigate("chaobot","",cx))))
            .child(div().id("workspace-list").flex_1().min_h_0().mt_1().mb_2().px_3().child(items).scrollbar(t))
            .child(col().p_3().gap_2().border_t_1().border_color(rgb(t.line))
                .when(!configured,|b|b.child(self.command("setup","sparkles","待完成 · 初始配置",Command::Settings("wizard"),cx).text_color(rgb(t.amber))))
                .child(row().justify_between().child(self.command("settings","settings","设置",Command::Settings("model"),cx).px(px(12.)).bg(rgb(t.card)).border_1().border_color(rgb(t.line)))
                    .when(!connected||issue.is_some(),|b|{
                        let (title,tab)=match issue.map(|s|field(s,"id")){Some("model")=>("模型异常","model"),Some("wecom")=>("企微异常","wecom"),_=>("DSH 待连入","tools")};
                        b.child(self.command("health","triangle-alert",title,Command::Settings(tab),cx).px(px(10.)).rounded_full().text_color(rgb(t.amber)).bg(rgb(t.amber_bg())).border_1().border_color(rgb(t.amber_border())))
                    })))
    }
    fn nav_task(&self,id:&str,title:&str,path:&str,c:u32,badge:Option<&str>,cx:&mut Context<Self>)->Stateful<Div>{
        let t=self.theme;
        self.command(format!("entry-{id}"),"","",Command::Session(id.to_string(),path.into()),cx).justify_start().gap_2().h(px(32.)).min_w_0().px(px(8.))
            .when(self.session==id&&self.page==Page::Chat,|b|b.bg(rgb(t.active)).text_color(rgb(t.ink)))
            .child(dot(c)).child(label(title.to_string(),13.,t.muted).truncate())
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
            buttons=buttons.child(button(id,t).p_0().size(px(32.)).child(icon(id,size,t.muted)).occlude().when(id=="x",|b|b.hover(|s|s.bg(rgb(0xce3737)).text_color(rgb(0xffffff)))).when(id!="x",|b|b.hover(move|s|s.bg(rgb(t.active))))
                .on_click(cx.listener(move|this,_,w,cx|match id{"x"=>this.request_close(w,cx),"minus"=>w.minimize_window(),_=>toggle_zoom(w)})));
        }
        controls=controls.child(buttons);
        let avatar_size=(35.2+width*0.008).clamp(40.,48.);
        div().relative().w_full().flex_shrink_0().h(px(if master{88.}else{52.}))
            .child(div().size_full().window_control_area(WindowControlArea::Drag))
            .when(narrow,|h|h.child(button("drawer",t).absolute().left_3().top_3().rounded_full().bg(rgb(t.glass)).occlude().child(icon("menu",16.,t.ink)).on_click(cx.listener(|this,_,_,cx|{this.drawer=true;cx.notify()}))))
            .when(master,|h|h.child(col().absolute().top(px(if main_width<560.{22.}else{10.})).left(relative(0.5)).ml(-px(40.)).w(px(80.)).items_center().window_control_area(WindowControlArea::Drag)
                .child(avatar(false,avatar_size,t)).child(label("ChaoBot",11.5,t.ink).font_weight(FontWeight::MEDIUM).rounded_full().bg(rgb(t.glass_strong())).border_1().border_color(rgb(t.line)).mt(-px(9.)).px(px(10.)).py(px(1.)).shadow_sm())))
            .child(controls.occlude().absolute().top_3().right(px(if narrow{10.}else{24.})))
    }

    fn transcript(&self,cx:&mut Context<Self>)->AnyElement{
        let t=self.theme;
        let entity=cx.entity();
        let transcript=list(self.list.clone(),move|index,_,cx|{
            let chat=entity.read(cx);
            let t=chat.theme;
            let Some((entry,part))=chat.messages.row(index)else{return div().into_any_element()};
            let block=&entry.blocks[part];
            let last=entry.blocks.len()==part+1;
            let user=entry.msg.role=="user";
            let worker=chat.session!="chaobot";
            let msg=&entry.msg;
            let arriving = part == 0 && chat.arrival.as_ref().is_some_and(|(id,when)|
                id == &msg.id && when.elapsed() < Duration::from_millis(160));
            if user{
                let mut footer=row().gap(px(6.)).items_center().mt(px(5.)).mr(px(4.));
                if msg.source.as_deref()==Some("wecom"){
                    footer=footer.child(icon("smartphone",12.,t.green)).child(label("来自手机企微",11.5,t.green));
                }
                footer=footer.child(label(clock(&msg.created_at),11.5,t.dim).font_family("Consolas"));
                let row=col().w_full().items_end().pt(px(14.)).
                    child(div().max_w(relative(0.82)).px(px(14.)).py(px(10.)).rounded(px(12.)).
                        border_1().border_color(rgb(t.bubble_border())).bg(rgb(t.bubble)).
                        line_height(px(24.)).child(block.text.clone())).
                    child(footer);
                if !arriving {return row.into_any_element();}
                return row.with_animation((ElementId::from("chat-row"),msg.id.clone()),Animation::new(Duration::from_millis(140)).with_easing(ease_out_quint()),
                    |el,delta|el.opacity(0.55+0.45*delta).relative().top(px((1.-delta)*3.))).into_any_element();
            }
            let mut body=col().min_w_0().flex_1();
            if part==0{
                body=body.child(row().gap(px(8.)).items_center().mb(px(6.)).
                    child(label(if worker{"DSH 桌面端"}else{"ChaoBot"},13.4,t.ink).font_weight(FontWeight::MEDIUM)).
                    child(label(clock(&msg.created_at),11.5,t.dim).font_family("Consolas")));
            }
            let gap=if part>0&&!block.continuation{block_gap(block)}else{0.};
            body=body.when(gap>0.,|b|b.pt(px(gap))).child(crate::prose::message_block(block,t,index));
            if last&&entry.streaming{
                let cursor=div().w(px(2.)).h(px(15.)).rounded_full().bg(rgb(t.accent)).
                    with_animation(("stream-cursor",index),Animation::new(Duration::from_millis(900)).repeat().with_max_fps(24.),
                        |el,delta|el.opacity(0.25+0.75*(delta*std::f32::consts::PI).sin().abs()));
                body=body.child(row().h(px(16.)).items_center().pt(px(2.)).child(cursor));
            }
            if last&&!entry.streaming{
                let mut disclosures=col().w_full().gap(px(6.)).mt(px(10.));
                let mut has_disclosures=false;
                if let Some(steps)=msg.steps.as_ref().filter(|steps|!steps.is_empty()){
                    has_disclosures=true;
                    let key=format!("steps:{}",msg.id);
                    let open=chat.expanded.contains(&key);
                    let total=steps.iter().map(|step|step["durationMs"].as_f64().unwrap_or(0.)).sum::<f64>()/1000.;
                    let running=steps.iter().any(|step|field(step,"status")=="running");
                    let tools=steps.iter().map(|step|field(step,"tool")).collect::<Vec<_>>().join(" → ");
                    let toggle_entity=entity.clone();
                    let toggle_key=key.clone();
                    let header=row().id(("steps",index)).h(px(32.)).px(px(12.)).gap(px(8.)).cursor_pointer().
                        hover(move|style|style.bg(rgb(t.hover))).
                        child(icon(if running{"loader-circle"}else{"wrench"},14.,if running{t.green}else{t.muted})).
                        child(label(if running{format!("正在执行步骤 ({})",steps.len())}else{format!("{} 个执行步骤",steps.len())},12.5,t.body()).font_weight(FontWeight::MEDIUM).flex_shrink_0()).
                        child(label(tools,11.5,t.dim).font_family("Consolas").truncate().min_w_0().flex_1()).
                        child(label(format!("{total:.1}s"),11.5,t.dim).font_family("Consolas")).
                        child(icon(if open{"chevron-down"}else{"chevron-right"},14.,t.dim)).
                        on_click(move|_,_,cx|toggle_entity.update(cx,|this,cx|{
                            if !this.expanded.remove(&toggle_key){this.expanded.insert(toggle_key.clone());}
                            this.list.remeasure_items(index..index+1);cx.notify();
                        }));
                    let mut disclosure=col().w_full().rounded(px(10.)).border_1().border_color(rgb(t.line)).bg(rgb(t.card)).overflow_hidden().child(header);
                    if open{
                        let mut list=col().w_full().gap(px(7.)).px(px(12.)).py(px(10.)).border_t_1().border_color(rgb(t.line));
                        for step in steps{
                            let status=field(step,"status");
                            let (status_icon,status_color)=if status=="done"{("circle-check",t.green)}else if status=="running"{("loader-circle",t.green)}else{("triangle-alert",t.amber)};
                            let duration=step["durationMs"].as_f64().unwrap_or(0.)/1000.;
                            list=list.child(row().w_full().items_start().gap(px(8.)).
                                child(icon(status_icon,14.,status_color)).
                                child(chip(field(step,"tool").to_string(),t.body(),t.hover,11.).font_family("Consolas")).
                                child(label(field(step,"summary").to_string(),12.,t.muted).min_w_0().flex_1()).
                                child(label(format!("{duration:.2}s"),11.,t.dim).font_family("Consolas").flex_shrink_0()));
                        }
                        disclosure=disclosure.child(list.with_animation(format!("steps-open-{}-{open}",msg.id),Animation::new(Duration::from_millis(150)).with_easing(ease_out_quint()),
                            |el,delta|el.opacity(0.45+0.55*delta).relative().top(px((1.-delta)*3.))));
                    }
                    disclosures=disclosures.child(disclosure);
                }
                if let Some(thinking)=msg.thinking.as_ref().filter(|text|!text.trim().is_empty()){
                    has_disclosures=true;
                    let key=format!("think:{}",msg.id);
                    let open=chat.expanded.contains(&key);
                    let count=thinking.trim().chars().count();
                    let toggle_entity=entity.clone();
                    let toggle_key=key.clone();
                    let header=row().id(("thinking",index)).h(px(32.)).px(px(12.)).gap(px(7.)).cursor_pointer().
                        hover(move|style|style.bg(rgb(t.hover))).
                        child(icon("brain",14.,t.accent)).
                        child(label("思考过程",12.5,t.muted).font_weight(FontWeight::MEDIUM)).
                        child(label(format!("({count} 字)"),11.5,t.dim).font_family("Consolas")).
                        child(div().flex_1()).
                        child(icon(if open{"chevron-down"}else{"chevron-right"},14.,t.dim)).
                        on_click(move|_,_,cx|toggle_entity.update(cx,|this,cx|{
                            if !this.expanded.remove(&toggle_key){this.expanded.insert(toggle_key.clone());}
                            this.list.remeasure_items(index..index+1);cx.notify();
                        }));
                    let mut disclosure=col().w_full().rounded(px(10.)).border_1().border_color(rgb(t.line)).bg(rgb(t.card)).overflow_hidden().child(header);
                    if open{
                        let thought=div().w_full().min_w_0().px(px(12.)).py(px(10.)).border_t_1().border_color(rgb(t.line)).
                            child(label(thinking.trim().to_owned(),12.5,t.muted).line_height(px(21.)));
                        disclosure=disclosure.child(thought.with_animation(format!("thinking-open-{}-{open}",msg.id),Animation::new(Duration::from_millis(150)).with_easing(ease_out_quint()),
                            |el,delta|el.opacity(0.45+0.55*delta).relative().top(px((1.-delta)*3.))));
                    }
                    disclosures=disclosures.child(disclosure);
                }
                if has_disclosures{body=body.child(disclosures);}
                if let Some(task)=msg.dispatch_task_id.as_ref().and_then(|id|chat.tasks.iter().find(|task|&task.id==id)){
                    let local=chat.approvals.values().any(|approval|approval.task==task.id&&approval.status=="pending");
                    body=body.child(crate::pages::task_card(task,t,entity.clone(),format!("msg-{index}"),local));
                }
                if let Some(a)=msg.approval_id.as_ref().and_then(|id|chat.approvals.get(id)){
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
                if !entry.msg.content.trim().is_empty(){
                    body=body.child(row().mt(px(4.)).ml(-px(8.)).child(CopyReply{id:msg.id.clone(),text:entry.msg.content.clone().into(),t}));
                }
            }
            if (last&&(entry.truncated||entry.expanded))||(part==0&&entry.expanded&&!last){
                let view=entity.clone();let id=msg.id.clone();
                body=body.child(button(("expand",index),t).child(if entry.truncated{"展开完整消息"}else{"收起"}).text_color(rgb(t.accent))
                    .on_click(move|_,_,cx|view.update(cx,|this,cx|{this.messages.toggle(&id,&this.list);cx.notify();})));
            }
            let row=div().flex().items_start().w_full().pt(px(if part==0{14.}else{0.})).when(last,|d|d.pb(px(8.))).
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

    fn composer(&self,cx:&mut Context<Self>)->Div{
        let t=self.theme;let master=self.session=="chaobot";
        let input=self.input.clone();let measure=self.measured;
        let (filled,lines)=input.layout();
        let blocked=self.blocked();let can_send=self.connected&&!self.sending&&!blocked&&!self.gap&&filled;
        let state=self.send_state();
        let streaming=self.messages.is_streaming();
        let root=field(&self.config["tools"],"defaultRepoRoot");
        let workspace=if master {self.groups().into_iter().find(|(_,p)|p.eq_ignore_ascii_case(root)).map(|g|g.0).unwrap_or_default()}
            else{self.active().map(|t|t.project_name.clone()).unwrap_or_else(||self.workspace.rsplit(['\\','/']).next().unwrap_or("").to_string())};
        let target=if master{if workspace.is_empty(){"主管家".to_string()}else{format!("主管家 · 默认工作区 {workspace}")}}else{format!("DSH · {workspace}")};
        let hint=if blocked{"当前任务待处理，可先写草稿，不会自动发送…"}else if master{"直接交代任务或提问，主管家会按目标工作区处理…"}else{"在当前工作区继续会话…"};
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
            SendState::Rejected(reason)=>{
                stack=stack.child(row().w_full().flex_wrap().items_center().justify_between().gap(px(8.))
                    .px(px(12.)).py(px(8.)).rounded(px(10.)).border_1().border_color(rgb(t.red_border())).bg(rgb(t.red_bg()))
                    .child(row().min_w_0().flex_1().items_start().gap(px(6.))
                        .child(div().mt(px(2.)).child(icon("triangle-alert",14.,t.red)))
                        .child(label(format!("未发送：{reason}（草稿已保留）"),12.,t.red).min_w_0()))
                    .child(button("retry-send",t).h(px(28.)).px(px(9.)).rounded_full().border_1().border_color(rgb(t.red_border()))
                        .bg(rgb(t.input())).text_color(rgb(t.red)).child(icon("rotate-ccw",12.,t.red)).child("重新发送")
                        .on_click(cx.listener(|this,_,_,cx|this.submit(cx)))));
            }
            SendState::Unknown(reason)=>{
                stack=stack.child(row().w_full().flex_wrap().items_center().justify_between().gap(px(8.))
                    .px(px(12.)).py(px(8.)).rounded(px(10.)).border_1().border_color(rgb(t.amber_border())).bg(rgb(t.amber_bg()))
                    .child(row().min_w_0().flex_1().items_start().gap(px(6.))
                        .child(div().mt(px(2.)).child(icon("triangle-alert",14.,t.amber)))
                        .child(label(format!("送达未知：{reason}（草稿已保留）"),12.,t.amber).min_w_0()))
                    .child(button("check-send",t).h(px(28.)).px(px(9.)).rounded_full().border_1().border_color(rgb(t.amber_border()))
                        .bg(rgb(t.input())).text_color(rgb(t.amber)).child(icon("refresh-cw",12.,t.amber)).child("核对状态")
                        .on_click(cx.listener(|this,_,window,cx|{
                            this.send_states.insert(this.session.clone(),SendState::Idle);
                            this.execute(Command::Refresh,false,window,cx);
                        }))));
            }
            SendState::Blocked(message)=>{
                stack=stack.child(row().w_full().items_start().gap(px(6.))
                    .px(px(12.)).py(px(8.)).rounded(px(10.)).border_1().border_color(rgb(t.amber_border())).bg(rgb(t.amber_bg()))
                    .child(div().mt(px(2.)).child(icon("shield-alert",14.,t.amber)))
                    .child(label(message.clone(),12.,t.amber).min_w_0().flex_1()));
            }
            _=>{}
        }
        let boxed=col().w_full().p(px(12.)).gap(px(8.)).bg(rgb(t.input())).border_1().border_color(rgb(if filled{t.accent}else{t.line})).rounded(px(12.)).flex_shrink_0()
            .child(div().mx(px(4.)).mt(px(4.)).child(canvas(|_,_,_|(),move|bounds,_,window,_|{
                input.place(bounds,window.scale_factor(),t.ink,t.input(),hint);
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
                    if matches!(state,SendState::Rejected(_)|SendState::Unknown(_)){"草稿已保留"}
                    else if blocked{"草稿模式"}
                    else if !self.connected{"等待连接"}
                    else if !filled{"Enter 发送 · Shift+Enter 换行"}
                    else{"Enter 发送"},11.5,t.dim))))
                .child(row().id("send").size(px(36.)).flex_shrink_0().rounded_full().justify_center().bg(rgb(if can_send{t.accent}else{t.card})).child(icon("arrow-up",18.,if can_send{t.fg}else{t.dim}))
                    .when(can_send,|b|b.cursor_pointer().hover(move|s|s.opacity(0.88)).active(move|s|s.opacity(0.68)).on_click(cx.listener(|this,_,_,cx|this.submit(cx))))));
        stack.child(boxed)
    }
    fn welcome(&self,cx:&mut Context<Self>)->Div{
        let t=self.theme;let master=self.session=="chaobot";
        let mut examples=row().justify_center().flex_wrap().gap_2().mt_4();
        let prompts:&[(&str,&str)]=if master{&[("查看 DSH 当前运行的会话","我的 dsh 当前有哪些运行的会话"),("让 DSH 补全缓存层单测","让 DSH 帮我给缓存模块补齐边界单元测试，确认全部通过后汇报结果"),("让 DSH 分析昨晚 502 日志","让 DSH 聚合昨晚的网关 502 报错并给出根因与修复建议")]}else{&[("检查当前工作区 git 状态","检查当前工作区的 git 状态、未提交变更和最近提交摘要"),("梳理核心模块并建议改进","梳理当前工作区的核心模块结构，指出潜在风险或可简化的地方")]};
        for (i,&(title,prompt)) in prompts.iter().enumerate(){
            examples=examples.child(button(("prompt",i),t).h(px(36.)).rounded_full().bg(rgb(t.card)).child(dot(t.violet)).child(title).on_click(cx.listener(move|this,_,_,_|{crate::editor::set_text(this.input.hwnd,prompt);this.input.focus();})));
        }
        col().min_h_0().w_full().flex_1().items_center().justify_center().gap_2()
            .child(label(if master{"今天想做什么？"}else{"开始新的 DSH 会话"},23.,t.ink))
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
            .track_focus(&self.focus).on_key_down(cx.listener(|this,e:&KeyDownEvent,w,cx|{
                let k=&e.keystroke;
                if k.key=="escape"{this.key(27,w,cx)}else if k.key=="k"&&k.modifiers.control{this.key(75,w,cx)}
            }))
            .when(!narrow,|r|r.child(self.sidebar(side,cx))).child(main);
        if self.drawer{
            root=root.child(div().id("drawer-shade").absolute().inset_0().occlude().bg(rgba(0x00000088)).on_click(cx.listener(|this,_,_,cx|this.close(cx))))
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
        if !self.status.is_empty() && self.page!=Page::Settings{
            root=root.child(row().id("notice").absolute().bottom(px(if show{124.}else{16.})).right_4().max_w(relative(0.82)).bg(rgb(t.glass)).border_1().border_color(rgb(t.line)).rounded_lg().px_3().py_2().gap_2().child(label(self.status.clone(),12.,t.amber)).child(icon("x",14.,t.dim)).cursor_pointer().on_click(cx.listener(|this,_,_,cx|{this.status.clear();cx.notify()})));
        }
        root
    }
}
