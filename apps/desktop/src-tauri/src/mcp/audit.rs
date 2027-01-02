//! What the audit log keeps of an answer: how many entries of each kind it
//! held and the ids of the projects it named, never any text.
use super::store::AuditDetails;
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};

/// Says how an answer is to be read, not anything about the user.
const FRAME: &str = "";
/// Not an entry itself: its own fields are listed one by one.
const NESTED: &str = ">";
/// Counted for a field missing below, so the log never hides that something
/// was sent.
const OTHER: &str = "other";

/// Every field of every tool's answer, by path, with the kind it counts as.
/// Kinds are worded in `KIND_WORDS` of `AgentsPage.tsx`.
const FIELDS: &[(&str, &str)] = &[
    ("data", NESTED),
    ("capture", FRAME),
    ("range", FRAME),
    ("truncated", FRAME),
    // get_capabilities
    ("data/clientStatus", FRAME),
    ("data/scopes", FRAME),
    ("data/tools", FRAME),
    ("data/requestMore", FRAME),
    // get_profile
    ("data/facts", "facts"),
    ("data/decisions", "decisions"),
    ("data/notes", "notes"),
    ("data/selection", NESTED),
    ("data/selection/basis", FRAME),
    ("data/selection/note", FRAME),
    ("data/selection/notShown", "savedTotals"),
    ("data/selection/confirmedByKind", "savedTotals"),
    // get_projects
    ("data/projects", "projects"),
    ("data/activeProjects", "projects"),
    ("data/projectAliases", "earlierNames"),
    ("data/workflows", "workflows"),
    ("data/goals", "goals"),
    // get_recent_activity, search_context
    ("data/trackedMinutes", "activityTotals"),
    ("data/apps", "apps"),
    ("data/sites", "sites"),
    ("data/editors", "editors"),
    ("data/searchQueries", "searchQueries"),
    ("data/matchedEvents", "activityTotals"),
    ("data/firstSeenAt", "activityTotals"),
    ("data/lastSeenAt", "activityTotals"),
    ("data/observedSpanSeconds", "activityTotals"),
    ("data/observedActiveSeconds", "activityTotals"),
    ("data/memories", "memories"),
    ("data/omitted", FRAME),
    // get_raw_activity
    ("data/events", "events"),
    // get_project_context
    ("data/project", NESTED),
    ("data/project/id", FRAME),
    ("data/project/projectId", FRAME),
    ("data/project/name", "projectName"),
    ("data/project/aliases", "earlierNames"),
    ("data/project/selection", FRAME),
    ("data/note", FRAME),
    ("data/generatedAt", FRAME),
    ("data/provenanceKey", FRAME),
    ("data/truncated", FRAME),
    ("data/openItems", "openItems"),
    ("data/recentProgress", "recentProgress"),
    ("data/resources", "resources"),
    ("data/uncertainties", "uncertainties"),
    ("data/changesSince", NESTED),
    ("data/changesSince/since", FRAME),
    ("data/changesSince/sessions", "sessions"),
    ("data/changesSince/created", "newItems"),
    ("data/changesSince/resolved", "resolvedItems"),
    ("data/changesSince/superseded", "replacedItems"),
    ("data/otherRecentProjects", "otherProjects"),
    ("data/lastSession", "lastSession"),
    ("data/objective", "objective"),
    ("data/instructions", "instructions"),
    ("data/about", "about"),
    ("data/aboutRequest", FRAME),
    ("data/attachedResources", NESTED),
    ("data/attachedResources/note", FRAME),
    ("data/attachedResources/items", "sharedResources"),
    ("data/currentWork", "currentWork"),
    ("data/narrative", "narrative"),
    ("data/matches", "matches"),
    // report_project_update: what the report changed
    ("created", "created"),
    ("merged", "merged"),
    ("resolved", "resolved"),
    ("aboutSuggestion", "aboutSuggestions"),
    ("stored", FRAME),
    ("duplicate", FRAME),
    ("rejected", FRAME),
    ("refused", FRAME),
    ("limit", FRAME),
    ("message", FRAME),
];

#[derive(Default)]
struct Tally {
    kinds: BTreeMap<String, u32>,
    unknown: Vec<String>,
}

impl Tally {
    fn add(&mut self, prefix: &str, value: &Value) {
        for (key, value) in value.as_object().into_iter().flatten() {
            let path = format!("{prefix}{key}");
            let kind = FIELDS.iter().find(|(field, _)| *field == path);
            let kind = match kind.map(|(_, kind)| *kind) {
                Some(FRAME) => continue,
                Some(NESTED) if value.is_object() => {
                    self.add(&format!("{path}/"), value);
                    continue;
                }
                // A project cut down to its name to fit.
                Some(NESTED) if path == "data/project" => "projectName",
                Some(kind) if kind != NESTED => kind,
                _ => {
                    self.unknown.push(path.clone());
                    OTHER
                }
            };
            let amount = amount(&path, value);
            if amount == 0 {
                continue;
            }
            let count = self.kinds.entry(kind.to_string()).or_default();
            // `projects` and `activeProjects` list the same projects.
            *count = if kind == "projects" {
                amount.max(*count)
            } else {
                count.saturating_add(amount)
            };
        }
    }
}

/// How many entries `value` holds.
fn amount(path: &str, value: &Value) -> u32 {
    let count = match value {
        Value::Null => 0,
        Value::Bool(value) => usize::from(*value),
        Value::String(text) if path == "aboutSuggestion" => {
            usize::from(text == super::hub::ABOUT_WAITING)
        }
        Value::String(text) => usize::from(!text.is_empty()),
        // A report's answer holds counts; other numbers are one total each.
        Value::Number(number) if !path.starts_with("data/") => number
            .as_u64()
            .unwrap_or(0)
            .try_into()
            .unwrap_or(usize::MAX),
        Value::Number(number) => usize::from(number.as_f64() != Some(0.0)),
        Value::Array(list) => list.len(),
        Value::Object(map) => match path {
            "data/projectAliases" => map.values().filter_map(Value::as_array).map(Vec::len).sum(),
            "data/selection/confirmedByKind" => map.len(),
            _ => usize::from(!map.is_empty()),
        },
    };
    count.try_into().unwrap_or(u32::MAX)
}

fn tally(content: &Value) -> Tally {
    let mut tally = Tally::default();
    tally.add("", content);
    tally
}

pub(super) fn details(content: &Value, projects: &[String]) -> AuditDetails {
    let mut kinds = tally(content).kinds;
    // A repeated request gets the first answer again but stores nothing.
    if content["duplicate"] == true {
        kinds.remove("aboutSuggestions");
    }
    AuditDetails {
        kinds,
        projects: projects.to_vec(),
    }
}

/// The ids, from `known` (name, id), of the projects `data` names. Read from
/// the finished answer, so a project dropped to fit is not listed.
pub(super) fn named_projects(data: &Value, known: Vec<(String, String)>) -> Vec<String> {
    let list = |key: &str| data[key].as_array().into_iter().flatten();
    let names = list("activeProjects")
        .chain(list("otherRecentProjects"))
        .chain(list("projects").map(|project| &project["name"]))
        .chain(list("workflows").map(|workflow| &workflow["thread"]))
        .chain([&data["project"], &data["project"]["name"]])
        .filter_map(Value::as_str)
        .chain(
            data["projectAliases"]
                .as_object()
                .into_iter()
                .flat_map(|aliases| aliases.keys().map(String::as_str)),
        )
        .collect::<HashSet<_>>();
    let mut ids = Vec::new();
    for (name, id) in known {
        if names.contains(name.as_str()) && !ids.contains(&id) {
            ids.push(id);
        }
    }
    ids
}

/// Fails the test that built `content` when it has a field [`FIELDS`] lacks:
/// add the field there, and a new kind to `KIND_WORDS` too.
#[cfg(test)]
pub(crate) fn assert_known(content: &Value) {
    assert_eq!(tally(content).unknown, Vec::<String>::new());
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn keeps_counts_and_never_content() {
        let content = json!({"data":{
            "project":{"name":"Atlas","aliases":["Old name"],"selection":"requested"},
            "decisions":[],
            "objective":{"text":"Ship it"},
            "attachedResources":{"note":"n","items":[{"label":"Budget"},{"label":"Notes"}]},
            "currentWork":{"text":"Fixing the parser"},
            "narrative":{"text":"Mostly the parser"},
            "changesSince":{"since":"2026-12-01","sessions":[{"headline":"Parser"}],
                "created":[{"text":"a"},{"text":"b"}],"resolved":[{"text":"c"}],"superseded":[{"text":"d"}]},
            "otherRecentProjects":["Secret plan","Payroll"],
        },"truncated":false});
        let details = serde_json::to_value(details(&content, &["prj_1".into()])).unwrap();
        assert_eq!(
            details,
            json!({"kinds":{
                "projectName":1,"earlierNames":1,"objective":1,"sharedResources":2,"currentWork":1,
                "narrative":1,"sessions":1,"newItems":2,"resolvedItems":1,"replacedItems":1,
                "otherProjects":2
            },"projects":["prj_1"]})
        );
        let kinds = |content: Value| serde_json::to_value(tally(&content).kinds).unwrap();
        assert_eq!(
            kinds(json!({"stored":true,"created":2,"merged":0,"resolved":1})),
            json!({"created":2,"resolved":1})
        );
        // Two lists of the same projects, one cut to fit.
        assert_eq!(
            kinds(
                json!({"data":{"activeProjects":["A","B"],"projects":[{"id":"1","name":"A"}],
                "projectAliases":{"A":["Old","Older"]}}})
            ),
            json!({"projects":2,"earlierNames":2})
        );
        assert_eq!(
            kinds(json!({"data":{"project":"A"}})),
            json!({"projectName":1})
        );
        assert_eq!(kinds(json!({"data":{"omitted":["projects"]}})), json!({}));
    }

    #[test]
    fn a_field_the_log_does_not_know_is_found_and_still_counted() {
        let content = json!({"data":{"facts":[],"mood":"good","changesSince":{"renamed":["x","y"]}},"extra":[]});
        let mut found = tally(&content);
        found.unknown.sort();
        assert_eq!(
            found.unknown,
            ["data/changesSince/renamed", "data/mood", "extra"]
        );
        assert_eq!(found.kinds, BTreeMap::from([("other".into(), 3)]));
    }

    #[test]
    fn every_kind_has_words_on_the_ai_apps_page() {
        let page = include_str!("../../../src/pages/AgentsPage.tsx");
        let words = page.split("const KIND_WORDS").nth(1).unwrap();
        let words = words.split("\n};").next().unwrap();
        for kind in FIELDS.iter().map(|(_, kind)| *kind).chain([OTHER]) {
            assert!(
                [FRAME, NESTED].contains(&kind) || words.contains(&format!(" {kind}: [")),
                "{kind} has no words"
            );
        }
    }

    #[test]
    fn names_projects_only_while_the_answer_still_does() {
        let known = || {
            ["Atlas", "Vega", "Orion"]
                .map(|name| (name.to_string(), format!("prj_{name}")))
                .to_vec()
        };
        let context = json!({"project":{"name":"Atlas"},"otherRecentProjects":["Vega"]});
        assert_eq!(named_projects(&context, known()), ["prj_Atlas", "prj_Vega"]);
        let listed =
            json!({"projects":[],"activeProjects":["Vega"],"workflows":[{"thread":"Orion"}]});
        assert_eq!(named_projects(&listed, known()), ["prj_Vega", "prj_Orion"]);
        assert!(named_projects(&json!({}), known()).is_empty());
    }
}
