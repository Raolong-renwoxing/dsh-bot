use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashSet;

const DESKTOP: &str = "请在 DSH 桌面端查看并处理这个问题。";
const MAX_PROMPT_BYTES: usize = 3000;

#[derive(Debug, Clone)]
pub(super) struct QuestionForm {
    questions: Vec<Question>,
    answers: Vec<Value>,
    timed: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Question {
    id: String,
    question: String,
    #[serde(default)]
    header: String,
    #[serde(default)]
    detail: String,
    #[serde(default)]
    options: Vec<Choice>,
    #[serde(default)]
    multi_select: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Choice {
    label: String,
    #[serde(default)]
    description: String,
}

fn sensitive(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let compact = lower.replace([' ', '-', '_', '\r', '\n', '\t'], "");
    [
        "密码",
        "密钥",
        "秘钥",
        "私钥",
        "口令",
        "令牌",
        "验证码",
        "助记词",
        "password",
        "passphrase",
        "apikey",
        "accesskey",
        "privatekey",
        "credential",
        "secret",
        "token",
        "bearer",
        "cookie",
        "githubpat",
    ]
    .iter()
    .any(|key| compact.contains(key))
        || lower.contains("ghp_")
        || lower.contains("<@")
        || lower
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '-')
            .any(|word| word.starts_with("sk-") && word.len() > 8)
}

impl QuestionForm {
    pub(super) fn parse(request: &Value) -> Result<Self, &'static str> {
        let has_item_intent = request["questions"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item.get("intent").is_some()));
        if request.get("intent").is_some() || has_item_intent {
            return Err(DESKTOP);
        }
        let questions = Vec::<Question>::deserialize(&request["questions"]).map_err(|_| DESKTOP)?;
        if questions.is_empty() {
            return Err(DESKTOP);
        }
        let mut ids = HashSet::new();
        for q in &questions {
            let mut labels = HashSet::new();
            if q.id.trim().is_empty()
                || q.id.len() > MAX_PROMPT_BYTES
                || !ids.insert(q.id.trim())
                || q.question.trim().is_empty()
                || q.options.iter().any(|opt| {
                    opt.label.trim().is_empty()
                        || opt.label.contains(['\r', '\n'])
                        || !labels.insert(opt.label.trim())
                })
            {
                return Err(DESKTOP);
            }
            let prompt = q.prompt();
            if prompt.len() > MAX_PROMPT_BYTES || sensitive(&prompt) || sensitive(&q.id) {
                return Err(DESKTOP);
            }
        }
        let timed = request["wait"]["timed"].as_bool() == Some(true)
            || request.get("timeout").is_some_and(|v| !v.is_null())
            || request.get("timeoutMs").is_some_and(|v| !v.is_null());
        Ok(Self {
            questions,
            answers: Vec::new(),
            timed,
        })
    }

    pub(super) fn prompt(&self) -> String {
        let index = self.answers.len();
        let Some(q) = self.questions.get(index) else {
            return "这组问题已答完。".into();
        };
        let mut text = if self.questions.len() == 1 {
            q.prompt()
        } else {
            format!(
                "第 {}/{} 题 · {}",
                index + 1,
                self.questions.len(),
                q.prompt()
            )
        };
        if self.timed {
            text.push_str("\n本题有时限，超时将自动结束。");
        }
        text
    }

    pub(super) fn accepts_text(&self) -> bool {
        self.questions
            .get(self.answers.len())
            .is_some_and(|q| q.options.is_empty())
    }

    pub(super) fn reply(&mut self, text: &str) -> Result<Option<Value>, String> {
        let q = self
            .questions
            .get(self.answers.len())
            .ok_or("这组问题已答完。")?;
        let text = text.trim();
        if text.is_empty() {
            return Err("请填写回答。".into());
        }
        if text.len() > 3800 || sensitive(text) {
            return Err(DESKTOP.into());
        }
        let custom = if q.options.is_empty() {
            Some(text)
        } else {
            text.strip_prefix("其他")
                .and_then(|s| s.strip_prefix(char::is_whitespace))
                .map(str::trim)
        };
        let answer = if let Some(custom) = custom {
            json!({"id":q.id, "selected":[], "custom":custom})
        } else {
            let mut selected = Vec::<&str>::new();
            for n in text.split([',', '，', '、']).map(str::trim) {
                let choice = n
                    .parse::<usize>()
                    .ok()
                    .filter(|_| !n.starts_with(['+', '0']))
                    .and_then(|index| index.checked_sub(1))
                    .and_then(|index| q.options.get(index))
                    .ok_or("请回复题目中的选项编号。")?;
                if !selected.is_empty() && !q.multi_select {
                    return Err("这道题只能选一项。".into());
                }
                if selected.contains(&choice.label.as_str()) {
                    return Err("同一个编号只需选一次。".into());
                }
                selected.push(&choice.label);
            }
            json!({"id":q.id, "selected":selected})
        };
        self.answers.push(answer);
        Ok((self.answers.len() == self.questions.len()).then(|| json!({"answers":self.answers})))
    }
}

impl Question {
    fn prompt(&self) -> String {
        let mut lines = Vec::new();
        for part in [&self.header, &self.question, &self.detail] {
            if !part.trim().is_empty() {
                lines.push(part.trim().to_string());
            }
        }
        for (i, opt) in self.options.iter().enumerate() {
            let mut line = format!("{}. {}", i + 1, opt.label.trim());
            if !opt.description.trim().is_empty() {
                line.push_str(" · ");
                line.push_str(opt.description.trim());
            }
            lines.push(line);
        }
        let hint = if self.options.is_empty() {
            "直接回复文字即可。"
        } else if self.multi_select {
            "可多选，编号用逗号隔开。也可回复「其他 自填内容」。"
        } else {
            "回复一个编号，或回复「其他 自填内容」。"
        };
        lines.push(hint.into());
        lines.join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn format_question() -> Value {
        json!({"id":"format", "question":"用哪种格式？", "options":[
            {"label":"PDF"}, {"label":"Markdown", "description":"方便编辑"}
        ]})
    }

    #[test]
    fn invalid_choice_does_not_advance_or_submit() {
        let mut form = QuestionForm::parse(&json!({"questions":[format_question()]})).unwrap();
        assert!(form.prompt().contains("2. Markdown · 方便编辑"));
        for invalid in ["", "0", "3", "+1", "1,2", "其他", "同意"] {
            assert!(form.reply(invalid).is_err());
        }
        assert_eq!(
            form.reply("2").unwrap(),
            Some(json!({"answers":[{"id":"format","selected":["Markdown"]}]}))
        );
        assert!(form.reply("1").is_err());

        let timed_form = QuestionForm::parse(&json!({
            "questions":[format_question()],
            "wait":{"callId":"call-1","timed":true}
        }))
        .unwrap();
        assert!(timed_form.prompt().contains("有时限"));
        let blocking_deadline = QuestionForm::parse(&json!({
            "questions":[format_question()],
            "timeout":{"id":"to-1"}
        }))
        .unwrap();
        assert!(blocking_deadline.prompt().contains("有时限"));
    }

    #[test]
    fn sends_one_batch_in_request_order() {
        let mut form = QuestionForm::parse(&json!({"questions":[
            {"id":"parts","question":"包含哪些内容？","multiSelect":true,"options":[
                {"label":"结论"},{"label":"日志"},{"label":"建议"}
            ]},
            format_question(),
            {"id":"name","question":"报告叫什么名字？"}
        ]}))
        .unwrap();
        assert!(!form.accepts_text());
        assert!(form.reply("1,1").is_err());
        assert_eq!(form.reply("1， 3").unwrap(), None);
        assert!(form.prompt().contains("第 2/3 题"));
        assert_eq!(form.reply("其他 纯文本").unwrap(), None);
        assert!(form.accepts_text());
        assert_eq!(
            form.reply("周报").unwrap(),
            Some(json!({"answers":[
                {"id":"parts","selected":["结论","建议"]},
                {"id":"format","selected":[],"custom":"纯文本"},
                {"id":"name","selected":[],"custom":"周报"}
            ]}))
        );
    }

    #[test]
    fn one_unsafe_or_ambiguous_item_keeps_the_whole_batch_on_desktop() {
        for request in [json!(null), json!({"questions":[]})] {
            assert_eq!(QuestionForm::parse(&request).unwrap_err(), DESKTOP);
        }
        for item in [
            json!({"id":"b","question":"确认？","intent":{"kind":"approval"}}),
            json!({"id":"b","question":"确认？","intent":{"kind":"plan-review"}}),
            json!({"id":"b","question":"确认？","intent":{"kind":"unknown"}}),
            json!({"id":"b","question":"输入 API_KEY"}),
            json!({"id":"b","question":"确认？","detail":"sk-sample-12345"}),
            json!({"id":"b","question":"选择","options":[{"label":"A","description":"密码"}]}),
            json!({"id":"b","question":"选择","options":[{"label":"A"},{"label":"A"}]}),
            json!({"id":"b","question":"问".repeat(1300)}),
            json!({"id":"b","question":"  "}),
            json!({"question":"缺少题号"}),
            format_question(),
        ] {
            let request = json!({"questions":[format_question(),item]});
            assert_eq!(QuestionForm::parse(&request).unwrap_err(), DESKTOP);
        }
    }
}
