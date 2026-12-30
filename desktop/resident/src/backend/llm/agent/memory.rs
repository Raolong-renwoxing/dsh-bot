//! A read-only, single conversation view over the existing SQLite store.
//! Never translate an absent upstream scope into a global query. Writes go
//! through the explicit memory_store tool (authorization + durable step).
use anyhow::{bail, Result};
use async_trait::async_trait;
use zc_api::{
    attribution::{Attributable, MemoryKind, Role},
    memory_traits::{MemoryCategory, MemoryEntry},
};
use zc_memory::Memory;
use zeroclaw_api::Memory as _;

pub(super) struct Recall {
    pub db: zeroclaw_memory::SqliteMemory,
    pub scope: String,
}

impl Attributable for Recall {
    fn alias(&self) -> &str {
        "chaobot"
    }
    fn role(&self) -> Role {
        Role::Memory(MemoryKind::Sqlite)
    }
}

#[async_trait]
impl Memory for Recall {
    fn name(&self) -> &str {
        "chaobot-sqlite"
    }

    async fn recall(
        &self,
        query: &str,
        limit: usize,
        session: Option<&str>,
        since: Option<&str>,
        until: Option<&str>,
    ) -> Result<Vec<MemoryEntry>> {
        if session != Some(self.scope.as_str()) || since.is_some() || until.is_some() || limit == 0
        {
            return Ok(Vec::new());
        }
        self.db
            .recall(query, limit.min(8), Some(&self.scope))
            .await?
            .into_iter()
            .map(|row| Ok(serde_json::from_value(serde_json::to_value(row)?)?))
            .collect()
    }

    async fn health_check(&self) -> bool {
        self.db.stats().await.is_ok()
    }
    async fn store(&self, _: &str, _: &str, _: MemoryCategory, _: Option<&str>) -> Result<()> {
        bail!("use memory_store")
    }
    async fn store_with_agent(
        &self,
        _: &str,
        _: &str,
        _: MemoryCategory,
        _: Option<&str>,
        _: Option<&str>,
        _: Option<f64>,
        _: Option<&str>,
    ) -> Result<()> {
        bail!("use memory_store")
    }
    async fn recall_for_agents(
        &self,
        allowed: &[&str],
        query: &str,
        limit: usize,
        session: Option<&str>,
        since: Option<&str>,
        until: Option<&str>,
    ) -> Result<Vec<MemoryEntry>> {
        // Legacy rows have a conversation owner but no upstream agent ID.
        if !allowed.is_empty() {
            return Ok(Vec::new());
        }
        self.recall(query, limit, session, since, until).await
    }
    async fn get(&self, _: &str) -> Result<Option<MemoryEntry>> {
        bail!("use scoped recall")
    }
    async fn list(&self, _: Option<&MemoryCategory>, _: Option<&str>) -> Result<Vec<MemoryEntry>> {
        bail!("use scoped recall")
    }
    async fn forget(&self, _: &str) -> Result<bool> {
        bail!("read only")
    }
    async fn forget_for_agent(&self, _: &str, _: &str) -> Result<bool> {
        bail!("read only")
    }
    async fn count(&self) -> Result<usize> {
        bail!("unscoped count unavailable")
    }
}

#[cfg(test)]
#[tokio::test]
async fn private_memory_view_never_falls_back_to_an_unscoped_query() {
    let db = zeroclaw_memory::SqliteMemory::open_in_memory().unwrap();
    for name in ["alice", "bob"] {
        db.store(
            "project",
            &format!("orchid {name}"),
            zeroclaw_api::MemoryCategory::Core,
            Some(name),
        )
        .await
        .unwrap();
    }
    let view = Recall {
        db,
        scope: "alice".into(),
    };
    for scope in [None, Some("bob")] {
        assert!(view
            .recall("orchid", 5, scope, None, None)
            .await
            .unwrap()
            .is_empty());
    }
    let result = view
        .recall("orchid", 5, Some("alice"), None, None)
        .await
        .unwrap();
    assert_eq!(result.len(), 1);
    assert_eq!(result[0].content, "orchid alice");
    assert!(view
        .store("x", "unapproved", MemoryCategory::Core, Some("alice"))
        .await
        .is_err());
}
