use super::question_form::QuestionForm;
use serde_json::Value;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

tokio::task_local! {
    pub(super) static ORIGIN: Route;
}

#[derive(Clone)]
pub(super) struct Route {
    pub inbox: Arc<Mutex<Inbox>>,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct EventKey {
    pub bridge: u64,
    pub client: String,
    pub event: String,
}

struct Pending {
    key: EventKey,
    task: String,
    message: String,
    code: String,
    form: QuestionForm,
    submitting: bool,
}

#[derive(Default)]
pub(super) struct Inbox {
    pending: Vec<Pending>,
    last_closed: Option<Instant>,
    next_code: u32,
}

pub(super) enum Response {
    Text(String),
    Submit {
        key: EventKey,
        task: String,
        value: Value,
    },
}

impl Route {
    pub fn insert(&self, task: &str, key: EventKey, form: QuestionForm) {
        let mut inbox = self.inbox.lock().unwrap();
        inbox.next_code += 1;
        let code = format!("Q{}", inbox.next_code);
        inbox.pending.push(Pending {
            key,
            task: task.into(),
            message: self.message.clone(),
            code,
            form,
            submitting: false,
        });
    }

    pub fn remove(&self, key: &EventKey) -> bool {
        let mut inbox = self.inbox.lock().unwrap();
        let Some(i) = inbox
            .pending
            .iter()
            .position(|p| p.message == self.message && &p.key == key)
        else {
            return false;
        };
        inbox.pending.remove(i);
        inbox.last_closed = Some(Instant::now());
        true
    }

    pub fn notice(&self, task: &str) -> Option<(String, String)> {
        let inbox = self.inbox.lock().unwrap();
        let p = inbox
            .pending
            .iter()
            .find(|p| p.message == self.message && p.task == task && !p.submitting)?;
        Some((p.code.clone(), inbox.prompt(p)))
    }

    pub fn is_alive(&self, task: &str, code: &str) -> bool {
        let inbox = self.inbox.lock().unwrap();
        inbox
            .pending
            .iter()
            .any(|p| p.message == self.message && p.task == task && p.code == code)
    }
}

fn numbered(text: &str) -> bool {
    text.chars().any(|c| c.is_ascii_digit())
        && text
            .chars()
            .all(|c| c.is_ascii_digit() || c.is_whitespace() || matches!(c, ',' | '，' | '、'))
}

impl Inbox {
    fn recent(&self) -> bool {
        self.last_closed
            .is_some_and(|t| t.elapsed() < Duration::from_secs(60))
    }

    fn prompt(&self, p: &Pending) -> String {
        let mut s = format!("{} · {} 等你回答\n{}", p.task, p.code, p.form.prompt());
        if self.pending.len() > 1 || self.recent() {
            s.push_str(&format!("\n请在回答前加题号「{} 」以免答错题。", p.code));
        }
        s
    }

    pub fn respond(&mut self, text: &str, progress: bool, workspace: bool) -> Option<Response> {
        use Response::Text;
        let mut parts = text.splitn(2, char::is_whitespace);
        let head = parts.next()?.to_ascii_uppercase();
        let tagged = head
            .strip_prefix('Q')
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
        let expired = || Text("没有对应的待答问题，可能已结束或已在其他端处理。".into());
        if self.pending.is_empty() {
            return (tagged || (!workspace && numbered(text))).then(expired);
        }
        if progress {
            let prompts: Vec<_> = self
                .pending
                .iter()
                .filter(|p| !p.submitting)
                .map(|p| self.prompt(p))
                .collect();
            return Some(Text(if prompts.is_empty() {
                "回答已发送，正在等待 DSH 确认。".into()
            } else {
                prompts.join("\n\n")
            }));
        }
        let index = if tagged {
            let Some(i) = self.pending.iter().position(|p| p.code == head) else {
                return Some(expired());
            };
            i
        } else {
            if matches!(text, "取消" | "算了" | "不用了") {
                return (!workspace).then(|| Text("请在 DSH 桌面端取消当前问题或任务。".into()));
            }
            if matches!(text, "结果" | "查看结果" | "任务结果")
                || [
                    "继续：",
                    "继续:",
                    "继续 ",
                    "派单：",
                    "派单:",
                    "派单 ",
                    "结果 ",
                ]
                .iter()
                .any(|s| text.starts_with(s))
            {
                return None;
            }
            let is_answer = numbered(text)
                || text.starts_with("其他")
                || self.pending.iter().any(|p| p.form.accepts_text());
            if workspace && !is_answer {
                return None;
            }
            if workspace || self.pending.len() > 1 || self.recent() {
                let codes = self
                    .pending
                    .iter()
                    .map(|p| format!("{} {}", p.code, p.task))
                    .collect::<Vec<_>>()
                    .join("，");
                let hint = if workspace {
                    "。选工作区请回复「确认 本次确认码 编号」"
                } else {
                    ""
                };
                return Some(Text(format!(
                    "请带题号回复，例如「{} 2」。待答 {codes}{hint}",
                    self.pending[0].code
                )));
            }
            0
        };
        let body = if tagged {
            parts.next().unwrap_or("").trim()
        } else {
            text
        };
        let p = &self.pending[index];
        if p.submitting {
            return Some(Text("这道题正在提交，请勿重复回答。".into()));
        }
        if body.is_empty() {
            return Some(Text(self.prompt(p)));
        }
        let mut form = p.form.clone();
        Some(match form.reply(body) {
            Err(reason) => Text(format!("{reason}\n{}", self.prompt(p))),
            Ok(None) => {
                self.pending[index].form = form;
                Text(self.prompt(&self.pending[index]))
            }
            Ok(Some(value)) => {
                let p = &mut self.pending[index];
                p.submitting = true;
                Response::Submit {
                    key: p.key.clone(),
                    task: p.task.clone(),
                    value,
                }
            }
        })
    }

    pub fn finish(&mut self, key: &EventKey, success: bool) -> bool {
        let Some(i) = self.pending.iter().position(|p| &p.key == key) else {
            return false;
        };
        if success {
            self.pending.remove(i);
            self.last_closed = Some(Instant::now());
        } else {
            self.pending[i].submitting = false;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ask(route: &Route, id: &str) -> EventKey {
        let key = EventKey {
            bridge: 1,
            client: "desktop".into(),
            event: id.into(),
        };
        let form = QuestionForm::parse(&json!({"questions":[{"id":"title","question":"标题？"}]}))
            .unwrap();
        route.insert(id, key.clone(), form);
        key
    }

    fn route() -> Route {
        Route {
            inbox: Default::default(),
            message: "phone".into(),
        }
    }

    #[test]
    fn parallel_questions_and_workspace_numbers_require_an_explicit_target() {
        let route = route();
        let a = ask(&route, "t-1");
        assert!(
            matches!(route.inbox.lock().unwrap().respond("2",false,true),Some(Response::Text(s)) if s.contains("工作区"))
        );
        let b = ask(&route, "t-2");
        let mut inbox = route.inbox.lock().unwrap();
        assert!(
            matches!(inbox.respond("标题",false,false),Some(Response::Text(s)) if s.contains("Q1") && s.contains("Q2"))
        );
        assert!(
            matches!(inbox.respond("q2 分享",false,true),Some(Response::Submit{key,value,..}) if key==b && value["answers"][0]["custom"]=="分享")
        );
        assert!(matches!(
            inbox.respond("Q2 重复", false, false),
            Some(Response::Text(_))
        ));
        assert!(inbox.finish(&b, false));
        assert!(
            matches!(inbox.respond("Q2 重答",false,false),Some(Response::Submit{key,..}) if key==b)
        );
        assert!(inbox.finish(&b, true));
        assert!(
            matches!(inbox.respond("2",false,false),Some(Response::Text(s)) if s.contains("Q1"))
        );
        assert!(
            matches!(inbox.respond("Q1 2",false,false),Some(Response::Submit{key,..}) if key==a)
        );
    }

    #[test]
    fn only_original_connection_can_close_and_late_replies_cannot_dispatch() {
        let route = route();
        let key = ask(&route, "t-1");
        assert!(!route.remove(&EventKey {
            bridge: 2,
            ..key.clone()
        }));
        assert!(route.notice("t-1").is_some());
        assert!(route.remove(&key));
        assert!(route.notice("t-1").is_none());
        let mut inbox = route.inbox.lock().unwrap();
        for text in ["2", "Q1 标题"] {
            assert!(
                matches!(inbox.respond(text,false,false),Some(Response::Text(s)) if s.contains("已结束"))
            );
        }
        assert!(inbox.respond("进度", true, false).is_none());
    }
}
