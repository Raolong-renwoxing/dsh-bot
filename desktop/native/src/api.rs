use crate::{Chat, Page, SendState, feed::Event, client, editor, feed::Task};
use gpui::Context;
use serde_json::{Value,json};
use std::{io::Read,thread,time::Duration};
use reqwest::{Url,blocking::Client,redirect,retry};

pub fn path(prefix:&str,id:&str,action:&str)->String{
    let mut url=Url::parse("http://127.0.0.1:8787/api").unwrap();
    url.path_segments_mut().unwrap().extend(prefix.split('/')).push(id).push(action);
    url.path().to_string()
}
fn run(method:&str,path:&str,body:Value)->Result<Value,String>{
    if !path.starts_with("/api/"){return Err("无效的本机接口".into());}
    client::ensure_background()?;
    let http=Client::builder().no_proxy().redirect(redirect::Policy::none()).retry(retry::never())
        .timeout(Duration::from_secs(if path.ends_with("/transcript"){70}else{22})).build().map_err(|_|"无法初始化本机连接")?;
    let mut request=http.request(method.parse().map_err(|_|"无效请求")?,format!("http://127.0.0.1:8787{path}"))
        .header("X-ChaoBot-Client",env!("CARGO_PKG_NAME"));
    if !body.is_null(){request=request.json(&body);}
    let failed=if method=="GET"{"本机请求失败，请刷新"}else{"送达未知，请先刷新核对，避免重复操作"};
    let response=request.send().map_err(|error|{
        if method=="GET"{
            "本机请求失败，请刷新"
        }else if error.is_timeout(){
            "请求超时，消息可能已送达。请先核对状态，避免重复派单。"
        }else if error.is_connect(){
            "无法连接本机后台，未发送。请确认后台运行后重试。"
        }else{
            "与本机后端通信中断，无法确认是否送达。请先核对状态，避免重复操作。"
        }
    })?;
    let status=response.status();
    let data:Value=serde_json::from_reader(response.take(16*1024*1024)).map_err(|_|{
        if method=="GET"{failed}else{"后台回执无法解析，送达未知，请先核对状态，避免重复操作。"}
    })?;
    if !status.is_success(){
        let fallback=if method=="GET"{failed}else{"本机服务拒收该请求，草稿已保留"};
        return Err(data["message"].as_str().or_else(||data["error"].as_str()).unwrap_or(fallback).into())
    }
    Ok(data)
}
pub fn receipt_is_unknown(error:&str)->bool{
    error.contains("送达未知")||error.contains("请求超时")||error.contains("通信中断")||error.contains("回执无法解析")
}
pub fn field<'a>(v:&'a Value,k:&str)->&'a str {v[k].as_str().unwrap_or_default()}
fn transcript_rows(data:&Value)->Vec<(String,String,Vec<crate::history::Block>)>{
    data["messages"].as_array().into_iter().flatten().filter_map(|message|{
        let role=field(message,"role").to_string();
        let raw=field(message,"content");
        let content=match role.as_str(){
            "user"=>raw.to_owned(),
            "assistant"=>crate::history::visible_reply(raw),
            _=>return None,
        };
        (!content.is_empty()).then(||{
            let blocks=if role=="user"{Vec::new()}else{crate::history::layout(&content)};
            (role,content,blocks)
        })
    }).collect()
}

impl Chat {
    pub fn refresh_sessions(&mut self) {
        self.session_request += 1;
        self.request(&format!("sessions:{}", self.session_request),"GET","/api/dsh/sessions",Value::Null);
    }
    pub fn dsh_archived(&self, task:&Task)->bool {
        task.native_session_id.as_deref().is_some_and(|id|crate::workspaces::archived(&self.bridge,id))
    }
    pub fn task_owner(&self, task:&Task)->Option<&str>{
        let id=task.native_session_id.as_deref()?;
        crate::workspaces::owner(&self.bridge,id).or_else(||
            self.sessions.iter().find(|s|s["id"]==id).and_then(|s|s["cwd"].as_str()))
    }
    pub fn request(&mut self,tag:&str,method:&str,path:&str,body:Value){
        let write=method!="GET";
        if write && self.busy {return;}
        if write { self.busy=true; }
        let (tag,method,path,tx)=(tag.to_string(),method.to_string(),path.to_string(),self.tx.clone());
        thread::spawn(move||{
            let result=run(&method,&path,body);
            let _=tx.send_blocking(Event::Response(tag,write,result));
        });
    }
    pub fn active(&self)->Option<&Task>{self.tasks.iter().find(|t|t.id==self.session)}
    pub fn blocked(&self)->bool{
        self.approvals.values().any(|a|a.task==self.session&&a.status=="pending"&&self.session!="chaobot")||
        self.active().is_some_and(|t| t.archived||self.dsh_archived(t)||t.needs_review||matches!(t.status.as_str(),"queued"|"running"|"waiting_approval"|"waiting_input"))
        || self.session.strip_prefix("dsh:").is_some_and(|id|crate::workspaces::archived(&self.bridge,id))
        ||self.sessions.iter().any(|s|s["active"]==true&&self.session.strip_prefix("dsh:")==s["id"].as_str()&&s["id"].is_string())
    }
    pub fn submit(&mut self,cx:&mut Context<Self>){
        if self.page!=Page::Chat||self.overlay.is_some()||self.sending||!self.connected||self.gap||self.blocked()||editor::composing(self.input.hwnd){return;}
        let text=editor::text(self.input.hwnd);
        let text=text.trim();
        if text.is_empty(){self.input.focus();return;}
        let id=self.session.clone();
        let mut body=json!({"content":text,"stream":id=="chaobot"});
        let mut route=path("sessions",&id,"messages");
        if id.starts_with("new:")||id.starts_with("dsh:"){
            let native=id.strip_prefix("dsh:");
            let target=crate::workspaces::execution_path(&self.sessions,native,&self.workspace);
            if target.is_empty(){
                self.send_states.insert(id,SendState::Rejected("缺少目标工作区，请先核对路径".into()));
                return cx.notify()
            }
            body=json!({"worker":"dsh","prompt":text,"repoRoot":target,"isolateWorktree":native.is_none()&&self.config["safety"]["isolateWorktreesByDefault"]!=false});
            if let Some(native)=native{body["nativeSessionId"]=json!(native);}
            route="/api/tasks".into();
        }else if id!="chaobot" && self.active().is_none(){return;}
        if id!="chaobot"&&!self.options.is_null(){body["dshOptions"]=self.options.clone();}
        self.input.read_only(true);self.sending=true;self.status.clear();
        self.send_states.insert(id.clone(),SendState::Sending);
        let tx=self.tx.clone();
        thread::spawn(move||{
            let result=run("POST",&route,body).and_then(|v|{
                if v["ok"]==true || v["id"].is_string(){Ok(v)}
                else {Err(v["message"].as_str().unwrap_or("后台未接收消息，已保留草稿").into())}
            });
            let _=tx.send_blocking(Event::Receipt(id,result));
        });
        cx.notify()
    }
    pub fn response(&mut self,tag:&str,result:Result<Value,String>,cx:&mut Context<Self>){
        if let Some(seq)=tag.strip_prefix("sessions:") {
            if seq.parse::<u64>().ok()!=Some(self.session_request) {return;}
        }
        if tag.starts_with("settings")&&!matches!(self.page,Page::Settings|Page::Routines){return;}
        if tag.starts_with("diff:")||tag.starts_with("transcript:"){
            if tag!=self.detail_tag{return;}
        }
        let mut data=match result{
            Ok(v)=>v,Err(e)=>{
                if tag.starts_with("diff:")||tag.starts_with("transcript:"){
                    self.detail_loading=false;
                    self.detail_error=e;
                }else{
                    self.status=e;
                }
                cx.notify();
                return;
            }
        };
        match tag{
            "config"=>{data["tools"]["dshBridgeToken"]=Value::Null;self.config=data;},
            s if s.starts_with("sessions:")=>{
                if data["ok"]!=true {
                    if let Some(e)=data["error"].as_str(){self.status=e.into();}
                    return cx.notify();
                }
                self.sessions=data["sessions"].as_array_mut().map(std::mem::take).unwrap_or_default();
                let archived=data["archivedSessionIds"].as_array();
                self.sessions.retain(|s|s["id"].is_string()&&!archived.is_some_and(|ids|ids.contains(&s["id"]))&&s["isSubagent"]!=true);
                if let Some(id)=self.session.strip_prefix("dsh:") {
                    if let Some(s)=self.sessions.iter().find(|s|s["id"]==id){
                        self.workspace=s["workspacePath"].as_str().unwrap_or_else(||field(s,"cwd")).to_string();
                    }
                }
            }
            "options"=>self.catalog=data,
            "decision" if data["alreadyResolved"]==true=>self.status="审批已由其他端处理".into(),
            "control"=>{if data["archived"]==true && data["id"]==self.session{ self.navigate("chaobot","",cx); }}
            s if s.starts_with("settings")=>self.settings_response(s,data,cx),
            s if s.starts_with("diff:")=>{
                self.detail_loading=false;
                self.detail_error.clear();
                if self.active().is_some_and(|t|data["id"]==t.id && data["updatedAt"]==t.updated_at && data["attemptId"].as_str()==t.attempt_id.as_deref()){
                    self.detail=field(&data,"diffPatch").into();
                }else{self.detail_error="任务版本已变化，请刷新后重试".into();}
            }
            s if s.starts_with("transcript:")=>{
                self.detail_loading=false;
                self.detail_error.clear();
                self.detail=crate::history::visible_reply(field(&data,"transcript"));
                if data["ok"]==false{
                    self.detail_error=field(&data,"error").into();
                    if self.detail_error.is_empty(){self.detail_error="读取 DSH 会话记录失败".into();}
                }
                if data["messages"].is_array(){
                    self.detail_messages=transcript_rows(&data);
                    if data["messages"].as_array().is_some_and(|items|!items.is_empty()) {
                        self.detail=self.detail_messages.iter().map(|(role,content,_)|{
                            let label=if role=="user"{"用户"}else{"DSH"};
                            format!("**{label}**\n\n{content}")
                        }).collect::<Vec<_>>().join("\n\n");
                    }
                }
            }
            _=>{}
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use crate::SendState;

    #[test]
    fn segment_escaping(){assert_eq!(super::path("dsh/sessions","a/b?#","transcript"),"/api/dsh/sessions/a%2Fb%3F%23/transcript");}
    #[test]
    fn receipt_failures_keep_timeout_and_uncertain_delivery_separate_from_rejection(){
        assert!(super::receipt_is_unknown("请求超时，消息可能已送达。请先核对状态，避免重复派单。"));
        assert!(super::receipt_is_unknown("与本机后端通信中断，无法确认是否送达。请先核对状态，避免重复操作。"));
        assert!(super::receipt_is_unknown("后台回执无法解析，送达未知，请先核对状态，避免重复操作。"));
        assert!(!super::receipt_is_unknown("无法连接本机后台，未发送。请确认后台运行后重试。"));
        assert!(!super::receipt_is_unknown("消息内容不能为空"));
        assert_eq!(SendState::default(),SendState::Idle);
    }
    #[test]
    fn transcript_rows_keep_literal_user_text_and_render_markdown_for_assistant(){
        let rows=super::transcript_rows(&serde_json::json!({"messages":[
            {"role":"user","content":"- **原样**"},
            {"role":"assistant","content":"<think>PRIVATE</think>## 标题\n- 项目"},
            {"role":"tool","content":"PRIVATE"},
            {"role":"system","content":""}
        ]}));
        assert_eq!(rows.len(),2);
        assert!(rows[0].2.is_empty());
        assert_eq!(rows[1].2[0].kind,crate::history::Kind::Heading(2));
        assert_eq!(rows[1].2[1].kind,crate::history::Kind::Bullet);
    }
}
