//! Pure consent policy. Ordering here follows the consent decision table.
use super::catalog::{Range, Scope, ToolName};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone)]
pub struct CallAsk {
    pub tool: ToolName,
    pub scope: Option<Scope>,
    pub range: Option<Range>,
    pub query: Option<String>,
    pub limit: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientView {
    pub id: String,
    pub label: String,
    pub kind: String,
    pub status: String,
    pub token_hint: Option<String>,
    pub reported_name: Option<String>,
    pub reported_version: Option<String>,
    pub approved_name: Option<String>,
    pub created_at: i64,
    pub approved_at: Option<i64>,
    pub revoked_at: Option<i64>,
    pub last_seen_at: Option<i64>,
    #[serde(default)]
    pub grants: Vec<GrantView>,
    /// Project keys this agent may see; `None` = every project.
    #[serde(default)]
    pub project_allowlist: Option<Vec<String>>,
    /// The connection whose key it uses, when it has none of its own.
    #[serde(default)]
    pub shares_key_with: Option<String>,
}

/// Which Claude app a reported name is, as a connection kind.
pub(crate) fn claude_kind(reported_name: &str) -> Option<&'static str> {
    match reported_name.trim().to_ascii_lowercase().as_str() {
        "claude-code" => Some("claude_code"),
        "claude-ai" => Some("claude_desktop"),
        _ => None,
    }
}

impl ClientView {
    /// The kind of the other Claude app when that is what `reported_name`
    /// says is calling with this connection's key. The Claude app's Code tab
    /// runs Claude Code with the key meant for chats, for example.
    pub(crate) fn other_claude(&self, reported_name: &str) -> Option<&'static str> {
        let own = self
            .approved_name
            .as_deref()
            .and_then(claude_kind)
            .unwrap_or(&self.kind);
        claude_kind(reported_name)
            .filter(|kind| ["claude_code", "claude_desktop"].contains(&own) && *kind != own)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GrantView {
    pub id: String,
    pub client_id: Option<String>,
    pub scope: Scope,
    pub mode: String,
    pub max_range: Option<Range>,
    pub include_search_queries: bool,
    pub source: String,
    pub created_at: i64,
    pub expires_at: Option<i64>,
    pub revoked_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestView {
    pub id: String,
    pub client_id: String,
    pub kind: RequestKind,
    pub scope: Option<Scope>,
    pub range: Option<Range>,
    pub tool: Option<String>,
    pub dedupe_key: String,
    pub status: String,
    pub created_at: i64,
    pub expires_at: i64,
    pub decided_at: Option<i64>,
    pub consumed_at: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestKind {
    Connect,
    Scope,
    Widen,
    Raw,
    Once,
}
impl RequestKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Connect => "connect",
            Self::Scope => "scope",
            Self::Widen => "widen",
            Self::Raw => "raw",
            Self::Once => "once",
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    SharingPaused,
    UnknownClient,
    Revoked,
    FirstConnection,
    IdentityChanged,
    DeniedByUser,
    RecentlyDenied,
    NotGranted,
    AskEachTime,
    RangeExceedsGrant,
    RawApprovalRequired,
}
impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SharingPaused => "sharing_paused",
            Self::UnknownClient => "unknown_client",
            Self::Revoked => "revoked",
            Self::FirstConnection => "first_connection",
            Self::IdentityChanged => "identity_changed",
            Self::DeniedByUser => "denied_by_user",
            Self::RecentlyDenied => "recently_denied",
            Self::NotGranted => "not_granted",
            Self::AskEachTime => "ask_each_time",
            Self::RangeExceedsGrant => "range_exceeds_grant",
            Self::RawApprovalRequired => "raw_approval_required",
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Allow {
        grant_id: Option<String>,
        once: Option<String>,
        search_queries: bool,
    },
    Pending {
        kind: RequestKind,
        reason: Reason,
    },
    Deny {
        reason: Reason,
    },
}

pub fn request_key(client_id: &str, kind: RequestKind, ask: &CallAsk) -> String {
    let (scope, range) = if kind == RequestKind::Connect {
        (None, None)
    } else {
        (ask.scope, ask.range)
    };
    format!(
        "{}|{}|{}|{}",
        client_id,
        kind.as_str(),
        scope.map(|v| v.as_str()).unwrap_or(""),
        range.map(|v| v.as_str()).unwrap_or("")
    )
}

fn same_ask(request: &RequestView, client: &ClientView, ask: &CallAsk) -> bool {
    request.client_id == client.id
        && request.scope == ask.scope
        && request.range == ask.range
        && request.kind != RequestKind::Connect
}

pub fn evaluate(
    client: Option<&ClientView>,
    reported_name: &str,
    ask: &CallAsk,
    grants: &[GrantView],
    requests: &[RequestView],
    sharing_paused: bool,
    now: i64,
) -> Verdict {
    let pending = |kind, reason| Verdict::Pending { kind, reason };
    let deny = |reason| Verdict::Deny { reason };
    if sharing_paused {
        return deny(Reason::SharingPaused);
    }
    let Some(client) = client else {
        return pending(RequestKind::Connect, Reason::UnknownClient);
    };
    if client.status == "revoked" {
        return deny(Reason::Revoked);
    }
    if (client.status != "approved" || client.approved_name.as_deref() != Some(reported_name))
        && requests.iter().any(|request| {
            request.client_id == client.id
                && request.kind == RequestKind::Connect
                && request.status == "denied"
                && request
                    .decided_at
                    .is_some_and(|at| at <= now && now - at < 600)
        })
    {
        return deny(Reason::RecentlyDenied);
    }
    if client.status != "approved" {
        return pending(RequestKind::Connect, Reason::FirstConnection);
    }
    if client.approved_name.as_deref() != Some(reported_name) {
        return pending(RequestKind::Connect, Reason::IdentityChanged);
    }
    if ask.tool == ToolName::GetCapabilities {
        return Verdict::Allow {
            grant_id: None,
            once: None,
            search_queries: false,
        };
    }
    let matching = grants
        .iter()
        .filter(|grant| {
            Some(grant.scope) == ask.scope
                && (grant.client_id.is_none() || grant.client_id.as_deref() == Some(&client.id))
                && grant.revoked_at.is_none()
                && grant.expires_at.is_none_or(|end| end > now)
        })
        .collect::<Vec<_>>();
    if matching.iter().any(|grant| grant.mode == "deny") {
        return deny(Reason::DeniedByUser);
    }
    if requests.iter().any(|request| {
        same_ask(request, client, ask)
            && request.status == "denied"
            && request
                .decided_at
                .is_some_and(|at| at <= now && now - at < 600)
    }) {
        return deny(Reason::RecentlyDenied);
    }
    // Writes need a rule the user made for this agent: rules for all agents
    // and setup-wizard defaults never authorize them (deny rules still win).
    let write = ask.scope == Some(Scope::ProjectUpdates);
    let best = matching
        .into_iter()
        .filter(|grant| !write || (grant.client_id.is_some() && grant.source != "wizard"))
        .max_by_key(|grant| (grant.client_id.is_some(), grant.created_at));
    let fits = |grant: &GrantView| {
        ask.range
            .is_none_or(|range| grant.max_range.is_some_and(|max| range <= max))
    };
    let allow = |grant: &GrantView| Verdict::Allow {
        grant_id: Some(grant.id.clone()),
        once: None,
        search_queries: grant.include_search_queries,
    };
    let raw = ask.scope == Some(Scope::RawActivity);
    if raw {
        if let Some(grant) = best.filter(|grant| {
            grant.mode == "allow"
                && grant.client_id.is_some()
                && grant
                    .expires_at
                    .is_some_and(|end| end - grant.created_at <= 86_400)
                && matches!(grant.max_range, Some(Range::H1 | Range::H24))
                && fits(grant)
        }) {
            return allow(grant);
        }
    }
    if let Some(request) = requests.iter().find(|request| {
        !raw && same_ask(request, client, ask)
            && request.kind == RequestKind::Once
            && request.status == "approved"
            && request.consumed_at.is_none()
            && request
                .decided_at
                .is_some_and(|at| at <= now && now - at < 600)
            && request.expires_at > now
    }) {
        return Verdict::Allow {
            grant_id: None,
            once: Some(request.id.clone()),
            search_queries: false,
        };
    }
    if raw {
        return pending(RequestKind::Raw, Reason::RawApprovalRequired);
    }
    let Some(best) = best else {
        return pending(RequestKind::Scope, Reason::NotGranted);
    };
    if best.mode == "ask" {
        return pending(RequestKind::Once, Reason::AskEachTime);
    }
    if best.mode == "allow" && fits(best) {
        return allow(best);
    }
    pending(RequestKind::Widen, Reason::RangeExceedsGrant)
}

#[cfg(test)]
mod tests {
    use super::*;
    const NOW: i64 = 10_000;
    pub(super) fn client(status: &str) -> ClientView {
        ClientView {
            id: "c".into(),
            label: "Agent".into(),
            kind: "codex".into(),
            status: status.into(),
            token_hint: Some("1234".into()),
            reported_name: Some("Codex".into()),
            reported_version: None,
            approved_name: Some("Codex".into()),
            created_at: 0,
            approved_at: Some(1),
            revoked_at: None,
            last_seen_at: None,
            grants: vec![],
            project_allowlist: None,
            shares_key_with: None,
        }
    }
    fn ask(scope: Scope, range: Option<Range>) -> CallAsk {
        CallAsk {
            tool: match scope {
                Scope::Profile => ToolName::GetProfile,
                Scope::Projects => ToolName::GetProjects,
                Scope::RecentActivity => ToolName::GetRecentActivity,
                Scope::Search => ToolName::SearchContext,
                Scope::RawActivity => ToolName::GetRawActivity,
                Scope::ProjectUpdates => ToolName::ReportProjectUpdate,
            },
            scope: Some(scope),
            range,
            query: None,
            limit: 100,
        }
    }
    fn grant(scope: Scope, mode: &str, client_id: Option<&str>) -> GrantView {
        GrantView {
            id: "g".into(),
            client_id: client_id.map(str::to_owned),
            scope,
            mode: mode.into(),
            max_range: Some(Range::D7),
            include_search_queries: true,
            source: "user".into(),
            created_at: 1,
            expires_at: None,
            revoked_at: None,
        }
    }
    fn request(ask: &CallAsk, status: &str) -> RequestView {
        RequestView {
            id: "r".into(),
            client_id: "c".into(),
            kind: RequestKind::Once,
            scope: ask.scope,
            range: ask.range,
            tool: Some(ask.tool.as_str().into()),
            dedupe_key: request_key("c", RequestKind::Once, ask),
            status: status.into(),
            created_at: NOW - 100,
            expires_at: NOW + 500,
            decided_at: Some(NOW - 50),
            consumed_at: None,
        }
    }
    fn run(ask: &CallAsk, grants: &[GrantView], requests: &[RequestView]) -> Verdict {
        evaluate(
            Some(&client("approved")),
            "Codex",
            ask,
            grants,
            requests,
            false,
            NOW,
        )
    }
    fn allowed(v: Verdict) -> bool {
        matches!(v, Verdict::Allow { .. })
    }
    #[test]
    fn identity_and_sharing_precede_all_grants() {
        let ask = ask(Scope::Profile, None);
        let grants = [grant(Scope::Profile, "allow", None)];
        assert_eq!(
            evaluate(None, "Codex", &ask, &grants, &[], true, NOW),
            Verdict::Deny {
                reason: Reason::SharingPaused
            }
        );
        assert_eq!(
            evaluate(None, "Codex", &ask, &grants, &[], false, NOW),
            Verdict::Pending {
                kind: RequestKind::Connect,
                reason: Reason::UnknownClient
            }
        );
        assert_eq!(
            evaluate(
                Some(&client("revoked")),
                "Codex",
                &ask,
                &grants,
                &[],
                false,
                NOW
            ),
            Verdict::Deny {
                reason: Reason::Revoked
            }
        );
        assert_eq!(
            evaluate(
                Some(&client("pending")),
                "Codex",
                &ask,
                &grants,
                &[],
                false,
                NOW
            ),
            Verdict::Pending {
                kind: RequestKind::Connect,
                reason: Reason::FirstConnection
            }
        );
        assert_eq!(
            evaluate(
                Some(&client("approved")),
                "Cursor",
                &ask,
                &grants,
                &[],
                false,
                NOW
            ),
            Verdict::Pending {
                kind: RequestKind::Connect,
                reason: Reason::IdentityChanged
            }
        );
    }
    #[test]
    fn capabilities_require_identity_but_no_scope() {
        let mut ask = ask(Scope::Profile, None);
        ask.tool = ToolName::GetCapabilities;
        ask.scope = None;
        assert!(allowed(run(&ask, &[], &[])));
    }
    #[test]
    fn deny_wins_and_client_grant_is_more_specific() {
        let ask = ask(Scope::RecentActivity, Some(Range::H24));
        assert_eq!(
            run(
                &ask,
                &[
                    grant(Scope::RecentActivity, "deny", None),
                    grant(Scope::RecentActivity, "allow", Some("c"))
                ],
                &[]
            ),
            Verdict::Deny {
                reason: Reason::DeniedByUser
            }
        );
        assert_eq!(
            run(
                &ask,
                &[
                    grant(Scope::RecentActivity, "allow", None),
                    grant(Scope::RecentActivity, "ask", Some("c"))
                ],
                &[]
            ),
            Verdict::Pending {
                kind: RequestKind::Once,
                reason: Reason::AskEachTime
            }
        );
        assert!(allowed(run(
            &ask,
            &[
                grant(Scope::RecentActivity, "ask", None),
                grant(Scope::RecentActivity, "allow", Some("c"))
            ],
            &[]
        )));
    }
    #[test]
    fn expired_revoked_unrelated_grants_do_not_authorize() {
        let ask = ask(Scope::Profile, None);
        let mut expired = grant(Scope::Profile, "allow", None);
        expired.expires_at = Some(NOW);
        let mut revoked = grant(Scope::Profile, "allow", None);
        revoked.revoked_at = Some(1);
        assert_eq!(
            run(
                &ask,
                &[
                    expired,
                    revoked,
                    grant(Scope::Projects, "allow", None),
                    grant(Scope::Profile, "allow", Some("other"))
                ],
                &[]
            ),
            Verdict::Pending {
                kind: RequestKind::Scope,
                reason: Reason::NotGranted
            }
        );
    }
    #[test]
    fn ranges_and_rangeless_grants_follow_ceiling() {
        let grant = grant(Scope::RecentActivity, "allow", None);
        assert!(allowed(run(
            &ask(Scope::RecentActivity, Some(Range::H24)),
            std::slice::from_ref(&grant),
            &[]
        )));
        assert!(allowed(run(
            &ask(Scope::RecentActivity, Some(Range::D7)),
            std::slice::from_ref(&grant),
            &[]
        )));
        assert_eq!(
            run(&ask(Scope::RecentActivity, Some(Range::D30)), &[grant], &[]),
            Verdict::Pending {
                kind: RequestKind::Widen,
                reason: Reason::RangeExceedsGrant
            }
        );
        let mut grant = super::tests::grant(Scope::Profile, "allow", None);
        grant.max_range = None;
        assert!(allowed(run(&ask(Scope::Profile, None), &[grant], &[])));
    }
    #[test]
    fn an_expired_allow_rule_grants_nothing_in_any_scope() {
        for scope in Scope::ALL {
            let range = match scope {
                Scope::RecentActivity | Scope::Search => Some(Range::H24),
                Scope::RawActivity => Some(Range::H1),
                _ => None,
            };
            let mut rule = grant(scope, "allow", Some("c"));
            rule.max_range = Some(Range::H24);
            rule.created_at = NOW - 3600;
            rule.expires_at = Some(NOW + 1);
            let ask = ask(scope, range);
            assert!(allowed(run(&ask, std::slice::from_ref(&rule), &[])));
            for end in [NOW, NOW - 1] {
                rule.expires_at = Some(end);
                assert!(!allowed(run(&ask, std::slice::from_ref(&rule), &[])));
            }
        }
    }
    #[test]
    fn once_is_exact_unconsumed_and_recent_and_deny_wins() {
        let ask = ask(Scope::Search, Some(Range::D7));
        let once = request(&ask, "approved");
        assert!(allowed(run(&ask, &[], std::slice::from_ref(&once))));
        assert_eq!(
            run(
                &ask,
                &[grant(Scope::Search, "deny", None)],
                std::slice::from_ref(&once)
            ),
            Verdict::Deny {
                reason: Reason::DeniedByUser
            }
        );
        let mut used = once.clone();
        used.consumed_at = Some(NOW);
        assert!(!allowed(run(&ask, &[], &[used])));
        let mut old = once.clone();
        old.decided_at = Some(NOW - 600);
        assert!(!allowed(run(&ask, &[], &[old])));
        let mut expired = once.clone();
        expired.expires_at = NOW;
        assert!(!allowed(run(&ask, &[], &[expired])));
        let mut wide = ask.clone();
        wide.range = Some(Range::D30);
        assert!(!allowed(run(&wide, &[], &[once])));
    }
    #[test]
    fn denied_request_cooldown_expires() {
        let ask = ask(Scope::Search, Some(Range::H24));
        let mut denied = request(&ask, "denied");
        assert_eq!(
            run(&ask, &[], std::slice::from_ref(&denied)),
            Verdict::Deny {
                reason: Reason::RecentlyDenied
            }
        );
        denied.decided_at = Some(NOW - 600);
        assert_eq!(
            run(&ask, &[], &[denied]),
            Verdict::Pending {
                kind: RequestKind::Scope,
                reason: Reason::NotGranted
            }
        );
    }
    #[test]
    fn raw_requires_explicit_client_grant_with_bounded_expiry_and_range() {
        let ask = ask(Scope::RawActivity, Some(Range::H1));
        let pending = Verdict::Pending {
            kind: RequestKind::Raw,
            reason: Reason::RawApprovalRequired,
        };
        assert_eq!(run(&ask, &[], &[]), pending);
        let mut grant = grant(Scope::RawActivity, "allow", Some("c"));
        grant.max_range = Some(Range::H24);
        grant.created_at = NOW - 100;
        grant.expires_at = Some(NOW + 3600);
        assert!(allowed(run(&ask, std::slice::from_ref(&grant), &[])));
        let mut expired = grant.clone();
        expired.expires_at = Some(NOW);
        assert_eq!(run(&ask, &[expired], &[]), pending);
        let mut general = grant.clone();
        general.client_id = None;
        assert_eq!(run(&ask, &[general], &[]), pending);
        let mut forever = grant.clone();
        forever.expires_at = None;
        assert_eq!(run(&ask, &[forever], &[]), pending);
        grant.expires_at = Some(NOW + 86_400);
        assert_eq!(run(&ask, &[grant], &[]), pending);
    }
    #[test]
    fn project_updates_need_a_client_rule_the_user_made() {
        let ask = ask(Scope::ProjectUpdates, None);
        let rangeless = |scope, mode: &str, client: Option<&str>, source: &str| {
            let mut grant = grant(scope, mode, client);
            grant.max_range = None;
            grant.source = source.into();
            grant
        };
        let not_granted = Verdict::Pending {
            kind: RequestKind::Scope,
            reason: Reason::NotGranted,
        };
        assert_eq!(run(&ask, &[], &[]), not_granted);
        // Rules for all agents, wizard defaults and read scopes never allow writes.
        assert_eq!(
            run(
                &ask,
                &[rangeless(Scope::ProjectUpdates, "allow", None, "user")],
                &[]
            ),
            not_granted
        );
        assert_eq!(
            run(
                &ask,
                &[rangeless(
                    Scope::ProjectUpdates,
                    "allow",
                    Some("c"),
                    "wizard"
                )],
                &[]
            ),
            not_granted
        );
        let reads = Scope::ALL
            .into_iter()
            .filter(|scope| *scope != Scope::ProjectUpdates)
            .map(|scope| rangeless(scope, "allow", Some("c"), "user"))
            .collect::<Vec<_>>();
        assert_eq!(run(&ask, &reads, &[]), not_granted);
        let client_rule = rangeless(Scope::ProjectUpdates, "allow", Some("c"), "approval");
        assert!(allowed(run(&ask, std::slice::from_ref(&client_rule), &[])));
        // A deny rule, for this agent or for all, wins.
        assert_eq!(
            run(
                &ask,
                &[
                    client_rule.clone(),
                    rangeless(Scope::ProjectUpdates, "deny", None, "user")
                ],
                &[]
            ),
            Verdict::Deny {
                reason: Reason::DeniedByUser
            }
        );
        assert_eq!(
            evaluate(
                Some(&client("approved")),
                "Codex",
                &ask,
                std::slice::from_ref(&client_rule),
                &[],
                true,
                NOW
            ),
            Verdict::Deny {
                reason: Reason::SharingPaused
            }
        );
        assert_eq!(
            evaluate(
                Some(&client("revoked")),
                "Codex",
                &ask,
                &[client_rule],
                &[],
                false,
                NOW
            ),
            Verdict::Deny {
                reason: Reason::Revoked
            }
        );
    }
    #[test]
    fn non_approved_identity_never_allows_for_every_tool_and_grant_mode() {
        for tool in ToolName::ALL {
            for status in ["pending", "revoked", ""] {
                for mode in ["allow", "ask", "deny"] {
                    let ask = CallAsk {
                        tool,
                        scope: tool.scope(),
                        range: Some(Range::H1),
                        query: None,
                        limit: 1,
                    };
                    let grants = [grant(tool.scope().unwrap_or(Scope::Profile), mode, None)];
                    let once = request(&ask, "approved");
                    assert!(!allowed(evaluate(
                        Some(&client(status)),
                        "Codex",
                        &ask,
                        &grants,
                        &[once],
                        false,
                        NOW
                    )));
                }
            }
        }
    }
}
