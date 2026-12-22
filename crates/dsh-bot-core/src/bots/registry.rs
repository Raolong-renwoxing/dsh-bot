use anyhow::Result;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use thiserror::Error;

use crate::bots::types::{
    connector_is_open, BotActor, BotAvatar, BotModelSelection, BotProfile, BotToolGroups,
    ChatBinding, PermissionPresetId, CONNECTOR_DSH, DEFAULT_MAIN_SOUL,
};
use crate::fs_util::{atomic_write_json, atomic_write_text, sanitize_slug};

#[derive(Debug, Error)]
#[error("{0}")]
pub struct BotPermissionError(pub String);

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PartialToolGroups {
    pub control: Option<bool>,
    pub memory: Option<bool>,
    pub schedule: Option<bool>,
    pub collab: Option<bool>,
    pub files: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpsertBotInput {
    pub id: Option<String>,
    pub name: Option<String>,
    pub role: Option<String>,
    pub description: Option<String>,
    pub avatar: Option<BotAvatar>,
    pub is_main: Option<bool>,
    /// Connector to bind ("dsh"). Absent = leave unchanged on update,
    /// unbound on create. Use `unbind_connector` to release a binding;
    /// a bound bot cannot switch directly to another connector.
    pub connector_id: Option<String>,
    #[serde(default)]
    pub unbind_connector: bool,
    pub default_model: Option<BotModelSelection>,
    pub default_cwd: Option<String>,
    pub permission_preset: Option<PermissionPresetId>,
    pub tool_groups: Option<PartialToolGroups>,
    pub memory_consolidation_enabled: Option<bool>,
    pub consolidation_cron: Option<String>,
    pub soul: Option<String>,
}

const AVATAR_PALETTE: &[(&str, &str)] = &[
    ("🤖", "#3b82f6"),
    ("🧠", "#8b5cf6"),
    ("🛠️", "#10b981"),
    ("🔍", "#f59e0b"),
    ("📝", "#ec4899"),
    ("⚡", "#06b6d4"),
];

/// Persistent DS-Bot style registry compatible with existing `$DSH_HOME/dsh-bot/` layout.
pub struct BotRegistry {
    bots_file: PathBuf,
    bindings_file: PathBuf,
    bots_dir: PathBuf,
    bots: HashMap<String, BotProfile>,
    bindings: HashMap<String, ChatBinding>,
}

impl BotRegistry {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            bots_file: data_dir.join("bots.json"),
            bindings_file: data_dir.join("chat-bindings.json"),
            bots_dir: data_dir.join("memory").join("bots"),
            bots: HashMap::new(),
            bindings: HashMap::new(),
        }
    }

    pub fn load(&mut self) -> Result<()> {
        if self.bots_file.exists() {
            if let Ok(raw) = fs::read_to_string(&self.bots_file) {
                if let Ok(list) = serde_json::from_str::<Vec<BotProfile>>(&raw) {
                    self.bots.clear();
                    for bot in list {
                        if !bot.id.is_empty() {
                            self.bots.insert(bot.id.clone(), bot);
                        }
                    }
                }
            }
        }

        if self.bindings_file.exists() {
            if let Ok(raw) = fs::read_to_string(&self.bindings_file) {
                if let Ok(list) = serde_json::from_str::<Vec<ChatBinding>>(&raw) {
                    self.bindings.clear();
                    for b in list {
                        if !b.chat_key.is_empty() {
                            self.bindings.insert(b.chat_key.clone(), b);
                        }
                    }
                }
            }
        }

        // One bot, one connector — and a configured connector cannot be
        // configured again. Migrate pre-connector data: the main bot
        // owns DSH, other bots start unbound; duplicates keep the main
        // bot (or earliest) and release the rest.
        if !self.bots.is_empty() {
            let mut dirty = false;
            let mut owners: HashMap<String, String> = HashMap::new();
            let mut ordered: Vec<BotProfile> = self.bots.values().cloned().collect();
            ordered.sort_by(|a, b| match (a.is_main, b.is_main) {
                (true, false) => std::cmp::Ordering::Less,
                (false, true) => std::cmp::Ordering::Greater,
                _ => a.created_at.cmp(&b.created_at),
            });
            for bot in &ordered {
                if let Some(cid) = bot.connector_id.as_deref().filter(|s| !s.trim().is_empty()) {
                    if owners.contains_key(cid) || !connector_is_open(cid) {
                        if let Some(stored) = self.bots.get_mut(&bot.id) {
                            stored.connector_id = None;
                            dirty = true;
                        }
                    } else {
                        owners.insert(cid.to_string(), bot.id.clone());
                    }
                }
            }
            if !owners.contains_key(CONNECTOR_DSH) {
                if let Some(main) = ordered.iter().find(|b| b.is_main).or_else(|| ordered.first()) {
                    if let Some(stored) = self.bots.get_mut(&main.id) {
                        if stored.connector_id.is_none() {
                            stored.connector_id = Some(CONNECTOR_DSH.to_string());
                            dirty = true;
                        }
                    }
                }
            }
            if dirty {
                self.save_bots()?;
            }
        }

        if self.bots.is_empty() {
            let now = Utc::now().to_rfc3339();
            let main = BotProfile {
                id: "main".to_string(),
                name: "DSH".to_string(),
                role: "编程助手".to_string(),
                description: "在选定的项目中使用 DSH 开发、调试和测试。".to_string(),
                avatar: BotAvatar::default(),
                is_main: true,
                connector_id: Some(CONNECTOR_DSH.to_string()),
                default_model: None,
                default_cwd: None,
                permission_preset: PermissionPresetId::WorkspaceWrite,
                tool_groups: BotToolGroups::default(),
                memory_consolidation_enabled: false,
                consolidation_cron: None,
                created_at: now.clone(),
                updated_at: now,
            };
            self.bots.insert(main.id.clone(), main);
            self.save_bots()?;
            self.write_soul("main", DEFAULT_MAIN_SOUL)?;
        }

        Ok(())
    }

    pub fn soul_path(&self, bot_id: &str) -> PathBuf {
        self.bots_dir.join(sanitize_slug(bot_id, "bot")).join("SOUL.md")
    }

    pub fn list_bots(&self) -> Vec<BotProfile> {
        let mut list: Vec<BotProfile> = self.bots.values().cloned().collect();
        list.sort_by(|a, b| match (a.is_main, b.is_main) {
            (true, false) => std::cmp::Ordering::Less,
            (false, true) => std::cmp::Ordering::Greater,
            _ => a.created_at.cmp(&b.created_at),
        });
        list
    }

    pub fn get_bot(&self, bot_id: Option<&str>) -> Option<BotProfile> {
        match bot_id {
            Some(id) if !id.is_empty() => self.bots.get(id).cloned(),
            _ => Some(self.get_main_bot()),
        }
    }

    pub fn get_main_bot(&self) -> BotProfile {
        self.bots
            .values()
            .find(|b| b.is_main)
            .cloned()
            .or_else(|| self.bots.values().next().cloned())
            .expect("BotRegistry must contain at least one bot")
    }

    pub fn find_bot_by_query(&self, query: &str) -> Option<BotProfile> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return None;
        }
        let bots = self.list_bots();
        bots.iter()
            .find(|b| b.id.to_lowercase() == q || b.name.to_lowercase() == q)
            .or_else(|| {
                bots.iter()
                    .find(|b| b.name.to_lowercase().contains(&q) || b.role.to_lowercase().contains(&q))
            })
            .cloned()
    }

    pub fn connector_owner(&self, connector_id: &str) -> Option<BotProfile> {
        self.bots
            .values()
            .find(|b| b.connector_id.as_deref() == Some(connector_id))
            .cloned()
    }

    /// One bot, one connector; a configured connector cannot be
    /// configured again by another bot. Only DSH is open this version.
    fn validate_connector(&self, connector_id: Option<&str>, self_id: Option<&str>) -> Result<Option<String>> {
        let Some(cid) = connector_id.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(None);
        };
        if !connector_is_open(cid) {
            anyhow::bail!("连接器「{cid}」尚未开放，本版只做 DSH，Claude Code / Codex 敬请期待");
        }
        if let Some(owner) = self.connector_owner(cid) {
            if Some(owner.id.as_str()) != self_id {
                anyhow::bail!(
                    "连接器「{cid}」已被 Bot「{}」配置，一个连接器只能配一个 Bot；先在那个 Bot 里解绑再来",
                    owner.name
                );
            }
        }
        Ok(Some(cid.to_string()))
    }

    pub fn create_bot(&mut self, input: UpsertBotInput, actor: &BotActor) -> Result<BotProfile> {
        if let BotActor::Bot { is_main: false, .. } = actor {
            return Err(BotPermissionError("只有 Main Bot 或人类管理员可以创建新的 Bot".into()).into());
        }
        if matches!(actor, BotActor::Bot { .. }) && input.is_main == Some(true) {
            return Err(BotPermissionError("Bot 无权授予 isMain 主控权限，仅人类可在设置页修改".into()).into());
        }
        if matches!(actor, BotActor::Bot { .. })
            && input.permission_preset == Some(PermissionPresetId::DangerFullAccess)
        {
            return Err(
                BotPermissionError("Bot 创建子 Bot 时不允许直接赋予 danger-full-access 权限".into()).into(),
            );
        }

        let name = input.name.clone().unwrap_or_default().trim().to_string();
        let seed = input
            .id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&name);
        let base_id = sanitize_slug(seed, "bot");
        let mut id = base_id.clone();
        let mut suffix = 2usize;
        while self.bots.contains_key(&id) {
            id = format!("{base_id}-{suffix}");
            suffix += 1;
        }

        let now = Utc::now().to_rfc3339();
        let (emoji, color) = AVATAR_PALETTE[self.bots.len() % AVATAR_PALETTE.len()];
        let avatar = input.avatar.unwrap_or_else(|| BotAvatar {
            emoji: emoji.to_string(),
            color: color.to_string(),
            avatar_id: None,
        });
        let connector_id = if input.unbind_connector {
            None
        } else {
            self.validate_connector(input.connector_id.as_deref(), None)?
        };

        let mut tool_groups = BotToolGroups::default();
        if let Some(tg) = input.tool_groups {
            if let Some(v) = tg.control { tool_groups.control = v; }
            if let Some(v) = tg.memory { tool_groups.memory = v; }
            if let Some(v) = tg.schedule { tool_groups.schedule = v; }
            if let Some(v) = tg.collab { tool_groups.collab = v; }
            if let Some(v) = tg.files { tool_groups.files = v; }
        }

        let bot = BotProfile {
            id: id.clone(),
            name: if name.is_empty() { id.clone() } else { name },
            role: input
                .role
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "专业助理".to_string()),
            description: input.description.unwrap_or_default().trim().to_string(),
            avatar,
            is_main: matches!(actor, BotActor::Human) && input.is_main.unwrap_or(false),
            connector_id,
            default_model: input.default_model,
            default_cwd: input.default_cwd.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
            permission_preset: input.permission_preset.unwrap_or(PermissionPresetId::WorkspaceWrite),
            tool_groups,
            memory_consolidation_enabled: input.memory_consolidation_enabled.unwrap_or(false),
            consolidation_cron: input.consolidation_cron,
            created_at: now.clone(),
            updated_at: now,
        };

        self.bots.insert(bot.id.clone(), bot.clone());
        self.save_bots()?;

        let soul = input.soul.unwrap_or_else(|| {
            format!(
                "# {}\n\n角色：{}\n\n{}\n",
                bot.name,
                bot.role,
                if bot.description.is_empty() {
                    "请在这里描述该 Bot 的职责、工作方式、语气和边界。"
                } else {
                    &bot.description
                }
            )
        });
        self.write_soul(&bot.id, &soul)?;
        Ok(bot)
    }

    pub fn update_bot(
        &mut self,
        bot_id: &str,
        patch: UpsertBotInput,
        actor: &BotActor,
    ) -> Result<BotProfile> {
        let existing = self
            .bots
            .get(bot_id)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("Bot not found: {bot_id}"))?;

        if let BotActor::Bot { is_main, .. } = actor {
            if !is_main {
                return Err(BotPermissionError("只有 Main Bot 或人类管理员可以修改 Bot 配置".into()).into());
            }
            if let Some(next_main) = patch.is_main {
                if next_main != existing.is_main {
                    return Err(BotPermissionError("仅人类可在桌面端设置页修改 isMain 主控权限".into()).into());
                }
            }
            if patch.permission_preset == Some(PermissionPresetId::DangerFullAccess)
                && existing.permission_preset != PermissionPresetId::DangerFullAccess
            {
                return Err(BotPermissionError(
                    "Bot 无权自行提升权限至 danger-full-access，请由人类确认".into(),
                )
                .into());
            }
        }

        // Connector binding: bound bots cannot switch directly —
        // unbind first, then bind. Uniqueness is enforced for everyone.
        let connector_id = if patch.unbind_connector {
            None
        } else if let Some(wanted) = patch.connector_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            if let Some(current) = existing.connector_id.as_deref() {
                if current != wanted {
                    anyhow::bail!(
                        "这个 Bot 已绑定连接器「{current}」，不能直接改绑；先解绑，再绑定新的"
                    );
                }
            }
            self.validate_connector(Some(wanted), Some(bot_id))?
        } else {
            existing.connector_id.clone()
        };

        let mut tg = existing.tool_groups.clone();
        if let Some(p) = patch.tool_groups {
            if let Some(v) = p.control { tg.control = v; }
            if let Some(v) = p.memory { tg.memory = v; }
            if let Some(v) = p.schedule { tg.schedule = v; }
            if let Some(v) = p.collab { tg.collab = v; }
            if let Some(v) = p.files { tg.files = v; }
        }

        let updated = BotProfile {
            id: existing.id.clone(),
            name: patch
                .name
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or(existing.name),
            role: patch.role.map(|s| s.trim().to_string()).unwrap_or(existing.role),
            description: patch
                .description
                .map(|s| s.trim().to_string())
                .unwrap_or(existing.description),
            avatar: patch.avatar.unwrap_or(existing.avatar),
            is_main: if matches!(actor, BotActor::Human) {
                patch.is_main.unwrap_or(existing.is_main)
            } else {
                existing.is_main
            },
            connector_id,
            default_model: patch.default_model.or(existing.default_model),
            default_cwd: match patch.default_cwd {
                Some(s) => {
                    let t = s.trim().to_string();
                    if t.is_empty() { None } else { Some(t) }
                }
                None => existing.default_cwd,
            },
            permission_preset: patch.permission_preset.unwrap_or(existing.permission_preset),
            tool_groups: tg,
            memory_consolidation_enabled: patch
                .memory_consolidation_enabled
                .unwrap_or(existing.memory_consolidation_enabled),
            consolidation_cron: patch.consolidation_cron.or(existing.consolidation_cron),
            created_at: existing.created_at,
            updated_at: Utc::now().to_rfc3339(),
        };

        self.bots.insert(bot_id.to_string(), updated.clone());
        self.save_bots()?;
        if let Some(soul) = patch.soul {
            self.write_soul(bot_id, &soul)?;
        }
        Ok(updated)
    }

    pub fn delete_bot(&mut self, bot_id: &str, actor: &BotActor) -> Result<()> {
        if !matches!(actor, BotActor::Human) {
            return Err(BotPermissionError("遵循安全策略，仅人类用户可在桌面端删除 Bot".into()).into());
        }
        let Some(existing) = self.bots.get(bot_id).cloned() else {
            return Ok(());
        };
        if existing.is_main && self.bots.values().filter(|b| b.is_main).count() <= 1 {
            anyhow::bail!("至少需要保留一个 Main Bot");
        }
        self.bots.remove(bot_id);
        self.save_bots()?;

        let fallback = self.get_main_bot();
        let mut dirty = false;
        let now = Utc::now().to_rfc3339();
        for b in self.bindings.values_mut() {
            if b.bot_id == bot_id {
                b.bot_id = fallback.id.clone();
                if let Some(id) = b.session_id.take() { b.previous_session_ids.push(id); }
                b.updated_at = now.clone();
                dirty = true;
            }
        }
        if dirty {
            self.save_bindings()?;
        }
        let _ = fs::remove_dir_all(self.bots_dir.join(sanitize_slug(bot_id, "bot")));
        Ok(())
    }

    pub fn read_soul(&self, bot_id: &str) -> String {
        let p = self.soul_path(bot_id);
        fs::read_to_string(p).unwrap_or_default()
    }

    pub fn write_soul(&self, bot_id: &str, content: &str) -> Result<()> {
        atomic_write_text(&self.soul_path(bot_id), content)
    }

    // ---- Chat bindings ----

    pub fn make_chat_key(channel_id: &str, chat_type: &str, chat_id: &str) -> String {
        format!("{channel_id}:{chat_type}:{chat_id}")
    }

    pub fn get_binding(&self, chat_key: &str) -> Option<ChatBinding> {
        self.bindings.get(chat_key).cloned()
    }

    pub fn find_binding_by_session_id(&self, session_id: &str) -> Option<ChatBinding> {
        self.bindings
            .values()
            .find(|b| b.session_id.as_deref() == Some(session_id))
            .cloned()
    }

    pub fn list_bindings(&self) -> Vec<ChatBinding> {
        let mut list: Vec<ChatBinding> = self.bindings.values().cloned().collect();
        list.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        list
    }

    pub fn session_available(&self, key: &str, sid: &str) -> bool {
        !self.bindings.values().any(|b| b.chat_key != key &&
            (b.session_id.as_deref() == Some(sid) || b.previous_session_ids.iter().any(|id| id == sid)))
    }

    pub fn upsert_binding(&mut self, mut binding: ChatBinding) -> Result<ChatBinding> {
        if let Some(sid) = &binding.session_id {
            anyhow::ensure!(self.session_available(&binding.chat_key, sid), "该会话属于其他对话，请选择另一个会话");
        }
        if let Some(old) = self.bindings.get(&binding.chat_key) {
            binding.previous_session_ids = old.previous_session_ids.clone();
            if old.session_id != binding.session_id {
                if let Some(id) = &old.session_id {
                    binding.previous_session_ids.push(id.clone());
                }
                binding.previous_session_ids.retain(|id| Some(id) != binding.session_id.as_ref());
            }
        }
        binding.updated_at = Utc::now().to_rfc3339();
        self.bindings.insert(binding.chat_key.clone(), binding.clone());
        self.save_bindings()?;
        Ok(binding)
    }

    pub fn clear_binding_session(&mut self, chat_key: &str) -> Result<Option<ChatBinding>> {
        let Some(b) = self.bindings.get_mut(chat_key) else {
            return Ok(None);
        };
        if let Some(id) = b.session_id.take() { b.previous_session_ids.push(id); }
        b.updated_at = Utc::now().to_rfc3339();
        let out = b.clone();
        self.save_bindings()?;
        Ok(Some(out))
    }

    fn save_bots(&self) -> Result<()> {
        atomic_write_json(&self.bots_file, &self.list_bots())
    }

    fn save_bindings(&self) -> Result<()> {
        atomic_write_json(&self.bindings_file, &self.list_bindings())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn bootstraps_main_bot_and_enforces_invariants() {
        let dir = tempdir().unwrap();
        let mut reg = BotRegistry::new(dir.path());
        reg.load().unwrap();

        let main = reg.get_main_bot();
        assert_eq!(main.id, "main");
        assert!(main.is_main);

        // Non-main bot cannot create bots
        let sub_actor = BotActor::Bot {
            bot_id: "helper".into(),
            is_main: false,
        };
        assert!(reg
            .create_bot(
                UpsertBotInput {
                    name: Some("Rogue".into()),
                    ..Default::default()
                },
                &sub_actor,
            )
            .is_err());

        // Main bot cannot grant isMain or danger-full-access
        let main_actor = BotActor::Bot {
            bot_id: "main".into(),
            is_main: true,
        };
        assert!(reg
            .create_bot(
                UpsertBotInput {
                    name: Some("Boss".into()),
                    is_main: Some(true),
                    ..Default::default()
                },
                &main_actor,
            )
            .is_err());
        assert!(reg
            .create_bot(
                UpsertBotInput {
                    name: Some("Unsafe".into()),
                    permission_preset: Some(PermissionPresetId::DangerFullAccess),
                    ..Default::default()
                },
                &main_actor,
            )
            .is_err());

        // Main bot can create normal worker
        let worker = reg
            .create_bot(
                UpsertBotInput {
                    name: Some("代码审查".into()),
                    role: Some("Reviewer".into()),
                    ..Default::default()
                },
                &main_actor,
            )
            .unwrap();

        // Bots cannot delete bots
        assert!(reg.delete_bot(&worker.id, &main_actor).is_err());

        // Cannot delete last main bot
        assert!(reg.delete_bot("main", &BotActor::Human).is_err());

        // Deleting worker repoints binding back to main
        reg.upsert_binding(ChatBinding {
            chat_key: "ch1:single:u1".into(),
            channel_id: "ch1".into(),
            chat_type: "single".into(),
            chat_id: "u1".into(),
            user_id: Some("u1".into()),
            bot_id: worker.id.clone(),
            session_id: Some("sess-123".into()),
            previous_session_ids: Vec::new(),
            override_cwd: None,
            override_model: None,
            workspace_id: None,
            workspace_path: None,
            harness_id: "dsh".into(),
            last_route_at: None,
            updated_at: String::new(),
        })
        .unwrap();

        reg.delete_bot(&worker.id, &BotActor::Human).unwrap();
        let rebound = reg.get_binding("ch1:single:u1").unwrap();
        assert_eq!(rebound.bot_id, "main");
        assert!(rebound.session_id.is_none());
        assert!(!reg.session_available("__local__:single:desktop:__assistant__", "sess-123"));
        assert!(reg.session_available("ch1:single:u1", "sess-123"));
    }
    #[test]
    fn one_bot_one_connector_unique_and_unbind_first() {
        let dir = tempdir().unwrap();
        let mut reg = BotRegistry::new(dir.path());
        reg.load().unwrap();
        assert_eq!(reg.get_main_bot().connector_id.as_deref(), Some("dsh"));

        // DSH already configured by main: another bot cannot take it.
        assert!(reg
            .create_bot(
                UpsertBotInput {
                    name: Some("二号".into()),
                    connector_id: Some("dsh".into()),
                    ..Default::default()
                },
                &BotActor::Human,
            )
            .is_err());
        // Claude Code / Codex are not open yet.
        assert!(reg
            .create_bot(
                UpsertBotInput {
                    name: Some("三号".into()),
                    connector_id: Some("codex".into()),
                    ..Default::default()
                },
                &BotActor::Human,
            )
            .is_err());
        let worker = reg
            .create_bot(
                UpsertBotInput { name: Some("二号".into()), ..Default::default() },
                &BotActor::Human,
            )
            .unwrap();
        assert!(worker.connector_id.is_none());

        // Bound bot cannot switch directly; unbind, then bind elsewhere.
        assert!(reg
            .update_bot(
                "main",
                UpsertBotInput { connector_id: Some("codex".into()), ..Default::default() },
                &BotActor::Human,
            )
            .is_err());
        reg.update_bot(
            "main",
            UpsertBotInput { unbind_connector: true, ..Default::default() },
            &BotActor::Human,
        )
        .unwrap();
        let rebound = reg
            .update_bot(
                &worker.id,
                UpsertBotInput { connector_id: Some("dsh".into()), ..Default::default() },
                &BotActor::Human,
            )
            .unwrap();
        assert_eq!(rebound.connector_id.as_deref(), Some("dsh"));
    }

    #[test]
    fn switching_and_resetting_preserve_session_ownership_across_restart() {
        let dir = tempdir().unwrap();
        let mut reg = BotRegistry::new(dir.path());
        reg.load().unwrap();
        let mut binding: ChatBinding = serde_json::from_value(serde_json::json!({
            "chatKey":"wecom:single:u", "channelId":"wecom", "chatType":"single", "chatId":"u",
            "botId":"main", "updatedAt":"", "sessionId":"s1"
        })).unwrap();
        reg.upsert_binding(binding.clone()).unwrap();
        binding.session_id = Some("s2".into());
        reg.upsert_binding(binding.clone()).unwrap();
        reg.clear_binding_session(&binding.chat_key).unwrap();
        let mut restarted = BotRegistry::new(dir.path());
        restarted.load().unwrap();
        for id in ["s1", "s2"] {
            assert!(restarted.session_available(&binding.chat_key, id));
            assert!(!restarted.session_available("__local__:single:desktop:__assistant__", id));
        }
        binding.chat_key = "wecom:single:other".into();
        assert!(restarted.upsert_binding(binding).is_err());
    }

    #[test]
    fn old_binding_json_without_routing_fields_loads() {
        let raw = r#"[{
            "chatKey":"wecom:single:u1","channelId":"c1","chatType":"single",
            "chatId":"u1","userId":"u1","botId":"main","sessionId":"s1",
            "updatedAt":"2026-01-01T00:00:00Z"
        }]"#;
        let list: Vec<ChatBinding> = serde_json::from_str(raw).unwrap();
        assert_eq!(list[0].harness_id, "dsh");
        assert!(list[0].workspace_id.is_none());
        assert!(list[0].workspace_path.is_none());
        assert!(list[0].last_route_at.is_none());
    }

}
