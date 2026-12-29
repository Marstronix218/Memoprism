//! The daily or weekly review, and a project-scoped hand-off to an assistant.

use chrono::{DateTime, Local, TimeZone};
use serde::{Deserialize, Serialize};

use super::{
    facts,
    overview::{shared, Loaded},
    review::{same_words, CandidateKind, Standings, Verdict},
    tasks::{ProjectTask, TaskList},
    time::Coverage,
    EvidenceLink, FactSource, OpenItem, Period, PeriodKey, ProgressFact, ProjectRef, WorkType,
};
use crate::{
    db::Database,
    error::{AppError, AppResult},
    exclusions::Exclusions,
    redaction::external_text,
};

/// Unfinished tasks listed per project; the rest are counted.
const MAX_TASK_LINES: usize = 5;
const TEXT_MAX_CHARS: usize = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SectionId {
    Time,
    Outcomes,
    Questions,
    Waiting,
    Quiet,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct ReportRequest {
    pub range: PeriodKey,
    /// `None`: every active project.
    pub project_ids: Option<Vec<String>>,
    /// `None`: every section.
    pub sections: Option<Vec<SectionId>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReportSection {
    pub id: SectionId,
    pub label: String,
    /// Whether it has anything to say for the selected projects.
    pub available: bool,
    pub included: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReportProject {
    pub id: String,
    pub name: String,
    pub included: bool,
}

/// One claim of the review, with what supports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReportLine {
    pub section: SectionId,
    pub project_id: Option<String>,
    pub text: String,
    pub source: Option<FactSource>,
    pub source_label: Option<String>,
    pub evidence: Vec<EvidenceLink>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProgressReport {
    pub period: Period,
    /// "Daily review" or "Weekly review".
    pub title: String,
    pub projects: Vec<ReportProject>,
    pub sections: Vec<ReportSection>,
    pub lines: Vec<ReportLine>,
    /// Markdown of the included lines, ready to edit and copy.
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct HandoffRequest {
    pub project_id: String,
    pub range: PeriodKey,
    /// The imported task list is private: only in when the user says so.
    pub include_tasks: bool,
    pub include_time: bool,
}

/// A change to suggest in the user's own tracker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProposedChange {
    /// The task as the tracker calls it, with its id, or the outcome itself.
    pub task: String,
    /// "Mark as done".
    pub change: String,
    pub because: ProgressFact,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Handoff {
    pub project_id: String,
    pub project_name: String,
    /// Backed by an outcome the user confirmed.
    pub approved: Vec<ProposedChange>,
    /// Suggestions and reports nobody confirmed; never proposed as changes.
    pub unconfirmed: Vec<ProgressFact>,
    /// What was left out and why ("A private task list with 6 tasks").
    pub left_out: Vec<String>,
    /// Markdown, ready to edit and copy.
    pub text: String,
}

pub(crate) fn report(
    db: &Database,
    request: &ReportRequest,
    now: i64,
) -> AppResult<ProgressReport> {
    let loaded = shared(db, request.range, now)?;
    Ok(report_of(&loaded, request))
}

/// One project's update for an assistant or the clipboard. Read-only.
pub(crate) fn handoff(db: &Database, request: &HandoffRequest, now: i64) -> AppResult<Handoff> {
    let loaded = shared(db, request.range, now)?;
    handoff_of(db, &loaded, request, now)
}

// ------------------------------------------------------------ wording

fn local(at: i64) -> DateTime<Local> {
    Local
        .timestamp_opt(at, 0)
        .earliest()
        .unwrap_or_else(Local::now)
}

/// "Dec 22".
pub(super) fn short_date(at: i64) -> String {
    local(at).format("%b %-d").to_string()
}

/// Rounded for reading only: "2h", "1h 50m", "45m".
pub(super) fn spoken(seconds: i64) -> String {
    let minutes = (seconds.max(0) + 30) / 60;
    match (minutes / 60, minutes % 60) {
        (0, 0) => "under 1m".into(),
        (0, minutes) => format!("{minutes}m"),
        (hours, 0) => format!("{hours}h"),
        (hours, minutes) => format!("{hours}h {minutes}m"),
    }
}

/// "Dec 16 to Dec 22, 2026".
fn dates(period: &Period) -> String {
    let (start, end) = (local(period.start), local(period.end));
    let last = end.format("%b %-d, %Y").to_string();
    if start.date_naive() == end.date_naive() {
        last
    } else if start.format("%Y").to_string() == end.format("%Y").to_string() {
        format!("{} to {last}", start.format("%b %-d"))
    } else {
        format!("{} to {last}", start.format("%b %-d, %Y"))
    }
}

fn period_words(range: PeriodKey) -> &'static str {
    match range {
        PeriodKey::Today => "today",
        PeriodKey::Week => "the last 7 days",
        PeriodKey::Month => "the last 30 days",
    }
}

fn is_confirmed(source: FactSource) -> bool {
    source == FactSource::UserConfirmed
}

/// Who says so, and that nobody confirmed it when that is the case.
fn said_by(source: FactSource, label: &str) -> String {
    match source {
        FactSource::AgentReported | FactSource::Inferred => format!("{label}, not confirmed"),
        _ => label.to_string(),
    }
}

fn open_words(item: &OpenItem) -> String {
    let mut text = item.text.clone();
    // A list's date has no time zone.
    let due = item.due_on.as_ref().map(|due| {
        chrono::NaiveDate::parse_from_str(due, "%Y-%m-%d")
            .map_or_else(|_| due.clone(), |date| date.format("%b %-d").to_string())
    });
    match (due, item.overdue) {
        (Some(due), true) => text.push_str(&format!(" — was due {due} and is still open there")),
        (Some(due), false) => text.push_str(&format!(" — due {due}")),
        (None, _) => {}
    }
    text
}

/// What the recording may be missing, in whole sentences.
fn gaps(coverage: &Coverage, period: &Period) -> Vec<String> {
    let mut gaps = Vec::new();
    if !coverage.collection_enabled {
        gaps.push("Capture is off, so nothing new is recorded.".to_string());
    }
    if coverage.paused_seconds >= 60 {
        gaps.push(format!(
            "Capture was paused or off for {} of this period.",
            spoken(coverage.paused_seconds)
        ));
    }
    if !coverage.empty_days.is_empty() {
        let days = coverage
            .empty_days
            .iter()
            .take(5)
            .map(|day| short_date(*day))
            .collect::<Vec<_>>();
        let more = coverage.empty_days.len() - days.len();
        gaps.push(format!(
            "Nothing at all was recorded on {}{}.",
            days.join(", "),
            if more > 0 {
                format!(" and {more} more days")
            } else {
                String::new()
            }
        ));
    }
    match coverage.recorded_since {
        None => gaps.push("Memoprism has no recorded activity yet.".into()),
        Some(since) if short_date(since) != short_date(period.start) && since > period.start => {
            gaps.push(format!("Recording starts on {}.", short_date(since)));
        }
        Some(_) => {}
    }
    if coverage.titles_missing {
        gaps.push(
            "Window titles are missing, so most work can't be matched to a project.".to_string(),
        );
    }
    for browser in &coverage.untitled_browsers {
        gaps.push(format!(
            "Most recent {browser} windows have no title, so that time may not be matched to a project."
        ));
    }
    gaps
}

// ------------------------------------------------------------ the review

const SECTIONS: [(SectionId, &str); 5] = [
    (SectionId::Time, "Where time went"),
    (SectionId::Outcomes, "What moved forward"),
    (SectionId::Questions, "Needs an answer"),
    (SectionId::Waiting, "Waiting and pending"),
    (SectionId::Quiet, "No recorded activity"),
];

fn report_of(loaded: &Loaded, request: &ReportRequest) -> ProgressReport {
    let period = loaded.report.period;
    let active = loaded
        .projects
        .iter()
        .filter(|project| project.lifecycle == "active")
        .collect::<Vec<_>>();
    let chosen = active
        .iter()
        .copied()
        .filter(|project| {
            request
                .project_ids
                .as_ref()
                .is_none_or(|ids| ids.contains(&project.id))
        })
        .collect::<Vec<_>>();
    let wanted = |id: SectionId| {
        request
            .sections
            .as_ref()
            .is_none_or(|sections| sections.contains(&id))
    };
    let everything = chosen.len() == active.len();
    let mut all = time_lines(loaded, &chosen, everything);
    for project in &chosen {
        all.extend(project_lines(loaded, project));
    }
    // Known gaps explain a quiet project; without one they qualify the times.
    if !chosen.is_empty() {
        let quiet = all.iter().any(|line| line.section == SectionId::Quiet);
        let section = if quiet && wanted(SectionId::Quiet) {
            SectionId::Quiet
        } else {
            SectionId::Time
        };
        all.extend(
            gaps(&loaded.report.coverage, &period)
                .into_iter()
                .map(|text| plain(section, None, text)),
        );
    }
    let sections = SECTIONS
        .iter()
        .map(|(id, label)| ReportSection {
            id: *id,
            label: label.to_string(),
            available: all.iter().any(|line| line.section == *id),
            included: wanted(*id),
        })
        .collect::<Vec<_>>();
    let mut lines = Vec::new();
    for (id, _) in SECTIONS.iter().filter(|(id, _)| wanted(*id)) {
        lines.extend(all.iter().filter(|line| line.section == *id).cloned());
    }
    let title = match period.range {
        PeriodKey::Today => "Daily review",
        PeriodKey::Week => "Weekly review",
        PeriodKey::Month => "30-day review",
    };
    let mut parts = vec![format!("# {title}\n\n{}", dates(&period))];
    for (id, label) in SECTIONS {
        let own = lines
            .iter()
            .filter(|line| line.section == id)
            .map(|line| match (&line.source, &line.source_label) {
                (Some(source), Some(label)) => {
                    format!("- {} ({})", line.text, said_by(*source, label))
                }
                _ => format!("- {}", line.text),
            })
            .collect::<Vec<_>>();
        if !own.is_empty() {
            parts.push(format!("## {label}\n\n{}", own.join("\n")));
        }
    }
    ProgressReport {
        period,
        title: title.into(),
        projects: active
            .iter()
            .map(|project| ReportProject {
                id: project.id.clone(),
                name: project.name.clone(),
                included: chosen.iter().any(|other| other.id == project.id),
            })
            .collect(),
        sections,
        lines,
        text: parts.join("\n\n"),
    }
}

fn plain(section: SectionId, project: Option<&ProjectRef>, text: String) -> ReportLine {
    ReportLine {
        section,
        project_id: project.map(|project| project.id.clone()),
        text,
        source: None,
        source_label: None,
        evidence: Vec::new(),
    }
}

/// Time of the chosen projects. The total across all projects, and the time
/// that belongs to none, are only there when every project is.
fn time_lines(loaded: &Loaded, chosen: &[&ProjectRef], everything: bool) -> Vec<ReportLine> {
    let mut timed = chosen
        .iter()
        .filter_map(|project| Some((*project, loaded.report.projects.get(&project.id)?)))
        .filter(|(_, time)| time.seconds > 0)
        .collect::<Vec<_>>();
    timed.sort_by_key(|(_, time)| std::cmp::Reverse(time.seconds));
    let mut lines = timed
        .iter()
        .map(|(project, time)| {
            let named = time
                .deliverables
                .iter()
                .any(|part| part.id.is_some() && part.seconds > 0);
            let parts = if named {
                time.deliverables
                    .iter()
                    .filter(|part| part.seconds > 0)
                    .map(|part| format!("{} {}", part.name, spoken(part.seconds)))
                    .collect::<Vec<_>>()
            } else {
                work_types(time)
            };
            let text = format!("{}: {}", project.name, spoken(time.seconds));
            plain(
                SectionId::Time,
                Some(project),
                if parts.is_empty() {
                    text
                } else {
                    format!("{text} — {}", parts.join(", "))
                },
            )
        })
        .collect::<Vec<_>>();
    let total: i64 = timed.iter().map(|(_, time)| time.seconds).sum();
    if timed.len() > 1 {
        lines.push(plain(
            SectionId::Time,
            None,
            if everything {
                format!("All active projects: {}", spoken(total))
            } else {
                format!(
                    "The {} projects listed here: {}",
                    timed.len(),
                    spoken(total)
                )
            },
        ));
    }
    if everything && !chosen.is_empty() && loaded.report.unassigned_seconds > 0 {
        lines.push(plain(
            SectionId::Time,
            None,
            format!(
                "Not assigned to a project, and not counted above: {}",
                spoken(loaded.report.unassigned_seconds)
            ),
        ));
    }
    lines
}

fn work_types(time: &super::time::ProjectTime) -> Vec<String> {
    time.work_types
        .iter()
        .filter(|part| part.seconds > 0)
        .map(|part| match part.work_type {
            WorkType::Unclassified => format!("unclassified {}", spoken(part.seconds)),
            kind => format!("{} {}", kind.label().to_lowercase(), spoken(part.seconds)),
        })
        .collect()
}

fn project_lines(loaded: &Loaded, project: &ProjectRef) -> Vec<ReportLine> {
    let name = &project.name;
    let mut lines = Vec::new();
    let mut push = |section, text: String, source: FactSource, label: &str, evidence: Vec<_>| {
        lines.push(ReportLine {
            section,
            project_id: Some(project.id.clone()),
            text: format!("{name}: {text}"),
            source: Some(source),
            source_label: Some(label.to_string()),
            evidence,
        });
    };
    let facts = loaded.facts.get(&project.id);
    for fact in facts.iter().flat_map(|facts| &facts.outcomes) {
        push(
            SectionId::Outcomes,
            format!("{} — {}", fact.text, short_date(fact.at)),
            fact.source,
            &fact.source_label,
            fact.evidence.clone(),
        );
    }
    for question in loaded
        .reviews
        .iter()
        .filter(|question| question.project_id == project.id)
    {
        push(
            SectionId::Questions,
            format!("{} Not confirmed. {}", question.question, question.why),
            question.source,
            match question.source {
                FactSource::AgentReported => "Reported by an agent",
                FactSource::TaskList => "Task list",
                _ => facts::SEEN,
            },
            question.evidence.clone(),
        );
    }
    let mut tasks = 0;
    for item in facts.iter().flat_map(|facts| &facts.open) {
        let section = match item.kind {
            "question" | "blocker" => SectionId::Questions,
            _ => SectionId::Waiting,
        };
        if item.kind == "task" && !item.overdue {
            tasks += 1;
            if tasks > MAX_TASK_LINES {
                continue;
            }
        }
        let text = match item.kind {
            "blocker" => format!("Blocked: {}", open_words(item)),
            "waiting" => format!("Waiting: {}", open_words(item)),
            "testing" => format!("In testing or review: {}", open_words(item)),
            _ => open_words(item),
        };
        let label = if item.source == FactSource::TaskList {
            format!("{}, imported {}", item.source_label, short_date(item.at))
        } else {
            item.source_label.clone()
        };
        push(section, text, item.source, &label, Vec::new());
    }
    if tasks > MAX_TASK_LINES {
        lines.push(plain(
            SectionId::Waiting,
            Some(project),
            format!("{name}: {} more unfinished tasks", tasks - MAX_TASK_LINES),
        ));
    }
    let seconds = loaded
        .report
        .projects
        .get(&project.id)
        .map_or(0, |time| time.seconds);
    if seconds == 0 {
        lines.push(plain(
            SectionId::Quiet,
            Some(project),
            format!("{name}: No recorded activity"),
        ));
    }
    lines
}

// ------------------------------------------------------------ the hand-off

/// What may leave the app about one project: cleaned like everything agents
/// get, and nothing that names another project or an exclusion.
struct Share<'a> {
    rules: &'a Exclusions,
    names_other: Box<dyn Fn(&str) -> bool + 'a>,
    other_projects: usize,
    withheld: usize,
}

impl Share<'_> {
    fn clean(&self, text: &str, users: bool) -> Option<String> {
        let excluded = |text: &str| {
            if users {
                self.rules.mentions_excluded_site(text)
            } else {
                self.rules.mentions_excluded(text)
            }
        };
        if excluded(text) || (self.names_other)(text) {
            return None;
        }
        // A query string can be part of a bare address too.
        let text = text
            .split_whitespace()
            .map(|word| match word.split_once('?') {
                Some((address, query)) if query.contains('=') => address,
                _ => word,
            })
            .collect::<Vec<_>>()
            .join(" ");
        let clean = external_text(&text, TEXT_MAX_CHARS);
        let clean = if users {
            clean
        } else {
            crate::intelligence::memory_store::without_provenance_labels(&clean)
        };
        let left = clean
            .replace("[redacted]", "")
            .replace("[local-path-redacted]", "");
        (left.chars().any(char::is_alphanumeric) && !excluded(&clean)).then_some(clean)
    }

    /// [`Self::clean`], counting what is left out.
    fn text(&mut self, text: &str, users: bool) -> Option<String> {
        let clean = self.clean(text, users);
        if clean.is_none() {
            if (self.names_other)(text) {
                self.other_projects += 1;
            } else {
                self.withheld += 1;
            }
        }
        clean
    }

    fn fact(&mut self, fact: &ProgressFact) -> Option<ProgressFact> {
        let text = self.text(&fact.text, is_confirmed(fact.source))?;
        Some(ProgressFact {
            text,
            source: fact.source,
            source_label: self
                .clean(&fact.source_label, true)
                .unwrap_or_else(|| "Source not shared".into()),
            at: fact.at,
            evidence: fact
                .evidence
                .iter()
                .filter_map(|link| {
                    Some(EvidenceLink {
                        label: self.clean(&link.label, false)?,
                        at: link.at,
                    })
                })
                .collect(),
            item_id: fact.item_id.clone(),
        })
    }
}

fn handoff_of(
    db: &Database,
    loaded: &Loaded,
    request: &HandoffRequest,
    now: i64,
) -> AppResult<Handoff> {
    let project = loaded
        .projects
        .iter()
        .find(|project| project.id == request.project_id && project.lifecycle == "active")
        .ok_or_else(|| {
            AppError::InvalidInput("Choose an active project to prepare an update for.".into())
        })?;
    let known = &loaded.known;
    let rules = &known.rules;
    let own_lists = loaded
        .lists
        .iter()
        .filter(|list| list.project_id == project.id)
        .collect::<Vec<_>>();
    // The lists decide what still holds even when nothing of them is shared.
    let standings = Standings::new(known, project, &loaded.lists);
    let mut from_list = 0;
    let reviews = loaded
        .reviews
        .iter()
        .filter(|question| question.project_id == project.id)
        .filter(|question| {
            let listed = question.source == FactSource::TaskList
                || question
                    .closes
                    .iter()
                    .any(|open| open.same_task && open.id.starts_with("task:"));
            let keep = request.include_tasks || !listed;
            from_list += usize::from(!keep);
            keep
        })
        .collect::<Vec<_>>();
    let facts = loaded.facts.get(&project.id);
    // Without the list, open items it shares with memory come from memory.
    let open_items = if request.include_tasks {
        facts.map(|facts| facts.open.clone()).unwrap_or_default()
    } else {
        facts::open_in_memory(project, known, now)
    };
    let mut share = Share {
        rules,
        names_other: Box::new(crate::mcp::serve::names_other_projects(
            db,
            rules,
            &project.id,
        )?),
        other_projects: 0,
        withheld: 0,
    };
    let mut approved = Vec::new();
    let mut unconfirmed = Vec::new();
    // Tasks proposed as done, by their name.
    let mut named: Vec<&ProjectTask> = Vec::new();
    for fact in facts.iter().flat_map(|facts| &facts.outcomes) {
        if fact.source == FactSource::TaskList {
            // The tracker already says so.
            continue;
        }
        let verdict = match fact.item_id.as_deref() {
            Some(item) if is_confirmed(fact.source) => standings.verdict(item),
            _ => {
                unconfirmed.extend(share.fact(fact));
                continue;
            }
        };
        if matches!(verdict, Verdict::Skip) {
            continue;
        }
        let Some(shared) = share.fact(fact) else {
            continue;
        };
        match verdict {
            Verdict::Skip => {}
            Verdict::Hold { why, private } => {
                let why = if request.include_tasks { why } else { private };
                unconfirmed.push(ProgressFact {
                    text: format!("{} — {why}", shared.text),
                    source_label: "Confirmed by you earlier".into(),
                    ..shared
                });
            }
            Verdict::Propose(task) => {
                let task = task
                    .filter(|_| request.include_tasks)
                    .and_then(|(list, task)| {
                        named.push(task);
                        called(&share, &own_lists, list, task)
                    });
                approved.push(ProposedChange {
                    task: task.unwrap_or_else(|| shared.text.clone()),
                    change: "Mark as done".into(),
                    because: shared,
                });
            }
        }
    }
    for question in reviews
        .iter()
        .filter(|question| question.kind != CandidateKind::Recheck)
    {
        unconfirmed.extend(share.fact(&ProgressFact {
            text: question.question.clone(),
            source: question.source,
            source_label: "A question I have not answered".into(),
            at: question.at,
            evidence: question.evidence.clone(),
            item_id: None,
        }));
    }
    let open = open_items
        .iter()
        .filter_map(|item| {
            let mut text = share.text(&item.text, item.source != FactSource::AgentReported)?;
            // A second task of a name proposed above has to be told from it.
            if named.iter().any(|task| same_words(&task.title, &item.text)) {
                let id = item.id.strip_prefix("task:");
                let task = own_lists
                    .iter()
                    .flat_map(|list| list.tasks.iter().map(move |task| (*list, task)))
                    .find(|(_, task)| Some(task.id.as_str()) == id);
                if let Some(name) =
                    task.and_then(|(list, task)| called(&share, &own_lists, list, task))
                {
                    text = name;
                }
            }
            let source = share
                .clean(&item.source_label, true)
                .unwrap_or_else(|| "Source not shared".into());
            Some(format!(
                "{} ({})",
                open_words(&OpenItem {
                    text: match item.kind {
                        "blocker" => format!("Blocked: {text}"),
                        "waiting" => format!("Waiting: {text}"),
                        "testing" => format!("In testing or review: {text}"),
                        _ => text,
                    },
                    ..item.clone()
                }),
                said_by(item.source, &first_person(&source))
            ))
        })
        .collect::<Vec<_>>();

    let mut left_out = Vec::new();
    let tasks: usize = own_lists.iter().map(|list| list.tasks.len()).sum();
    if !request.include_tasks && tasks > 0 {
        left_out.push(format!(
            "Your private task list with {tasks} {}{}",
            if tasks == 1 { "task" } else { "tasks" },
            if from_list > 0 {
                ", and questions about its tasks"
            } else {
                ""
            }
        ));
    }
    if !request.include_time {
        left_out.push("Recorded time".into());
    }
    if share.other_projects > 0 {
        left_out.push(counted(share.other_projects, "that names another project"));
    }
    if share.withheld > 0 {
        left_out.push(counted(
            share.withheld,
            "with private details or something you excluded",
        ));
    }

    let name = external_text(&project.name, TEXT_MAX_CHARS);
    let mut parts = vec![
        format!("# Update for {name}\n\n{}", dates(&loaded.report.period)),
        "Memoprism prepared this draft on my Mac from my recorded activity and my answers. It has not changed anything in any tracker.\n\n\
         1. Compare it with the latest state in my tracker first. Something may have changed there.\n\
         2. Show me the exact changes you would make and wait for my go-ahead before you change anything.\n\
         3. Do not apply anything under “Not confirmed”."
            .to_string(),
    ];
    let mut part = |heading: &str, lines: Vec<String>, empty: Option<&str>| {
        if !lines.is_empty() {
            let lines = lines
                .iter()
                .map(|line| format!("- {line}"))
                .collect::<Vec<_>>();
            parts.push(format!("## {heading}\n\n{}", lines.join("\n")));
        } else if let Some(empty) = empty {
            parts.push(format!("## {heading}\n\n{empty}"));
        }
    };
    part(
        "Approved by me",
        approved
            .iter()
            .map(|change| {
                let because = if change.task == change.because.text {
                    String::new()
                } else {
                    format!("{}. ", change.because.text)
                };
                format!(
                    "{}: {}. {because}{}, {}.",
                    change.task,
                    change.change.to_lowercase(),
                    first_person(&change.because.source_label),
                    short_date(change.because.at)
                )
            })
            .collect(),
        Some("Nothing. Propose no status changes from this update."),
    );
    part(
        "Not confirmed: do not apply",
        unconfirmed
            .iter()
            .map(|fact| {
                format!(
                    "{} ({}, {})",
                    fact.text,
                    first_person(&fact.source_label),
                    short_date(fact.at)
                )
            })
            .collect(),
        None,
    );
    part("Pending work", open, None);
    if request.include_time {
        let time = loaded.report.projects.get(&project.id);
        let seconds = time.map_or(0, |time| time.seconds);
        let line = if seconds == 0 {
            format!("No recorded activity in {}", period_words(request.range))
        } else {
            // What the work was on could name a private resource; its kind can't.
            let parts = time.map(work_types).unwrap_or_default();
            format!(
                "{} in {}: {}. Time an app was in front on this Mac, not billable hours.",
                spoken(seconds),
                period_words(request.range),
                parts.join(", ")
            )
        };
        part("Recorded time", vec![line], None);
    }
    Ok(Handoff {
        project_id: project.id.clone(),
        project_name: project.name.clone(),
        approved,
        unconfirmed,
        left_out,
        text: parts.join("\n\n"),
    })
}

/// A task as the tracker calls it, with its id. Where another one has the same
/// name and id, or neither has an id, its list tells them apart.
fn called(
    share: &Share,
    lists: &[&TaskList],
    list: &TaskList,
    task: &ProjectTask,
) -> Option<String> {
    let title = share.clean(&task.title, true)?;
    let id = task.source_id.as_deref();
    let twin = lists.iter().flat_map(|list| &list.tasks).any(|other| {
        other.in_latest
            && other.id != task.id
            && other.source_id == task.source_id
            && same_words(&other.title, &task.title)
    });
    let marks = [
        id.and_then(|id| share.clean(id, true)),
        share
            .clean(&list.source, true)
            .filter(|_| twin)
            .map(|source| format!("in {source}")),
    ];
    let marks = marks.into_iter().flatten().collect::<Vec<_>>();
    Some(if marks.is_empty() {
        title
    } else {
        format!("{title} ({})", marks.join(", "))
    })
}

/// The draft is in the user's voice.
fn first_person(label: &str) -> String {
    label
        .replace("Confirmed by you", "Confirmed by me")
        .replace("Noted by you", "Noted by me")
        .replace("your activity", "my activity")
}

fn counted(count: usize, what: &str) -> String {
    if count == 1 {
        format!("1 item {what}")
    } else {
        format!("{count} items {}", what.replacen("names", "name", 1))
    }
}

#[cfg(test)]
mod tests {
    use std::{collections::HashMap, sync::Arc};

    use super::*;
    use crate::{
        intelligence::memory_store::{add_user_item, AgentReport, MemoryKind},
        progress::{
            review::{
                self,
                tests::{
                    acme, agent_says, measured, now, questions, reply, task, worked, Acme, HOUR,
                },
                Decision, Known,
            },
            tasks::{import, lists, TaskRow},
            time::Slice,
        },
        project_registry::create_project,
        project_resources::{add_resource, ResourceInput},
    };

    /// What [`shared`] gives, with these slices as the measured time.
    fn loaded(db: &Database, slices: &[Slice], range: PeriodKey, now: i64) -> Loaded {
        let projects = crate::progress::projects_in(&db.conn()).unwrap();
        let report = measured(range, slices.to_vec(), now);
        let reviews = questions(db, slices, now);
        let lists = lists(db, None).unwrap();
        let known = Known::load(db, &projects).unwrap();
        let facts: HashMap<_, _> =
            facts::load(db, &known, &projects, &report, &reviews, &lists, now).unwrap();
        Loaded {
            projects,
            known,
            report: Arc::new(report),
            reviews,
            decisions: review::decisions_since(db, 0).unwrap(),
            lists,
            facts,
            last: Default::default(),
        }
    }

    /// Acme for 2 hours, Atlas for 45 minutes and 15 minutes of nobody's.
    fn week(db: &Database, now: i64) -> (Acme, String, Vec<Slice>) {
        let acme = acme(db, now);
        let atlas = create_project(db, "Atlas", None).unwrap().id;
        let mut slices = vec![acme.work.clone(), acme.file.clone()];
        slices[1].end = slices[1].start + 120;
        for (project, title, kind, start, seconds) in [
            (Some(&acme.id), "Homepage v2", WorkType::Design, 26, 28 * 60),
            (Some(&atlas), "Brand book", WorkType::Writing, 24, 45 * 60),
            (None, "Trip photos", WorkType::Unclassified, 22, 15 * 60),
        ] {
            slices.push(worked(
                db,
                project.map(String::as_str),
                "Figma",
                title,
                kind,
                (now - start * HOUR, seconds),
            ));
        }
        (acme, atlas, slices)
    }

    #[test]
    fn the_weekly_review_says_what_is_done_and_what_is_not() {
        let db = Database::in_memory().unwrap();
        let now = now();
        let (acme, _, slices) = week(&db, now);
        create_project(&db, "Orion", None).unwrap();
        let request = ReportRequest {
            range: PeriodKey::Week,
            ..Default::default()
        };
        let before = report_of(&loaded(&db, &slices, request.range, now), &request);
        assert!(before
            .text
            .contains("Is the pricing draft finished? Not confirmed."));
        assert!(!before.text.contains("Pricing draft finished"));
        assert!(!before.text.contains("Confirmed by you"));

        let answer = reply(&db, &slices, Decision::Confirmed, None, &[&acme.task], now);
        let mut data = loaded(&db, &slices, request.range, now);
        Arc::get_mut(&mut data.report)
            .unwrap()
            .coverage
            .paused_seconds = 7_200;
        let after = report_of(&data, &request);
        assert_eq!(after.title, "Weekly review");
        for said in [
            "- Acme: 2h — design 1h 58m, research 2m",
            "- Atlas: 45m — writing 45m",
            "- All active projects: 2h 45m",
            "- Not assigned to a project, and not counted above: 15m",
            "- Acme: Pricing draft finished — ",
            "(Confirmed by you, for work from ",
            "- Acme: Waiting: Client approval of the pricing draft",
            "- Orion: No recorded activity",
            "- Capture was paused or off for 2h of this period.",
        ] {
            assert!(after.text.contains(said), "{said}\n{}", after.text);
        }
        for never in ["delay", "abandon", "behind", "billable", "productiv"] {
            assert!(!after.text.to_lowercase().contains(never), "{never}");
        }
        assert!(after.sections.iter().all(|section| section.included));
        // The gap is told where it explains the silence.
        let gap = after.lines.iter().find(|line| line.text.contains("paused"));
        assert_eq!(gap.unwrap().section, SectionId::Quiet);

        review::undo(&db, &answer.id, now + 1).unwrap();
        let undone = report_of(&loaded(&db, &slices, request.range, now), &request);
        assert_eq!(undone.text, before.text);
    }

    #[test]
    fn a_review_only_speaks_of_the_chosen_projects_and_sections() {
        let db = Database::in_memory().unwrap();
        let now = now();
        let (acme, atlas, slices) = week(&db, now);
        let data = loaded(&db, &slices, PeriodKey::Week, now);
        let ask = |ids: &[&String], sections: Option<Vec<SectionId>>| {
            let project_ids = Some(ids.iter().map(|id| id.to_string()).collect());
            report_of(
                &data,
                &ReportRequest {
                    range: PeriodKey::Week,
                    project_ids,
                    sections,
                },
            )
        };
        let one = ask(&[&acme.id], None);
        assert!(one.text.contains("Acme: 2h"));
        for hidden in ["Atlas", "Brand book", "2h 45m", "45m", "15m", "All active"] {
            assert!(!one.text.contains(hidden), "{hidden}\n{}", one.text);
        }
        assert!(one
            .lines
            .iter()
            .all(|line| line.project_id.as_ref().is_none_or(|id| *id == acme.id)));
        let included = one.projects.iter().map(|project| project.included);
        assert_eq!(included.collect::<Vec<_>>(), [true, false]);

        let time = ask(&[&acme.id, &atlas], Some(vec![SectionId::Time]));
        assert!(time
            .lines
            .iter()
            .all(|line| line.section == SectionId::Time));
        assert!(!time.text.contains("pricing draft"));
        let waiting = time
            .sections
            .iter()
            .find(|section| section.id == SectionId::Waiting)
            .unwrap();
        assert!(waiting.available && !waiting.included);

        let orion = create_project(&db, "Orion", None).unwrap().id;
        let data = loaded(&db, &slices, PeriodKey::Week, now);
        let two = report_of(
            &data,
            &ReportRequest {
                range: PeriodKey::Week,
                project_ids: Some(vec![acme.id, atlas]),
                sections: None,
            },
        );
        assert!(two.text.contains("The 2 projects listed here: 2h 45m"));
        assert!(!two.text.contains("Orion") && !two.text.contains("Not assigned"));
        let none = report_of(
            &data,
            &ReportRequest {
                range: PeriodKey::Week,
                project_ids: Some(vec![orion]),
                sections: Some(Vec::new()),
            },
        );
        assert!(none.lines.is_empty());
    }

    fn request(project: &str, include_tasks: bool, include_time: bool) -> HandoffRequest {
        HandoffRequest {
            project_id: project.into(),
            range: PeriodKey::Week,
            include_tasks,
            include_time,
        }
    }

    #[test]
    fn a_hand_off_proposes_only_what_the_user_confirmed() {
        let db = Database::in_memory().unwrap();
        let now = now();
        let (acme, _, slices) = week(&db, now);
        import(
            &db,
            &acme.id,
            "Client plan",
            &[
                TaskRow {
                    source_id: Some("ACM-12".into()),
                    ..task("Pricing draft", "In progress")
                },
                task("Order the wombat signs", "To do"),
            ],
            now - 95 * HOUR,
        )
        .unwrap();
        agent_says(
            &db,
            "1",
            AgentReport {
                completed: vec!["Login page works".into()],
                ..Default::default()
            },
            now - HOUR,
        );
        let draft = |tasks, time| {
            let data = loaded(&db, &slices, PeriodKey::Week, now);
            handoff_of(&db, &data, &request(&acme.id, tasks, time), now).unwrap()
        };
        let before = draft(true, false);
        assert!(before.approved.is_empty());
        assert!(before.text.contains("Propose no status changes"));
        assert!(before
            .unconfirmed
            .iter()
            .any(|fact| fact.text == "Is the pricing draft finished?"));
        // The question is about a private task, so it stays out by default.
        let private = draft(false, false);
        assert!(!private
            .text
            .to_lowercase()
            .contains("pricing draft finished"));

        let answer = reply(&db, &slices, Decision::Confirmed, None, &[&acme.task], now);
        let after = draft(true, true);
        let [change] = &after.approved[..] else {
            panic!("{after:?}")
        };
        assert_eq!(change.task, "Pricing draft (ACM-12)");
        assert_eq!(change.change, "Mark as done");
        let not_confirmed = after.text.find("## Not confirmed: do not apply").unwrap();
        assert!(after.text.find("Login page works").unwrap() > not_confirmed);
        assert!(after
            .text
            .contains("Waiting: Client approval of the pricing draft"));
        assert!(after.text.contains("Order the wombat signs"));
        assert!(after.text.contains("2h in the last 7 days"));
        assert!(after.text.contains("latest state in my tracker"));
        assert!(after.text.contains("wait for my go-ahead"));
        assert!(after.text.contains("has not changed anything"));

        let private = draft(false, false);
        assert_eq!(private.approved[0].task, "Pricing draft finished");
        for hidden in ["ACM-12", "wombat", "Client plan", "2h", "Recorded time"] {
            assert!(!private.text.contains(hidden), "{hidden}");
        }
        assert_eq!(
            private.left_out,
            ["Your private task list with 2 tasks", "Recorded time"]
        );
        // Evidence against it: no longer proposed.
        agent_says(
            &db,
            "2",
            AgentReport {
                open_items: vec!["Pricing draft failed the accessibility check".into()],
                ..Default::default()
            },
            now + 10,
        );
        let data = loaded(&db, &slices, PeriodKey::Week, now + 20);
        let doubted = handoff_of(&db, &data, &request(&acme.id, true, false), now + 20).unwrap();
        assert!(doubted.approved.is_empty());
        assert!(doubted.text.contains("newer evidence disagrees"));
        review::undo(&db, &answer.id, now + 30).unwrap();
        assert!(draft(true, false).approved.is_empty());
    }

    #[test]
    fn a_hand_off_holds_nothing_private_or_of_another_project() {
        let db = Database::in_memory().unwrap();
        let now = now();
        let (acme, atlas, slices) = week(&db, now);
        create_project(&db, "Zephyr", None).unwrap();
        db.conn()
            .execute(
                "UPDATE projects SET status='archived' WHERE name='Zephyr'",
                [],
            )
            .unwrap();
        for text in [
            "Reuse the Atlas brand colors",
            "Ask Zephyr's designer about fonts",
            "Is the plan in /Users/jane/Clients/plan.md current?",
            "Does https://acme.example/plans?session=abc123 load?",
            "Will jane.doe@client.example sign?",
            "Is the moneyhouse feed needed?",
        ] {
            add_user_item(&db, "Acme", MemoryKind::OpenQuestion, text, now - HOUR).unwrap();
        }
        add_user_item(
            &db,
            "Atlas",
            MemoryKind::Blocker,
            "Printer is broken",
            now - HOUR,
        )
        .unwrap();
        import(
            &db,
            &atlas,
            "Atlas plan",
            &[task("Cover art", "Doing")],
            now - HOUR,
        )
        .unwrap();
        import(
            &db,
            &acme.id,
            "Second",
            &[
                task("Copy the Atlas footer", "Doing"),
                task("Header", "Doing"),
            ],
            now - HOUR,
        )
        .unwrap();
        add_resource(
            &db,
            &acme.id,
            ResourceInput::Note {
                label: Some("Budget memo".into()),
                content: "The kangaroo budget is 12000".into(),
            },
        )
        .unwrap();
        let mut settings = db.settings().unwrap();
        settings.excluded_domains = vec!["moneyhouse.com".into()];
        db.save_settings(&settings).unwrap();
        let data = loaded(&db, &slices, PeriodKey::Week, now);
        let draft = handoff_of(&db, &data, &request(&acme.id, true, true), now).unwrap();
        let all = format!("{}{}", draft.text, serde_json::to_string(&draft).unwrap());
        for hidden in [
            "Atlas",
            "Zephyr",
            "/Users",
            "Clients/plan",
            "session=",
            "abc123",
            "jane.doe",
            "moneyhouse",
            "Printer",
            "Cover art",
            "Budget memo",
            "kangaroo",
            "2h 45m",
            "45m",
            "15m",
            "Brand book",
            "Trip photos",
        ] {
            assert!(!all.contains(hidden), "{hidden}\n{all}");
        }
        assert!(draft.text.contains("Header"));
        assert!(draft
            .left_out
            .iter()
            .any(|line| line == "3 items that name another project"));

        for id in ["project-none", ""] {
            assert!(handoff_of(&db, &data, &request(id, false, false), now).is_err());
        }
        db.conn()
            .execute(
                "UPDATE projects SET status='archived' WHERE id=?1",
                [&acme.id],
            )
            .unwrap();
        let data = loaded(&db, &slices, PeriodKey::Week, now);
        assert!(handoff_of(&db, &data, &request(&acme.id, false, false), now).is_err());
    }

    #[test]
    fn times_are_rounded_for_reading_only() {
        for (seconds, said) in [
            (20, "under 1m"),
            (2_700, "45m"),
            (7_200, "2h"),
            (6_600, "1h 50m"),
            (7_190, "2h"),
        ] {
            assert_eq!(spoken(seconds), said);
        }
    }
}
