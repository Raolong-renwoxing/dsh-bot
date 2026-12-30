use crate::{api::field, feed::Task};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

pub enum Row<'a> {
    Task(&'a Task),
    Native(&'a Value),
}

pub struct Group<'a> {
    pub name: String,
    pub qualifier: Option<String>,
    pub path: String,
    pub rows: Vec<Row<'a>>,
}

pub fn key(path: &str) -> String {
    path.trim()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_ascii_lowercase()
}

pub fn leaf(path: &str) -> &str {
    path.trim_end_matches(['\\', '/'])
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(path)
}

pub fn archived(bridge: &Value, id: &str) -> bool {
    bridge["archivedSessionIds"]
        .as_array()
        .is_some_and(|ids| ids.iter().any(|v| v == id))
}

pub fn caption(bridge: &Value, path: &str) -> String {
    let Some(spaces) = bridge["workspaces"].as_array() else {
        return leaf(path).into();
    };
    let normalized = key(path);
    let name = spaces
        .iter()
        .find(|w| key(field(w, "path")) == normalized)
        .map(|w| field(w, "name"))
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| leaf(path));
    if spaces
        .iter()
        .any(|w| field(w, "name").eq_ignore_ascii_case(name) && key(field(w, "path")) != normalized)
    {
        path.to_owned()
    } else {
        name.into()
    }
}

// The registered folder owns the row. An existing session may execute elsewhere.
pub fn execution_path<'a>(sessions: &'a [Value], id: Option<&str>, workspace: &'a str) -> &'a str {
    id.and_then(|id| sessions.iter().find(|s| s["id"] == id))
        .and_then(|s| s["cwd"].as_str())
        .filter(|cwd| !cwd.trim().is_empty())
        .unwrap_or(workspace)
}

pub fn owner<'a>(bridge: &'a Value, id: &str) -> Option<&'a str> {
    bridge["workspaces"].as_array()?.iter().find(|w| {
        w["sessionIds"]
            .as_array()
            .is_some_and(|ids| ids.iter().any(|v| v == id))
    })?["path"]
        .as_str()
}

pub fn groups<'a>(
    bridge: &Value,
    tasks: &'a [Task],
    sessions: &'a [Value],
    default: &str,
) -> Vec<Group<'a>> {
    let mut groups = Vec::<Group>::new();
    let mut by_path = HashMap::new();
    let mut members = HashMap::new();
    let mut add = |name: &str, path: &str, row: Option<Row<'a>>| {
        if path.trim().is_empty() {
            return;
        }
        let index = *by_path.entry(key(path)).or_insert_with(|| {
            let name = if name.is_empty() { leaf(path) } else { name };
            groups.push(Group {
                name: name.into(),
                qualifier: None,
                path: path.into(),
                rows: vec![],
            });
            groups.len() - 1
        });
        if let Some(row) = row {
            groups[index].rows.push(row);
        }
    };
    for w in bridge["workspaces"].as_array().into_iter().flatten() {
        let path = field(w, "path");
        add(field(w, "name"), path, None);
        for (pos, id) in w["sessionIds"].as_array().into_iter().flatten().enumerate() {
            if let Some(id) = id.as_str() {
                members.insert(id, (path, pos));
            }
        }
    }
    let live: HashMap<_, _> = sessions.iter().map(|s| (field(s, "id"), s)).collect();
    let path_for = |id: &str| {
        members
            .get(id)
            .map(|(path, _)| *path)
            .or_else(|| live.get(id).map(|s| field(s, "cwd")))
            .filter(|s| !s.is_empty())
    };
    let mut bound = HashSet::new();
    let mut shown = HashSet::new();
    for task in tasks {
        let id = task.native_session_id.as_deref().filter(|s| !s.is_empty());
        if let Some(id) = id {
            bound.insert(id);
        }
        if task.archived || id.is_some_and(|id| archived(bridge, id) || !shown.insert(id)) {
            continue;
        }
        if let Some(path) = id.and_then(path_for) {
            add("", path, Some(Row::Task(task)));
        } else {
            let path = if task.repo_root.is_empty() {
                &task.working_dir
            } else {
                &task.repo_root
            };
            add(&task.project_name, path, Some(Row::Task(task)));
        }
    }
    for s in sessions {
        let id = field(s, "id");
        if id.is_empty()
            || s["isSubagent"] == true
            || bound.contains(id)
            || archived(bridge, id)
            || !shown.insert(id)
        {
            continue;
        }
        if let Some(path) = path_for(id) {
            add("", path, Some(Row::Native(s)));
        }
    }
    add("", default, None);
    let mut names = HashMap::new();
    for g in &groups {
        *names.entry(g.name.to_ascii_lowercase()).or_insert(0) += 1;
    }
    for g in &mut groups {
        if names[&g.name.to_ascii_lowercase()] > 1 {
            let path = g.path.trim_end_matches(['\\', '/']);
            let parent = path
                .rsplit_once(['\\', '/'])
                .map(|(parent, _)| parent)
                .unwrap_or(path);
            g.qualifier = Some(
                if g.name.eq_ignore_ascii_case(leaf(path)) {
                    parent
                } else {
                    path
                }
                .to_owned(),
            );
        }
        g.rows.sort_by_key(|r| {
            let id = match r {
                Row::Task(t) => t.native_session_id.as_deref().unwrap_or_default(),
                Row::Native(s) => field(s, "id"),
            };
            members.get(id).map_or(usize::MAX, |(_, pos)| *pos)
        });
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn archive_and_restore_keep_native_order_and_distinct_paths() {
        let mut bridge = json!({"workspaces":[
            {"path":"C:/A/Downloads","name":"Downloads","sessionIds":["b","a"]},
            {"path":"D:/B/Downloads","name":"Downloads","sessionIds":["c"]}
        ],"archivedSessionIds":["a"]});
        let tasks = [Task {
            native_session_id: Some("a".into()),
            repo_root: "E:/stale".into(),
            ..Task::default()
        }];
        let live = [
            json!({"id":"a","cwd":"C:/A/Downloads"}),
            json!({"id":"c","cwd":"D:/runtime/tmp"}),
            json!({"id":"b"}),
        ];
        let hidden = groups(&bridge, &tasks, &live, "c:\\a\\Downloads\\");
        assert_eq!(hidden.len(), 2);
        assert_eq!(hidden[0].name, "Downloads");
        assert_eq!(hidden[0].qualifier.as_deref(), Some("C:/A"));
        assert_eq!(hidden[1].qualifier.as_deref(), Some("D:/B"));
        assert_eq!(caption(&bridge, &hidden[0].path), "C:/A/Downloads");
        assert_eq!(
            execution_path(&live, Some("c"), &hidden[1].path),
            "D:/runtime/tmp"
        );
        assert_eq!(
            execution_path(&live, Some("b"), &hidden[0].path),
            "C:/A/Downloads"
        );
        assert_eq!(
            execution_path(&live, None, &hidden[0].path),
            "C:/A/Downloads"
        );
        assert!(matches!(hidden[0].rows.as_slice(),[Row::Native(s)] if s["id"]=="b"));
        assert!(matches!(hidden[1].rows.as_slice(),[Row::Native(s)] if s["id"]=="c"));
        bridge["archivedSessionIds"] = json!([]);
        let restored = groups(&bridge, &tasks, &live, "");
        assert!(matches!(
            restored[0].rows.as_slice(),
            [Row::Native(_), Row::Task(_)]
        ));
        assert_eq!(restored.len(), 2);
    }
}
