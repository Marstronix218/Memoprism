//! Minimized, exclusion-filtered context for approved clients.
use super::{
    catalog::{Scope, ToolName},
    consent::{evaluate, CallAsk, ClientView, GrantView, Verdict},
};
use crate::{
    agent, capture,
    db::{map_activity, Database},
    error::AppResult,
    exclusions::Exclusions,
    intelligence::{
        personal_facts::{self, SharedFact},
        relevance::{Entry, Topic},
    },
    models::{ActivityEvent, ActivitySource, Settings},
    project_registry::about_suggestions,
    redaction::external_text,
};
#[cfg(test)]
use chrono::Utc;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use url::Url;

pub struct ServedPayload {
    pub content: Value,
    pub items: u32,
    pub truncated: bool,
    /// Ids of the projects `content` names. For the audit log only.
    pub projects: Vec<String>,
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

    /// Every project name or key Memoprism has stored: work sessions, project
    /// memory, agent reports and every saved profile's project list, so
    /// retired, renamed, hidden and model-dropped projects are included.
    fn mcp_known_project_names(&self) -> AppResult<Vec<String>> {
        let conn = self.conn();
        let mut names = Vec::new();
        for sql in [
            "SELECT DISTINCT project_name FROM work_sessions WHERE project_name IS NOT NULL",
            "SELECT DISTINCT project_key FROM work_sessions WHERE project_key IS NOT NULL",
            "SELECT DISTINCT project_key FROM project_memory_items",
            "SELECT DISTINCT project_key FROM agent_project_reports",
            "SELECT DISTINCT p.value FROM profile_versions v,
               json_each(CASE WHEN json_valid(v.document) THEN v.document ELSE '{}' END,
                         '$.activeProjects') p
             WHERE p.type='text'",
        ] {
            let mut statement = conn.prepare(sql)?;
            let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
            names.extend(rows.collect::<Result<Vec<_>, _>>()?);
        }
        Ok(names)
    }

    /// Ids of events in `[start, end]` work sessions of the projects with
    /// `keys` (direct or contextual, as `project_event_ids` attributes them
    /// for project context) and in no session of another project.
    fn mcp_project_event_ids(
        &self,
        keys: &HashSet<String>,
        start: i64,
        end: i64,
    ) -> AppResult<HashSet<i64>> {
        let conn = self.conn();
        let mut statement = conn.prepare(
            "SELECT e.event_id,s.project_key FROM work_session_events e
             JOIN work_sessions s ON s.id=e.session_id
             WHERE e.attribution<>'interruption' AND s.project_key IS NOT NULL
               AND s.ended_at>=?1 AND s.started_at<=?2",
        )?;
        let rows = statement.query_map(rusqlite::params![start, end], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?;
        let (mut ours, mut others) = (HashSet::new(), HashSet::new());
        for row in rows {
            let (id, key) = row?;
            if keys.contains(&key) {
                ours.insert(id);
            } else {
                others.insert(id);
            }
        }
        ours.retain(|id| !others.contains(id));
        Ok(ours)
    }
}

fn text(rules: &Exclusions, value: &str, limit: usize) -> Option<String> {
    if rules.mentions_excluded(value) {
        return None;
    }
    let safe = external_text(value, limit);
    (!safe.is_empty()).then_some(safe)
}
/// Most facts, decisions and notes a `get_profile` answer to a query carries.
const PROFILE_MAX_MATCHES: usize = 10;
/// Most preferences, and most notes, `get_profile` returns without a query.
const PROFILE_MAX_GENERAL: usize = 10;
/// Most `memories` in a `search_context` answer.
const SEARCH_MAX_MEMORIES: usize = 5;

/// What this client may know about the user as a person: facts and decisions
/// the user confirmed, and the user's own notes, most recent first. Never the
/// inferred profile, a suggestion or a decision the user has changed. An
/// entry naming an excluded app or site, or a project hidden from this client,
/// is left out whole, also when only its reason names one.
struct Personal {
    facts: Vec<SharedFact>,
    notes: Vec<String>,
}

fn personal(
    db: &Database,
    rules: &Exclusions,
    view: &ProjectView,
    now: i64,
) -> AppResult<Personal> {
    // `None` drops the whole entry; `Some(None)` is a field left empty.
    let clean = |value: Option<String>| match value {
        None => Some(None),
        Some(value) if view.names_hidden(&value) => None,
        Some(value) => text(rules, &value, 300).map(Some),
    };
    let facts = personal_facts::shared(db, rules, now)?
        .into_iter()
        .filter_map(|fact| {
            Some(SharedFact {
                text: clean(Some(fact.text))??,
                reason: clean(fact.reason)?,
                ruled_out: clean(fact.ruled_out)?,
                ..fact
            })
        })
        .collect();
    // Project corrections reach agents through get_projects.
    let notes = crate::projects::notes(db.corrections()?)
        .into_iter()
        .map(|note| {
            if note.value.trim().is_empty() {
                note.subject
            } else {
                format!("{} — {}", note.subject, note.value)
            }
        })
        .filter(|note| !view.names_hidden(note))
        .filter_map(|note| text(rules, &note, 300))
        .collect();
    Ok(Personal { facts, notes })
}

impl Personal {
    fn len(&self) -> usize {
        self.facts.len() + self.notes.len()
    }

    /// Only what fits `topic`, best first.
    fn about(self, topic: &Topic, limit: usize) -> Vec<Item> {
        let mut items = self
            .facts
            .into_iter()
            .map(Item::Fact)
            .chain(self.notes.into_iter().map(Item::Note))
            .map(Some)
            .collect::<Vec<_>>();
        let entries = items
            .iter()
            .flatten()
            .map(|item| match item {
                Item::Note(note) => Entry {
                    subject: note.clone(),
                    ..Default::default()
                },
                Item::Fact(fact) => fact.entry(),
            })
            .collect::<Vec<_>>();
        let chosen = topic.matching(&entries, limit);
        chosen
            .into_iter()
            .filter_map(|index| items[index].take())
            .collect()
    }

    /// What can apply to any answer: preferences the user confirmed and the
    /// notes they wrote.
    fn general(self) -> Vec<Item> {
        let preferences = self
            .facts
            .into_iter()
            .filter(|fact| fact.category == "preference")
            .take(PROFILE_MAX_GENERAL)
            .map(Item::Fact);
        let notes = self
            .notes
            .into_iter()
            .take(PROFILE_MAX_GENERAL)
            .map(Item::Note);
        preferences.chain(notes).collect()
    }
}

/// The facts, decisions and notes an agent with the profile scope can get,
/// all of them, as the app shows them to the user. Nothing here is sent.
#[derive(Debug, Clone, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SharedProfile {
    pub facts: Vec<SharedEntry>,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SharedEntry {
    pub text: String,
    /// `decision` when the user said why or what they ruled out.
    pub category: String,
    pub reason: Option<String>,
    pub ruled_out: Option<String>,
}

/// Built by the same code as `get_profile`, for one agent with its project
/// limits, or for an agent without any. Writes nothing.
pub(crate) fn shared_profile(
    db: &Database,
    client: Option<&ClientView>,
    now: i64,
) -> AppResult<SharedProfile> {
    let rules = Exclusions::from_settings(&db.settings()?);
    let view = match client {
        Some(client) => projects(db, &rules, client)?,
        None => ProjectView {
            shared: Vec::new(),
            allowed: None,
            hidden: Vec::new(),
        },
    };
    let personal = personal(db, &rules, &view, now)?;
    Ok(SharedProfile {
        facts: personal
            .facts
            .into_iter()
            .map(|fact| SharedEntry {
                category: if fact.is_decision() {
                    personal_facts::DECISION.into()
                } else {
                    fact.category
                },
                text: fact.text,
                reason: fact.reason,
                ruled_out: fact.ruled_out,
            })
            .collect(),
        notes: personal.notes,
    })
}

/// One entry an agent gets.
enum Item {
    Fact(SharedFact),
    Note(String),
}

impl Item {
    /// As one line, for `search_context`.
    fn line(self) -> String {
        match self {
            Self::Note(note) => note,
            Self::Fact(fact) => fact.line(),
        }
    }
}

/// The `get_profile` payload. With a query it holds only what matches. Without
/// one, or with one that names no subject, it holds what can apply to any
/// answer and says how much more there is, by kind and never by content.
fn profile_payload(personal: Personal, query: Option<&str>) -> Value {
    let total = personal.len();
    let topic = query.and_then(Topic::of);
    let mut kinds = BTreeMap::<String, usize>::new();
    for fact in &personal.facts {
        let kind = if fact.is_decision() {
            personal_facts::DECISION
        } else {
            &fact.category
        };
        *kinds.entry(kind.to_string()).or_default() += 1;
    }
    let items = match &topic {
        Some(topic) => personal.about(topic, PROFILE_MAX_MATCHES),
        None => personal.general(),
    };
    let not_shown = total - items.len();
    let (mut facts, mut decisions, mut notes) = (Vec::new(), Vec::new(), Vec::new());
    for item in items {
        let fact = match item {
            Item::Note(note) => {
                notes.push(note);
                continue;
            }
            Item::Fact(fact) => fact,
        };
        let day = chrono::DateTime::from_timestamp(fact.confirmed_at, 0).map(|at| {
            at.with_timezone(&chrono::Local)
                .format("%Y-%m-%d")
                .to_string()
        });
        if !fact.is_decision() {
            facts.push(json!({"text":fact.text,"category":fact.category,"confirmedOn":day}));
            continue;
        }
        let mut decision = json!({"choice":fact.text,"confirmedOn":day});
        for (key, value) in [("reason", fact.reason), ("ruledOut", fact.ruled_out)] {
            if let Some(value) = value {
                decision[key] = json!(value);
            }
        }
        decisions.push(decision);
    }
    let nothing = facts.is_empty() && decisions.is_empty() && notes.is_empty();
    let selection = match topic {
        Some(_) if nothing => json!({
            "basis":"query","notShown":not_shown,
            "note":"Nothing the user confirmed matches this query. Try related words, or ask the user; do not guess."
        }),
        Some(_) => json!({
            "basis":"query","notShown":not_shown,
            "note":"Only what matches the query."
        }),
        None => json!({
            "basis":"general","notShown":not_shown,"confirmedByKind":kinds,
            "note":"No topic was given, so this holds only preferences and notes that can apply to any answer. Call again with a query naming the topic for related plans, interests, skills, routines and decisions."
        }),
    };
    json!({"facts":facts,"decisions":decisions,"notes":notes,"selection":selection})
}

/// The user's projects as one client may see them.
struct ProjectView {
    /// Effective projects inside the client's allowlist, as (name, earlier
    /// names, registry id), redacted for agents.
    shared: Vec<(String, Vec<String>, String)>,
    /// Project keys of every name of the shared projects (what work
    /// sessions store); `None` when the client has no allowlist.
    allowed: Option<HashSet<String>>,
    /// Every project name Memoprism knows that the allowlist does not cover
    /// (current, retired, hidden, renamed-away, model-dropped), as
    /// [`fold_words`] joined by spaces. Empty without an allowlist.
    hidden: Vec<String>,
}

impl ProjectView {
    /// Whether `value` names a project hidden from this client: whole words
    /// after [`fold_words`] (case, punctuation, diacritics, camelCase and
    /// digit boundaries ignored), a trailing "s"/"es" on a text word
    /// allowed. CJK names match anywhere.
    fn names_hidden(&self, value: &str) -> bool {
        if self.hidden.is_empty() {
            return false;
        }
        let forms = [fold_words(value, true), fold_words(value, false)];
        self.hidden.iter().any(|key| {
            let wanted = key.split(' ').collect::<Vec<_>>();
            forms.iter().any(|words| {
                if key.chars().any(is_cjk) {
                    return words.concat().contains(&wanted.concat());
                }
                words.windows(wanted.len()).any(|window| {
                    window.iter().zip(&wanted).all(|(word, want)| {
                        word.strip_prefix(want)
                            .is_some_and(|rest| matches!(rest, "" | "s" | "es"))
                    })
                })
            })
        })
    }

    /// Whether `name` is a name of a project this client may see.
    fn covers(&self, name: &str) -> bool {
        self.allowed
            .as_ref()
            .is_none_or(|keys| keys.contains(&crate::projects::project_key(name)))
    }

    /// For data scoped to the shared projects themselves: a hidden name that
    /// is part of a shared project's own name ("Memoprism" vs "Memoprism app") cannot
    /// be told apart from it, so it is not treated as hidden.
    fn for_shared_data(mut self) -> Self {
        let shared = self
            .shared
            .iter()
            .flat_map(|(name, aliases, _)| std::iter::once(name).chain(aliases))
            .flat_map(|name| [fold_words(name, true), fold_words(name, false)])
            .map(|words| format!(" {} ", words.join(" ")))
            .collect::<Vec<_>>();
        self.hidden
            .retain(|key| !shared.iter().any(|name| name.contains(&format!(" {key} "))));
        self
    }

    /// Whether any text of `event` names a hidden project.
    fn event_names_hidden(&self, event: &ActivityEvent) -> bool {
        [
            Some(event.app_name.as_str()),
            event.window_title.as_deref(),
            event.page_title.as_deref(),
            event.url.as_deref(),
            event.search_query.as_deref(),
        ]
        .into_iter()
        .flatten()
        .any(|value| self.names_hidden(value))
    }
}

fn is_cjk(character: char) -> bool {
    matches!(character as u32, 0x3040..=0x30FF | 0x31F0..=0x31FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0xAC00..=0xD7AF)
}

fn is_combining_mark(character: char) -> bool {
    matches!(character as u32, 0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE20..=0xFE2F)
}

/// A lowercase Latin letter without its diacritic (what NFKD followed by
/// dropping combining marks gives for these), or ligatures spelled out.
fn fold_latin(character: char, out: &mut String) {
    let folded = match character {
        'à'..='å' | 'ā' | 'ă' | 'ą' => "a",
        'æ' => "ae",
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => "c",
        'ð' | 'ď' | 'đ' => "d",
        'è'..='ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => "e",
        'ĝ' | 'ğ' | 'ġ' | 'ģ' => "g",
        'ĥ' | 'ħ' => "h",
        'ì'..='ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => "i",
        'ĳ' => "ij",
        'ĵ' => "j",
        'ķ' | 'ĸ' => "k",
        'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' => "l",
        'ñ' | 'ń' | 'ņ' | 'ň' | 'ŉ' | 'ŋ' => "n",
        'ò'..='ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => "o",
        'œ' => "oe",
        'ŕ' | 'ŗ' | 'ř' => "r",
        'ś' | 'ŝ' | 'ş' | 'š' | 'ș' | 'ſ' => "s",
        'ß' => "ss",
        'ţ' | 'ť' | 'ŧ' | 'ț' => "t",
        'þ' => "th",
        'ù'..='ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => "u",
        'ŵ' => "w",
        'ý' | 'ÿ' | 'ŷ' => "y",
        'ź' | 'ż' | 'ž' => "z",
        other => {
            out.push(other);
            return;
        }
    };
    out.push_str(folded);
}

/// Words of `value` for hidden-name matching: full-width forms and Latin
/// diacritics folded, lowercase, split at punctuation, between CJK scripts,
/// at letter–digit boundaries and, with `camel`, at camelCase boundaries
/// ("PayrollExport", "HTMLParser").
fn fold_words(value: &str, camel: bool) -> Vec<String> {
    let chars = value
        .chars()
        .filter(|character| !is_combining_mark(*character))
        .map(|character| match character as u32 {
            // Full-width ASCII forms.
            code @ 0xFF01..=0xFF5E => char::from_u32(code - 0xFEE0).unwrap_or(character),
            _ => character,
        })
        .collect::<Vec<_>>();
    // Hiragana, katakana, han and hangul runs are words of their own.
    let script = |character: char| match character as u32 {
        0x3040..=0x309F => 1,
        0x30A0..=0x30FF | 0x31F0..=0x31FF => 2,
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF => 3,
        0xAC00..=0xD7AF => 4,
        _ => 0,
    };
    let mut words = Vec::new();
    let mut current = String::new();
    let mut previous: Option<char> = None;
    for (index, &character) in chars.iter().enumerate() {
        if !character.is_alphanumeric() {
            if !current.is_empty() {
                words.push(std::mem::take(&mut current));
            }
            previous = None;
            continue;
        }
        if let Some(previous) = previous {
            let next_lower = chars.get(index + 1).is_some_and(|next| next.is_lowercase());
            let boundary = previous.is_numeric() != character.is_numeric()
                || script(previous) != script(character)
                || (camel
                    && character.is_uppercase()
                    && (previous.is_lowercase() || (previous.is_uppercase() && next_lower)));
            if boundary && !current.is_empty() {
                words.push(std::mem::take(&mut current));
            }
        }
        previous = Some(character);
        for lower in character.to_lowercase().filter(|c| !is_combining_mark(*c)) {
            fold_latin(lower, &mut current);
        }
    }
    if !current.is_empty() {
        words.push(current);
    }
    words
}

/// Active registry projects with their earlier names, as shared with
/// `client`: only projects its allowlist (project ids) covers, all without
/// one. Read-only, so the in-app preview (which builds its payload here)
/// has no side effects: a stale allowlist id (deleted or merged project)
/// covers nothing, since ids are never reused, and registry syncs and
/// project writes prune it from storage.
fn projects(db: &Database, rules: &Exclusions, client: &ClientView) -> AppResult<ProjectView> {
    project_view(db, rules, client.project_allowlist.as_deref())
}

/// Whether a text names any project but the one with id `only`, as for an
/// agent that may see nothing else.
pub(crate) fn names_other_projects(
    db: &Database,
    rules: &Exclusions,
    only: &str,
) -> AppResult<impl Fn(&str) -> bool> {
    let view = project_view(db, rules, Some(&[only.to_string()]))?.for_shared_data();
    Ok(move |text: &str| view.names_hidden(text))
}

fn project_view(
    db: &Database,
    rules: &Exclusions,
    allowlist: Option<&[String]>,
) -> AppResult<ProjectView> {
    let stored = db.profile()?;
    let corrections = db.corrections()?;
    // Confirmed projects only: suggested and archived ones are never served.
    let resolved = crate::projects::resolved(db)?;
    let names = |project: &crate::projects::Project| {
        std::iter::once(project.name.clone())
            .chain(project.aliases.clone())
            .collect::<Vec<_>>()
    };
    let (allowed, hidden): (Vec<_>, Vec<_>) = resolved
        .active
        .iter()
        .partition(|project| crate::projects::allowlist_covers(allowlist, project));
    let shared = allowed
        .iter()
        .filter_map(|project| {
            let name = text(rules, &project.name, 300)?;
            let aliases = project
                .aliases
                .iter()
                .filter_map(|alias| text(rules, alias, 300))
                .collect::<Vec<_>>();
            Some((name, aliases, project.id.clone()))
        })
        .take(20)
        .collect();
    if allowlist.is_none() {
        return Ok(ProjectView {
            shared,
            allowed: None,
            hidden: Vec::new(),
        });
    }
    let allowed_names = allowed
        .iter()
        .flat_map(|project| names(project))
        .collect::<Vec<_>>();
    let allowed_keys = allowed_names
        .iter()
        .map(|name| crate::projects::project_key(name))
        .filter(|key| !key.is_empty())
        .collect::<HashSet<_>>();
    let allowed_folded = allowed_names
        .iter()
        .flat_map(|name| [fold_words(name, true), fold_words(name, false)])
        .map(|words| words.join(" "))
        .collect::<HashSet<_>>();
    // Every name Memoprism knows for a project outside the allowlist.
    let known = hidden
        .iter()
        .flat_map(|project| names(project).into_iter().chain(project.model_name.clone()))
        .chain(resolved.retired.iter().map(|project| project.name.clone()))
        .chain(
            resolved
                .archived
                .iter()
                .chain(&resolved.suggested)
                .flat_map(names),
        )
        .chain(stored.active_projects.iter().cloned())
        .chain(
            corrections
                .iter()
                .filter(|correction| correction.kind != crate::models::CorrectionKind::Note)
                .flat_map(|correction| {
                    std::iter::once(correction.subject.clone()).chain(correction.target.clone())
                }),
        )
        .chain(db.mcp_known_project_names()?);
    let mut hidden = Vec::<String>::new();
    for name in known {
        if allowed_keys.contains(&crate::projects::project_key(&name)) {
            continue;
        }
        for form in [fold_words(&name, true), fold_words(&name, false)] {
            let key = form.join(" ");
            if !key.is_empty() && !allowed_folded.contains(&key) && !hidden.contains(&key) {
                hidden.push(key);
            }
        }
    }
    Ok(ProjectView {
        shared,
        allowed: Some(allowed_keys),
        hidden,
    })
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
            "memoprism_mcp_",
            "hushprism_mcp_", // Credentials issued before the renames.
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

/// The most bytes a served payload (other than raw activity) may take, and
/// so the budget of a `get_project_context` package.
pub const CONTEXT_MAX_BYTES: usize = 32 * 1024;
/// [`CONTEXT_MAX_BYTES`] as an estimated token budget (four bytes a token).
pub const CONTEXT_BUDGET_TOKENS: usize = CONTEXT_MAX_BYTES / 4;

/// Asks an app that may report progress to describe a project without an
/// `about`. Fixed text: nothing from the project goes in it.
const ABOUT_REQUEST: &str = "This project has no description yet. Once you know from this work what the project is and who it is for, suggest one with report_project_update's `about_suggestion`. The user reviews it before it is saved. Skip this if you would have to guess.";

/// [`serve_project_at`] now.
#[cfg(test)]
pub fn serve(
    db: &Database,
    ask: &CallAsk,
    project: Option<&str>,
    search_queries: bool,
    client: &ClientView,
    grants: &[GrantView],
) -> AppResult<ServedPayload> {
    let now = Utc::now().timestamp();
    serve_project_at(db, ask, project, search_queries, client, grants, now)
}

/// The project and task a `get_project_context` call focuses on; other
/// tools ignore both.
#[derive(Debug, Clone, Copy, Default)]
pub struct Focus<'a> {
    pub project: Option<&'a str>,
    pub task: Option<&'a str>,
}

/// [`serve_focused_at`] without a focus (deterministic evaluation).
#[allow(dead_code)] // Used by the evaluation harness.
pub fn serve_at(
    db: &Database,
    ask: &CallAsk,
    search_queries: bool,
    client: &ClientView,
    grants: &[GrantView],
    now: i64,
) -> AppResult<ServedPayload> {
    serve_focused_at(
        db,
        ask,
        Focus::default(),
        search_queries,
        client,
        grants,
        now,
    )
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
#[allow(dead_code)] // Used by tests and the evaluation harness.
pub fn serve_project_at(
    db: &Database,
    ask: &CallAsk,
    project: Option<&str>,
    search_queries: bool,
    client: &ClientView,
    grants: &[GrantView],
    now: i64,
) -> AppResult<ServedPayload> {
    let focus = Focus {
        project,
        task: None,
    };
    serve_focused_at(db, ask, focus, search_queries, client, grants, now)
}

/// [`serve_at`] with the `get_project_context` project and task. The one
/// place a payload is built: MCP calls and the in-app preview both reach it
/// through `hub::prepare_read`.
pub fn serve_focused_at(
    db: &Database,
    ask: &CallAsk,
    focus: Focus<'_>,
    search_queries: bool,
    client: &ClientView,
    grants: &[GrantView],
    now: i64,
) -> AppResult<ServedPayload> {
    let project = focus.project;
    let settings = db.settings()?;
    let rules = Exclusions::from_settings(&settings);
    let start = ask.range.map(|r| now - r.seconds());
    let mut truncated = false;
    // Name and id of each project the answer may name.
    let mut known = Vec::new();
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
            json!({"clientStatus":client.status,"scopes":scopes,"tools":tools,"requestMore":"Call the tool with the scope or range you need. Memoprism will ask the user for approval."})
        }
        ToolName::GetProfile => {
            let view = projects(db, &rules, client)?;
            let personal = personal(db, &rules, &view, now)?;
            profile_payload(personal, ask.query.as_deref())
        }
        ToolName::GetProjects => {
            let view = projects(db, &rules, client)?;
            let workflows = agent::workflows(db)?.into_iter().filter(|w|w.status!="dismissed").filter_map(|w| {
                // A workflow naming a project hidden from this client is left
                // out; with an allowlist, so is one not tied to a shared project.
                if view.allowed.is_some() && !w.stats.thread.as_deref().is_some_and(|t| view.covers(t)) {return None;}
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
                .filter(|g| {
                    (view.allowed.is_none() || view.covers(&g.topic))
                        && !view.names_hidden(&g.title)
                })
                .filter_map(|g| text(&rules, &g.title, 200))
                .take(10)
                .collect::<Vec<_>>();
            // `activeProjects` stays a list of names; earlier names and
            // `projects` (id and name, for get_project_context) are additive.
            let aliases = view
                .shared
                .iter()
                .filter(|(_, aliases, _)| !aliases.is_empty())
                .map(|(name, aliases, _)| (name.clone(), json!(aliases)))
                .collect::<serde_json::Map<_, _>>();
            let listed = view
                .shared
                .iter()
                .map(|(name, _, id)| json!({"id":id,"name":name}))
                .collect::<Vec<_>>();
            let resolved = crate::projects::resolved(db)?;
            for project in resolved.active.iter().chain(&resolved.archived) {
                for name in std::iter::once(&project.name).chain(&project.aliases) {
                    known.extend(text(&rules, name, 300).map(|name| (name, project.id.clone())));
                }
            }
            let names = view
                .shared
                .into_iter()
                .map(|(name, ..)| name)
                .collect::<Vec<_>>();
            json!({"activeProjects":names,"projects":listed,"projectAliases":aliases,"workflows":workflows,"goals":goals})
        }
        ToolName::GetProjectContext => {
            // Checked as recent activity with its range; project content
            // also needs the projects scope, like search memories need profile.
            if scope_allowed(db, &settings, client, grants, ToolName::GetProjects, now)? {
                let (context, named) = crate::intelligence::understanding::agent_context_naming(
                    db,
                    &rules,
                    client.project_allowlist.as_deref(),
                    project,
                    // A topic asked for wins; otherwise the task picks the
                    // matching items, within the same budget.
                    ask.query.as_deref().or(focus.task),
                    start.unwrap_or(now),
                    search_queries,
                    now,
                    CONTEXT_MAX_BYTES,
                )?;
                // Text in an allowed project's context that names a hidden
                // project is dropped too, like profile entries and memories.
                // A hidden name that is part of a shared project's own name
                // ("Memoprism" vs "Memoprism app") cannot be told apart, so it is kept.
                known = named;
                let id = context["project"]["projectId"].as_str().map(str::to_owned);
                let view = projects(db, &rules, client)?.for_shared_data();
                let mut context = scrub_with(context, &rules, &|value| view.names_hidden(value))
                    .unwrap_or_else(|| json!({}));
                // Only an app allowed to send one is asked. Excluded hours are
                // not checked: the note coming and going would reveal them.
                if let Some(id) = id.filter(|_| context["project"].is_object()) {
                    if !capture::is_paused(&settings, now)
                        && scope_allowed(
                            db,
                            &settings,
                            client,
                            grants,
                            ToolName::ReportProjectUpdate,
                            now,
                        )?
                        && about_suggestions::wanted(db, &id, &client.id, now).unwrap_or(false)
                    {
                        context["aboutRequest"] = json!(ABOUT_REQUEST);
                    }
                }
                context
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
            // An agent limited to some projects reads only activity that work
            // sessions attribute to them (never unassigned activity or an
            // event shared with another project's session), and no event
            // whose text names another project.
            if client.project_allowlist.is_some() {
                let view = projects(db, &rules, client)?.for_shared_data();
                let keys = view.allowed.clone().unwrap_or_default();
                let ids = db.mcp_project_event_ids(&keys, start.unwrap_or(now), now)?;
                rows.retain(|e| {
                    e.id.is_some_and(|id| ids.contains(&id)) && !view.event_names_hidden(e)
                });
            }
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
                        let view = projects(db, &rules, client)?;
                        let personal = personal(db, &rules, &view, now)?;
                        let memories = Topic::of(query)
                            .map_or(Vec::new(), |topic| {
                                personal.about(&topic, SEARCH_MAX_MEMORIES)
                            })
                            .into_iter()
                            .map(Item::line)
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
        CONTEXT_MAX_BYTES
    };
    // The note gives way before anything about the project does.
    if serde_json::to_vec(&content)?.len() > cap {
        if let Some(data) = content["data"].as_object_mut() {
            data.remove("aboutRequest");
        }
    }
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
    #[cfg(test)]
    super::audit::assert_known(&content);
    Ok(ServedPayload {
        projects: super::audit::named_projects(&content["data"], known),
        content,
        items,
        truncated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::catalog::Range;
    use crate::{commands::stable_profile_id, models::ProfileDocument};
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
            shares_key_with: None,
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
    fn confirmed(db: &Database, text: &str, category: &str) {
        personal_facts::insert_for_test(db, text, category, "confirmed", Utc::now().timestamp());
    }
    fn note(db: &Database, id: &str, subject: &str, value: &str) {
        db.upsert_correction(&crate::models::UserCorrection {
            id: id.into(),
            subject: subject.into(),
            value: value.into(),
            ..Default::default()
        })
        .unwrap();
    }

    /// The data an agent without limits gets from `get_profile`.
    fn profile(db: &Database, query: Option<&str>) -> Value {
        let mut call = ask(ToolName::GetProfile, None);
        call.query = query.map(Into::into);
        serve(db, &call, None, false, &client(), &[])
            .unwrap()
            .content["data"]
            .clone()
    }
    fn words<'a>(text: &'a str, reason: &'a str, ruled_out: &'a str) -> personal_facts::Words<'a> {
        personal_facts::Words {
            text: Some(text),
            reason: Some(reason),
            ruled_out: Some(ruled_out),
            ends_on: None,
        }
    }
    fn decide(db: &Database, text: &str, reason: &str, ruled_out: &str) {
        let now = Utc::now().timestamp();
        personal_facts::add_decision(db, words(text, reason, ruled_out), now).unwrap();
    }
    fn change(db: &Database, from: &str, text: &str, reason: &str, ruled_out: &str) {
        let now = Utc::now().timestamp();
        let view = personal_facts::view(db, now).unwrap();
        let old = view.confirmed.iter().find(|fact| fact.text == from);
        let id = &old.unwrap().id;
        personal_facts::act(db, id, "change", words(text, reason, ruled_out), now).unwrap();
    }

    #[test]
    fn get_profile_returns_only_what_fits_the_query() {
        let db = Database::in_memory().unwrap();
        confirmed(&db, "Planning a trip to Tokyo", "plan");
        confirmed(&db, "Learning watercolor painting", "skill");
        confirmed(&db, "Prefers window seats", "preference");
        note(&db, "n1", "Tokyo", "Already seen Shibuya");
        note(&db, "n2", "Answer in metric units", "");
        decide(&db, "Host on Hetzner", "Cheaper for small apps", "Vercel");

        let tokyo = profile(&db, Some("Tokyo Japan hotels"));
        assert_eq!(tokyo["facts"].as_array().unwrap().len(), 1);
        assert_eq!(tokyo["facts"][0]["text"], "Planning a trip to Tokyo");
        assert_eq!(tokyo["notes"], json!(["Tokyo — Already seen Shibuya"]));
        assert_eq!(tokyo["decisions"], json!([]));
        assert_eq!(tokyo["selection"]["basis"], "query");
        assert_eq!(tokyo["selection"]["notShown"], 4);

        // What was ruled out counts, so it is not proposed again.
        let today = chrono::Local::now().format("%Y-%m-%d").to_string();
        let hosting = profile(&db, Some("deploy the site to vercel"));
        assert_eq!(
            hosting["decisions"],
            json!([{"choice":"Host on Hetzner","reason":"Cheaper for small apps",
                "ruledOut":"Vercel","confirmedOn":today}])
        );
        assert_eq!(hosting["facts"], json!([]));

        let none = profile(&db, Some("fix a printer driver"));
        for list in ["facts", "decisions", "notes"] {
            assert_eq!(none[list], json!([]), "{list}");
        }
        assert_eq!(none["selection"]["notShown"], 6);
        assert!(none["selection"]["note"]
            .as_str()
            .unwrap()
            .contains("do not guess"));
    }

    #[test]
    fn get_profile_without_a_topic_is_general_and_says_what_it_left_out() {
        let db = Database::in_memory().unwrap();
        confirmed(&db, "Planning a trip to Tokyo", "plan");
        confirmed(&db, "Prefers window seats", "preference");
        note(&db, "n", "Answer in metric units", "");
        decide(&db, "Host on Hetzner", "", "Vercel");
        for query in [None, Some("what do you know about me?")] {
            let data = profile(&db, query);
            assert_eq!(data["facts"][0]["text"], "Prefers window seats");
            assert_eq!(data["notes"], json!(["Answer in metric units"]));
            assert_eq!(data["selection"]["basis"], "general");
            assert_eq!(
                data["selection"]["confirmedByKind"],
                json!({"decision":1,"plan":1,"preference":1})
            );
            for left_out in ["Tokyo", "Hetzner", "Vercel"] {
                assert!(!data.to_string().contains(left_out), "{left_out}");
            }
        }
        // Many of them never arrive at once.
        for index in 0..30 {
            confirmed(&db, &format!("Prefers tea number{index}"), "preference");
            confirmed(&db, &format!("Learning tea ceremony{index}"), "skill");
        }
        assert_eq!(profile(&db, None)["facts"].as_array().unwrap().len(), 10);
        let tea = profile(&db, Some("tea"));
        assert_eq!(tea["facts"].as_array().unwrap().len(), 10);
        assert_eq!(tea["selection"]["notShown"], 54);
    }

    #[test]
    fn the_shared_profile_shown_to_the_user_is_what_agents_can_get() {
        let db = Database::in_memory().unwrap();
        confirmed(&db, "Planning a trip to Tokyo", "plan");
        decide(&db, "Host on Hetzner", "Cheaper", "Vercel");
        note(&db, "n", "Answer in metric units", "");
        let now = Utc::now().timestamp();
        personal_facts::insert_for_test(&db, "Learning Rust", "skill", "suggested", now);
        let shown = shared_profile(&db, None, now).unwrap();
        assert_eq!(shown.notes, ["Answer in metric units"]);
        let facts = shown
            .facts
            .iter()
            .map(|fact| (fact.text.as_str(), fact.category.as_str()))
            .collect::<HashSet<_>>();
        assert_eq!(
            facts,
            HashSet::from([
                ("Planning a trip to Tokyo", "plan"),
                ("Host on Hetzner", "decision"),
            ])
        );
        let served = [Some("Tokyo"), Some("Vercel host"), None]
            .map(|query| profile(&db, query).to_string())
            .concat();
        for text in facts.iter().map(|(text, _)| *text).chain(["metric units"]) {
            assert!(served.contains(text), "{text}");
        }
        // Naming an excluded app hides it here as it does from agents.
        db.update_settings(|settings| {
            settings.excluded_apps = vec!["Vercel".into()];
            Ok(())
        })
        .unwrap();
        assert_eq!(shared_profile(&db, None, now).unwrap().facts.len(), 1);
    }

    #[test]
    fn a_changed_decision_is_replaced_for_agents_at_once() {
        let db = Database::in_memory().unwrap();
        decide(&db, "Host on Hetzner", "Cheaper", "Vercel");
        change(&db, "Host on Hetzner", "Host on Fly", "Fewer servers", "");
        let data = profile(&db, Some("Hetzner Fly Vercel host"));
        assert_eq!(data["decisions"].as_array().unwrap().len(), 1);
        assert_eq!(data["decisions"][0]["choice"], "Host on Fly");
        assert_eq!(data["decisions"][0]["reason"], "Fewer servers");
        // Nothing of the old decision is carried over.
        for old in ["Hetzner", "Vercel", "Cheaper"] {
            assert!(!data.to_string().contains(old), "{old}");
        }
        let mut search = ask(ToolName::SearchContext, Some(Range::D7));
        search.query = Some("where to host".into());
        let grants = [grant(Scope::Profile, None)];
        let result = serve(&db, &search, None, false, &client(), &grants).unwrap();
        assert_eq!(
            result.content["data"]["memories"],
            json!(["Host on Fly (reason: Fewer servers)"])
        );
    }

    #[test]
    fn get_profile_returns_confirmed_facts_and_notes_only() {
        let db = Database::in_memory().unwrap();
        insert_profile(
            &db,
            1,
            &ProfileDocument {
                summary: "Builder".into(),
                interests: vec!["Rust".into()],
                skills: vec!["Welding".into()],
                patterns: vec!["Night owl".into()],
                active_projects: vec!["Atlas".into()],
                ..Default::default()
            },
        );
        confirmed(&db, "Learning watercolor painting", "skill");
        confirmed(&db, "Prefers window seats", "preference");
        confirmed(&db, "Prefers Slack for chat", "preference");
        note(&db, "n1", "Answer in metric units", "");
        note(&db, "n2", "Timezone", "Lives in UTC+9");
        db.update_settings(|s| {
            s.excluded_apps = vec!["Slack".into()];
            Ok(())
        })
        .unwrap();
        let served = serve(
            &db,
            &ask(ToolName::GetProfile, None),
            None,
            false,
            &client(),
            &[],
        )
        .unwrap();
        let data = &served.content["data"];
        assert_eq!(
            data.as_object().unwrap().keys().collect::<Vec<_>>(),
            ["decisions", "facts", "notes", "selection"]
        );
        let today = chrono::Local::now().format("%Y-%m-%d").to_string();
        assert_eq!(
            data["facts"],
            json!([{"text":"Prefers window seats","category":"preference","confirmedOn":today}])
        );
        // The skill is counted, not named, until a query is about it.
        assert_eq!(
            data["selection"]["confirmedByKind"],
            json!({"preference":1,"skill":1})
        );
        assert_eq!(data["selection"]["notShown"], 1);
        assert!(!data.to_string().contains("watercolor"));
        assert_eq!(
            profile(&db, Some("watercolor paper"))["facts"],
            json!([{"text":"Learning watercolor painting","category":"skill","confirmedOn":today}])
        );
        let notes = data["notes"].as_array().unwrap();
        assert!(notes.contains(&json!("Answer in metric units")));
        assert!(notes.contains(&json!("Timezone — Lives in UTC+9")));
        assert_eq!(served.items, 3);
        for inferred in ["Builder", "Rust", "Welding", "Night owl", "Atlas"] {
            assert!(!data.to_string().contains(inferred), "{inferred}");
        }
        // Without the profile scope, search says so and carries no memories.
        let mut query = ask(ToolName::SearchContext, Some(Range::D7));
        query.query = Some("watercolor".into());
        let result = serve(&db, &query, None, false, &client(), &[]).unwrap();
        assert_eq!(result.content["data"]["omitted"], json!(["profile"]));
        assert!(result.content["data"].get("memories").is_none());
    }

    #[test]
    fn search_memories_are_matching_confirmed_facts_and_notes_never_inferences() {
        let db = Database::in_memory().unwrap();
        insert_profile(
            &db,
            1,
            &ProfileDocument {
                summary: "Paints with watercolor".into(),
                interests: vec!["watercolor paper".into()],
                patterns: vec!["watercolor at night".into()],
                active_projects: vec!["Watercolor Shop".into()],
                ..Default::default()
            },
        );
        confirmed(&db, "Learning watercolor painting", "skill");
        confirmed(&db, "Exploring sourdough baking", "interest");
        note(&db, "n", "Watercolor brand", "Prefers small pans");
        let mut query = ask(ToolName::SearchContext, Some(Range::D7));
        query.query = Some("watercolor painting".into());
        let grants = [grant(Scope::Profile, None)];
        let result = serve(&db, &query, None, false, &client(), &grants).unwrap();
        assert_eq!(
            result.content["data"]["memories"],
            json!([
                "Learning watercolor painting",
                "Watercolor brand — Prefers small pans"
            ])
        );
    }

    /// The rule the whole feature rests on, over every tool with every scope.
    #[test]
    fn no_tool_ever_returns_a_fact_the_user_has_not_confirmed() {
        let now = Utc::now().timestamp();
        let db = seeded_projects(now);
        let old = now - 31 * 86_400;
        let suggested = "Planning a zanzibar trip";
        personal_facts::insert_for_test(&db, suggested, "plan", "suggested", now);
        let rejected = personal_facts::insert_for_test(
            &db,
            "Learning theremin music",
            "skill",
            "suggested",
            now,
        );
        personal_facts::act(&db, &rejected, "reject", Default::default(), now).unwrap();
        personal_facts::insert_for_test(&db, "Planning a patagonia trek", "plan", "expired", old);
        // A decision the user has changed since.
        decide(&db, "Host on krakatoa cloud", "Cheapest krakatoa plan", "");
        change(&db, "Host on krakatoa cloud", "Host at home", "", "");
        // The reason alone names an excluded site.
        decide(&db, "Learning the oboe", "Lessons on quillhaven", "");
        // Quiet for 30 days, and upkeep has not run yet.
        personal_facts::insert_for_test(
            &db,
            "Planning a svalbard cruise",
            "plan",
            "confirmed",
            old,
        );
        // Named after an excluded site since it was confirmed.
        confirmed(&db, "Browses quillhaven daily", "routine");
        confirmed(&db, "Learning marimba music", "skill");
        db.update_settings(|s| {
            s.excluded_domains = vec!["quillhaven.com".into()];
            Ok(())
        })
        .unwrap();
        let mut grants = Scope::ALL
            .into_iter()
            .filter(|scope| *scope != Scope::RawActivity)
            .map(|scope| {
                let ranged = !matches!(
                    scope,
                    Scope::Profile | Scope::Projects | Scope::ProjectUpdates
                );
                grant(scope, ranged.then_some(Range::D30))
            })
            .collect::<Vec<_>>();
        grants.push(grant(Scope::RawActivity, Some(Range::H24)));
        let words = "zanzibar theremin patagonia svalbard quillhaven krakatoa oboe marimba trip";
        let mut seen = 0;
        for tool in ToolName::ALL {
            if tool == ToolName::ReportProjectUpdate {
                continue; // Stores a report; its answer is counts only.
            }
            let range = match tool {
                ToolName::GetRawActivity => Some(Range::H24),
                ToolName::GetRecentActivity
                | ToolName::SearchContext
                | ToolName::GetProjectContext => Some(Range::D30),
                _ => None,
            };
            for query in [None, Some(words)] {
                let optional = matches!(tool, ToolName::GetProjectContext | ToolName::GetProfile);
                if (tool == ToolName::SearchContext) != query.is_some() && !optional {
                    continue;
                }
                let mut call = ask(tool, range);
                call.query = query.map(Into::into);
                let body = serve(&db, &call, None, true, &client(), &grants)
                    .unwrap()
                    .content["data"]
                    .to_string()
                    .to_lowercase();
                for hidden in [
                    "zanzibar",
                    "theremin",
                    "patagonia",
                    "svalbard",
                    "quillhaven",
                    "krakatoa",
                    "oboe",
                ] {
                    assert!(
                        !body.contains(hidden),
                        "{} returned {hidden}",
                        tool.as_str()
                    );
                }
                seen += usize::from(body.contains("marimba"));
            }
        }
        // The confirmed fact is served by get_profile and search_context.
        assert_eq!(seen, 2);
    }

    #[test]
    fn a_project_allowlist_limits_profile_projects_and_search_memories() {
        let db = Database::in_memory().unwrap();
        let profile = ProfileDocument {
            summary: "Builds Payroll tooling".into(),
            active_projects: vec!["Atlas".into(), "Payroll".into()],
            ..Default::default()
        };
        db.conn().execute("INSERT INTO profile_versions(created_at,run_day,run_kind,document) VALUES(1,'2026-12-20','daily',?1)",[serde_json::to_string(&profile).unwrap()]).unwrap();
        db.sync_project_registry().unwrap();
        for fact in ["Payroll automation", "Atlas release", "Rust tooling"] {
            confirmed(&db, fact, "interest");
        }
        let grants = [grant(Scope::Profile, None)];
        let mut query = ask(ToolName::SearchContext, Some(Range::D7));
        query.query = Some("Payroll Atlas Rust tooling".into());
        let mut limited = client();
        limited.project_allowlist = Some(vec![id_of(&db, "Atlas")]);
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
        // A decision is hidden when only its reason or what was ruled out
        // names the hidden project.
        decide(&db, "Learning Rust macros", "For the Payroll export", "");
        decide(&db, "Learning Rust async", "", "Payroll scripts");
        let mut about = ask(ToolName::GetProfile, None);
        about.query = query.query.clone();
        assert!(body(&client(), &about).contains("Rust macros"));
        for call in [&ask(ToolName::GetProfile, None), &about] {
            let profile = body(&limited, call);
            for hidden in ["Payroll", "macros", "async"] {
                assert!(!profile.contains(hidden), "{profile}");
            }
        }
        let profile = body(&limited, &about);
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
        assert_eq!(projects.projects, [id_of(&db, "Atlas")]);
        // An id no current project has (deleted, merged away) or a legacy
        // name key matches nothing.
        limited.project_allowlist = Some(vec!["prj_gone".into(), "orion".into()]);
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
            allowed: Some(HashSet::new()),
            hidden: vec!["pay roll".into(), "atlas".into()],
        };
        assert!(view.names_hidden("Fixed the Pay-Roll export"));
        assert!(view.names_hidden("ATLAS: release"));
        assert!(!view.names_hidden("Atlassian docs"));
        assert!(!view.names_hidden("payroll"));
        let open = ProjectView {
            shared: vec![],
            allowed: None,
            hidden: vec![],
        };
        assert!(!open.names_hidden("Atlas"));
    }

    #[test]
    fn hidden_project_names_match_camel_case_diacritics_and_plurals() {
        let hidden = ["Payroll", "Café", "給与"]
            .iter()
            .map(|name| fold_words(name, true).join(" "))
            .collect::<Vec<_>>();
        assert_eq!(hidden, ["payroll", "cafe", "給与"]);
        let view = ProjectView {
            shared: vec![],
            allowed: Some(HashSet::new()),
            hidden,
        };
        for leak in [
            "Moved PayrollExport to cron",
            "payrollExport.csv",
            "HTMLPayroll",
            "Payroll2026 review",
            "Payrolls due Friday",
            "Payroll's owner",
            "Cafe menu",
            "CAFÉ",
            "Cafe\u{301} launch",
            "ｐａｙｒｏｌｌ",
            "https://payroll.example.com/run",
            "給与計算の確認",
        ] {
            assert!(view.names_hidden(leak), "{leak}");
        }
        for fine in ["Cafeteria", "Rust tooling", "pay day", "Atlas"] {
            assert!(!view.names_hidden(fine), "{fine}");
        }
    }

    /// The registry id of the active project named `name` (allowlists hold ids).
    fn id_of(db: &Database, name: &str) -> String {
        crate::projects::resolved(db)
            .unwrap()
            .active
            .into_iter()
            .find(|project| project.name == name)
            .unwrap_or_else(|| panic!("no active project {name}"))
            .id
    }

    fn insert_profile(db: &Database, created_at: i64, profile: &ProfileDocument) {
        db.conn().execute("INSERT INTO profile_versions(created_at,run_day,run_kind,document) VALUES(?1,?2,'daily',?3)",rusqlite::params![created_at, format!("day-{created_at}"), serde_json::to_string(profile).unwrap()]).unwrap();
        db.sync_project_registry().unwrap();
    }

    #[test]
    fn a_restricted_profile_hides_every_known_project_name() {
        use crate::models::CorrectionKind::*;
        let db = Database::in_memory().unwrap();
        // Payroll and Ledger were projects once; the model dropped them.
        insert_profile(
            &db,
            1,
            &ProfileDocument {
                active_projects: vec!["Atlas".into(), "Payroll".into(), "Ledger".into()],
                ..Default::default()
            },
        );
        insert_profile(
            &db,
            2,
            &ProfileDocument {
                summary: "Builds Payroll tooling and ships Atlas".into(),
                active_projects: vec!["Atlas".into(), "Orion".into(), "Mercury".into()],
                ..Default::default()
            },
        );
        let typed =
            |id: &str, kind, subject: &str, target: Option<&str>| crate::models::UserCorrection {
                id: id.into(),
                kind,
                subject: subject.into(),
                target: target.map(Into::into),
                ..Default::default()
            };
        for correction in [
            // Retired.
            typed("r", ProjectRetire, "Orion", None),
            // Added and still active, but not allowed.
            typed("a", ProjectAdd, "Café", None),
            // Renamed away, then retired: "Beacon v1" survives only here.
            typed("n", ProjectRename, "Beacon", Some("Beacon v1")),
            typed("r2", ProjectRetire, "Beacon", None),
        ] {
            db.upsert_project_correction(&correction).unwrap();
        }
        note(&db, "note", "Wants Ledger numbers weekly", "");
        for fact in [
            "PayrollExport scripts",
            "Ledgers cleanup",
            "Orion launch",
            "Mercury notes",
            "Cafe opening hours",
            "Beacon v1 design",
            "Atlas release",
            "Rust tooling",
        ] {
            // Preferences, so that no query is needed to be offered them all.
            confirmed(&db, fact, "preference");
        }
        db.update_settings(|s| {
            // Mercury is hidden by the user.
            s.suppressed_profile_items = vec![stable_profile_id("projects", "Mercury")];
            Ok(())
        })
        .unwrap();
        let get = |client: &ClientView| {
            serve(
                &db,
                &ask(ToolName::GetProfile, None),
                None,
                false,
                client,
                &[],
            )
            .unwrap()
            .content["data"]
                .clone()
        };
        // Without an allowlist every one of them is served.
        let open = get(&client());
        assert!(open.get("summary").is_none());
        assert_eq!(open["facts"].as_array().unwrap().len(), 8);
        assert_eq!(open["notes"].as_array().unwrap().len(), 1);

        let mut limited = client();
        limited.project_allowlist = Some(vec![id_of(&db, "Atlas")]);
        let data = get(&limited);
        let mut facts = data["facts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|fact| fact["text"].as_str().unwrap())
            .collect::<Vec<_>>();
        facts.sort_unstable();
        assert_eq!(facts, ["Atlas release", "Rust tooling"], "{data}");
        assert_eq!(data["notes"], json!([]));
    }

    #[test]
    fn a_project_allowlist_limits_activity_to_events_of_allowed_projects() {
        let db = Database::in_memory().unwrap();
        insert_profile(
            &db,
            1,
            &ProfileDocument {
                active_projects: vec!["Memoprism".into(), "Payroll".into()],
                ..Default::default()
            },
        );
        let now = Utc::now().timestamp();
        let rows = [
            // Memoprism's session, directly.
            ("Code", "serve.rs — memoprism", None, now - 500),
            // Payroll's session.
            (
                "Google Chrome",
                "Run dashboard",
                Some("https://payroll.example.com/run"),
                now - 400,
            ),
            // No session: unassigned.
            ("Figma", "Untitled", None, now - 300),
            // Context for both projects.
            (
                "Safari",
                "serde docs",
                Some("https://docs.rs/serde"),
                now - 200,
            ),
            // Memoprism's session, but its title names the hidden project.
            ("Numbers", "PayrollExport.csv", None, now - 100),
        ];
        for (index, (app, title, url, at)) in rows.iter().enumerate() {
            db.insert_event(&event(app, title, *url, *at), &index.to_string())
                .unwrap();
        }
        let id = |app: &str| -> i64 {
            db.conn()
                .query_row(
                    "SELECT id FROM activity_events WHERE app_name=?1",
                    [app],
                    |row| row.get(0),
                )
                .unwrap()
        };
        let sql = format!(
            "INSERT INTO work_sessions(id,project_key,project_name,started_at,ended_at,
                   facts_json,input_hash,updated_at)
                 VALUES('k','memoprism','Memoprism',{s},{e},'{{}}','h',1),
                       ('p','payroll','Payroll',{s},{e},'{{}}','h',1);
                 INSERT INTO work_session_events(session_id,event_id,attribution) VALUES
                   ('k',{code},'direct'),('p',{chrome},'direct'),
                   ('k',{safari},'contextual'),('p',{safari},'contextual'),
                   ('k',{numbers},'direct'),('p',{code},'interruption');",
            s = now - 600,
            e = now - 50,
            code = id("Code"),
            chrome = id("Google Chrome"),
            safari = id("Safari"),
            numbers = id("Numbers"),
        );
        db.conn().execute_batch(&sql).unwrap();
        let call = |tool: ToolName, query: Option<&str>, client: &ClientView| {
            let mut ask = ask(tool, Some(Range::H24));
            ask.query = query.map(Into::into);
            serve(&db, &ask, None, false, client, &[])
                .unwrap()
                .content
                .to_string()
        };
        let mut limited = client();
        limited.project_allowlist = Some(vec![id_of(&db, "Memoprism")]);
        for tool in [
            ToolName::GetRecentActivity,
            ToolName::GetRawActivity,
            ToolName::SearchContext,
        ] {
            let query =
                (tool == ToolName::SearchContext).then_some("serve docs dashboard untitled");
            // Without an allowlist every event is there, as before.
            let open = call(tool, query, &client());
            for app in ["Code", "Google Chrome", "Figma", "Safari"] {
                assert!(open.contains(app), "{tool:?} {open}");
            }
            let body = call(tool, query, &limited);
            assert!(body.contains("Code"), "{tool:?} {body}");
            for private in [
                "Google Chrome",
                "payroll",
                "Figma",
                "Safari",
                "docs.rs",
                "Numbers",
                "Payroll",
            ] {
                assert!(!body.contains(private), "{tool:?} {private} {body}");
            }
        }
        let mut search = ask(ToolName::SearchContext, Some(Range::H24));
        search.query = Some("dashboard".into());
        let served = serve(&db, &search, None, false, &limited, &[]).unwrap();
        assert_eq!(served.content["data"]["matchedEvents"], 0);
        // An agent limited to no projects reads no activity.
        limited.project_allowlist = Some(vec![]);
        let raw = serve(
            &db,
            &ask(ToolName::GetRawActivity, Some(Range::H24)),
            None,
            false,
            &limited,
            &[],
        )
        .unwrap();
        assert_eq!(raw.content["data"]["events"], json!([]));
    }

    #[test]
    fn allowlists_keep_ids_through_renames_and_archives_and_drop_deleted_projects() {
        use crate::models::{CorrectionKind, UserCorrection};
        let db = Database::in_memory().unwrap();
        let refresh = |names: &[&str], day: &str| {
            let profile = ProfileDocument {
                active_projects: names.iter().map(|name| name.to_string()).collect(),
                ..Default::default()
            };
            db.commit_profile_refresh(&profile, &[], day, "daily", None)
                .unwrap();
        };
        let correction = |id: &str, kind, subject: &str, target: Option<&str>| UserCorrection {
            id: id.into(),
            kind,
            subject: subject.into(),
            target: target.map(Into::into),
            ..Default::default()
        };
        let (agent, _) = db.mcp_create_client("codex", "Agent", None, 1).unwrap();
        let stored = || {
            db.mcp_client(&agent.id)
                .unwrap()
                .unwrap()
                .project_allowlist
                .unwrap()
        };
        let visible = || {
            serve(
                &db,
                &ask(ToolName::GetProjects, None),
                None,
                false,
                &db.mcp_client(&agent.id).unwrap().unwrap(),
                &[],
            )
            .unwrap()
            .content["data"]["activeProjects"]
                .clone()
        };
        refresh(&["Atlas", "Orion", "Vega"], "2026-12-01");
        let (atlas, orion, vega) = (id_of(&db, "Atlas"), id_of(&db, "Orion"), id_of(&db, "Vega"));
        // Names are accepted for compatibility and stored as ids.
        db.mcp_set_project_allowlist(
            &agent.id,
            Some(&["Atlas".into(), orion.clone(), "Vega".into()]),
            2,
        )
        .unwrap();
        assert_eq!(stored(), vec![atlas.clone(), orion.clone(), vega.clone()]);
        // Retiring archives: not served, but the entry stays for a restore.
        db.upsert_project_correction(&correction(
            "retire",
            CorrectionKind::ProjectRetire,
            "Orion",
            None,
        ))
        .unwrap();
        assert_eq!(stored(), vec![atlas.clone(), orion.clone(), vega.clone()]);
        assert_eq!(visible(), json!(["Atlas", "Vega"]));
        // A rename keeps access: the id is the same.
        db.upsert_project_correction(&correction(
            "rename",
            CorrectionKind::ProjectRename,
            "Atlas 2",
            Some("Atlas"),
        ))
        .unwrap();
        assert_eq!(id_of(&db, "Atlas 2"), atlas);
        assert_eq!(visible(), json!(["Atlas 2", "Vega"]));
        // A refresh whose model list drops Vega keeps the confirmed project.
        refresh(&["Atlas", "Orion"], "2026-12-02");
        assert_eq!(visible(), json!(["Atlas 2", "Vega"]));
        // Removing the retirement restores Orion with the same access.
        db.remove_correction("retire").unwrap();
        assert_eq!(visible(), json!(["Atlas 2", "Orion", "Vega"]));
        // Deleting Vega removes it from every allowlist; a new Vega (new id)
        // is not shared.
        crate::project_registry::delete_project(&db, &vega, false).unwrap();
        assert_eq!(stored(), vec![atlas.clone(), orion.clone()]);
        crate::project_registry::create_project(&db, "Vega", None).unwrap();
        assert_ne!(id_of(&db, "Vega"), vega);
        assert_eq!(visible(), json!(["Atlas 2", "Orion"]));
        // Restricted names are refused, not silently dropped.
        assert!(db
            .mcp_set_project_allowlist(&agent.id, Some(&["Secret".into()]), 3)
            .is_err());
    }

    #[test]
    fn legacy_allowlist_keys_convert_once_to_ids_and_never_widen() {
        let db = Database::in_memory().unwrap();
        let (agent, _) = db.mcp_create_client("codex", "Agent", None, 1).unwrap();
        let (other, _) = db.mcp_create_client("cursor", "Other", None, 1).unwrap();
        let (open, _) = db
            .mcp_create_client("claude_code", "Open", None, 1)
            .unwrap();
        // A pre-registry database: profile, a rename, and key allowlists.
        db.conn().execute("INSERT INTO profile_versions(created_at,run_day,run_kind,document) VALUES(1,'2026-12-20','daily',?1)",[serde_json::to_string(&ProfileDocument {
            active_projects: vec!["Atlas".into(), "Orion".into()],
            ..Default::default()
        }).unwrap()]).unwrap();
        db.conn()
            .execute_batch(
                r#"INSERT INTO user_corrections(id,kind,subject,target,value,created_at,updated_at)
                   VALUES('n','project_rename','Atlas 2','Atlas','',1,1);"#,
            )
            .unwrap();
        let set_raw = |id: &str, json: &str| {
            db.conn()
                .execute(
                    "UPDATE mcp_clients SET project_allowlist=?2 WHERE id=?1",
                    rusqlite::params![id, json],
                )
                .unwrap();
        };
        set_raw(&agent.id, r#"["atlas","orion"]"#);
        set_raw(&other.id, r#"["unknown","orion"]"#);
        db.sync_project_registry().unwrap();
        let stored = |id: &str| db.mcp_client(id).unwrap().unwrap().project_allowlist;
        let (atlas, orion) = (id_of(&db, "Atlas 2"), id_of(&db, "Orion"));
        assert_eq!(stored(&agent.id), Some(vec![atlas.clone(), orion.clone()]));
        assert_eq!(stored(&other.id), Some(vec![orion.clone()]));
        assert_eq!(stored(&open.id), None);
        // Converting is once: a later key-looking entry is not reinterpreted.
        set_raw(&other.id, &format!(r#"["{orion}","atlas"]"#));
        db.sync_project_registry().unwrap();
        assert_eq!(stored(&other.id), Some(vec![orion]));
    }

    #[test]
    fn get_projects_returns_effective_names_with_earlier_names() {
        let db = Database::in_memory().unwrap();
        let profile = ProfileDocument {
            active_projects: vec!["Memoprism alpha".into(), "Payroll".into()],
            ..Default::default()
        };
        db.conn().execute("INSERT INTO profile_versions(created_at,run_day,run_kind,document) VALUES(1,'2026-12-20','daily',?1)",[serde_json::to_string(&profile).unwrap()]).unwrap();
        db.sync_project_registry().unwrap();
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
            typed("n", ProjectRename, "Memoprism", Some("Memoprism alpha")),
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
            json!(["Memoprism", "Orion"])
        );
        assert_eq!(
            result.content["data"]["projectAliases"],
            json!({"Memoprism": ["Memoprism alpha"]})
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
    /// Memoprism and Payroll with one agent report each; Memoprism's mentions a site
    /// excluded afterwards.
    fn seeded_projects(now: i64) -> Database {
        use crate::intelligence::memory_store::{apply_agent_report, AgentIdentity, AgentReport};
        let db = Database::in_memory().unwrap();
        let profile = ProfileDocument {
            active_projects: vec!["Memoprism".into(), "Payroll".into()],
            ..Default::default()
        };
        db.conn().execute("INSERT INTO profile_versions(created_at,run_day,run_kind,document) VALUES(1,'2026-12-20','daily',?1)",[serde_json::to_string(&profile).unwrap()]).unwrap();
        db.sync_project_registry().unwrap();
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
            "Memoprism",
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
            Some("Memoprism"),
            false,
            &client(),
            &[grant(Scope::RecentActivity, Some(Range::D30))],
            now,
        )
        .unwrap();
        assert_eq!(served.content["data"], json!({"omitted":["projects"]}));
        assert_eq!(served.items, 0);
        let body = served.content.to_string();
        for private in ["Memoprism", "Payroll", "consent migration"] {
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
            Some("Memoprism"),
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
        assert_eq!(served.projects, [id_of(&db, "Memoprism")]);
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
            "Memoprism",
            &AgentReport {
                completed: vec![
                    "Moved the Payroll importer behind a flag".into(),
                    "Retried the PayrollExport job".into(),
                    "Synced the Cafe menu export".into(),
                    "Shipped the consent screen copy".into(),
                ],
                ..Default::default()
            },
            "r-mention",
            now - 1_800,
        )
        .unwrap();
        // A hidden project whose name has a diacritic.
        db.upsert_project_correction(&crate::models::UserCorrection {
            id: "cafe".into(),
            kind: crate::models::CorrectionKind::ProjectAdd,
            subject: "Café".into(),
            ..Default::default()
        })
        .unwrap();
        let grants = [
            grant(Scope::RecentActivity, Some(Range::D30)),
            grant(Scope::Projects, None),
        ];
        let body = |client: &ClientView| {
            serve_project_at(
                &db,
                &ask(ToolName::GetProjectContext, Some(Range::D7)),
                Some("Memoprism"),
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
        limited.project_allowlist = Some(vec![id_of(&db, "Memoprism")]);
        let limited = body(&limited);
        assert!(!limited.contains("Payroll"), "{limited}");
        assert!(!limited.contains("Cafe menu"), "{limited}");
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
            "Memoprism",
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
                Some("Memoprism"),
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
            "project": "Memoprism",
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
                "Memoprism",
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
        for project in [Some("Memoprism"), None] {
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
        // The request for a description never costs the project an entry.
        let data = |grants: &[GrantView]| {
            let ask = ask(ToolName::GetProjectContext, Some(Range::D30));
            let project = Some("Memoprism");
            let served =
                serve_project_at(&db, &ask, project, false, &client(), grants, now).unwrap();
            let size = serde_json::to_vec(&served.content).unwrap().len();
            assert!(size <= 32 * 1024);
            served.content["data"].clone()
        };
        let plain = data(&grants);
        let mut writing = grants.to_vec();
        writing.push(grant(Scope::ProjectUpdates, None));
        let mut asked = data(&writing);
        assert!(asked["aboutRequest"].is_string());
        asked.as_object_mut().unwrap().remove("aboutRequest");
        assert_eq!(asked, plain);
    }
}
