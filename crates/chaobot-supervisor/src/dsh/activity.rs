use serde_json::Value;
use std::collections::{HashMap, HashSet};

fn id(row: &Value) -> Option<&str> {
    row["sessionId"].as_str().or_else(|| row["id"].as_str())
}

// DSH keeps finished children in the catalog. Only session/list's running
// flag indicates live work, but the catalog supplies missing parent links.
pub fn has_running_descendants(list: &Value, root: &str) -> Result<bool, String> {
    let rows = list
        .as_array()
        .or_else(|| list["items"].as_array())
        .or_else(|| list["sessions"].as_array())
        .ok_or("DSH 未返回有效的会话列表，无法确认子任务状态")?;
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
        if let Some(catalog) = row["projections"]["values"]["subagentCatalog"].as_array() {
            for child in catalog.iter().filter_map(id) {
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
}
