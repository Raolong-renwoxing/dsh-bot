use crate::{Chat,Page,editor,api::{field,path},client};
use gpui::{Window,Context};
use serde_json::{Value,json};
#[derive(Clone)]
pub enum Command {
    Session(String,String),Today,Routines,Settings(&'static str),Theme,Refresh,Quit,
    Task(String,&'static str,Option<String>), Decide(String,&'static str),
}
pub struct Choice(pub &'static str,pub &'static str,pub String,pub String,pub Command);
pub enum Overlay {
    Search, Field(String,bool),Confirm(String,Command),Options,
}
impl Chat {
    pub fn groups(&self)->Vec<(String,String)>{
        let mut groups=vec![];
        let mut add=|name:&str,path:&str|{
            if !path.is_empty()&&!groups.iter().any(|(_,p):&(String,String)|p.eq_ignore_ascii_case(path)){
                groups.push((if name.is_empty(){path.rsplit(['\\','/']).next().unwrap_or(path)}else{name}.to_string(),path.into()));
            }
        };
        if let Some(rows)=self.bridge["workspaces"].as_array(){for w in rows{add(field(w,"name"),field(w,"path"));}}
        for task in self.tasks.iter().filter(|t|!t.archived){add(&task.project_name,&task.repo_root);}
        for s in &self.sessions {add("",field(s,"cwd"));}
        add("",field(&self.config["tools"],"defaultRepoRoot"));
        groups
    }
    pub fn navigate(&mut self,id:&str,workspace:&str,cx:&mut Context<Self>){
        if self.sending||editor::composing(self.input.hwnd){return}
        self.finish_note();
        if self.page==Page::Settings{self.clear_settings();}
        self.page=Page::Chat;self.drawer=false;self.dismiss();self.collapsed.remove(workspace);
        self.workspace=workspace.into();
        self.tab="对话";self.detail.clear();self.detail_tag.clear();self.detail_loading=false;self.detail_error.clear();self.detail_messages.clear();
        self.options=Value::Null;self.expanded.clear();
        self.switch(id.into(),cx);
        if let Some(native)=id.strip_prefix("dsh:"){
            self.load_detail("会话记录",native,cx);
        }
    }
    pub fn load_detail(&mut self,tab:&'static str,id:&str,cx:&mut Context<Self>){
        self.tab=tab;self.status.clear();self.detail.clear();self.detail_tag.clear();self.detail_loading=false;self.detail_error.clear();self.detail_messages.clear();
        if tab=="变更"||tab=="会话记录"{
            let (kind,endpoint)=if tab=="变更"{("diff",path("tasks",id,"diff"))}else{("transcript",path("dsh/sessions",id,"transcript"))};
            let tag=format!("{kind}:{}:{id}",self.generation);
            self.detail_tag=tag.clone();
            self.detail_loading=true;
            self.request(&tag,"GET",&endpoint,Value::Null);
        }
        cx.notify();
    }
    pub fn choices(&self)->Vec<Choice>{
        let query=editor::text(self.edit.hwnd).trim().to_lowercase();
        use Command::*;
        let mut items=vec![Choice("快捷切换","whale","ChaoBot 主管家".into(),"自然语言交代任务与追问".into(),Session("chaobot".into(),String::new()))];
        let groups=self.groups();
        for (name,path) in &groups{
            items.push(Choice("新建会话","plus",format!("在 {name} 新建会话"),path.clone(),Session(format!("new:{path}"),path.clone())));
        }
        for (name,path) in &groups{
            if let Some(task)=self.tasks.iter().find(|t|t.repo_root.eq_ignore_ascii_case(path)&&!t.archived){
                items.push(Choice("继续最近会话","folder",format!("{name} · {}",task.title),path.clone(),Session(task.id.clone(),path.clone())));
            }
        }
        for task in &self.tasks {
            items.push(Choice(if task.archived{"已归档"}else{"已有会话"},"penguin",task.title.clone(),format!("{} · {} · {}",task.id,task.project_name,task.label()),Session(task.id.clone(),task.repo_root.clone())));
        }
        for s in &self.sessions{
            items.push(Choice("DSH 桌面端","penguin",field(s,"title").into(),field(s,"cwd").into(),Session(format!("dsh:{}",field(s,"id")),field(s,"cwd").into())));
        }
        for (group,icon,title,subtitle,cmd) in [
            ("设置与外观","settings","打开设置","大模型 / 企业微信 / DSH 桌面端 / 安全审批与诊断",Settings("model")),
            ("设置与外观","sun",if self.theme.dark(){"切换为暖纸护眼浅色"}else{"切换为暖墨护眼深色"},"切换护眼配色主题",Theme),
            ("设置与外观","sparkles","打开 4 步开箱配置向导","重新检查大模型、企微、DSH 与安全审批",Settings("wizard")),
            ("工作台","panels-top-left","今日总览","任务进度、审批与动态",Today),
            ("工作台","calendar-clock","例行任务","管理巡检与执行记录",Routines),
            ("系统","refresh-cw","刷新本机后端连接","重新检查 127.0.0.1 服务状态",Refresh),
            ("系统","power","退出 ChaoBot 和后台","停止本机服务并清除未发送的草稿",Quit)
        ]{items.push(Choice(group,icon,title.into(),subtitle.into(),cmd));}
        items.retain(|item|query.is_empty()||format!("{} {} {}",item.0,item.2,item.3).to_lowercase().contains(&query));
        items
    }
    pub fn dismiss(&mut self){
        self.finish_note();
        self.overlay=None;self.edit.visible(false);editor::set_text(self.edit.hwnd,"");self.edit.password(false);
    }
    pub fn finish_note(&mut self){
        if let Some(id)=self.editing_note.take(){
            let text=editor::text(self.edit.hwnd);
            if text.trim().is_empty(){self.approval_notes.remove(&id);}else{self.approval_notes.insert(id,text);}
            self.edit.visible(false);
            editor::set_text(self.edit.hwnd,"");
        }
    }
    pub fn edit_note(&mut self,id:String,cx:&mut Context<Self>){
        self.finish_note();
        let value=self.approval_notes.get(&id).cloned().unwrap_or_default();
        self.editing_note=Some(id);
        self.edit.password(false);
        editor::set_text(self.edit.hwnd,&value);
        self.edit.visible(true);
        self.edit.focus();
        cx.notify();
    }
    pub fn close(&mut self,cx:&mut Context<Self>){
        if self.editing_note.is_some(){
            self.finish_note();
            if self.page==Page::Chat{self.input.visible(true);self.input.focus();}
            return cx.notify();
        }
        if self.overlay.is_some(){self.dismiss();}
        else if self.drawer{self.drawer=false;}
        else{
            if self.page==Page::Settings{self.clear_settings();self.page=self.prev;}
            else{self.page=Page::Chat;}
        }
        if self.page==Page::Chat&&self.overlay.is_none(){
            self.input.visible(true);self.input.focus();
        }
        cx.notify();
    }
    pub fn prompt(&mut self,overlay:Overlay,cx:&mut Context<Self>){
        self.finish_note();
        self.drawer=false;
        self.input.visible(false);
        self.selected=0;self.menu_scroll.scroll_to_item(0);
        let mut value=String::new();
        let editable=matches!(&overlay,Overlay::Search|Overlay::Field(..));
        if let Overlay::Field(key,secret)=&overlay{value=self.field_value(key);self.edit.password(*secret);}
        self.overlay=Some(overlay);
        editor::set_text(self.edit.hwnd,&value);
        self.edit.visible(editable);
        if editable{self.edit.focus();self.edit.select_all();}
        cx.notify();
    }
    pub fn accept_field(&mut self,cx:&mut Context<Self>){
        if editor::composing(self.edit.hwnd){return}
        if let Some(Overlay::Field(key,_))=&self.overlay{
            self.fields.insert(key.clone(),editor::text(self.edit.hwnd));
        }
        self.close(cx);
    }
    pub fn key(&mut self,key:u32,window:&mut Window,cx:&mut Context<Self>){
        if self.editing_note.is_some() && matches!(key,13|27){
            self.finish_note();
            if self.page==Page::Chat{self.input.visible(true);self.input.focus();}
            cx.notify();
            return;
        }
        match key{
            27=>self.close(cx),
            75 if self.overlay.is_none()&&self.page!=Page::Settings=>self.prompt(Overlay::Search,cx),
            13 if matches!(self.overlay,Some(Overlay::Field(..)))=>self.accept_field(cx),
            13|38|40 if matches!(self.overlay,Some(Overlay::Search))=>{
                let items=self.choices();let count=items.len();
                if count==0{return}
                if key==13{
                    if let Some(item)=items.get(self.selected){self.execute(item.4.clone(),false,window,cx);}
                }else{
                    self.selected=(self.selected+if key==38{count-1}else{1})%count;
                    self.menu_scroll.scroll_to_item(self.selected);cx.notify();
                }
            }
            _=>{}
        }
    }
    pub fn execute(&mut self,cmd:Command,confirmed:bool,window:&mut Window,cx:&mut Context<Self>){
        use Command::*;
        self.dismiss();self.drawer=false;self.status.clear();
        match cmd {
            Session(id,path)=>self.navigate(&id,&path,cx),
            Today=>self.page=Page::Today,
            Routines=>self.open_routines(cx),
            Settings(tab)=>{self.prev=self.page; self.open_settings(tab,cx);}
            Theme=>self.toggle_theme(cx),
            Refresh=>{self.request("config","GET","/api/config",Value::Null);self.switch(self.session.clone(),cx);}
            Quit if !confirmed=>self.prompt(Overlay::Confirm("停止本机后台？所有未发送的草稿将丢失。".into(),Quit),cx),
            Quit=>{
                if client::desktop().and_then(|mut c|c.arg("--quit").spawn().map_err(|e|e.to_string())).is_ok(){window.remove_window();}
                else{self.status="未能启动退出命令".into();}
            }
            Task(id,action,attempt)=>{
                if !confirmed && matches!(action,"cleanup_worktree"|"cancel"|"retry"|"resume"){
                    let label=match action{"cleanup_worktree"=>"清理工作树","cancel"=>"停止本机任务（远端可能继续运行）",_=>"按上次提示词重新执行"};
                    self.prompt(Overlay::Confirm(format!("{label} · {id}？"),Task(id,action,attempt)),cx);
                }else{
                    self.request("control","POST",&path("tasks",&id,"control"),json!({"action":action,"attemptId":attempt}));
                }
            }
            Decide(id,decision)=>{
                let Some(_)=self.approvals.get(&id).filter(|a|a.status=="pending")else{self.status="审批状态已变化，请刷新".into();return cx.notify()};
                let note=self.approval_notes.get(&id).map(|note|note.trim()).unwrap_or_default();
                let mut body=json!({"decision":decision});
                if !note.is_empty(){body["note"]=json!(note);}
                self.request("decision","POST",&path("approvals",&id,"decision"),body);
            }
        }
        if self.page==Page::Chat&&self.overlay.is_none(){self.input.visible(true);self.input.focus();}
        else{window.focus(&self.focus,cx);}
        cx.notify();
    }
    pub fn toggle_theme(&mut self,cx:&mut Context<Self>){
        self.theme=crate::view::Theme::new(!self.theme.dark());
        if let Err(_)=self.theme.save(){self.status="本次已切换，未能储存主题偏好".into();}
        cx.notify()
    }
}
impl crate::feed::Task{
    pub fn label(&self)->&str{match self.status.as_str(){
        "queued"=>"排队中","running"=>"执行中","waiting_input"=>"待回答","waiting_approval"=>"待审批","paused"=>"已暂停","completed"=>"已完成","cancelled"=>"已取消","failed"=>"失败",other=>other
    }}
}
