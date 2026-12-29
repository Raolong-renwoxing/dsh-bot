use serde_json::Value;
use std::collections::{HashMap, HashSet};

fn id(row: &Value) -> Option<&str> {
    row["sessionId"]
        .as_str()
        .or_else(|| row["id"].as_str())
        .filter(|s| !s.is_empty())
}

pub(crate) fn session_rows(list: &Value) -> Option<&[Value]> {
    list.as_array()
        .or_else(|| list["items"].as_array())
        .or_else(|| list["sessions"].as_array())
        .map(Vec::as_slice)
}

pub(crate) fn subagent_catalog_items(row: &Value) -> Option<&[Value]> {
    let catalog = &row["projections"]["values"]["subagentCatalog"];
    catalog
        .as_array()
        .or_else(|| catalog["head"]["values"].as_array())
        .map(Vec::as_slice)
}

pub(crate) fn catalog_child_id(child: &Value) -> Option<&str> {
    child["childId"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| id(child))
}

pub(crate) fn session_cwd(row: &Value) -> Option<&str> {
    row["projections"]["values"]["workingDirectory"]
        .as_str()
        .filter(|v| !v.is_empty())
        .or_else(|| row["cwd"].as_str().filter(|v| !v.is_empty()))
        .or_else(|| row["projectPath"].as_str().filter(|v| !v.is_empty()))
}

pub(crate) fn is_subagent_row(row: &Value) -> bool {
    match row["origin"].as_str() {
        Some(origin) => origin == "subagent",
        None => row["projections"]["values"]["subagent"].is_object(),
    }
}

// DSH keeps finished children in the catalog. Only session/list's running
// flag indicates live work, but the catalog supplies missing parent links.
pub fn has_running_descendants(list: &Value, root: &str) -> Result<bool, String> {
    let rows = session_rows(list).ok_or("DSH 未返回有效的会话列表，无法确认子任务状态")?;
    Ok(running_parents(rows).contains(root))
}

pub fn running_parents(rows: &[Value]) -> HashSet<&str> {
    let mut parents = HashMap::new();
    let mut running = Vec::new();
    for row in rows {
        let Some(sid) = id(row) else { continue };
        if row["running"].as_bool().or_else(|| row["active"].as_bool()) == Some(true) {
            running.push(sid);
        }
        if let Some(parent) = row["parentSessionId"].as_str() {
            parents.insert(sid, parent);
        }
        if let Some(catalog) = subagent_catalog_items(row) {
            for child in catalog.iter().filter_map(catalog_child_id) {
                parents.entry(child).or_insert(sid);
            }
        }
    }
    let mut active = HashSet::new();
    for mut child in running {
        while let Some(&parent) = parents.get(child) {
            if !active.insert(parent) {
                break;
            }
            child = parent;
        }
    }
    active
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn checks_only_live_descendants_of_the_target_session() {
        let mut list = json!({"items": [
            {"sessionId":"lead","projections":{"values":{"subagentCatalog":[{"id":"child"}]}}},
            {"sessionId":"child","running":false},
            {"sessionId":"grandchild","parentSessionId":"child","running":true},
            {"sessionId":"unrelated","parentSessionId":"other","running":true}
        ]});
        assert!(has_running_descendants(&list, "lead").unwrap());
        list["items"][2]["running"] = json!(false);
        assert!(!has_running_descendants(&list, "lead").unwrap());
        assert!(has_running_descendants(&json!({}), "lead").is_err());
    }

    #[test]
    fn checks_nested_subagent_catalog_head_values_and_child_id() {
        let mut list = json!({"items": [
            {"sessionId":"lead","projections":{"values":{"subagentCatalog":{"head":{"values":[{"childId":"child-a"}]}}}}},
            {"sessionId":"child-a","running":true}
        ]});
        assert!(has_running_descendants(&list, "lead").unwrap());
        list["items"][1]["running"] = json!(false);
        assert!(!has_running_descendants(&list, "lead").unwrap());
    }
}
