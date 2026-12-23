//! Minimized, exclusion-filtered context for approved clients.
use super::{
    catalog::{Scope, ToolName},
    consent::{evaluate, CallAsk, ClientView, GrantView, Verdict},
};
use crate::{
    agent, capture,
    commands::stable_profile_id,
    db::{map_activity, Database},
    error::AppResult,
    exclusions::Exclusions,
    memory::safe_local_search,
    models::{ActivityEvent, ActivitySource, ProfileDocument, Settings},
    redaction::external_text,
};
use chrono::Utc;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use url::Url;

pub struct ServedPayload {
    pub content: Value,
    pub items: u32,
    pub truncated: bool,
}

impl Database {
    pub(crate) fn mcp_events(
        &self,
        start: i64,
        end: i64,
        max_rows: usize,
    ) -> AppResult<Vec<ActivityEvent>> {
        let conn = self.conn();
        let mut statement = conn.prepare("SELECT id,occurred_at,ended_at,duration_seconds,app_name,window_title,url,page_title,search_query,browser_profile_id,source,is_bootstrap FROM activity_events WHERE occurred_at BETWEEN ?1 AND ?2 ORDER BY occurred_at DESC,id DESC LIMIT ?3")?;
        let rows =
            statement.query_map(rusqlite::params![start, end, max_rows as i64], map_activity)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }
}

fn text(rules: &Exclusions, value: &str, limit: usize) -> Option<String> {
    if rules.mentions_excluded(value) {
        return None;
    }
    let safe = external_text(value, limit);
    (!safe.is_empty()).then_some(safe)
}
/// The profile as shared with this client: its projects are the ones the
/// client may see, and an entry naming a project hidden from it is left out.
fn profile(
    db: &Database,
    settings: &Settings,
    rules: &Exclusions,
    view: &ProjectView,
) -> AppResult<ProfileDocument> {
    let mut profile = db.profile()?;
    let section = |name: &str, values: Vec<String>| {
        values
            .into_iter()
            .filter(|value| {
                !settings
                    .suppressed_profile_items
                    .contains(&stable_profile_id(name, value))
                    && !view.names_hidden(value)
            })
            .filter_map(|value| text(rules, &value, 300))
            .take(20)
            .collect::<Vec<_>>()
    };
    profile.summary = Some(&profile.summary)
        .filter(|summary| !view.names_hidden(summary))
        .and_then(|summary| text(rules, summary, 300))
        .unwrap_or_default();
    profile.interests = section("interests", profile.interests);
    profile.skills = section("skills", profile.skills);
    profile.patterns = section("patterns", profile.patterns);
    profile.active_projects = view.shared.iter().map(|(name, _)| name.clone()).collect();
    Ok(profile)
}

/// The user's projects as one client may see them.
struct ProjectView {
    /// Effective projects inside the client's allowlist, as (name, earlier
    /// names), redacted for agents.
    shared: Vec<(String, Vec<String>)>,
    /// Keys of every name of the effective projects outside the allowlist.
    hidden: Vec<String>,
}

impl ProjectView {
    /// Whether `value` names a project hidden from this client (whole
    /// words, case and punctuation ignored).
    fn names_hidden(&self, value: &str) -> bool {
        if self.hidden.is_empty() {
            return false;
        }
        let words = format!(" {} ", crate::projects::project_key(value));
        self.hidden
            .iter()
            .any(|key| words.contains(&format!(" {key} ")))
    }
}

/// Effective project names with their earlier names, as shared with
/// `client`: only projects its allowlist covers (all without one).
fn projects(
    db: &Database,
    settings: &Settings,
    rules: &Exclusions,
    client: &ClientView,
) -> AppResult<ProjectView> {
    let resolved = crate::projects::effective_projects(
        &db.profile()?.active_projects,
        &db.corrections()?,
        &settings.suppressed_profile_items,
        rules,
    );
    let allowlist = client.project_allowlist.as_deref();
    let (allowed, hidden): (Vec<_>, Vec<_>) = resolved
        .active
        .into_iter()
        .partition(|project| crate::projects::allowlist_covers(allowlist, project));
    let shared = allowed
        .into_iter()
        .filter_map(|project| {
            let name = text(rules, &project.name, 300)?;
            let aliases = project
                .aliases
                .iter()
                .filter_map(|alias| text(rules, alias, 300))
                .collect::<Vec<_>>();
            Some((name, aliases))
        })
        .take(20)
        .collect();
    let hidden = hidden
        .iter()
        .flat_map(|project| std::iter::once(&project.name).chain(&project.aliases))
        .map(|name| crate::projects::project_key(name))
        .filter(|key| !key.is_empty())
        .collect();
    Ok(ProjectView { shared, hidden })
}

fn ranked<T>(
    map: HashMap<String, T>,
    cap: usize,
    score: impl Fn(&T) -> i64,
    value: impl Fn(String, T) -> Value,
) -> Vec<Value> {
    let mut values = map.into_iter().collect::<Vec<_>>();
    values.sort_by(|a, b| score(&b.1).cmp(&score(&a.1)).then(a.0.cmp(&b.0)));
    values
        .into_iter()
        .take(cap)
        .map(|(k, v)| value(k, v))
        .collect()
}
fn aggregate(
    events: &[ActivityEvent],
    search_queries: bool,
    rules: &Exclusions,
    window: (i64, i64),
) -> Value {
    let mut apps = HashMap::<String, f64>::new();
    let mut sites = HashMap::<String, (f64, i64)>::new();
    let mut editors = HashMap::<String, i64>::new();
    let mut queries = HashMap::<String, i64>::new();
    let mut tracked = 0f64;
    // Concurrent tabs, history visits and focus rows overlap; attribute each
    // second once so minutes never exceed the window's wall-clock length, and
    // credit sites only when no non-browser app has focus.
    let shares = crate::db::attribute_time(events, window.0, window.1);
    for ((event, seconds), site_seconds) in events.iter().zip(shares.app).zip(shares.site) {
        let Some(app) = text(rules, &event.app_name, 100) else {
            continue;
        };
        if event.source == ActivitySource::AppFocus {
            tracked += seconds;
        }
        *apps.entry(app.clone()).or_default() += seconds;
        if event.source == ActivitySource::EditorHistory {
            *editors.entry(app).or_default() += 1;
        }
        if let Some(host) = event
            .url
            .as_deref()
            .and_then(crate::prediction::safe_domain)
            .and_then(|s| text(rules, &s, 253))
        {
            let site = sites.entry(host).or_default();
            site.0 += site_seconds;
            site.1 += 1;
        }
        if search_queries {
            if let Some(query) = event
                .search_query
                .as_deref()
                .and_then(|v| text(rules, v, 200))
            {
                *queries.entry(query).or_default() += 1;
            }
        }
    }
    let minutes = |seconds: f64| (seconds / 60.0 + 1e-6).floor() as i64;
    let apps = apps
        .into_iter()
        .map(|(name, seconds)| (name, minutes(seconds)))
        .collect::<HashMap<_, _>>();
    let sites = sites
        .into_iter()
        .map(|(domain, (seconds, visits))| (domain, (minutes(seconds), visits)))
        .collect::<HashMap<_, _>>();
    let mut data = json!({"trackedMinutes":minutes(tracked),"apps":ranked(apps,15,|v|*v,|name,seconds|json!({"name":name,"minutes":seconds})),"sites":ranked(sites,15,|v|v.0,|domain,(minutes,visits)|json!({"domain":domain,"minutes":minutes,"visits":visits})),"editors":ranked(editors,5,|v|*v,|app,changes|json!({"app":app,"changes":changes}))});
    if search_queries {
        data["searchQueries"] = json!(ranked(
            queries,
            10,
            |v| *v,
            |query, count| json!({"query":query,"count":count})
        ));
    }
    data
}

fn raw_url(value: &str, allow_queries: bool) -> Option<String> {
    let mut url = Url::parse(value).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    if !allow_queries {
        url.set_query(None);
        url.set_fragment(None);
    }
    let decoded = percent_encoding::percent_decode_str(url.as_str()).decode_utf8_lossy();
    let lowercase = decoded.to_lowercase();
    if decoded.contains('@')
        || [
            "/users/",
            "/home/",
            "/private/",
            "/tmp/",
            "file://",
            "password",
            "token=",
            "session=",
            "code=",
            "key=",
            "signature=",
            "credential=",
            "secret=",
            "api_key",
            "apikey",
            "bearer",
            "authorization",
            "sk-ant-",
            "sk-proj-",
            "knov_mcp_",
            "ghp_",
        ]
        .iter()
        .any(|marker| lowercase.contains(marker))
    {
        return None;
    }
    // Avoid returning partially truncated URL components.
    (url.as_str().len() <= 2048).then(|| url.to_string())
}

fn shrink(data: &mut Value) -> bool {
    if let Some(arr) = data.as_array_mut() {
        return arr.pop().is_some();
    }
    if let Some(map) = data.as_object_mut() {
        if let Some((_, largest)) = map
            .iter_mut()
            .filter(|(_, v)| v.as_array().is_some_and(|a| !a.is_empty()))
            .max_by_key(|(_, v)| v.to_string().len())
        {
            return shrink(largest);
        }
    }
    false
}

/// `project` focuses `get_project_context` on one project; other tools ignore it.
pub fn serve(
    db: &Database,
    ask: &CallAsk,
    project: Option<&str>,
    search_queries: bool,
    client: &ClientView,
    grants: &[GrantView],
) -> AppResult<ServedPayload> {
    serve_project_at(
        db,
        ask,
        project,
        search_queries,
        client,
        grants,
        Utc::now().timestamp(),
    )
}

/// [`serve`] at a given time (deterministic evaluation).
#[allow(dead_code)] // Used by the evaluation harness.
pub fn serve_at(
    db: &Database,
    ask: &CallAsk,
    search_queries: bool,
    client: &ClientView,
    grants: &[GrantView],
    now: i64,
) -> AppResult<ServedPayload> {
    serve_project_at(db, ask, None, search_queries, client, grants, now)
}

/// Whether `client` may read `scope` itself right now, without a range and
/// without using up a one-time approval.
fn scope_allowed(
    db: &Database,
    settings: &Settings,
    client: &ClientView,
    grants: &[GrantView],
    tool: ToolName,
    now: i64,
) -> AppResult<bool> {
    let ask = CallAsk {
        tool,
        scope: tool.scope(),
        range: None,
        query: None,
        limit: 0,
    };
    Ok(matches!(
        evaluate(
            Some(client),
            client.approved_name.as_deref().unwrap_or(""),
            &ask,
            grants,
            &db.mcp_requests()?,
            settings.agent_sharing_paused,
            now
        ),
        Verdict::Allow { once: None, .. }
    ))
}

/// Applies current exclusions and redaction to every string of `value`. An
/// object with a string naming an excluded app or site is dropped whole, so
/// no item survives with only its sensitive field removed.
#[cfg(test)]
fn scrub(value: Value, rules: &Exclusions) -> Option<Value> {
    scrub_with(value, rules, &|_| false)
}

/// [`scrub`], also dropping every string `reject` matches, and the whole item
/// (object) holding it.
fn scrub_with(value: Value, rules: &Exclusions, reject: &dyn Fn(&str) -> bool) -> Option<Value> {
    match value {
        Value::String(s) if s.is_empty() => Some(Value::String(s)),
        Value::String(s) if reject(&s) => None,
        Value::String(s) => text(rules, &s, 2_000).map(Value::String),
        Value::Array(list) => Some(Value::Array(
            list.into_iter()
                .filter_map(|v| scrub_with(v, rules, reject))
                .collect(),
        )),
        Value::Object(map) => {
            let mut clean = serde_json::Map::new();
            for (key, value) in map {
                let leaf = value.is_string();
                match scrub_with(value, rules, reject) {
                    Some(value) => {
                        clean.insert(key, value);
                    }
                    None if leaf => return None,
                    None => {}
                }
            }
            Some(Value::Object(clean))
        }
        other => Some(other),
    }
}

/// [`serve_at`] with the `get_project_context` project.
pub fn serve_project_at(
    db: &Database,
    ask: &CallAsk,
    project: Option<&str>,
    search_queries: bool,
    client: &ClientView,
    grants: &[GrantView],
    now: i64,
) -> AppResult<ServedPayload> {
    let settings = db.settings()?;
    let rules = Exclusions::from_settings(&settings);
    let start = ask.range.map(|r| now - r.seconds());
    let mut truncated = false;
    let data = match ask.tool {
        ToolName::GetCapabilities => {
            let mut scopes = BTreeMap::new();
            for scope in Scope::ALL {
                let active = grants
                    .iter()
                    .filter(|g| {
                        g.scope == scope
                            && (g.client_id.is_none() || g.client_id.as_deref() == Some(&client.id))
                            && g.revoked_at.is_none()
                            && g.expires_at.is_none_or(|end| end > now)
                    })
                    .collect::<Vec<_>>();
                let best = active
                    .iter()
                    .find(|g| g.mode == "deny")
                    .copied()
                    .or_else(|| {
                        active
                            .into_iter()
                            .max_by_key(|g| (g.client_id.is_some(), g.created_at))
                    });
                scopes.insert(scope.as_str(),best.map(|g|json!({"mode":g.mode,"maxRange":g.max_range,"searchQueries":g.include_search_queries})).unwrap_or(json!({"mode":"ask"})));
            }
            let tools = ToolName::ALL
                .into_iter()
                .map(|t| (t.as_str(), t.scope().map(|s| s.as_str())))
                .collect::<BTreeMap<_, _>>();
            json!({"clientStatus":client.status,"scopes":scopes,"tools":tools,"requestMore":"Call the tool with the scope or range you need. Knov will ask the user for approval."})
        }
        ToolName::GetProfile => {
            let view = projects(db, &settings, &rules, client)?;
            let profile = profile(db, &settings, &rules, &view)?;
            // Project corrections reach agents through get_projects.
            let preferences = db
                .corrections()?
                .iter()
                .filter(|c| c.kind == crate::models::CorrectionKind::Note)
                .filter(|c| !view.names_hidden(&format!("{} {}", c.subject, c.value)))
                .filter_map(|c| text(&rules, &format!("{} — {}", c.subject, c.value), 300))
                .take(20)
                .collect::<Vec<_>>();
            json!({"summary":profile.summary,"interests":profile.interests,"skills":profile.skills,"patterns":profile.patterns,"preferences":preferences})
        }
        ToolName::GetProjects => {
            let view = projects(db, &settings, &rules, client)?;
            let workflows = agent::workflows(db)?.into_iter().filter(|w|w.status!="dismissed").filter_map(|w| {
                // A workflow naming a project hidden from this client is left out.
                if view.names_hidden(&w.title) || w.stats.thread.as_deref().is_some_and(|t|view.names_hidden(t)) || w.steps.iter().any(|s|view.names_hidden(&s.label)||view.names_hidden(&s.title)) {return None;}
                let title = text(&rules,&w.title,300)?;
                if w.steps.iter().any(|s|rules.mentions_excluded(&s.label)||rules.mentions_excluded(&s.title)||s.resource.as_deref().is_some_and(|r|rules.excludes_url(r))) {return None;}
                if w.evidence.iter().any(|e|rules.excludes_interval(e.started_at,e.ended_at)) {return None;}
                let steps = w.steps.iter().filter_map(|s|text(&rules,&s.title,200)).take(8).collect::<Vec<_>>();
                Some(json!({"title":title,"occurrences":w.stats.occurrences,"lastSeenDay":chrono::DateTime::from_timestamp(w.last_seen_at,0).map(|t|t.format("%Y-%m-%d").to_string()),"thread":w.stats.thread.as_deref().and_then(|t|text(&rules,t,200)),"steps":steps}))
            }).take(20).collect::<Vec<_>>();
            let goals = agent::work_state(db, &settings, now)?
                .goals
                .into_iter()
                .filter(|g| !view.names_hidden(&g.title))
                .filter_map(|g| text(&rules, &g.title, 200))
                .take(10)
                .collect::<Vec<_>>();
            // `activeProjects` stays a list of names; earlier names are additive.
            let aliases = view
                .shared
                .iter()
                .filter(|(_, aliases)| !aliases.is_empty())
                .map(|(name, aliases)| (name.clone(), json!(aliases)))
                .collect::<serde_json::Map<_, _>>();
            let names = view
                .shared
                .into_iter()
                .map(|(name, _)| name)
                .collect::<Vec<_>>();
            json!({"activeProjects":names,"projectAliases":aliases,"workflows":workflows,"goals":goals})
        }
        ToolName::GetProjectContext => {
            // Checked as recent activity with its range; project content
            // also needs the projects scope, like search memories need profile.
            if scope_allowed(db, &settings, client, grants, ToolName::GetProjects, now)? {
                let context = crate::intelligence::understanding::agent_context_for(
                    db,
                    &rules,
                    client.project_allowlist.as_deref(),
                    project,
                    ask.query.as_deref(),
                    start.unwrap_or(now),
                    search_queries,
                    now,
                    32 * 1024,
                )?;
                // Text in an allowed project's context that names a hidden
                // project is dropped too, like profile entries and memories.
                // A hidden name that is part of a shared project's own name
                // ("Knov" vs "Knov app") cannot be told apart, so it is kept.
                let mut view = projects(db, &settings, &rules, client)?;
                let shared_keys = view
                    .shared
                    .iter()
                    .flat_map(|(name, aliases)| std::iter::once(name).chain(aliases))
                    .map(|name| format!(" {} ", crate::projects::project_key(name)))
                    .collect::<Vec<_>>();
                view.hidden.retain(|key| {
                    !shared_keys
                        .iter()
                        .any(|shared| shared.contains(&format!(" {key} ")))
                });
                scrub_with(context, &rules, &|value| view.names_hidden(value))
                    .unwrap_or_else(|| json!({}))
            } else {
                json!({"omitted":["projects"]})
            }
        }
        ToolName::ReportProjectUpdate => {
            return Err(crate::error::AppError::InvalidInput(
                "Reports are stored, not served.".into(),
            ))
        }
        ToolName::GetRecentActivity | ToolName::SearchContext | ToolName::GetRawActivity => {
            let rows = db.mcp_events(start.unwrap_or(now), now, 50_001)?;
            truncated = rows.len() > 50_000;
            let mut rows = rows
                .into_iter()
                .take(50_000)
                .filter(|e| !rules.matches_event(e))
                .collect::<Vec<_>>();
            if ask.tool == ToolName::GetRawActivity {
                truncated |= rows.len() > ask.limit;
                let events = rows.iter().take(ask.limit).map(|e|json!({"at":e.occurred_at,"seconds":e.duration_seconds,"app":external_text(&e.app_name,100),"title":if search_queries || e.search_query.is_none() { e.page_title.as_deref().or(e.window_title.as_deref()).and_then(|t|text(&rules,t,200)) } else {None},"url":e.url.as_deref().and_then(|u|raw_url(u,search_queries)),"source":e.source.as_str()})).collect::<Vec<_>>();
                json!({"events":events})
            } else {
                if let Some(query) = &ask.query {
                    let terms = crate::db::meaningful_query_terms(query);
                    rows.retain(|e| {
                        let fields = format!(
                            "{} {} {} {} {}",
                            e.app_name,
                            if search_queries || e.search_query.is_none() {
                                e.window_title.as_deref().unwrap_or("")
                            } else {
                                ""
                            },
                            if search_queries || e.search_query.is_none() {
                                e.page_title.as_deref().unwrap_or("")
                            } else {
                                ""
                            },
                            e.url
                                .as_deref()
                                .and_then(crate::prediction::safe_domain)
                                .unwrap_or_default(),
                            if search_queries {
                                e.search_query.as_deref().unwrap_or("")
                            } else {
                                ""
                            }
                        )
                        .to_lowercase();
                        (terms.is_empty() && crate::db::activity_metric_intent(query))
                            || terms
                                .iter()
                                .any(|term| crate::db::metadata_contains_query_term(&fields, term))
                    });
                }
                let mut data =
                    aggregate(&rows, search_queries, &rules, (start.unwrap_or(now), now));
                if let Some(query) = &ask.query {
                    let mut intervals = rows
                        .iter()
                        .filter(|e| {
                            matches!(
                                e.source,
                                ActivitySource::AppFocus | ActivitySource::ChromeExtension
                            )
                        })
                        .map(crate::exclusions::event_interval)
                        .map(|(start, end)| (start, end.min(now)))
                        .collect::<Vec<_>>();
                    let first = rows.iter().map(|e| e.occurred_at).min();
                    let last = rows
                        .iter()
                        .map(|e| {
                            if matches!(
                                e.source,
                                ActivitySource::AppFocus | ActivitySource::ChromeExtension
                            ) {
                                crate::exclusions::event_interval(e).1.min(now)
                            } else {
                                e.occurred_at
                            }
                        })
                        .max();
                    data["matchedEvents"] = json!(rows.len());
                    data["firstSeenAt"] = json!(first);
                    data["lastSeenAt"] = json!(last);
                    data["observedSpanSeconds"] =
                        json!(last.zip(first).map(|(last, first)| last - first));
                    data["observedActiveSeconds"] =
                        json!(crate::db::merged_interval_seconds(&mut intervals));

                    let profile_ask = CallAsk {
                        tool: ToolName::GetProfile,
                        scope: Some(Scope::Profile),
                        range: None,
                        query: None,
                        limit: 0,
                    };
                    if matches!(
                        evaluate(
                            Some(client),
                            client.approved_name.as_deref().unwrap_or(""),
                            &profile_ask,
                            grants,
                            &db.mcp_requests()?,
                            settings.agent_sharing_paused,
                            now
                        ),
                        Verdict::Allow { once: None, .. }
                    ) {
                        // Only projects this client may see, and no entry
                        // naming one hidden from it.
                        let view = projects(db, &settings, &rules, client)?;
                        let profile = profile(db, &settings, &rules, &view)?;
                        // Notes only; projects come from the resolver via `profile`.
                        let corrections = crate::projects::notes(db.corrections()?)
                            .into_iter()
                            .filter(|c| {
                                let note = format!("{} {}", c.subject, c.value);
                                !rules.mentions_excluded(&note) && !view.names_hidden(&note)
                            })
                            .collect::<Vec<_>>();
                        let memories = safe_local_search(&profile, &corrections, query, 5)
                            .iter()
                            .filter(|m| !view.names_hidden(&m.text))
                            .filter_map(|m| text(&rules, &m.text, 300))
                            .collect::<Vec<_>>();
                        data["memories"] = json!(memories);
                    } else {
                        data["omitted"] = json!(["profile"]);
                    }
                }
                data
            }
        }
    };
    let paused = capture::is_paused(&settings, now);
    let paused_until = settings
        .capture_paused_until
        .filter(|until| paused && *until != capture::PAUSE_UNTIL_RESUMED);
    let mut content = json!({"data":data,"capture":{"paused":paused,"pausedUntil":paused_until},"range":{"start":start,"end":now},"truncated":truncated});
    let cap = if ask.tool == ToolName::GetRawActivity {
        256 * 1024
    } else {
        32 * 1024
    };
    while serde_json::to_vec(&content)?.len() > cap && shrink(&mut content["data"]) {
        truncated = true;
    }
    if serde_json::to_vec(&content)?.len() > cap {
        content["data"] = json!({});
        truncated = true;
    }
    content["truncated"] = json!(truncated);
    let items = content["data"].as_object().map_or(0, |map| {
        map.iter()
            .filter(|(key, _)| key.as_str() != "omitted")
            .filter_map(|(_, v)| v.as_array())
            .map(|list| list.len() as u32)
            .sum()
    });
    Ok(ServedPayload {
        content,
        items,
        truncated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::catalog::Range;
    fn client() -> ClientView {
        ClientView {
            id: "c".into(),
            label: "Agent".into(),
            kind: "codex".into(),
            status: "approved".into(),
            token_hint: Some("abcd".into()),
            reported_name: Some("Agent".into()),
            reported_version: None,
            approved_name: Some("Agent".into()),
            created_at: 0,
            approved_at: Some(0),
            revoked_at: None,
            last_seen_at: None,
            grants: vec![],
            project_allowlist: None,
        }
    }
    fn ask(tool: ToolName, range: Option<Range>) -> CallAsk {
        CallAsk {
            tool,
            scope: tool.scope(),
            range,
            query: None,
            limit: 200,
        }
    }
    fn event(app: &str, title: &str, url: Option<&str>, at: i64) -> ActivityEvent {
        ActivityEvent {
            id: None,
            occurred_at: at,
            ended_at: Some(at + 10),
            duration_seconds: 10,
            app_name: app.into(),
            window_title: Some(title.into()),
            url: url.map(str::to_owned),
            page_title: None,
            search_query: None,
            browser_profile_id: None,
            source: ActivitySource::AppFocus,
            is_bootstrap: false,
        }
    }
    #[test]
    fn aggregate_counts_concurrent_chrome_visits_once() {
        let day = 86_400;
        let window = (0, 30 * day);
        let mut events = Vec::new();
        // Three Chrome profiles each keep a 12-hour visit open every hour, and
        // Chrome focus is captured for the same time.
        for hour in 0..(30 * 24) {
            for (profile, site) in ["a.example", "b.example", "c.example"].iter().enumerate() {
                let mut visit = event(
                    "Google Chrome",
                    "",
                    Some(&format!("https://{site}/{hour}")),
                    hour * 3_600 + profile as i64,
                );
                visit.duration_seconds = 12 * 3_600;
                visit.source = ActivitySource::ChromeHistory;
                events.push(visit);
            }
            let mut focus = event("Google Chrome", "Tab", None, hour * 3_600);
            focus.duration_seconds = 3_600;
            events.push(focus);
        }
        let rules = Exclusions::from_settings(&Settings::default());
        let data = aggregate(&events, false, &rules, window);
        let chrome = data["apps"]
            .as_array()
            .unwrap()
            .iter()
            .find(|app| app["name"] == "Google Chrome")
            .unwrap();
        assert_eq!(chrome["minutes"], 30 * 24 * 60);
        let site_minutes = data["sites"]
            .as_array()
            .unwrap()
            .iter()
            .map(|site| site["minutes"].as_i64().unwrap())
            .sum::<i64>();
        assert!(site_minutes <= 43_200, "{site_minutes}");
        assert_eq!(data["trackedMinutes"], 43_200);
    }

    #[test]
    fn aggregate_gives_no_site_or_app_time_to_background_history() {
        let mut code = event("Visual Studio Code", "main.rs", None, 9 * 3_600);
        code.duration_seconds = 8 * 3_600;
        let mut docs = event(
            "Google Chrome",
            "",
            Some("https://docs.rs/serde"),
            9 * 3_600,
        );
        docs.duration_seconds = 8 * 3_600;
        docs.source = ActivitySource::ChromeHistory;
        // Overnight, capture paused: only a history visit is left.
        let mut night = event(
            "Google Chrome",
            "",
            Some("https://news.example/"),
            20 * 3_600,
        );
        night.duration_seconds = 4 * 3_600;
        night.source = ActivitySource::ChromeHistory;
        let rules = Exclusions::from_settings(&Settings::default());
        let data = aggregate(&[code, docs, night], false, &rules, (0, 86_400));
        let minutes = |list: &str, key: &str, name: &str| {
            data[list]
                .as_array()
                .unwrap()
                .iter()
                .find(|item| item[key] == name)
                .map(|item| item["minutes"].as_i64().unwrap())
        };
        assert_eq!(minutes("apps", "name", "Visual Studio Code"), Some(480));
        assert_eq!(minutes("apps", "name", "Google Chrome"), Some(0));
        assert_eq!(minutes("sites", "domain", "docs.rs"), Some(0));
        // History still says which site an unobserved browser hour went to.
        assert_eq!(minutes("sites", "domain", "news.example"), Some(240));
    }

    #[test]
    fn raw_and_aggregate_remove_historic_exclusions_and_secrets() {
        let db = Database::in_memory().unwrap();
        let now = Utc::now().timestamp();
        let mut allowed = event(
            "Safari",
            "Work /Users/me/Documents Alice@example.com",
            Some("https://docs.example.com/page?q=rust#frag"),
            now - 50,
        );
        allowed.search_query = Some("rust".into());
        db.insert_event(&allowed, "1").unwrap();
        db.insert_event(&event("Slack", "Private", None, now - 60), "2")
            .unwrap();
        db.insert_event(
            &event(
                "Safari",
                "Bank",
                Some("https://app.bank.example/private"),
                now - 70,
            ),
            "3",
        )
        .unwrap();
        db.insert_event(&event("Notes", "Pause secret", None, now - 80), "4")
            .unwrap();
        db.update_settings(|s| {
            s.collection_enabled = true;
            s.excluded_apps = vec!["slack".into()];
            s.excluded_domains = vec!["bank.example".into()];
            s.capture_paused_at = Some(now - 20);
            s.capture_paused_until = Some(i64::MAX);
            s.capture_pause_history = vec![crate::exclusions::PauseSpan {
                start: now - 85,
                end: now - 75,
            }];
            Ok(())
        })
        .unwrap();
        let raw = serve(
            &db,
            &ask(ToolName::GetRawActivity, Some(Range::H1)),
            None,
            false,
            &client(),
            &[],
        )
        .unwrap();
        let body = raw.content.to_string();
        for secret in [
            "Slack",
            "Bank",
            "bank.example",
            "/Users/me",
            "Alice@example.com",
            "q=rust",
            "#frag",
            "Pause secret",
        ] {
            assert!(!body.contains(secret), "{body}");
        }
        assert_eq!(raw.items, 1);
        assert_eq!(raw.content["capture"]["paused"], true);
        assert!(body.contains("https://docs.example.com/page"));
        let grant_query = serve(
            &db,
            &ask(ToolName::GetRecentActivity, Some(Range::H24)),
            None,
            true,
            &client(),
            &[],
        )
        .unwrap();
        assert_eq!(
            grant_query.content["data"]["searchQueries"][0]["query"],
            "rust"
        );
        let no_query = serve(
            &db,
            &ask(ToolName::GetRecentActivity, Some(Range::H24)),
            None,
            false,
            &client(),
            &[],
        )
        .unwrap();
        assert!(no_query.content["data"].get("searchQueries").is_none());
        assert!(no_query.content.to_string().contains("docs.example.com"));
    }
    #[test]
    fn raw_urls_strip_credentials_and_query_by_default() {
        assert_eq!(
            raw_url("https://site.example/path?q=rust#ref", false).as_deref(),
            Some("https://site.example/path")
        );
        assert!(raw_url("https://site.example/path?q=rust#ref", true)
            .unwrap()
            .contains("q=rust"));
        for value in [
            "https://u:p@site.example/",
            "https://site.example/?q=user%40email.test",
            "https://site.example/Users/me/private",
            "https://site.example/?access_token=secret",
        ] {
            assert!(raw_url(value, true).is_none());
        }
    }
    #[test]
    fn raw_response_cap_and_limit_are_enforced() {
        let db = Database::in_memory().unwrap();
        let now = Utc::now().timestamp();
        for i in 0..205 {
            let url = format!("https://example.com/{}", "x".repeat(1800));
            db.insert_event(
                &event("Safari", &"文".repeat(200), Some(&url), now - 100 - i),
                &format!("{i}"),
            )
            .unwrap();
        }
        let result = serve(
            &db,
            &ask(ToolName::GetRawActivity, Some(Range::H1)),
            None,
            false,
            &client(),
            &[],
        )
        .unwrap();
        assert!(result.truncated);
        assert!(result.items < 200);
        assert!(serde_json::to_vec(&result.content).unwrap().len() <= 256 * 1024);
    }
    #[test]
    fn profile_suppression_and_search_scope_are_respected() {
        let db = Database::in_memory().unwrap();
        let profile = ProfileDocument {
            summary: "Builder".into(),
            interests: vec!["Rust".into(), "Slack".into(), "Suppressed".into()],
            ..Default::default()
        };
        db.conn().execute("INSERT INTO profile_versions(created_at,run_day,run_kind,document) VALUES(1,'2026-12-20','daily',?1)",[serde_json::to_string(&profile).unwrap()]).unwrap();
        db.update_settings(|s| {
            s.excluded_apps = vec!["Slack".into()];
            s.suppressed_profile_items = vec![stable_profile_id("interests", "Suppressed")];
            Ok(())
        })
        .unwrap();
        let profile = serve(
            &db,
            &ask(ToolName::GetProfile, None),
            None,
            false,
            &client(),
            &[],
        )
        .unwrap();
        assert_eq!(profile.content["data"]["interests"], json!(["Rust"]));
        let mut query = ask(ToolName::SearchContext, Some(Range::D7));
        query.query = Some("Rust".into());
        let result = serve(&db, &query, None, false, &client(), &[]).unwrap();
        assert_eq!(result.content["data"]["omitted"], json!(["profile"]));
        assert!(result.content["data"].get("memories").is_none());
    }
    #[test]
    fn search_memories_use_effective_projects_not_typed_corrections() {
        use crate::models::CorrectionKind::*;
        let db = Database::in_memory().unwrap();
        let profile = ProfileDocument {
            summary: "Builder".into(),
            active_projects: vec!["Atlas".into(), "Payroll".into()],
            ..Default::default()
        };
        db.conn().execute("INSERT INTO profile_versions(created_at,run_day,run_kind,document) VALUES(1,'2026-12-20','daily',?1)",[serde_json::to_string(&profile).unwrap()]).unwrap();
        let typed =
            |id: &str, kind, subject: &str, target: Option<&str>| crate::models::UserCorrection {
                id: id.into(),
                kind,
                subject: subject.into(),
                target: target.map(Into::into),
                ..Default::default()
            };
        db.upsert_project_correction(&typed("n", ProjectRename, "Orion", Some("Atlas")))
            .unwrap();
        db.upsert_project_correction(&typed("r", ProjectRetire, "Payroll", None))
            .unwrap();
        let mut query = ask(ToolName::SearchContext, Some(Range::D7));
        query.query = Some("Orion Payroll Atlas".into());
        let grants = [GrantView {
            id: "g".into(),
            client_id: None,
            scope: Scope::Profile,
            mode: "allow".into(),
            max_range: None,
            include_search_queries: false,
            source: "user".into(),
            created_at: 1,
            expires_at: None,
            revoked_at: None,
        }];
        let result = serve(&db, &query, None, false, &client(), &grants).unwrap();
        let memories = result.content["data"]["memories"].as_array().unwrap();
        let texts = memories
            .iter()
            .map(|memory| memory.as_str().unwrap())
            .collect::<Vec<_>>();
        assert!(texts.contains(&"Orion"), "{texts:?}");
        assert!(
            texts
                .iter()
                .all(|text| !text.contains("Payroll") && !text.contains("Atlas")),
            "{texts:?}"
        );
    }

    #[test]
    fn a_project_allowlist_limits_profile_projects_and_search_memories() {
        let db = Database::in_memory().unwrap();
        let profile = ProfileDocument {
            summary: "Builds Payroll tooling".into(),
            interests: vec!["Payroll automation".into(), "Rust tooling".into()],
            active_projects: vec!["Atlas".into(), "Payroll".into()],
            ..Default::default()
        };
        db.conn().execute("INSERT INTO profile_versions(created_at,run_day,run_kind,document) VALUES(1,'2026-12-20','daily',?1)",[serde_json::to_string(&profile).unwrap()]).unwrap();
        let grants = [grant(Scope::Profile, None)];
        let mut query = ask(ToolName::SearchContext, Some(Range::D7));
        query.query = Some("Payroll Atlas Rust tooling".into());
        let mut limited = client();
        limited.project_allowlist = Some(vec!["atlas".into()]);
        let body = |client: &ClientView, ask: &CallAsk| {
            serve(&db, ask, None, false, client, &grants)
                .unwrap()
                .content["data"]
                .to_string()
        };
        // Without an allowlist the hidden project is visible, as before.
        assert!(body(&client(), &query).contains("Payroll"));
        let memories = body(&limited, &query);
        assert!(!memories.contains("Payroll"), "{memories}");
        assert!(memories.contains("Atlas"), "{memories}");
        let profile = body(&limited, &ask(ToolName::GetProfile, None));
        assert!(!profile.contains("Payroll"), "{profile}");
        assert!(profile.contains("Rust tooling"), "{profile}");
        let projects = serve(
            &db,
            &ask(ToolName::GetProjects, None),
            None,
            false,
            &limited,
            &[],
        )
        .unwrap();
        assert_eq!(projects.content["data"]["activeProjects"], json!(["Atlas"]));
        // A key no current project has (retired, renamed away, unknown)
        // matches nothing.
        limited.project_allowlist = Some(vec!["orion".into()]);
        let projects = serve(
            &db,
            &ask(ToolName::GetProjects, None),
            None,
            false,
            &limited,
            &[],
        )
        .unwrap();
        assert_eq!(projects.content["data"]["activeProjects"], json!([]));
    }

    #[test]
    fn hidden_project_names_match_whole_words_only() {
        let view = ProjectView {
            shared: vec![],
            hidden: vec!["pay roll".into(), "atlas".into()],
        };
        assert!(view.names_hidden("Fixed the Pay-Roll export"));
        assert!(view.names_hidden("ATLAS: release"));
        assert!(!view.names_hidden("Atlassian docs"));
        assert!(!view.names_hidden("payroll"));
        let open = ProjectView {
            shared: vec![],
            hidden: vec![],
        };
        assert!(!open.names_hidden("Atlas"));
    }

    #[test]
    fn get_projects_returns_effective_names_with_earlier_names() {
        let db = Database::in_memory().unwrap();
        let profile = ProfileDocument {
            active_projects: vec!["Knov alpha".into(), "Payroll".into()],
            ..Default::default()
        };
        db.conn().execute("INSERT INTO profile_versions(created_at,run_day,run_kind,document) VALUES(1,'2026-12-20','daily',?1)",[serde_json::to_string(&profile).unwrap()]).unwrap();
        let typed =
            |id: &str, kind, subject: &str, target: Option<&str>| crate::models::UserCorrection {
                id: id.into(),
                kind,
                subject: subject.into(),
                target: target.map(Into::into),
                ..Default::default()
            };
        use crate::models::CorrectionKind::*;
        for correction in [
            typed("n", ProjectRename, "Knov", Some("Knov alpha")),
            typed("r", ProjectRetire, "Payroll", None),
            typed("a", ProjectAdd, "Orion", None),
        ] {
            db.upsert_project_correction(&correction).unwrap();
        }
        let result = serve(
            &db,
            &ask(ToolName::GetProjects, None),
            None,
            false,
            &client(),
            &[],
        )
        .unwrap();
        assert_eq!(
            result.content["data"]["activeProjects"],
            json!(["Knov", "Orion"])
        );
        assert_eq!(
            result.content["data"]["projectAliases"],
            json!({"Knov": ["Knov alpha"]})
        );
    }

    // ------------------------------------------------- get_project_context

    fn grant(scope: Scope, range: Option<Range>) -> GrantView {
        GrantView {
            id: format!("g-{}", scope.as_str()),
            client_id: Some("c".into()),
            scope,
            mode: "allow".into(),
            max_range: range,
            include_search_queries: false,
            source: "user".into(),
            created_at: 1,
            expires_at: None,
            revoked_at: None,
        }
    }
    /// Knov and Payroll with one agent report each; Knov's mentions a site
    /// excluded afterwards.
    fn seeded_projects(now: i64) -> Database {
        use crate::intelligence::memory_store::{apply_agent_report, AgentIdentity, AgentReport};
        let db = Database::in_memory().unwrap();
        let profile = ProfileDocument {
            active_projects: vec!["Knov".into(), "Payroll".into()],
            ..Default::default()
        };
        db.conn().execute("INSERT INTO profile_versions(created_at,run_day,run_kind,document) VALUES(1,'2026-12-20','daily',?1)",[serde_json::to_string(&profile).unwrap()]).unwrap();
        let agent = AgentIdentity {
            client_id: "c".into(),
            client_name: "Agent".into(),
        };
        let report = |entries: &[&str]| AgentReport {
            completed: entries.iter().map(|v| v.to_string()).collect(),
            ..Default::default()
        };
        apply_agent_report(
            &db,
            &agent,
            "Knov",
            &report(&[
                "Wrote consent migration tests",
                "Compared statements on bank.example portal",
            ]),
            "r1",
            now - 3_600,
        )
        .unwrap();
        apply_agent_report(
            &db,
            &agent,
            "Payroll",
            &report(&["Filed quarterly payroll export"]),
            "r2",
            now - 3_600,
        )
        .unwrap();
        db.update_settings(|s| {
            s.excluded_domains = vec!["bank.example".into()];
            Ok(())
        })
        .unwrap();
        db
    }
    #[test]
    fn project_context_without_projects_scope_omits_all_project_content() {
        let now = 1_800_000_000;
        let db = seeded_projects(now);
        let served = serve_project_at(
            &db,
            &ask(ToolName::GetProjectContext, Some(Range::D7)),
            Some("Knov"),
            false,
            &client(),
            &[grant(Scope::RecentActivity, Some(Range::D30))],
            now,
        )
        .unwrap();
        assert_eq!(served.content["data"], json!({"omitted":["projects"]}));
        assert_eq!(served.items, 0);
        let body = served.content.to_string();
        for private in ["Knov", "Payroll", "consent migration"] {
            assert!(!body.contains(private), "{body}");
        }
    }
    #[test]
    fn project_context_drops_exclusions_and_other_projects() {
        let now = 1_800_000_000;
        let db = seeded_projects(now);
        let grants = [
            grant(Scope::RecentActivity, Some(Range::D30)),
            grant(Scope::Projects, None),
        ];
        let served = serve_project_at(
            &db,
            &ask(ToolName::GetProjectContext, Some(Range::D7)),
            Some("Knov"),
            false,
            &client(),
            &grants,
            now,
        )
        .unwrap();
        let body = served.content.to_string();
        assert!(body.contains("Wrote consent migration tests"), "{body}");
        for private in ["bank.example", "statements", "payroll export"] {
            assert!(!body.contains(private), "{body}");
        }
        assert_eq!(served.content["range"]["start"], now - Range::D7.seconds());
    }
    #[test]
    fn project_context_drops_mentions_of_projects_hidden_from_the_agent() {
        use crate::intelligence::memory_store::{apply_agent_report, AgentIdentity, AgentReport};
        let now = 1_800_000_000;
        let db = seeded_projects(now);
        apply_agent_report(
            &db,
            &AgentIdentity {
                client_id: "c".into(),
                client_name: "Agent".into(),
            },
            "Knov",
            &AgentReport {
                completed: vec![
                    "Moved the Payroll importer behind a flag".into(),
                    "Shipped the consent screen copy".into(),
                ],
                ..Default::default()
            },
            "r-mention",
            now - 1_800,
        )
        .unwrap();
        let grants = [
            grant(Scope::RecentActivity, Some(Range::D30)),
            grant(Scope::Projects, None),
        ];
        let body = |client: &ClientView| {
            serve_project_at(
                &db,
                &ask(ToolName::GetProjectContext, Some(Range::D7)),
                Some("Knov"),
                false,
                client,
                &grants,
                now,
            )
            .unwrap()
            .content
            .to_string()
        };
        // Without an allowlist the mention is shared, as before.
        assert!(body(&client()).contains("Payroll importer"));
        let mut limited = client();
        limited.project_allowlist = Some(vec!["knov".into()]);
        let limited = body(&limited);
        assert!(!limited.contains("Payroll"), "{limited}");
        assert!(
            limited.contains("Shipped the consent screen copy"),
            "{limited}"
        );
    }
    #[test]
    fn project_context_reads_only_the_asked_range() {
        use crate::intelligence::memory_store::{apply_agent_report, AgentIdentity, AgentReport};
        let now = 1_800_000_000;
        let db = seeded_projects(now);
        apply_agent_report(
            &db,
            &AgentIdentity {
                client_id: "c".into(),
                client_name: "Agent".into(),
            },
            "Knov",
            &AgentReport {
                completed: vec!["Rotated the staging signing keys".into()],
                ..Default::default()
            },
            "r-old",
            now - 3 * 86_400,
        )
        .unwrap();
        let grants = [
            grant(Scope::RecentActivity, Some(Range::D30)),
            grant(Scope::Projects, None),
        ];
        let body = |range: Range| {
            serve_project_at(
                &db,
                &ask(ToolName::GetProjectContext, Some(range)),
                Some("Knov"),
                false,
                &client(),
                &grants,
                now,
            )
            .unwrap()
            .content
            .to_string()
        };
        let day = body(Range::H24);
        assert!(day.contains("Wrote consent migration tests"), "{day}");
        assert!(!day.contains("staging signing keys"), "{day}");
        assert!(body(Range::D7).contains("staging signing keys"));
    }
    #[test]
    fn project_context_scrub_drops_whole_items_and_redacts() {
        let rules = Exclusions::from_settings(&Settings {
            excluded_domains: vec!["bank.example".into()],
            excluded_apps: vec!["Slack".into()],
            ..Default::default()
        });
        let value = json!({
            "project": "Knov",
            "items": [
                {"text": "Checked bank.example", "provenance": "observed"},
                {"text": "Mail alice@example.com about /Users/me/notes", "provenance": "inferred"},
                {"text": "", "evidence": [{"label": "Slack thread"}, {"label": "Editor"}]}
            ],
            "count": 3
        });
        let clean = scrub(value, &rules).unwrap();
        let items = clean["items"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        let body = clean.to_string();
        assert!(!body.contains("bank.example") && !body.contains("Slack"));
        assert!(!body.contains("alice@example.com") && !body.contains("/Users/me"));
        assert_eq!(items[1]["evidence"], json!([{"label": "Editor"}]));
        assert_eq!(clean["count"], 3);
        assert!(scrub(json!({"project": "bank.example work"}), &rules).is_none());
    }
    #[test]
    fn project_context_payload_stays_within_the_cap() {
        use crate::intelligence::memory_store::{apply_agent_report, AgentIdentity, AgentReport};
        let now = 1_800_000_000;
        let db = seeded_projects(now);
        let agent = AgentIdentity {
            client_id: "c".into(),
            client_name: "Agent".into(),
        };
        for report in 0..40 {
            let entries = (0..10)
                .map(|entry| {
                    format!(
                        "Report {report} entry {entry} {} {}",
                        ["alpha", "beta", "gamma", "delta", "omega"][entry % 5],
                        "detail ".repeat(25)
                    )
                })
                .collect::<Vec<_>>();
            apply_agent_report(
                &db,
                &agent,
                "Knov",
                &AgentReport {
                    completed: entries.clone(),
                    decisions: entries,
                    ..Default::default()
                },
                &format!("bulk-{report}"),
                now - 600,
            )
            .unwrap();
        }
        let grants = [
            grant(Scope::RecentActivity, Some(Range::D30)),
            grant(Scope::Projects, None),
        ];
        for project in [Some("Knov"), None] {
            let served = serve_project_at(
                &db,
                &ask(ToolName::GetProjectContext, Some(Range::D30)),
                project,
                false,
                &client(),
                &grants,
                now,
            )
            .unwrap();
            assert!(serde_json::to_vec(&served.content).unwrap().len() <= 32 * 1024);
        }
    }
}
