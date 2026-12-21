use super::{
    catalog::{parse_arguments, ToolName},
    consent::{evaluate, CallAsk, ClientView, GrantView, RequestView, Verdict},
    store::{AuditRow, GrantInput},
    wire::{WireErrorCode, WireOp, WireOutcome, WireRequest, WireResponse, WIRE_VERSION},
};
use crate::{
    db::Database,
    error::{AppError, AppResult},
};
use chrono::Utc;
use std::{
    collections::HashMap,
    io,
    sync::{Arc, Condvar, Mutex, RwLock},
    time::{Duration, Instant},
};

pub trait ApprovalNotifier: Send + Sync {
    fn request_created(&self, request: &RequestView);
}
pub struct ConsentHub {
    pub db: Arc<Database>,
    notifier: Arc<dyn ApprovalNotifier>,
    locks: Mutex<HashMap<String, Arc<RwLock<()>>>>,
    policy_lock: RwLock<()>,
    revision: Mutex<u64>,
    changed: Condvar,
    approval_wait: Duration,
    #[cfg(test)]
    before_write: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}
impl ConsentHub {
    pub fn new(db: Arc<Database>, notifier: Arc<dyn ApprovalNotifier>) -> Self {
        Self {
            db,
            notifier,
            locks: Mutex::new(HashMap::new()),
            policy_lock: RwLock::new(()),
            revision: Mutex::new(0),
            changed: Condvar::new(),
            approval_wait: Duration::from_secs(20),
            #[cfg(test)]
            before_write: Mutex::new(None),
        }
    }
    #[cfg(test)]
    pub fn with_wait(mut self, wait: Duration) -> Self {
        self.approval_wait = wait;
        self
    }
    fn client_lock(&self, id: &str) -> Arc<RwLock<()>> {
        self.locks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(id.into())
            .or_insert_with(|| Arc::new(RwLock::new(())))
            .clone()
    }
    pub fn notify(&self) {
        let mut revision = self.revision.lock().unwrap_or_else(|e| e.into_inner());
        *revision = revision.wrapping_add(1);
        self.changed.notify_all();
    }
    pub fn create_client(
        &self,
        kind: &str,
        label: &str,
        anonymous_id: Option<&str>,
        grants: &[GrantInput],
    ) -> AppResult<(ClientView, String)> {
        let _policy = self.policy_lock.write().unwrap_or_else(|e| e.into_inner());
        let now = Utc::now().timestamp();
        let (client, token) =
            self.db
                .mcp_create_client_with_grants(kind, label, anonymous_id, grants, now)?;
        self.notify();
        let client = self
            .db
            .mcp_clients()?
            .into_iter()
            .find(|v| v.id == client.id)
            .ok_or_else(|| AppError::InvalidInput("Agent was removed.".into()))?;
        Ok((client, token))
    }
    pub fn with_policy_write<T>(&self, apply: impl FnOnce() -> AppResult<T>) -> AppResult<T> {
        let _guard = self.policy_lock.write().unwrap_or_else(|e| e.into_inner());
        let value = apply()?;
        self.notify();
        Ok(value)
    }
    pub fn delete_all_local_data(&self) -> AppResult<()> {
        let _guard = self.policy_lock.write().unwrap_or_else(|e| e.into_inner());
        self.db.delete_all_local_data()?;
        self.notify();
        Ok(())
    }

    pub fn audit_transport_error(&self, code: &str) -> AppResult<()> {
        self.db.mcp_append_audit(&AuditRow {
            id: 0,
            at: Utc::now().timestamp(),
            client_id: None,
            client_label: "Unknown agent".into(),
            reported_name: None,
            tool: "transport".into(),
            scope: None,
            range: None,
            query_preview: None,
            decision: "error".into(),
            reason: code.into(),
            grant_id: None,
            request_id: None,
            item_count: 0,
            bytes: 0,
            duration_ms: 0,
        })
    }
    pub fn rotate_client_token(&self, id: &str) -> AppResult<String> {
        let lock = self.client_lock(id);
        let _guard = lock.write().unwrap_or_else(|e| e.into_inner());
        let token = self.db.mcp_rotate_token(id, Utc::now().timestamp())?;
        self.notify();
        Ok(token)
    }
    pub fn revoke_client(&self, id: &str) -> AppResult<()> {
        let lock = self.client_lock(id);
        let _guard = lock.write().unwrap_or_else(|e| e.into_inner());
        self.db.mcp_revoke_client(id, Utc::now().timestamp())?;
        self.notify();
        Ok(())
    }
    pub fn remove_client(&self, id: &str) -> AppResult<()> {
        let lock = self.client_lock(id);
        let _guard = lock.write().unwrap_or_else(|e| e.into_inner());
        self.db.mcp_remove_client(id)?;
        self.notify();
        Ok(())
    }
    pub fn set_grant(&self, client_id: Option<&str>, input: &GrantInput) -> AppResult<GrantView> {
        let _guard = self.policy_lock.write().unwrap_or_else(|e| e.into_inner());
        let grant = self
            .db
            .mcp_put_grant(client_id, input, "user", Utc::now().timestamp())?;
        self.notify();
        Ok(grant)
    }
    pub fn revoke_grant(&self, id: &str) -> AppResult<()> {
        let _guard = self.policy_lock.write().unwrap_or_else(|e| e.into_inner());
        self.db.mcp_revoke_grant(id, Utc::now().timestamp())?;
        self.notify();
        Ok(())
    }
    pub fn decide_request(&self, id: &str, decision: &str) -> AppResult<()> {
        let _guard = self.policy_lock.write().unwrap_or_else(|e| e.into_inner());
        self.db
            .mcp_decide_request(id, decision, Utc::now().timestamp())?;
        self.notify();
        Ok(())
    }
    pub fn set_sharing_paused(&self, paused: bool) -> AppResult<()> {
        let _guard = self.policy_lock.write().unwrap_or_else(|e| e.into_inner());
        self.db.update_settings(|settings| {
            settings.agent_sharing_paused = paused;
            Ok(())
        })?;
        self.notify();
        Ok(())
    }
    fn identity(&self, request: &WireRequest) -> AppResult<Option<ClientView>> {
        request
            .token
            .as_deref()
            .map(|token| self.db.mcp_lookup_token(token))
            .transpose()
            .map(Option::flatten)
    }
    fn verdict(
        &self,
        request: &WireRequest,
        ask: &CallAsk,
    ) -> AppResult<(Option<ClientView>, Verdict)> {
        let client = self.identity(request)?;
        let now = Utc::now().timestamp();
        let verdict = evaluate(
            client.as_ref(),
            request.client.name.trim(),
            ask,
            &self.db.mcp_grants()?,
            &self.db.mcp_requests()?,
            self.db.settings()?.agent_sharing_paused,
            now,
        );
        Ok((client, verdict))
    }
    #[cfg(test)]
    pub fn handle(&self, request: WireRequest) -> WireResponse {
        let mut response = None;
        let id = request.id.clone();
        let result = self.handle_with_writer(request, |value| {
            response = Some(value.clone());
            Ok(())
        });
        response.unwrap_or_else(|| WireResponse {
            v: WIRE_VERSION,
            id,
            outcome: WireOutcome::Error {
                code: WireErrorCode::Internal,
                message: result
                    .err()
                    .map(|_| "Knov could not complete this request.")
                    .unwrap_or("Knov could not complete this request.")
                    .into(),
            },
        })
    }
    pub fn handle_with_writer(
        &self,
        request: WireRequest,
        writer: impl FnOnce(&WireResponse) -> io::Result<()>,
    ) -> io::Result<()> {
        let started = Instant::now();
        let result = self.process(&request, writer, started);
        result.map_err(|error| io::Error::other(error.to_string()))
    }
    fn process(
        &self,
        request: &WireRequest,
        writer: impl FnOnce(&WireResponse) -> io::Result<()>,
        started: Instant,
    ) -> AppResult<()> {
        let error = |code, message: &str| WireOutcome::Error {
            code,
            message: message.into(),
        };
        let mut ask = None;
        let invalid = if request.v != WIRE_VERSION {
            Some(error(
                WireErrorCode::ProtocolMismatch,
                "Unsupported Knov protocol version.",
            ))
        } else if [
            &request.client.name,
            &request.client.version,
            &request.client.instance,
        ]
        .iter()
        .any(|value| {
            value.trim().is_empty()
                || value.trim().chars().count() > 120
                || value.chars().any(char::is_control)
        }) {
            Some(error(
                WireErrorCode::InvalidArguments,
                "Invalid client information.",
            ))
        } else {
            match &request.op {
                WireOp::Hello => {
                    ask = Some(CallAsk {
                        tool: ToolName::GetCapabilities,
                        scope: None,
                        range: None,
                        query: None,
                        limit: 0,
                    });
                    None
                }
                WireOp::Call { tool, arguments } => match ToolName::parse(tool) {
                    None => Some(error(WireErrorCode::UnknownTool, "Unknown Knov tool.")),
                    Some(tool) => match parse_arguments(tool, arguments) {
                        Err(message) => Some(error(WireErrorCode::InvalidArguments, &message)),
                        Ok(args) => {
                            ask = Some(CallAsk {
                                tool,
                                scope: tool.scope(),
                                range: args.range,
                                query: args.query,
                                limit: args.limit,
                            });
                            None
                        }
                    },
                },
            }
        };
        if let Some(outcome) = invalid {
            return self.write_audited(
                request,
                ask.as_ref(),
                outcome,
                (None, None),
                writer,
                started,
            );
        }
        let ask = ask.ok_or_else(|| AppError::InvalidInput("Missing tool.".into()))?;
        self.db.mcp_sweep_requests(Utc::now().timestamp())?;
        let initial = self.identity(request)?;
        let authenticated = initial.is_some();
        let tracked = match initial {
            Some(client) => client,
            None => self.db.mcp_anonymous_client(
                request.client.name.trim(),
                request.client.version.trim(),
                Utc::now().timestamp(),
            )?,
        };
        if authenticated {
            let lock = self.client_lock(&tracked.id);
            let _client = lock.write().unwrap_or_else(|e| e.into_inner());
            if self.identity(request)?.is_some() {
                self.db.mcp_touch_client(
                    &tracked.id,
                    request.client.name.trim(),
                    request.client.version.trim(),
                    Utc::now().timestamp(),
                )?;
            }
        }
        let deadline = Instant::now() + self.approval_wait;
        loop {
            // Read the revision before evaluation so decisions racing evaluation
            // cannot be lost between the database read and the wait.
            let revision = *self.revision.lock().unwrap_or_else(|e| e.into_inner());
            let (client, verdict) = self.verdict(request, &ask)?;
            if authenticated && client.is_none() {
                return self.write_audited(
                    request,
                    Some(&ask),
                    WireOutcome::Denied {
                        reason: "identity_changed".into(),
                        message: "This agent token is no longer valid.".into(),
                    },
                    (Some(&tracked), None),
                    writer,
                    started,
                );
            }
            match verdict {
                Verdict::Deny { reason } => {
                    return self.write_audited(
                        request,
                        Some(&ask),
                        WireOutcome::Denied {
                            reason: reason.as_str().into(),
                            message: "This request is denied by your Knov sharing settings.".into(),
                        },
                        (client.as_ref(), None),
                        writer,
                        started,
                    )
                }
                Verdict::Pending { kind, reason } => {
                    let (pending, inserted) = {
                        // Keep identity and request creation consistent with setup,
                        // rotation, revocation, and the decision displayed in Knov.
                        let _policy = self.policy_lock.read().unwrap_or_else(|e| e.into_inner());
                        let pending_client = if client.is_none() {
                            self.db.mcp_anonymous_client(
                                request.client.name.trim(),
                                request.client.version.trim(),
                                Utc::now().timestamp(),
                            )?
                        } else {
                            tracked.clone()
                        };
                        let lock = self.client_lock(&pending_client.id);
                        let _client = lock.write().unwrap_or_else(|e| e.into_inner());
                        let (_, fresh) = self.verdict(request, &ask)?;
                        if fresh != (Verdict::Pending { kind, reason }) {
                            continue;
                        }
                        self.db.mcp_touch_client(
                            &pending_client.id,
                            request.client.name.trim(),
                            request.client.version.trim(),
                            Utc::now().timestamp(),
                        )?;
                        self.db.mcp_pending_request(
                            &pending_client.id,
                            kind,
                            &ask,
                            Utc::now().timestamp(),
                        )?
                    };
                    if inserted {
                        self.notifier.request_created(&pending);
                    }
                    let guard = self.revision.lock().unwrap_or_else(|e| e.into_inner());
                    if *guard != revision {
                        continue;
                    }
                    let now = Instant::now();
                    if now >= deadline || client.is_none() || matches!(request.op, WireOp::Hello) {
                        drop(guard);
                        return self.write_audited(request,Some(&ask),WireOutcome::Pending{request_id:pending.id,message:"Waiting for your approval in Knov. Approve it there, then ask again.".into()},(Some(&tracked),None),writer,started);
                    }
                    let (_guard, _) = self
                        .changed
                        .wait_timeout(guard, deadline.saturating_duration_since(now))
                        .unwrap_or_else(|e| e.into_inner());
                }
                allowed @ Verdict::Allow { search_queries, .. } => {
                    let Some(client) = client else {
                        continue;
                    };
                    // Build without blocking revocation, then authorize the
                    // completed payload again under the final write guards.
                    let policy_snapshot = serde_json::to_value(self.db.settings()?)?;
                    let built_at = Utc::now().timestamp();
                    let grants = self.db.mcp_grants()?;
                    let outcome = if matches!(request.op, WireOp::Hello) {
                        WireOutcome::Hello {
                            client_status: client.status.clone(),
                        }
                    } else {
                        match super::serve::serve(&self.db, &ask, search_queries, &client, &grants)
                        {
                            Ok(served) => WireOutcome::Ok {
                                content: served.content,
                                items: served.items,
                                truncated: served.truncated,
                            },
                            Err(_) => WireOutcome::Error {
                                code: WireErrorCode::Internal,
                                message: "Knov could not prepare this context.".into(),
                            },
                        }
                    };
                    #[cfg(test)]
                    if let Some(hook) = self.before_write.lock().unwrap().take() {
                        hook();
                    }
                    let lock = self.client_lock(&client.id);
                    let _policy = self.policy_lock.read().unwrap_or_else(|e| e.into_inner());
                    let _client = lock.read().unwrap_or_else(|e| e.into_inner());
                    if *self.revision.lock().unwrap_or_else(|e| e.into_inner()) != revision
                        || serde_json::to_value(self.db.settings()?)? != policy_snapshot
                        || grants.iter().any(|grant| {
                            grant
                                .expires_at
                                .is_some_and(|at| at > built_at && at <= Utc::now().timestamp())
                        })
                    {
                        continue;
                    }
                    let (fresh, final_verdict) = self.verdict(request, &ask)?;
                    if final_verdict != allowed {
                        continue;
                    }
                    let Some(client) = fresh else {
                        continue;
                    };
                    if let Verdict::Allow {
                        once: Some(ref id), ..
                    } = allowed
                    {
                        if !self.db.mcp_consume_once(id, Utc::now().timestamp())? {
                            continue;
                        }
                    }
                    return self.write_audited(
                        request,
                        Some(&ask),
                        outcome,
                        (Some(&client), Some(&allowed)),
                        writer,
                        started,
                    );
                }
            }
        }
    }
    fn write_audited(
        &self,
        request: &WireRequest,
        ask: Option<&CallAsk>,
        outcome: WireOutcome,
        authorization: (Option<&ClientView>, Option<&Verdict>),
        writer: impl FnOnce(&WireResponse) -> io::Result<()>,
        started: Instant,
    ) -> AppResult<()> {
        let (client, verdict) = authorization;
        let (decision, reason, mut request_id, items, bytes) = match &outcome {
            WireOutcome::Hello { .. } => ("allowed", "connected", None, 0, 0),
            WireOutcome::Ok { content, items, .. } => (
                "allowed",
                "granted",
                None,
                *items,
                serde_json::to_vec(content)?.len() as u32,
            ),
            WireOutcome::Pending { request_id, .. } => (
                "pending",
                "approval_required",
                Some(request_id.clone()),
                0,
                0,
            ),
            WireOutcome::Denied { reason, .. } => ("denied", reason.as_str(), None, 0, 0),
            WireOutcome::Error { .. } => ("error", "invalid_request", None, 0, 0),
        };
        let grant_id = match verdict {
            Some(Verdict::Allow { grant_id, once, .. }) => {
                request_id = once.clone();
                grant_id.clone()
            }
            _ => None,
        };
        let query_preview = ask
            .and_then(|ask| ask.query.as_deref())
            .map(|query| crate::redaction::external_text(query, 80));
        self.db.mcp_append_audit(&AuditRow {
            id: 0,
            at: Utc::now().timestamp(),
            client_id: client.map(|v| v.id.clone()),
            client_label: client
                .map(|v| crate::redaction::external_text(&v.label, 80))
                .unwrap_or_else(|| crate::redaction::external_text(&request.client.name, 80)),
            reported_name: Some(crate::redaction::external_text(&request.client.name, 120)),
            tool: match &request.op {
                WireOp::Hello => "hello".into(),
                WireOp::Call { tool, .. } => crate::redaction::external_text(tool, 120),
            },
            scope: ask.and_then(|a| a.scope).map(|s| s.as_str().into()),
            range: ask.and_then(|a| a.range).map(|r| r.as_str().into()),
            query_preview,
            decision: decision.into(),
            reason: reason.into(),
            grant_id,
            request_id,
            item_count: items,
            bytes,
            duration_ms: started.elapsed().as_millis().min(u64::MAX as u128) as u64,
        })?;
        writer(&WireResponse {
            v: WIRE_VERSION,
            id: request.id.clone(),
            outcome,
        })?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::{catalog::Scope, store::AuditFilter, wire::ClientInfoWire};
    use super::*;
    use serde_json::json;
    use std::sync::mpsc;
    struct Notifier(mpsc::Sender<RequestView>);
    impl ApprovalNotifier for Notifier {
        fn request_created(&self, request: &RequestView) {
            let _ = self.0.send(request.clone());
        }
    }
    fn setup(wait: Duration) -> (Arc<ConsentHub>, mpsc::Receiver<RequestView>) {
        let (tx, rx) = mpsc::channel();
        let db = Arc::new(Database::in_memory().unwrap());
        (
            Arc::new(ConsentHub::new(db, Arc::new(Notifier(tx))).with_wait(wait)),
            rx,
        )
    }
    fn request(token: Option<&str>, tool: &str) -> WireRequest {
        WireRequest {
            v: WIRE_VERSION,
            id: "request".into(),
            token: token.map(str::to_owned),
            client: ClientInfoWire {
                name: "Codex".into(),
                version: "1".into(),
                instance: "instance".into(),
            },
            op: WireOp::Call {
                tool: tool.into(),
                arguments: json!({}),
            },
        }
    }
    fn approved(hub: &ConsentHub) -> (ClientView, String) {
        let (client, token) = hub
            .create_client(
                "codex",
                "Codex",
                None,
                &[GrantInput {
                    scope: Scope::Profile,
                    mode: "allow".into(),
                    max_range: None,
                    include_search_queries: false,
                    expires_at: None,
                }],
            )
            .unwrap();
        hub.db
            .mcp_touch_client(&client.id, "Codex", "1", Utc::now().timestamp())
            .unwrap();
        let ask = CallAsk {
            tool: ToolName::GetCapabilities,
            scope: None,
            range: None,
            query: None,
            limit: 0,
        };
        let (pending, _) = hub
            .db
            .mcp_pending_request(
                &client.id,
                super::super::consent::RequestKind::Connect,
                &ask,
                Utc::now().timestamp(),
            )
            .unwrap();
        hub.decide_request(&pending.id, "allow").unwrap();
        (hub.db.mcp_client(&client.id).unwrap().unwrap(), token)
    }
    #[test]
    fn unknown_identity_never_served_and_pending_is_deduplicated() {
        let (hub, rx) = setup(Duration::ZERO);
        for _ in 0..2 {
            assert!(matches!(
                hub.handle(request(Some("unknown"), "get_profile")).outcome,
                WireOutcome::Pending { .. }
            ));
        }
        assert_eq!(hub.db.mcp_clients().unwrap().len(), 1);
        assert_eq!(hub.db.mcp_requests().unwrap().len(), 1);
        assert_eq!(rx.try_iter().count(), 1);
        assert_eq!(hub.db.mcp_audit(&AuditFilter::default()).unwrap().len(), 2);
    }
    #[test]
    fn approval_wakes_connection_and_first_scope_call() {
        let (hub, rx) = setup(Duration::from_secs(2));
        let (client, token) = hub.create_client("codex", "Codex", None, &[]).unwrap();
        let worker = hub.clone();
        let worker_token = token.clone();
        let thread =
            std::thread::spawn(move || worker.handle(request(Some(&worker_token), "get_profile")));
        let connect = rx.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(connect.kind, super::super::consent::RequestKind::Connect);
        hub.decide_request(&connect.id, "allow").unwrap();
        let scope = rx.recv_timeout(Duration::from_secs(1)).unwrap();
        hub.decide_request(&scope.id, "allow").unwrap();
        assert!(matches!(
            thread.join().unwrap().outcome,
            WireOutcome::Ok { .. }
        ));
        assert_eq!(
            hub.db.mcp_client(&client.id).unwrap().unwrap().status,
            "approved"
        );
        assert!(hub.db.mcp_audit(&AuditFilter::default()).unwrap()[0]
            .grant_id
            .is_some());
    }
    #[test]
    fn revoke_during_wait_wakes_promptly_and_cancels_pending() {
        let (hub, rx) = setup(Duration::from_secs(20));
        let (client, token) = approved(&hub);
        hub.revoke_grant(&hub.db.mcp_grants().unwrap()[0].id)
            .unwrap();
        let worker = hub.clone();
        let thread =
            std::thread::spawn(move || worker.handle(request(Some(&token), "get_profile")));
        let _ = rx.recv_timeout(Duration::from_secs(1)).unwrap();
        let start = Instant::now();
        hub.revoke_client(&client.id).unwrap();
        assert!(
            matches!(thread.join().unwrap().outcome,WireOutcome::Denied{ref reason,..} if reason=="revoked")
        );
        assert!(start.elapsed() < Duration::from_secs(1));
        assert!(!hub
            .db
            .mcp_requests()
            .unwrap()
            .iter()
            .any(|v| v.status == "pending"));
    }
    #[test]
    fn revoke_between_payload_and_write_discards_payload() {
        let (hub, _) = setup(Duration::ZERO);
        let (client, token) = approved(&hub);
        let writer_hub = hub.clone();
        *hub.before_write.lock().unwrap() = Some(Box::new(move || {
            writer_hub.revoke_client(&client.id).unwrap()
        }));
        let response = hub.handle(request(Some(&token), "get_profile"));
        assert!(matches!(response.outcome,WireOutcome::Denied{ref reason,..} if reason=="revoked"));
        let rows = hub.db.mcp_audit(&AuditFilter::default()).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].bytes, 0);
    }
    #[test]
    fn policy_change_after_payload_is_rechecked_before_write() {
        let (hub, _) = setup(Duration::ZERO);
        let (_, token) = approved(&hub);
        let writer_hub = hub.clone();
        *hub.before_write.lock().unwrap() = Some(Box::new(move || {
            writer_hub.set_sharing_paused(true).unwrap()
        }));
        assert!(
            matches!(hub.handle(request(Some(&token),"get_profile")).outcome,WireOutcome::Denied{ref reason,..} if reason=="sharing_paused")
        );
    }
    #[test]
    fn capture_pause_does_not_block_authorized_agent_reads() {
        let (hub, _) = setup(Duration::ZERO);
        let (_, token) = approved(&hub);
        hub.db
            .update_settings(|s| {
                s.capture_paused_at = Some(Utc::now().timestamp() - 1);
                s.capture_paused_until = Some(i64::MAX);
                Ok(())
            })
            .unwrap();
        let response = hub.handle(request(Some(&token), "get_profile"));
        let WireOutcome::Ok { content, .. } = response.outcome else {
            panic!("authorized read failed")
        };
        assert_eq!(content["capture"]["paused"], true);
    }
    #[test]
    fn audit_covers_errors_without_content_or_secrets() {
        let (hub, _) = setup(Duration::ZERO);
        let mut wrong = request(None, "get_profile");
        wrong.v = 0;
        assert!(matches!(
            hub.handle(wrong).outcome,
            WireOutcome::Error {
                code: WireErrorCode::ProtocolMismatch,
                ..
            }
        ));
        assert!(matches!(
            hub.handle(request(None, "invented")).outcome,
            WireOutcome::Error {
                code: WireErrorCode::UnknownTool,
                ..
            }
        ));
        let mut invalid = request(None, "get_profile");
        invalid.op = WireOp::Call {
            tool: "get_profile".into(),
            arguments: json!({"query":"private"}),
        };
        assert!(matches!(
            hub.handle(invalid).outcome,
            WireOutcome::Error {
                code: WireErrorCode::InvalidArguments,
                ..
            }
        ));
        let (_, token) = approved(&hub);
        let mut secret = request(Some(&token), "search_context");
        secret.op = WireOp::Call {
            tool: "search_context".into(),
            arguments: json!({"query":"password=secret", "range":"24h"}),
        };
        secret.client.name = "Authorization Bearer secret".into();
        let _ = hub.handle(secret);
        let rows = hub.db.mcp_audit(&AuditFilter::default()).unwrap();
        assert_eq!(rows.len(), 4);
        let serialized = serde_json::to_string(&rows).unwrap();
        assert!(!serialized.contains("password=secret"));
        assert!(!serialized.contains("Bearer secret"));
        assert!(!serialized.contains(&token));
    }
    #[test]
    fn once_approval_is_consumed_and_does_not_create_grant() {
        let (hub, rx) = setup(Duration::ZERO);
        let (client, token) = approved(&hub);
        hub.revoke_grant(&hub.db.mcp_grants().unwrap()[0].id)
            .unwrap();
        assert!(matches!(
            hub.handle(request(Some(&token), "get_profile")).outcome,
            WireOutcome::Pending { .. }
        ));
        let pending = rx.recv_timeout(Duration::from_secs(1)).unwrap();
        hub.decide_request(&pending.id, "allow_once").unwrap();
        assert!(matches!(
            hub.handle(request(Some(&token), "get_profile")).outcome,
            WireOutcome::Ok { .. }
        ));
        let row = hub
            .db
            .mcp_audit(&AuditFilter {
                client_id: Some(client.id),
                ..Default::default()
            })
            .unwrap()
            .remove(0);
        assert_eq!(row.request_id, Some(pending.id));
        assert!(matches!(
            hub.handle(request(Some(&token), "get_profile")).outcome,
            WireOutcome::Pending { .. }
        ));
        assert!(hub.db.mcp_grants().unwrap().is_empty());
    }
}
