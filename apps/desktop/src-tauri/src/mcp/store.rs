use super::{
    catalog::{Range, Scope},
    consent::{request_key, CallAsk, ClientView, GrantView, RequestKind, RequestView},
};
use crate::{
    db::Database,
    error::{AppError, AppResult},
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use rusqlite::{params, OptionalExtension};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use uuid::Uuid;

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GrantInput {
    pub scope: Scope,
    pub mode: String,
    pub max_range: Option<Range>,
    #[serde(default)]
    pub include_search_queries: bool,
    pub expires_at: Option<i64>,
}
/// What undoing a revocation restores: the agent's state and the rules that
/// were in force. Ids only.
#[derive(Debug, Clone)]
pub struct RevokedClient {
    pub id: String,
    pub status: String,
    grants: Vec<String>,
    /// The ones that used its key and were revoked with it.
    sharing: Vec<RevokedClient>,
}
/// A removed agent and its rules, as stored (the token only as its hash).
#[derive(Debug, Clone)]
pub struct RemovedClient {
    client: Vec<Row>,
    grants: Vec<Row>,
}
/// A token that was replaced, as stored: its hash, never the token.
#[derive(Debug, Clone)]
pub struct ReplacedToken {
    pub id: String,
    hash: String,
    hint: Option<String>,
    created_at: Option<i64>,
}
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AuditFilter {
    pub client_id: Option<String>,
    pub decision: Option<String>,
    pub tool: Option<String>,
    pub since: Option<i64>,
    pub before_id: Option<i64>,
    pub limit: Option<usize>,
}
/// What an allowed request got: how many entries of each kind and which
/// projects. Counts and ids only, never the content.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditDetails {
    #[serde(default)]
    pub kinds: BTreeMap<String, u32>,
    /// Registry ids: names are looked up when the log is read, so a deleted
    /// project leaves no name behind here.
    #[serde(default)]
    pub projects: Vec<String>,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditRow {
    pub id: i64,
    pub at: i64,
    pub client_id: Option<String>,
    pub client_label: String,
    pub reported_name: Option<String>,
    pub tool: String,
    pub scope: Option<String>,
    pub range: Option<String>,
    pub query_preview: Option<String>,
    pub decision: String,
    pub reason: String,
    pub grant_id: Option<String>,
    pub request_id: Option<String>,
    pub item_count: u32,
    pub bytes: u32,
    pub duration_ms: u64,
    /// Registry id of the project a project tool call was about (the
    /// project served or reported on, or the one asked for); `None` for
    /// other tools and when the reference resolved to no project the agent
    /// may see.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    /// `None` on requests that got nothing and on rows written before this
    /// was recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<AuditDetails>,
    /// Current names of the projects involved. Set when reading.
    pub project_names: Vec<String>,
    /// How many of those projects no longer exist. Set when reading.
    pub projects_gone: u32,
}
fn decode<T: DeserializeOwned>(row: &rusqlite::Row<'_>, index: usize) -> rusqlite::Result<T> {
    let value: String = row.get(index)?;
    serde_json::from_value(serde_json::Value::String(value)).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            index,
            rusqlite::types::Type::Text,
            Box::new(error),
        )
    })
}
fn optional_decode<T: DeserializeOwned>(
    row: &rusqlite::Row<'_>,
    index: usize,
) -> rusqlite::Result<Option<T>> {
    let value: Option<String> = row.get(index)?;
    value
        .map(|value| {
            serde_json::from_value(serde_json::Value::String(value)).map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(
                    index,
                    rusqlite::types::Type::Text,
                    Box::new(error),
                )
            })
        })
        .transpose()
}
const CLIENT_COLUMNS: &str = "id,label,kind,status,token_hint,reported_name,reported_version,approved_name,created_at,approved_at,revoked_at,last_seen_at,project_allowlist,shares_key_with";
fn client_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ClientView> {
    Ok(ClientView {
        id: row.get(0)?,
        label: row.get(1)?,
        kind: row.get(2)?,
        status: row.get(3)?,
        token_hint: row.get(4)?,
        reported_name: row.get(5)?,
        reported_version: row.get(6)?,
        approved_name: row.get(7)?,
        created_at: row.get(8)?,
        approved_at: row.get(9)?,
        revoked_at: row.get(10)?,
        last_seen_at: row.get(11)?,
        grants: vec![],
        // An unreadable allowlist fails closed: no projects.
        project_allowlist: row
            .get::<_, Option<String>>(12)?
            .map(|json| serde_json::from_str(&json).unwrap_or_default()),
        shares_key_with: row.get(13)?,
    })
}
fn grant_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<GrantView> {
    Ok(GrantView {
        id: row.get(0)?,
        client_id: row.get(1)?,
        scope: decode(row, 2)?,
        mode: row.get(3)?,
        max_range: optional_decode(row, 4)?,
        include_search_queries: row.get(5)?,
        source: row.get(6)?,
        created_at: row.get(7)?,
        expires_at: row.get(8)?,
        revoked_at: row.get(9)?,
    })
}
fn request_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RequestView> {
    Ok(RequestView {
        id: row.get(0)?,
        client_id: row.get(1)?,
        kind: decode(row, 2)?,
        scope: optional_decode(row, 3)?,
        range: optional_decode(row, 4)?,
        tool: row.get(5)?,
        dedupe_key: row.get(6)?,
        status: row.get(7)?,
        created_at: row.get(8)?,
        expires_at: row.get(9)?,
        decided_at: row.get(10)?,
        consumed_at: row.get(11)?,
    })
}
const REQUEST_COLUMNS: &str = "id,client_id,kind,scope,range,tool,dedupe_key,status,created_at,expires_at,decided_at,consumed_at";
fn token() -> AppResult<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes)
        .map_err(|error| AppError::Io(std::io::Error::other(error.to_string())))?;
    Ok(format!("memoprism_mcp_{}", URL_SAFE_NO_PAD.encode(bytes)))
}
fn token_hash(token: &str) -> String {
    format!("{:x}", Sha256::digest(token.as_bytes()))
}
fn invalid(message: &str) -> AppError {
    AppError::InvalidInput(message.into())
}

impl Database {
    pub fn mcp_clients(&self) -> AppResult<Vec<ClientView>> {
        let mut clients = self
            .conn()
            .prepare(&format!(
                "SELECT {CLIENT_COLUMNS} FROM mcp_clients ORDER BY created_at,id"
            ))?
            .query_map([], client_row)?
            .collect::<Result<Vec<_>, _>>()?;
        let grants = self.mcp_grants()?;
        for client in &mut clients {
            client.grants = grants
                .iter()
                .filter(|grant| grant.client_id.as_deref() == Some(&client.id))
                .cloned()
                .collect();
        }
        Ok(clients)
    }
    pub fn mcp_client(&self, id: &str) -> AppResult<Option<ClientView>> {
        Ok(self
            .conn()
            .query_row(
                &format!("SELECT {CLIENT_COLUMNS} FROM mcp_clients WHERE id=?1"),
                [id],
                client_row,
            )
            .optional()?)
    }
    pub fn mcp_lookup_token(&self, token: &str) -> AppResult<Option<ClientView>> {
        Ok(self
            .conn()
            .query_row(
                &format!("SELECT {CLIENT_COLUMNS} FROM mcp_clients WHERE token_hash=?1"),
                [token_hash(token)],
                client_row,
            )
            .optional()?)
    }
    /// The connection `reported_name` uses with `token`: the one that owns the
    /// key, or for the other Claude app its own one on the same key, so each
    /// is approved and allowed by itself. `None` when that one is missing.
    /// Once the owner is revoked its key is worth nothing to either.
    pub fn mcp_lookup_caller(
        &self,
        token: &str,
        reported_name: &str,
    ) -> AppResult<Option<ClientView>> {
        let Some(owner) = self.mcp_lookup_token(token)? else {
            return Ok(None);
        };
        let Some(kind) = super::consent::claude_kind(reported_name) else {
            return Ok(Some(owner));
        };
        if owner.status == "revoked" {
            return Ok(Some(owner));
        }
        // One made earlier stays that app's, whatever the owner is used for now.
        let sharing = self
            .conn()
            .query_row(
                &format!(
                    "SELECT {CLIENT_COLUMNS} FROM mcp_clients WHERE shares_key_with=?1 AND kind=?2"
                ),
                [owner.id.as_str(), kind],
                client_row,
            )
            .optional()?;
        if sharing.is_some() || owner.other_claude(reported_name).is_some() {
            return Ok(sharing);
        }
        Ok(Some(owner))
    }
    /// [`Self::mcp_lookup_caller`], making the other Claude app's connection
    /// the first time it calls. It starts waiting for approval, with no rules.
    pub fn mcp_caller(
        &self,
        token: &str,
        reported_name: &str,
        now: i64,
    ) -> AppResult<Option<ClientView>> {
        let found = self.mcp_lookup_caller(token, reported_name)?;
        if found.is_some() {
            return Ok(found);
        }
        let Some(owner) = self.mcp_lookup_token(token)? else {
            return Ok(None);
        };
        let Some(kind) = owner.other_claude(reported_name) else {
            return Ok(None);
        };
        let label = if kind == "claude_code" {
            "Claude Code in the Claude app"
        } else {
            "Claude chat"
        };
        let id = Uuid::new_v4().to_string();
        // An approved row needs a hash; this one is of no token anyone holds.
        let hash = token_hash(&format!("no key of its own: {id}"));
        self.conn().execute("INSERT OR IGNORE INTO mcp_clients(id,label,kind,status,token_hash,token_hint,created_at,shares_key_with) SELECT ?1,?2,?3,'pending',?4,token_hint,?5,id FROM mcp_clients WHERE id=?6 AND status<>'revoked'",params![id,label,kind,hash,now,owner.id])?;
        self.mcp_lookup_caller(token, reported_name)
    }
    pub fn mcp_anonymous_client(
        &self,
        name: &str,
        version: &str,
        now: i64,
    ) -> AppResult<ClientView> {
        let conn = self.conn();
        conn.execute("INSERT OR IGNORE INTO mcp_clients(id,label,kind,status,reported_name,reported_version,created_at,last_seen_at) VALUES(?1,?2,'other','pending',?3,?4,?5,?5)",params![Uuid::new_v4().to_string(),name.chars().take(80).collect::<String>(),name,version,now])?;
        Ok(conn.query_row(&format!("SELECT {CLIENT_COLUMNS} FROM mcp_clients WHERE token_hash IS NULL AND status='pending' AND reported_name=?1"),[name],client_row)?)
    }
    pub fn mcp_create_client(
        &self,
        kind: &str,
        label: &str,
        anonymous_id: Option<&str>,
        now: i64,
    ) -> AppResult<(ClientView, String)> {
        self.mcp_create_client_with_grants(kind, label, anonymous_id, &[], now)
    }
    pub fn mcp_create_client_with_grants(
        &self,
        kind: &str,
        label: &str,
        anonymous_id: Option<&str>,
        grants: &[GrantInput],
        now: i64,
    ) -> AppResult<(ClientView, String)> {
        let label = label.trim();
        if label.is_empty()
            || label.chars().count() > 80
            || !["claude_desktop", "claude_code", "cursor", "codex", "other"].contains(&kind)
        {
            return Err(invalid("Choose an AI app and give it a name."));
        }
        let token = token()?;
        let hash = token_hash(&token);
        let hint = &token[token.len() - 4..];
        let id = anonymous_id
            .map(str::to_owned)
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        {
            let mut conn = self.conn();
            let tx = conn.transaction()?;
            if anonymous_id.is_some() {
                if tx.execute("UPDATE mcp_clients SET label=?2,kind=?3,token_hash=?4,token_hint=?5,token_created_at=?6,reported_name=NULL,reported_version=NULL WHERE id=?1 AND status='pending' AND token_hash IS NULL",params![id,label,kind,hash,hint,now])? != 1 { return Err(invalid("This pending agent has already been set up.")); }
                tx.execute("UPDATE mcp_requests SET status='cancelled',decided_at=?2 WHERE client_id=?1 AND status='pending'",params![id,now])?;
            } else {
                tx.execute("INSERT INTO mcp_clients(id,label,kind,status,token_hash,token_hint,token_created_at,created_at) VALUES(?1,?2,?3,'pending',?4,?5,?6,?6)",params![id,label,kind,hash,hint,now])?;
            }
            for input in grants {
                put_grant(&tx, Some(&id), input, "wizard", now)?;
            }
            tx.commit()?;
        }
        Ok((
            self.mcp_client(&id)?
                .ok_or_else(|| invalid("Agent no longer exists."))?,
            token,
        ))
    }
    pub fn mcp_rotate_token(&self, id: &str, now: i64) -> AppResult<String> {
        if self
            .mcp_client(id)?
            .is_some_and(|client| client.shares_key_with.is_some())
        {
            return Err(invalid(
                "This connection uses another one's key. Make a new key there.",
            ));
        }
        let token = token()?;
        if self.conn().execute("UPDATE mcp_clients SET token_hash=?2,token_hint=?3,token_created_at=?4 WHERE id=?1 AND status<>'revoked'",params![id,token_hash(&token),&token[token.len()-4..],now])? != 1 { return Err(invalid("Agent is unavailable.")); }
        Ok(token)
    }
    pub fn mcp_touch_client(&self, id: &str, name: &str, version: &str, now: i64) -> AppResult<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        // Invalidate the approval shown for a different reported identity.
        tx.execute("UPDATE mcp_requests SET status='cancelled',decided_at=?3 WHERE client_id=?1 AND kind='connect' AND status='pending' AND EXISTS(SELECT 1 FROM mcp_clients WHERE id=?1 AND reported_name IS NOT ?2)",params![id,name,now])?;
        tx.execute("UPDATE mcp_clients SET reported_name=?2,reported_version=?3,last_seen_at=?4 WHERE id=?1",params![id,name,version,now])?;
        tx.commit()?;
        Ok(())
    }
    pub fn mcp_grants(&self) -> AppResult<Vec<GrantView>> {
        Ok(self.conn().prepare("SELECT id,client_id,scope,mode,max_range,include_search_queries,source,created_at,expires_at,revoked_at FROM mcp_grants WHERE revoked_at IS NULL")?.query_map([],grant_row)?.collect::<Result<Vec<_>,_>>()?)
    }
    pub fn mcp_put_grant(
        &self,
        client_id: Option<&str>,
        input: &GrantInput,
        source: &str,
        now: i64,
    ) -> AppResult<GrantView> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let id = put_grant(&tx, client_id, input, source, now)?;
        tx.commit()?;
        drop(conn);
        self.mcp_grants()?
            .into_iter()
            .find(|grant| grant.id == id)
            .ok_or_else(|| invalid("Grant was removed."))
    }
    pub fn mcp_revoke_grant(&self, id: &str, now: i64) -> AppResult<()> {
        self.conn().execute(
            "UPDATE mcp_grants SET revoked_at=?2 WHERE id=?1 AND revoked_at IS NULL",
            params![id, now],
        )?;
        Ok(())
    }
    /// Stops an agent's access, and that of the one using its key. Returns
    /// what it takes to give it back, or `None` when it was already revoked.
    pub fn mcp_revoke_client(&self, id: &str, now: i64) -> AppResult<Option<RevokedClient>> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let Some(mut revoked) = revoke(&tx, id, now)? else {
            return Ok(None);
        };
        for sharing in sharing_key(&tx, id)? {
            revoked.sharing.extend(revoke(&tx, &sharing, now)?);
        }
        tx.commit()?;
        Ok(Some(revoked))
    }
    /// Gives a just revoked agent back the access it had, and no more.
    /// Requests it had waiting stay cancelled.
    pub fn mcp_restore_revoked_client(&self, client: &RevokedClient) -> AppResult<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let dead_key = tx
            .prepare(
                "SELECT 1 FROM mcp_clients c JOIN mcp_clients o ON o.id=c.shares_key_with
                 WHERE c.id=?1 AND o.status='revoked'",
            )?
            .exists([&client.id])?;
        if dead_key {
            return Err(invalid(DEAD_KEY));
        }
        if !restore_revoked(&tx, client)? {
            return Err(invalid("This AI app is no longer here."));
        }
        for sharing in &client.sharing {
            // One removed since then stays removed.
            restore_revoked(&tx, sharing)?;
        }
        tx.commit()?;
        Ok(())
    }
    /// The hash of the token an agent uses now, to put back after
    /// [`Self::mcp_rotate_token`].
    pub fn mcp_current_token(&self, id: &str) -> AppResult<Option<ReplacedToken>> {
        Ok(self
            .conn()
            .query_row(
                "SELECT token_hash,token_hint,token_created_at FROM mcp_clients
                 WHERE id=?1 AND token_hash IS NOT NULL",
                [id],
                |row| {
                    Ok(ReplacedToken {
                        id: id.into(),
                        hash: row.get(0)?,
                        hint: row.get(1)?,
                        created_at: row.get(2)?,
                    })
                },
            )
            .optional()?)
    }
    /// Whether `token` is the one agent `id` uses now.
    pub fn mcp_token_matches(&self, id: &str, token: &str) -> AppResult<bool> {
        Ok(self
            .mcp_current_token(id)?
            .is_some_and(|current| current.hash == token_hash(token)))
    }
    /// Puts the earlier token back; the one that replaced it stops working.
    pub fn mcp_restore_token(&self, token: &ReplacedToken) -> AppResult<()> {
        if self.conn().execute(
            "UPDATE mcp_clients SET token_hash=?2,token_hint=?3,token_created_at=?4
             WHERE id=?1 AND status<>'revoked'",
            params![token.id, token.hash, token.hint, token.created_at],
        )? != 1
        {
            return Err(invalid("This AI app is no longer here."));
        }
        Ok(())
    }
    /// Sets which projects an agent may see: `None` = every project (the
    /// default), an empty list = none. Each entry is a registry project id
    /// (or, for compatibility, a current name) of an active or archived
    /// project; it is stored as the project's id. The change is recorded in
    /// the audit log as metadata (mode and count, no names).
    pub fn mcp_set_project_allowlist(
        &self,
        id: &str,
        projects: Option<&[String]>,
        now: i64,
    ) -> AppResult<Option<Vec<String>>> {
        let keys = projects
            .map(|projects| crate::project_registry::allowlist_ids(self, projects))
            .transpose()?;
        let json = keys.as_ref().map(serde_json::to_string).transpose()?;
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let client = tx
            .query_row(
                &format!(
                    "SELECT {CLIENT_COLUMNS} FROM mcp_clients WHERE id=?1 AND status<>'revoked'"
                ),
                [id],
                client_row,
            )
            .optional()?
            .ok_or_else(|| invalid("Agent is unavailable."))?;
        tx.execute(
            "UPDATE mcp_clients SET project_allowlist=?2 WHERE id=?1",
            params![id, json],
        )?;
        tx.execute("INSERT INTO mcp_audit(at,client_id,client_label,reported_name,tool,scope,decision,reason,item_count) VALUES(?1,?2,?3,?4,'project_access','projects','allowed',?5,?6)",params![now,client.id,crate::redaction::external_text(&client.label,80),client.reported_name.as_deref().map(|name|crate::redaction::external_text(name,120)),if keys.is_some() {"user_selected_projects"} else {"user_allowed_all_projects"},keys.as_ref().map_or(0,Vec::len) as i64])?;
        tx.commit()?;
        Ok(keys)
    }
    /// Drops every allowlist id that is not a current project. See
    /// [`prune_project_allowlists`]. Returns how many
    /// agents changed.
    pub fn mcp_prune_project_allowlists(&self) -> AppResult<usize> {
        prune_project_allowlists(&self.conn())
    }
    /// Removes an agent with its rules and requests, and returns them.
    pub fn mcp_remove_client(&self, id: &str) -> AppResult<Option<RemovedClient>> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        // One using its key goes with it, and comes back after it.
        let mut removed = RemovedClient {
            client: rows(&tx, "mcp_clients", "id", id)?,
            grants: rows(&tx, "mcp_grants", "client_id", id)?,
        };
        for sharing in sharing_key(&tx, id)? {
            removed
                .client
                .extend(rows(&tx, "mcp_clients", "id", &sharing)?);
            removed
                .grants
                .extend(rows(&tx, "mcp_grants", "client_id", &sharing)?);
        }
        tx.execute("DELETE FROM mcp_clients WHERE id=?1", [id])?;
        tx.commit()?;
        Ok((!removed.client.is_empty()).then_some(removed))
    }
    /// Puts a just removed agent and its rules back as they were. Requests it
    /// had waiting are gone.
    pub fn mcp_restore_removed_client(&self, removed: &RemovedClient) -> AppResult<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        for row in &removed.client {
            let text = |column: &str| {
                row.iter().find_map(|(name, value)| match value {
                    rusqlite::types::Value::Text(text) if name == column => Some(text.as_str()),
                    _ => None,
                })
            };
            let Some(owner) = text("shares_key_with") else {
                continue;
            };
            // It called again meanwhile and was asked to connect: the one the
            // user already knew takes that place.
            tx.execute(
                "DELETE FROM mcp_clients WHERE shares_key_with=?1 AND kind=?2 AND status='pending'
                   AND NOT EXISTS(SELECT 1 FROM mcp_grants WHERE client_id=mcp_clients.id)",
                params![owner, text("kind")],
            )?;
            let set_up_again = tx
                .prepare("SELECT 1 FROM mcp_clients WHERE shares_key_with=?1 AND kind=?2")?
                .exists(params![owner, text("kind")])?;
            if set_up_again {
                return Err(invalid("This AI app was already connected again."));
            }
        }
        // Without its key, one that borrows it can't come back.
        if let Some(owner) = missing_owner(&tx, &removed.client)? {
            return Err(invalid(owner));
        }
        for (table, rows) in [
            ("mcp_clients", &removed.client),
            ("mcp_grants", &removed.grants),
        ] {
            for row in rows {
                let columns = row
                    .iter()
                    .map(|(name, _)| name.as_str())
                    .collect::<Vec<_>>();
                tx.execute(
                    &format!(
                        "INSERT INTO {table}({}) VALUES({})",
                        columns.join(","),
                        vec!["?"; columns.len()].join(",")
                    ),
                    rusqlite::params_from_iter(row.iter().map(|(_, value)| value)),
                )?;
            }
        }
        // A project deleted meanwhile must not come back into its list.
        prune_project_allowlists(&tx)?;
        tx.commit()?;
        Ok(())
    }
    pub fn mcp_requests(&self) -> AppResult<Vec<RequestView>> {
        Ok(self
            .conn()
            .prepare(&format!(
                "SELECT {REQUEST_COLUMNS} FROM mcp_requests ORDER BY created_at,id"
            ))?
            .query_map([], request_row)?
            .collect::<Result<Vec<_>, _>>()?)
    }
    pub fn mcp_sweep_requests(&self, now: i64) -> AppResult<()> {
        self.conn().execute("UPDATE mcp_requests SET status='expired',decided_at=?1 WHERE status='pending' AND expires_at<=?1",[now])?;
        Ok(())
    }
    pub fn mcp_pending_request(
        &self,
        client_id: &str,
        kind: RequestKind,
        ask: &CallAsk,
        now: i64,
    ) -> AppResult<(RequestView, bool)> {
        let key = request_key(client_id, kind, ask);
        let (scope, range) = if kind == RequestKind::Connect {
            (None, None)
        } else {
            (ask.scope, ask.range)
        };
        let conn = self.conn();
        let inserted=conn.execute("INSERT OR IGNORE INTO mcp_requests(id,client_id,kind,scope,range,tool,dedupe_key,status,created_at,expires_at) VALUES(?1,?2,?3,?4,?5,?6,?7,'pending',?8,?9)",params![Uuid::new_v4().to_string(),client_id,kind.as_str(),scope.map(|v|v.as_str()),range.map(|v|v.as_str()),ask.tool.as_str(),key,now,now+600])?==1;
        let request=conn.query_row(&format!("SELECT {REQUEST_COLUMNS} FROM mcp_requests WHERE dedupe_key=?1 AND status='pending'"),[key],request_row)?;
        Ok((request, inserted))
    }
    pub fn mcp_consume_once(&self, id: &str, now: i64) -> AppResult<bool> {
        Ok(self.conn().execute("UPDATE mcp_requests SET consumed_at=?2 WHERE id=?1 AND status='approved' AND kind='once' AND consumed_at IS NULL AND expires_at>?2 AND decided_at>?2-600",params![id,now])?==1)
    }
    pub fn mcp_decide_request(&self, id: &str, decision: &str, now: i64) -> AppResult<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let request = tx.query_row(
            &format!("SELECT {REQUEST_COLUMNS} FROM mcp_requests WHERE id=?1"),
            [id],
            request_row,
        )?;
        if request.status != "pending" || request.expires_at <= now {
            return Err(invalid(
                "This approval request has expired or was already decided.",
            ));
        }
        let client = tx.query_row(
            &format!("SELECT {CLIENT_COLUMNS} FROM mcp_clients WHERE id=?1"),
            [&request.client_id],
            client_row,
        )?;
        if client.status == "revoked" {
            return Err(invalid("This AI app was revoked."));
        }
        if request.kind == RequestKind::Connect {
            if decision != "allow" && decision != "deny" {
                return Err(invalid("Approve or deny this connection."));
            }
            if decision == "allow" {
                if client.token_hint.is_none() || client.reported_name.is_none() {
                    return Err(invalid("Set up this AI app first."));
                }
                // Asked before each Claude app had its own connection.
                if client
                    .reported_name
                    .as_deref()
                    .is_some_and(|name| client.other_claude(name).is_some())
                {
                    return Err(invalid(
                        "This request is out of date. Use the AI app again, then approve the new one.",
                    ));
                }
                tx.execute("UPDATE mcp_clients SET status='approved',approved_at=?2,approved_name=reported_name WHERE id=?1",params![client.id,now])?;
            }
        } else {
            if request.scope == Some(Scope::RawActivity)
                && !["allow_1h", "deny"].contains(&decision)
            {
                return Err(invalid("Raw activity requires a one-hour approval."));
            }
            match decision {
                "allow_once" => {}
                "allow" | "allow_1h" | "always_deny" => {
                    let input = GrantInput {
                        scope: request
                            .scope
                            .ok_or_else(|| invalid("Request has no scope."))?,
                        mode: if decision == "always_deny" {
                            "deny"
                        } else {
                            "allow"
                        }
                        .into(),
                        max_range: request.range,
                        include_search_queries: false,
                        expires_at: (decision == "allow_1h").then_some(now + 3600),
                    };
                    put_grant(&tx, Some(&client.id), &input, "approval", now)?;
                }
                "deny" => {}
                _ => return Err(invalid("Choose a valid approval decision.")),
            }
        }
        let denied = matches!(decision, "deny" | "always_deny");
        tx.execute("UPDATE mcp_requests SET status=?2,decided_at=?3,kind=CASE WHEN ?4 THEN 'once' ELSE kind END WHERE id=?1",params![id,if denied {"denied"} else {"approved"},now,decision=="allow_once"])?;
        tx.commit()?;
        Ok(())
    }
    pub fn mcp_append_audit(&self, row: &AuditRow) -> AppResult<()> {
        self.conn().execute("INSERT INTO mcp_audit(at,client_id,client_label,reported_name,tool,scope,range,query_preview,decision,reason,grant_id,request_id,item_count,bytes,duration_ms,project_id,details) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)",params![row.at,row.client_id,row.client_label,row.reported_name,row.tool,row.scope,row.range,row.query_preview,row.decision,row.reason,row.grant_id,row.request_id,row.item_count,row.bytes,row.duration_ms,row.project_id,row.details.as_ref().map(serde_json::to_string).transpose()?])?;
        Ok(())
    }
    pub fn mcp_audit(&self, filter: &AuditFilter) -> AppResult<Vec<AuditRow>> {
        let conn = self.conn();
        let mut rows = conn.prepare("SELECT id,at,client_id,client_label,reported_name,tool,scope,range,query_preview,decision,reason,grant_id,request_id,item_count,bytes,duration_ms,project_id,details FROM mcp_audit WHERE (?1 IS NULL OR client_id=?1) AND (?2 IS NULL OR decision=?2) AND (?3 IS NULL OR tool=?3) AND (?4 IS NULL OR at>=?4) AND (?5 IS NULL OR id<?5) ORDER BY id DESC LIMIT ?6")?.query_map(params![filter.client_id,filter.decision,filter.tool,filter.since,filter.before_id,filter.limit.unwrap_or(200).clamp(1,200) as i64],|r|Ok(AuditRow{id:r.get(0)?,at:r.get(1)?,client_id:r.get(2)?,client_label:r.get(3)?,reported_name:r.get(4)?,tool:r.get(5)?,scope:r.get(6)?,range:r.get(7)?,query_preview:r.get(8)?,decision:r.get(9)?,reason:r.get(10)?,grant_id:r.get(11)?,request_id:r.get(12)?,item_count:r.get(13)?,bytes:r.get(14)?,duration_ms:r.get(15)?,project_id:r.get(16)?,details:r.get::<_,Option<String>>(17)?.and_then(|json|serde_json::from_str(&json).ok()),project_names:vec![],projects_gone:0}))?.collect::<Result<Vec<_>,_>>()?;
        let projects = conn
            .prepare("SELECT id,name,status,merged_into FROM projects")?
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    (
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, Option<String>>(3)?,
                    ),
                ))
            })?
            .collect::<Result<HashMap<_, _>, _>>()?;
        // A merged project lives on in the one it was merged into.
        let surviving = |id: &String| {
            let mut id = id.clone();
            let mut seen = BTreeSet::new();
            while seen.insert(id.clone()) {
                match projects.get(&id) {
                    Some((_, status, Some(target))) if status == "merged" => id.clone_from(target),
                    _ => break,
                }
            }
            id
        };
        for row in &mut rows {
            let listed = row.details.iter().flat_map(|details| &details.projects);
            let ids = row
                .project_id
                .iter()
                .chain(listed)
                .map(surviving)
                .collect::<BTreeSet<_>>();
            for id in ids {
                match projects.get(&id) {
                    Some((name, status, _)) if status == "active" || status == "archived" => {
                        row.project_names.push(name.clone())
                    }
                    _ => row.projects_gone += 1,
                }
            }
        }
        Ok(rows)
    }
    /// When `client_id` last called a project tool about `project_id`
    /// (whatever the decision), from the audit log.
    pub fn mcp_last_project_request(
        &self,
        client_id: &str,
        project_id: &str,
    ) -> AppResult<Option<i64>> {
        Ok(self.conn().query_row(
            "SELECT MAX(at) FROM mcp_audit WHERE project_id=?1 AND client_id=?2
               AND tool IN ('get_project_context','report_project_update')",
            params![project_id, client_id],
            |row| row.get(0),
        )?)
    }
}
type Row = Vec<(String, rusqlite::types::Value)>;

const DEAD_KEY: &str = "The key it used was revoked or removed, so it can't come back.";

/// Why the first of `clients` can't be put back, when the connection whose
/// key it uses is gone or revoked.
fn missing_owner(conn: &rusqlite::Connection, clients: &[Row]) -> AppResult<Option<&'static str>> {
    // An owner is restored together with the ones after it.
    let Some((_, rusqlite::types::Value::Text(owner))) = clients
        .first()
        .and_then(|row| row.iter().find(|(name, _)| name == "shares_key_with"))
    else {
        return Ok(None);
    };
    let works = conn
        .prepare("SELECT 1 FROM mcp_clients WHERE id=?1 AND status<>'revoked'")?
        .exists([owner])?;
    Ok((!works).then_some(DEAD_KEY))
}

/// The connections that use the key of `id`.
fn sharing_key(conn: &rusqlite::Connection, id: &str) -> AppResult<Vec<String>> {
    Ok(conn
        .prepare("SELECT id FROM mcp_clients WHERE shares_key_with=?1")?
        .query_map([id], |row| row.get(0))?
        .collect::<Result<_, _>>()?)
}

/// Revokes one agent, its rules and its waiting requests; `None` when it
/// already was.
fn revoke(conn: &rusqlite::Connection, id: &str, now: i64) -> AppResult<Option<RevokedClient>> {
    let Some(status) = conn
        .query_row(
            "SELECT status FROM mcp_clients WHERE id=?1 AND status<>'revoked'",
            [id],
            |row| row.get::<_, String>(0),
        )
        .optional()?
    else {
        return Ok(None);
    };
    let grants = conn
        .prepare("SELECT id FROM mcp_grants WHERE client_id=?1 AND revoked_at IS NULL")?
        .query_map([id], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    conn.execute(
        "UPDATE mcp_clients SET status='revoked',revoked_at=?2 WHERE id=?1",
        params![id, now],
    )?;
    conn.execute(
        "UPDATE mcp_grants SET revoked_at=?2 WHERE client_id=?1 AND revoked_at IS NULL",
        params![id, now],
    )?;
    conn.execute("UPDATE mcp_requests SET status='cancelled',decided_at=?2 WHERE client_id=?1 AND status='pending'",params![id,now])?;
    Ok(Some(RevokedClient {
        id: id.into(),
        status,
        grants,
        sharing: vec![],
    }))
}

/// Gives one agent back what [`revoke`] took; false when it isn't revoked.
fn restore_revoked(conn: &rusqlite::Connection, client: &RevokedClient) -> AppResult<bool> {
    if conn.execute(
        "UPDATE mcp_clients SET status=?2,revoked_at=NULL WHERE id=?1 AND status='revoked'",
        params![client.id, client.status],
    )? != 1
    {
        return Ok(false);
    }
    for grant in &client.grants {
        conn.execute(
            "UPDATE mcp_grants SET revoked_at=NULL WHERE id=?1 AND client_id=?2",
            params![grant, client.id],
        )?;
    }
    Ok(true)
}

/// Every column of the rows of `table` where `column` is `id`.
fn rows(conn: &rusqlite::Connection, table: &str, column: &str, id: &str) -> AppResult<Vec<Row>> {
    let mut statement = conn.prepare(&format!("SELECT * FROM {table} WHERE {column}=?1"))?;
    let names = statement
        .column_names()
        .into_iter()
        .map(str::to_string)
        .collect::<Vec<_>>();
    let rows = statement.query_map([id], |row| {
        names
            .iter()
            .enumerate()
            .map(|(index, name)| Ok((name.clone(), row.get(index)?)))
            .collect::<rusqlite::Result<Row>>()
    })?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

fn put_grant(
    conn: &rusqlite::Connection,
    client_id: Option<&str>,
    input: &GrantInput,
    source: &str,
    now: i64,
) -> AppResult<String> {
    if !["allow", "ask", "deny"].contains(&input.mode.as_str())
        || !["wizard", "user", "approval"].contains(&source)
    {
        return Err(invalid("Invalid grant mode or source."));
    }
    if source == "wizard" && input.scope == Scope::RawActivity {
        return Err(invalid("Raw activity is approved only when requested."));
    }
    if input.scope == Scope::ProjectUpdates {
        if input.max_range.is_some() {
            return Err(invalid("Project updates have no time range."));
        }
        if input.mode != "deny" && (client_id.is_none() || source == "wizard") {
            return Err(invalid(
                "Progress reports are allowed for one AI app at a time, after you choose to.",
            ));
        }
    }
    if matches!(input.scope, Scope::RecentActivity | Scope::Search)
        && input.mode != "deny"
        && input.max_range == Some(Range::H1)
    {
        return Err(invalid("This scope requires at least a 24-hour range."));
    }
    let id = Uuid::new_v4().to_string();
    conn.execute("UPDATE mcp_grants SET revoked_at=?3 WHERE client_id IS ?1 AND scope=?2 AND revoked_at IS NULL",params![client_id,input.scope.as_str(),now])?;
    conn.execute("INSERT INTO mcp_grants(id,client_id,scope,mode,max_range,include_search_queries,source,created_at,expires_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",params![id,client_id,input.scope.as_str(),input.mode,input.max_range.map(|v|v.as_str()),input.include_search_queries,source,now,input.expires_at])?;
    Ok(id)
}

/// Drops every allowlist id that is no longer an active or archived project
/// (deleted, merged away, ignored). Keeping it would grant nothing. Runs on
/// `conn`, so a registry change prunes in its own transaction. Not audited:
/// it only removes ids that grant nothing. Returns how many agents changed.
pub(crate) fn prune_project_allowlists(conn: &rusqlite::Connection) -> AppResult<usize> {
    crate::project_registry::prune_allowlists_in(conn)
}

#[cfg(test)]
mod tests {
    use super::super::catalog::ToolName;
    use super::*;
    const NOW: i64 = 10_000;
    fn profile(mode: &str) -> GrantInput {
        GrantInput {
            scope: Scope::Profile,
            mode: mode.into(),
            max_range: None,
            include_search_queries: false,
            expires_at: None,
        }
    }
    fn ask(scope: Scope) -> CallAsk {
        CallAsk {
            tool: if scope == Scope::RawActivity {
                ToolName::GetRawActivity
            } else {
                ToolName::GetProfile
            },
            scope: Some(scope),
            range: (scope == Scope::RawActivity).then_some(Range::H1),
            query: None,
            limit: 100,
        }
    }
    fn client(db: &Database) -> ClientView {
        db.mcp_create_client("codex", "Codex", None, NOW).unwrap().0
    }
    fn connect(db: &Database, client: &ClientView) {
        db.mcp_touch_client(&client.id, "Codex", "1", NOW).unwrap();
        let (request, _) = db
            .mcp_pending_request(&client.id, RequestKind::Connect, &ask(Scope::Profile), NOW)
            .unwrap();
        db.mcp_decide_request(&request.id, "allow", NOW + 1)
            .unwrap();
    }
    #[test]
    fn tokens_are_hashed_rotated_and_never_in_persistent_columns() {
        let db = Database::in_memory().unwrap();
        let (client, token) = db.mcp_create_client("codex", "Codex", None, NOW).unwrap();
        assert!(token.starts_with("memoprism_mcp_"));
        assert_eq!(db.mcp_lookup_token(&token).unwrap().unwrap().id, client.id);
        let stored: String = db
            .conn()
            .query_row(
                "SELECT token_hash FROM mcp_clients WHERE id=?1",
                [&client.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(stored, token_hash(&token));
        assert!(!stored.contains(&token));
        let rotated = db.mcp_rotate_token(&client.id, NOW + 1).unwrap();
        assert_ne!(rotated, token);
        assert!(db.mcp_lookup_token(&token).unwrap().is_none());
        assert_eq!(
            db.mcp_lookup_token(&rotated).unwrap().unwrap().status,
            "pending"
        );
    }
    #[test]
    fn anonymous_setup_is_deduplicated_and_cannot_approve_without_token() {
        let db = Database::in_memory().unwrap();
        let first = db.mcp_anonymous_client("Codex", "1", NOW).unwrap();
        assert_eq!(
            db.mcp_anonymous_client("Codex", "2", NOW).unwrap().id,
            first.id
        );
        let (request, _) = db
            .mcp_pending_request(&first.id, RequestKind::Connect, &ask(Scope::Profile), NOW)
            .unwrap();
        assert!(db
            .mcp_decide_request(&request.id, "allow", NOW + 1)
            .is_err());
        let (setup, token) = db
            .mcp_create_client("codex", "My Codex", Some(&first.id), NOW + 1)
            .unwrap();
        assert_eq!(setup.id, first.id);
        assert!(db.mcp_lookup_token(&token).unwrap().is_some());
        assert!(db
            .mcp_decide_request(&request.id, "allow", NOW + 2)
            .is_err());
        db.mcp_touch_client(&first.id, "Codex", "2", NOW + 2)
            .unwrap();
        let (request, _) = db
            .mcp_pending_request(
                &first.id,
                RequestKind::Connect,
                &ask(Scope::Profile),
                NOW + 2,
            )
            .unwrap();
        db.mcp_decide_request(&request.id, "allow", NOW + 2)
            .unwrap();
        let approved = db.mcp_client(&first.id).unwrap().unwrap();
        assert_eq!(approved.status, "approved");
        assert_eq!(approved.approved_name.as_deref(), Some("Codex"));
    }
    #[test]
    fn grant_replace_is_atomic_and_checks_reject_invalid_raw_or_missing_range() {
        let db = Database::in_memory().unwrap();
        let client = client(&db);
        let first = db
            .mcp_put_grant(Some(&client.id), &profile("allow"), "user", NOW)
            .unwrap();
        let replacement = db
            .mcp_put_grant(Some(&client.id), &profile("ask"), "user", NOW + 1)
            .unwrap();
        assert_ne!(first.id, replacement.id);
        assert_eq!(db.mcp_grants().unwrap().len(), 1);
        let mut invalid = profile("allow");
        invalid.expires_at = Some(NOW);
        assert!(db
            .mcp_put_grant(Some(&client.id), &invalid, "user", NOW + 2)
            .is_err());
        assert_eq!(db.mcp_grants().unwrap()[0].id, replacement.id);
        let mut raw = GrantInput {
            scope: Scope::RawActivity,
            mode: "allow".into(),
            max_range: Some(Range::H1),
            include_search_queries: false,
            expires_at: Some(NOW + 3600),
        };
        assert!(db.mcp_put_grant(None, &raw, "user", NOW).is_err());
        raw.expires_at = Some(NOW + 86_401);
        assert!(db
            .mcp_put_grant(Some(&client.id), &raw, "user", NOW)
            .is_err());
        raw.expires_at = Some(NOW + 3600);
        raw.max_range = Some(Range::D7);
        assert!(db
            .mcp_put_grant(Some(&client.id), &raw, "user", NOW)
            .is_err());
        raw.scope = Scope::Search;
        raw.max_range = None;
        assert!(db
            .mcp_put_grant(Some(&client.id), &raw, "user", NOW)
            .is_err());
    }
    #[test]
    fn wizard_failure_rolls_back_client_and_all_grants() {
        let db = Database::in_memory().unwrap();
        let bad = GrantInput {
            scope: Scope::RawActivity,
            mode: "allow".into(),
            max_range: Some(Range::H1),
            include_search_queries: false,
            expires_at: Some(NOW + 3600),
        };
        assert!(db
            .mcp_create_client_with_grants(
                "codex",
                "Codex",
                None,
                &[profile("allow"), bad.clone()],
                NOW
            )
            .is_err());
        assert!(db.mcp_clients().unwrap().is_empty());
        assert!(db.mcp_grants().unwrap().is_empty());
        let anon = db.mcp_anonymous_client("Codex", "1", NOW).unwrap();
        assert!(db
            .mcp_create_client_with_grants("codex", "Codex", Some(&anon.id), &[bad], NOW)
            .is_err());
        assert!(db
            .mcp_client(&anon.id)
            .unwrap()
            .unwrap()
            .token_hint
            .is_none());
    }
    #[test]
    fn request_dedupe_once_consumption_expiry_and_raw_choices() {
        let db = Database::in_memory().unwrap();
        let client = client(&db);
        connect(&db, &client);
        let ask = ask(Scope::Profile);
        let (first, inserted) = db
            .mcp_pending_request(&client.id, RequestKind::Scope, &ask, NOW + 2)
            .unwrap();
        assert!(inserted);
        let (same, inserted) = db
            .mcp_pending_request(&client.id, RequestKind::Scope, &ask, NOW + 3)
            .unwrap();
        assert!(!inserted);
        assert_eq!(same.id, first.id);
        db.mcp_decide_request(&first.id, "allow_once", NOW + 4)
            .unwrap();
        assert!(db.mcp_consume_once(&first.id, NOW + 5).unwrap());
        assert!(!db.mcp_consume_once(&first.id, NOW + 5).unwrap());
        let (raw, _) = db
            .mcp_pending_request(
                &client.id,
                RequestKind::Raw,
                &super::tests::ask(Scope::RawActivity),
                NOW + 2,
            )
            .unwrap();
        assert!(db
            .mcp_decide_request(&raw.id, "allow_once", NOW + 3)
            .is_err());
        assert!(db.mcp_decide_request(&raw.id, "allow", NOW + 3).is_err());
        db.mcp_decide_request(&raw.id, "allow_1h", NOW + 3).unwrap();
        let grant = db
            .mcp_grants()
            .unwrap()
            .into_iter()
            .find(|v| v.scope == Scope::RawActivity)
            .unwrap();
        assert_eq!(grant.expires_at, Some(NOW + 3603));
        let (expired, _) = db
            .mcp_pending_request(&client.id, RequestKind::Scope, &ask, NOW + 10)
            .unwrap();
        db.mcp_sweep_requests(NOW + 611).unwrap();
        assert!(db
            .mcp_decide_request(&expired.id, "allow", NOW + 611)
            .is_err());
    }
    #[test]
    fn revoke_cancels_requests_and_grants_and_remove_keeps_audit() {
        let db = Database::in_memory().unwrap();
        let client = client(&db);
        connect(&db, &client);
        db.mcp_put_grant(Some(&client.id), &profile("allow"), "user", NOW + 2)
            .unwrap();
        db.mcp_pending_request(
            &client.id,
            RequestKind::Scope,
            &ask(Scope::Profile),
            NOW + 2,
        )
        .unwrap();
        db.mcp_revoke_client(&client.id, NOW + 3).unwrap();
        assert_eq!(
            db.mcp_client(&client.id).unwrap().unwrap().status,
            "revoked"
        );
        assert!(db.mcp_grants().unwrap().is_empty());
        assert!(!db
            .mcp_requests()
            .unwrap()
            .iter()
            .any(|v| v.status == "pending"));
        db.mcp_remove_client(&client.id).unwrap();
        assert!(db.mcp_client(&client.id).unwrap().is_none());
        assert!(db.mcp_requests().unwrap().is_empty());
    }
    #[test]
    fn a_revoked_agent_reads_nothing_until_undo_gives_back_the_same_access() {
        let db = Database::in_memory().unwrap();
        let (client, token) = db.mcp_create_client("codex", "Codex", None, NOW).unwrap();
        connect(&db, &client);
        db.mcp_put_grant(Some(&client.id), &profile("allow"), "user", NOW)
            .unwrap();
        db.mcp_put_grant(Some(&client.id), &profile("ask"), "user", NOW + 1)
            .unwrap();
        let allowed = || {
            let client = db.mcp_lookup_token(&token).unwrap();
            super::super::consent::evaluate(
                client.as_ref(),
                "codex",
                &ask(Scope::Profile),
                &db.mcp_grants().unwrap(),
                &[],
                false,
                NOW + 5,
            )
        };
        let before = format!("{:?}", allowed());
        let revoked = db.mcp_revoke_client(&client.id, NOW + 2).unwrap().unwrap();
        assert!(db.mcp_grants().unwrap().is_empty());
        assert_ne!(format!("{:?}", allowed()), before);
        // A second press has nothing to take back.
        assert!(db.mcp_revoke_client(&client.id, NOW + 3).unwrap().is_none());

        db.mcp_restore_revoked_client(&revoked).unwrap();
        assert_eq!(format!("{:?}", allowed()), before);
        // Only the rule in force came back, not the one it had replaced.
        let grants = db.mcp_grants().unwrap();
        assert_eq!(grants.len(), 1);
        assert_eq!(grants[0].mode, "ask");
        assert!(db.mcp_restore_revoked_client(&revoked).is_err());
    }
    #[test]
    fn each_claude_app_has_its_own_connection_on_one_key() {
        let db = Database::in_memory().unwrap();
        let (chat, token) = db
            .mcp_create_client("claude_desktop", "Claude chat", None, NOW)
            .unwrap();
        let caller = |token: &str, name: &str| db.mcp_caller(token, name, NOW).unwrap().unwrap();
        // The Code tab may call before any chat does.
        let code = caller(&token, "claude-code");
        assert_eq!(code.shares_key_with.as_deref(), Some(chat.id.as_str()));
        assert_eq!(
            (code.kind.as_str(), code.status.as_str()),
            ("claude_code", "pending")
        );
        assert_eq!(caller(&token, "claude-code").id, code.id);
        assert_eq!(caller(&token, "claude-ai").id, chat.id);
        // Another app on the key is still a changed identity, not a new row.
        assert_eq!(caller(&token, "Cursor").id, chat.id);
        assert_eq!(db.mcp_clients().unwrap().len(), 2);
        // What the user allows one is not allowed to the other.
        db.mcp_put_grant(Some(&chat.id), &profile("allow"), "user", NOW)
            .unwrap();
        assert!(db
            .mcp_clients()
            .unwrap()
            .iter()
            .all(|client| client.grants.is_empty() == (client.id == code.id)));

        // The key is the owner's: a new one is made there, and works for both.
        assert!(db.mcp_rotate_token(&code.id, NOW).is_err());
        let fresh = db.mcp_rotate_token(&chat.id, NOW).unwrap();
        assert!(db.mcp_caller(&token, "claude-code", NOW).unwrap().is_none());
        assert_eq!(caller(&fresh, "claude-code").id, code.id);

        // Revoking the borrower leaves the owner; revoking the owner ends the key.
        let alone = db.mcp_revoke_client(&code.id, NOW).unwrap().unwrap();
        assert_eq!(caller(&fresh, "claude-ai").status, "pending");
        assert_eq!(caller(&fresh, "claude-code").status, "revoked");
        db.mcp_restore_revoked_client(&alone).unwrap();
        let both = db.mcp_revoke_client(&chat.id, NOW).unwrap().unwrap();
        assert_eq!(caller(&fresh, "claude-code").status, "revoked");
        assert!(db
            .mcp_clients()
            .unwrap()
            .iter()
            .all(|client| client.status == "revoked"));
        db.mcp_restore_revoked_client(&both).unwrap();
        assert_eq!(caller(&fresh, "claude-code").status, "pending");

        // Removing the owner takes both, and undo brings both back.
        let before = format!("{:?}", db.mcp_clients().unwrap());
        let removed = db.mcp_remove_client(&chat.id).unwrap().unwrap();
        assert!(db.mcp_clients().unwrap().is_empty());
        db.mcp_restore_removed_client(&removed).unwrap();
        assert_eq!(format!("{:?}", db.mcp_clients().unwrap()), before);
    }
    #[test]
    fn undo_for_a_borrowed_key_survives_new_calls_and_refuses_a_dead_key() {
        let db = Database::in_memory().unwrap();
        let (chat, token) = db
            .mcp_create_client("claude_desktop", "Claude chat", None, NOW)
            .unwrap();
        let code = db.mcp_caller(&token, "claude-code", NOW).unwrap().unwrap();
        db.mcp_put_grant(Some(&code.id), &profile("allow"), "user", NOW)
            .unwrap();
        let before = format!("{:?}", db.mcp_clients().unwrap());

        // It calls between the removal and the undo.
        let removed = db.mcp_remove_client(&code.id).unwrap().unwrap();
        let again = db.mcp_caller(&token, "claude-code", NOW).unwrap().unwrap();
        assert_ne!(again.id, code.id);
        db.mcp_restore_removed_client(&removed).unwrap();
        assert_eq!(format!("{:?}", db.mcp_clients().unwrap()), before);

        // One the user has given rules since then isn't overwritten.
        let removed = db.mcp_remove_client(&code.id).unwrap().unwrap();
        let again = db.mcp_caller(&token, "claude-code", NOW).unwrap().unwrap();
        db.mcp_put_grant(Some(&again.id), &profile("deny"), "user", NOW)
            .unwrap();
        assert!(db.mcp_restore_removed_client(&removed).is_err());
        assert!(db.mcp_client(&again.id).unwrap().is_some());

        // Nothing comes back onto a revoked or removed key.
        let revoked = db.mcp_revoke_client(&again.id, NOW).unwrap().unwrap();
        db.mcp_revoke_client(&chat.id, NOW).unwrap();
        assert!(db.mcp_restore_revoked_client(&revoked).is_err());
        let removed = db.mcp_remove_client(&again.id).unwrap().unwrap();
        db.mcp_remove_client(&chat.id).unwrap();
        assert!(db.mcp_restore_removed_client(&removed).is_err());
        assert!(db.mcp_clients().unwrap().is_empty());
    }
    #[test]
    fn a_claude_app_keeps_its_connection_and_approval_never_moves() {
        let db = Database::in_memory().unwrap();
        let (chat, token) = db
            .mcp_create_client("claude_desktop", "Claude chat", None, NOW)
            .unwrap();
        // A request left from when Claude Code called as this connection.
        db.mcp_touch_client(&chat.id, "claude-code", "1", NOW)
            .unwrap();
        let (left, _) = db
            .mcp_pending_request(&chat.id, RequestKind::Connect, &ask(Scope::Profile), NOW)
            .unwrap();
        assert!(db.mcp_decide_request(&left.id, "allow", NOW).is_err());
        assert_eq!(db.mcp_client(&chat.id).unwrap().unwrap().status, "pending");
        // Whatever the owner is approved as later, Claude Code stays apart.
        let code = db.mcp_caller(&token, "claude-code", NOW).unwrap().unwrap();
        db.conn()
            .execute(
                "UPDATE mcp_clients SET kind='cursor',approved_name='Cursor' WHERE id=?1",
                [&chat.id],
            )
            .unwrap();
        let caller = db.mcp_caller(&token, "claude-code", NOW).unwrap().unwrap();
        assert_eq!(caller.id, code.id);
    }
    #[test]
    fn a_revoked_key_makes_no_connection_for_the_other_claude_app() {
        let db = Database::in_memory().unwrap();
        let (chat, token) = db
            .mcp_create_client("claude_desktop", "Claude chat", None, NOW)
            .unwrap();
        db.mcp_revoke_client(&chat.id, NOW).unwrap();
        let caller = db.mcp_caller(&token, "claude-code", NOW).unwrap().unwrap();
        assert_eq!((caller.id, caller.status.as_str()), (chat.id, "revoked"));
        assert_eq!(db.mcp_clients().unwrap().len(), 1);
    }
    #[test]
    fn a_connection_claude_code_was_approved_on_stays_its_own() {
        let db = Database::in_memory().unwrap();
        // Set up as Claude Desktop, then used and approved for Claude Code.
        let (client, token) = db
            .mcp_create_client("claude_desktop", "Claude Desktop", None, NOW)
            .unwrap();
        db.conn()
            .execute(
                "UPDATE mcp_clients SET status='approved',approved_at=1,
                   reported_name='claude-code',approved_name='claude-code'",
                [],
            )
            .unwrap();
        let caller = |name: &str| db.mcp_caller(&token, name, NOW).unwrap().unwrap();
        assert_eq!(caller("claude-code").id, client.id);
        assert_eq!(db.mcp_clients().unwrap().len(), 1);
        assert_ne!(caller("claude-ai").id, client.id);
        assert_eq!(caller("claude-code").status, "approved");
    }
    #[test]
    fn undoing_a_new_token_puts_the_earlier_one_back() {
        let db = Database::in_memory().unwrap();
        let (client, old) = db.mcp_create_client("codex", "Codex", None, NOW).unwrap();
        let replaced = db.mcp_current_token(&client.id).unwrap().unwrap();
        let new = db.mcp_rotate_token(&client.id, NOW + 1).unwrap();
        assert!(db.mcp_lookup_token(&old).unwrap().is_none());
        db.mcp_restore_token(&replaced).unwrap();
        assert!(db.mcp_lookup_token(&new).unwrap().is_none());
        let restored = db.mcp_lookup_token(&old).unwrap().unwrap();
        assert_eq!(restored.token_hint, client.token_hint);
    }
    #[test]
    fn a_removed_agent_comes_back_with_its_rules_and_project_limits() {
        let db = Database::in_memory().unwrap();
        let (client, token) = db.mcp_create_client("codex", "Codex", None, NOW).unwrap();
        connect(&db, &client);
        db.mcp_put_grant(Some(&client.id), &profile("allow"), "user", NOW)
            .unwrap();
        db.mcp_set_project_allowlist(&client.id, Some(&[]), NOW)
            .unwrap();
        let before = format!("{:?}", db.mcp_clients().unwrap());
        let removed = db.mcp_remove_client(&client.id).unwrap().unwrap();
        assert!(db.mcp_clients().unwrap().is_empty() && db.mcp_grants().unwrap().is_empty());
        assert!(db.mcp_lookup_token(&token).unwrap().is_none());
        db.mcp_restore_removed_client(&removed).unwrap();
        assert_eq!(format!("{:?}", db.mcp_clients().unwrap()), before);
        // Seeing no project is a limit, and it holds.
        assert_eq!(
            db.mcp_clients().unwrap()[0].project_allowlist,
            Some(Vec::new())
        );
        assert!(db.mcp_remove_client("unknown").unwrap().is_none());
    }
    #[test]
    fn audit_details_name_current_projects_and_count_deleted_ones() {
        let db = Database::in_memory().unwrap();
        let project = crate::project_registry::create_project(&db, "Atlas", None).unwrap();
        let mut row = AuditRow {
            id: 0,
            at: NOW,
            client_id: None,
            client_label: "Codex".into(),
            reported_name: None,
            tool: "get_projects".into(),
            scope: Some("projects".into()),
            range: None,
            query_preview: None,
            decision: "allowed".into(),
            reason: "granted".into(),
            grant_id: None,
            request_id: None,
            item_count: 2,
            bytes: 10,
            duration_ms: 0,
            project_id: Some(project.id.clone()),
            details: Some(AuditDetails {
                kinds: BTreeMap::from([("projects".into(), 2)]),
                projects: vec![project.id, "prj_deleted".into()],
            }),
            project_names: vec![],
            projects_gone: 0,
        };
        db.mcp_append_audit(&row).unwrap();
        // A row from before details were recorded.
        row.details = None;
        row.project_id = None;
        db.mcp_append_audit(&row).unwrap();
        let rows = db.mcp_audit(&AuditFilter::default()).unwrap();
        assert_eq!(rows[1].project_names, ["Atlas"]);
        assert_eq!(rows[1].projects_gone, 1);
        assert_eq!(rows[1].details.as_ref().unwrap().kinds["projects"], 2);
        assert!(rows[0].details.is_none() && rows[0].project_names.is_empty());
    }
    #[test]
    fn audit_rows_of_a_merged_project_name_the_one_that_survives() {
        let db = Database::in_memory().unwrap();
        let project = |name: &str| {
            crate::project_registry::create_project(&db, name, None)
                .unwrap()
                .id
        };
        let (first, second, last) = (project("Atlas"), project("Borealis"), project("Cygnus"));
        crate::project_registry::merge_projects(&db, &first, &second).unwrap();
        crate::project_registry::merge_projects(&db, &second, &last).unwrap();
        let row = AuditRow {
            id: 0,
            at: NOW,
            client_id: None,
            client_label: "Codex".into(),
            reported_name: None,
            tool: "get_projects".into(),
            scope: Some("projects".into()),
            range: None,
            query_preview: None,
            decision: "allowed".into(),
            reason: "granted".into(),
            grant_id: None,
            request_id: None,
            item_count: 3,
            bytes: 10,
            duration_ms: 0,
            project_id: Some(first.clone()),
            details: Some(AuditDetails {
                kinds: BTreeMap::new(),
                projects: vec![first.clone(), second.clone(), last],
            }),
            project_names: vec![],
            projects_gone: 0,
        };
        db.mcp_append_audit(&row).unwrap();
        let read = || db.mcp_audit(&AuditFilter::default()).unwrap().remove(0);
        assert_eq!(read().project_names, ["Cygnus"]);
        assert_eq!(read().projects_gone, 0);
        // A cycle ends instead of hanging.
        db.conn()
            .execute(
                "UPDATE projects SET merged_into=?2 WHERE id=?1",
                [&second, &first],
            )
            .unwrap();
        assert_eq!(read().project_names, ["Cygnus"]);
        assert!(read().projects_gone > 0);
    }
    #[test]
    fn audit_filters_paginate_retention_and_delete_all() {
        let db = Database::in_memory().unwrap();
        let client = client(&db);
        let now = chrono::Utc::now().timestamp();
        for (at, decision) in [
            (now - 91 * 86_400, "allowed"),
            (now, "denied"),
            (now, "allowed"),
        ] {
            db.mcp_append_audit(&AuditRow {
                id: 0,
                at,
                client_id: Some(client.id.clone()),
                client_label: "Codex".into(),
                reported_name: Some("Codex".into()),
                tool: "get_profile".into(),
                scope: Some("profile".into()),
                range: None,
                query_preview: None,
                decision: decision.into(),
                reason: "test".into(),
                grant_id: None,
                request_id: None,
                item_count: 0,
                bytes: 0,
                duration_ms: 0,
                project_id: None,
                details: None,
                project_names: vec![],
                projects_gone: 0,
            })
            .unwrap();
        }
        let page = db
            .mcp_audit(&AuditFilter {
                limit: Some(1),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(page.len(), 1);
        assert_eq!(
            db.mcp_audit(&AuditFilter {
                before_id: Some(page[0].id),
                ..Default::default()
            })
            .unwrap()
            .len(),
            2
        );
        assert_eq!(
            db.mcp_audit(&AuditFilter {
                decision: Some("denied".into()),
                ..Default::default()
            })
            .unwrap()
            .len(),
            1
        );
        db.purge_expired(now, true).unwrap();
        assert_eq!(db.mcp_audit(&AuditFilter::default()).unwrap().len(), 2);
        db.delete_all_local_data().unwrap();
        assert!(db.mcp_audit(&AuditFilter::default()).unwrap().is_empty());
        assert!(db.mcp_clients().unwrap().is_empty());
    }
}
