//! Acceptance scenarios for project-first Memoprism (A, C, D, E and I of the
//! milestone's testing list), run end to end through the production
//! registry, resource, understanding, search and agent-context code. The
//! other scenarios are covered next to the code they exercise; the table is
//! in `docs/project-workspaces-progress.md`.

use chrono::Utc;
use rusqlite::params;

use crate::{
    db::Database,
    exclusions::Exclusions,
    intelligence::understanding::{
        agent_context_for, chat_context_text, project_understanding, render_brief, search_project,
        Purpose,
    },
    models::ProfileDocument,
    project_registry::{
        create_project, get_project, get_user_context, list_projects, save_user_context,
        ContextPatch,
    },
    project_resources::{add_resource, list_resources, ResourceInput},
    projects::project_key,
};

const DAY: i64 = 86_400;

fn rules(db: &Database) -> Exclusions {
    Exclusions::from_settings(&db.settings().unwrap())
}

fn now() -> i64 {
    Utc::now().timestamp()
}

fn save(db: &Database, id: &str, patch: ContextPatch) {
    let token = get_user_context(db, id).unwrap().updated_at;
    save_user_context(db, id, &patch, token).unwrap();
}

fn note(db: &Database, id: &str, content: &str) {
    add_resource(
        db,
        id,
        ResourceInput::Note {
            label: None,
            content: content.into(),
        },
    )
    .unwrap();
}

/// A stored memory item for the project named `name`.
fn item(
    db: &Database,
    name: &str,
    kind: &str,
    text: &str,
    provenance: &str,
    status: &str,
    at: i64,
) {
    db.conn()
        .execute(
            "INSERT INTO project_memory_items(id,project_key,kind,text,dedupe_key,provenance,
               status,certainty,created_at,last_supported_at,updated_at)
             VALUES(?1,?2,?3,?4,?5,?6,?7,'high',?8,?8,?8)",
            params![
                format!(
                    "{}-{}",
                    project_key(name),
                    crate::intelligence::memory_store::dedupe_key(text)
                ),
                project_key(name),
                kind,
                text,
                crate::intelligence::memory_store::dedupe_key(text),
                provenance,
                status,
                at
            ],
        )
        .unwrap();
}

fn brief(db: &Database, id: &str) -> String {
    let understanding = project_understanding(db, &rules(db), id, now(), Purpose::Brief)
        .unwrap()
        .unwrap();
    render_brief(&understanding, None, 4_000).markdown
}

/// The titles and details `search_work` shows for a search within one project.
fn project_search(db: &Database, id: &str, query: &str) -> String {
    search_project(db, &rules(db), id, query, now())
        .unwrap()
        .unwrap()
        .hits
        .iter()
        .map(|hit| format!("{} {}", hit.title, hit.detail.clone().unwrap_or_default()))
        .collect::<Vec<_>>()
        .join("\n")
}

fn agent(
    db: &Database,
    allowlist: Option<&[String]>,
    project: &str,
) -> crate::error::AppResult<String> {
    let now = now();
    agent_context_for(
        db,
        &rules(db),
        allowlist,
        Some(project),
        None,
        now - 30 * DAY,
        false,
        now,
        1 << 20,
    )
    .map(|value| value.to_string())
}

/// What a project-scoped chat answer is given: `chat` builds it from the
/// agent-purpose understanding (`chat_project_scope`) and `chat_context_text`.
fn chat_context(db: &Database, id: &str) -> String {
    let understanding = project_understanding(db, &rules(db), id, now(), Purpose::Agent)
        .unwrap()
        .unwrap();
    chat_context_text(&understanding, 2_000)
}

#[test]
fn scenario_a_new_project_without_activity_persists_briefs_and_is_searchable() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("memoprism.sqlite3");
    let id = {
        let db = Database::open(&path).unwrap();
        let project =
            create_project(&db, "Research Copilot", Some("Literature triage assistant")).unwrap();
        save(
            &db,
            &project.id,
            ContextPatch {
                instructions: Some("Summaries must cite the paper's DOI.".into()),
                about: Some("Helps me triage zettelkasten-adjacent papers each week.".into()),
                objective: None,
            },
        );
        note(
            &db,
            &project.id,
            "Shortlist: the axolotlin retrieval benchmark paper.",
        );
        project.id
    };

    // Restart.
    let db = Database::open(&path).unwrap();
    let project = get_project(&db, &id).unwrap();
    assert_eq!(
        (project.name.as_str(), project.status.as_str()),
        ("Research Copilot", "active")
    );
    assert_eq!(project.description, "Literature triage assistant");
    assert_eq!(project.last_active_at, None, "no recorded activity");
    assert!(list_projects(&db, false)
        .unwrap()
        .iter()
        .any(|p| p.id == id));
    let context = get_user_context(&db, &id).unwrap();
    assert_eq!(context.instructions, "Summaries must cite the paper's DOI.");
    assert!(context.about.contains("zettelkasten-adjacent"));
    let resources = list_resources(&db, &id).unwrap();
    assert_eq!(resources.len(), 1);

    // A useful brief without activity: the user's own context.
    let markdown = brief(&db, &id);
    assert!(
        markdown.contains("# Project: Research Copilot"),
        "{markdown}"
    );
    assert!(
        markdown.contains("Summaries must cite the paper's DOI."),
        "{markdown}"
    );
    assert!(markdown.contains("zettelkasten-adjacent"), "{markdown}");
    // The note is not pinned, so it is listed only when the user picks it.
    assert!(!markdown.contains("axolotlin"), "{markdown}");
    let mut understanding = project_understanding(&db, &rules(&db), &id, now(), Purpose::Brief)
        .unwrap()
        .unwrap();
    understanding.knowledge = crate::intelligence::understanding::selected_knowledge(
        &db,
        &rules(&db),
        &id,
        &[resources[0].id.clone()],
    )
    .unwrap();
    let picked = render_brief(&understanding, None, 4_000).markdown;
    assert!(
        picked.contains("## Relevant resources I attached"),
        "{picked}"
    );
    assert!(picked.contains("axolotlin"), "{picked}");
    let without = render_brief(
        &understanding,
        Some(&["project".to_string(), "about".to_string()]),
        4_000,
    )
    .markdown;
    assert!(
        !without.contains("axolotlin") && !without.contains("DOI"),
        "{without}"
    );

    // Searchable: within the project and across all work.
    assert!(project_search(&db, &id, "axolotlin").contains("axolotlin"));
    let global = crate::commands::search_work_local(&db, "axolotlin", 0, now()).unwrap();
    assert!(global
        .hits
        .iter()
        .any(|hit| hit.source.as_deref() == Some("resource")));
}

#[test]
fn scenario_c_overlapping_projects_stay_isolated_in_search_chat_and_agents() {
    let db = Database::in_memory().unwrap();
    let service = create_project(&db, "Billing Service", None).unwrap();
    let dashboard = create_project(&db, "Billing Dashboard", None).unwrap();
    let at = now() - DAY;
    item(
        &db,
        "Billing Service",
        "decision",
        "Invoice retries use exponential backoff with the quetzal queue",
        "user_confirmed",
        "current",
        at,
    );
    item(
        &db,
        "Billing Dashboard",
        "decision",
        "Invoice charts use the marmoset palette",
        "user_confirmed",
        "current",
        at,
    );
    note(
        &db,
        &service.id,
        "Invoice webhook secret rotation runbook for quetzal.",
    );
    note(
        &db,
        &dashboard.id,
        "Invoice table layout sketch with marmoset colours.",
    );

    // Project-scoped search: the shared word finds only this project's work.
    let found = project_search(&db, &service.id, "invoice");
    assert!(found.contains("quetzal"), "{found}");
    assert!(!found.contains("marmoset"), "{found}");
    let found = project_search(&db, &dashboard.id, "invoice");
    assert!(found.contains("marmoset"), "{found}");
    assert!(!found.contains("quetzal"), "{found}");

    // A chat scoped to one project is given only that project.
    let chat = chat_context(&db, &service.id);
    assert!(chat.contains("quetzal"), "{chat}");
    assert!(!chat.contains("marmoset"), "{chat}");
    let chat = chat_context(&db, &dashboard.id);
    assert!(
        chat.contains("marmoset") && !chat.contains("quetzal"),
        "{chat}"
    );

    // Personal search across all work reaches both.
    let global = crate::commands::search_work_local(&db, "invoice", 0, now()).unwrap();
    let text = global
        .hits
        .iter()
        .map(|hit| format!("{} {}", hit.title, hit.detail.clone().unwrap_or_default()))
        .collect::<String>();
    assert!(
        text.contains("quetzal") && text.contains("marmoset"),
        "{text}"
    );

    // An agent restricted to one project gets nothing of the other.
    let only_service = [service.id.clone()];
    let served = agent(&db, Some(&only_service), &service.id).unwrap();
    assert!(
        served.contains("quetzal") && !served.contains("marmoset"),
        "{served}"
    );
    assert!(agent(&db, Some(&only_service), &dashboard.id).is_err());
    assert!(agent(&db, Some(&only_service), "Billing Dashboard").is_err());
}

#[test]
fn scenario_d_instruction_change_and_objective_correction_survive_reinference() {
    let db = Database::in_memory().unwrap();
    let atlas = create_project(&db, "Atlas", None).unwrap();
    save(
        &db,
        &atlas.id,
        ContextPatch {
            instructions: Some("Run tests with npm test before committing.".into()),
            ..Default::default()
        },
    );
    item(
        &db,
        "Atlas",
        "objective",
        "Prepare the kiwi beta release",
        "inferred",
        "current",
        now() - 3 * DAY,
    );
    assert_eq!(
        project_understanding(&db, &rules(&db), &atlas.id, now(), Purpose::Ui)
            .unwrap()
            .unwrap()
            .objective,
        None,
        "activity does not say what the project is for"
    );

    // The user changes the instruction and corrects the objective.
    save(
        &db,
        &atlas.id,
        ContextPatch {
            instructions: Some("Run tests with cargo nextest before committing.".into()),
            objective: Some("Ship the offline sync milestone".into()),
            about: None,
        },
    );

    // Later inference: a new model objective and a profile refresh.
    item(
        &db,
        "Atlas",
        "objective",
        "Polish the kiwi beta onboarding",
        "inferred",
        "current",
        now() - 60,
    );
    let profile = ProfileDocument {
        active_projects: vec!["Atlas".into(), "Kiwi beta".into()],
        ..Default::default()
    };
    db.commit_profile_refresh(&profile, &[], "2026-12-20", "daily", None)
        .unwrap();
    db.sync_project_registry().unwrap();

    let understanding = project_understanding(&db, &rules(&db), &atlas.id, now(), Purpose::Ui)
        .unwrap()
        .unwrap();
    assert_eq!(
        understanding.objective.as_ref().unwrap().text,
        "Ship the offline sync milestone"
    );
    let markdown = brief(&db, &atlas.id);
    let objective = markdown
        .split("## Objective")
        .nth(1)
        .unwrap()
        .split("\n## ")
        .next()
        .unwrap();
    assert!(
        objective.contains("Ship the offline sync milestone"),
        "{markdown}"
    );
    assert!(!markdown.contains("kiwi"), "{markdown}");
    assert!(markdown.contains("cargo nextest"), "{markdown}");
    assert!(!markdown.contains("npm test"), "{markdown}");
    let served = agent(&db, None, &atlas.id).unwrap();
    assert!(
        served.contains("cargo nextest")
            && !served.contains("npm test")
            && !served.contains("kiwi"),
        "{served}"
    );
    assert_eq!(
        get_user_context(&db, &atlas.id).unwrap().instructions,
        "Run tests with cargo nextest before committing."
    );
}

#[test]
fn scenario_e_returning_after_weeks_separates_stale_from_resolved_and_briefs() {
    let db = Database::in_memory().unwrap();
    let atlas = create_project(&db, "Atlas Mobile", None).unwrap();
    let weeks_ago = now() - 40 * DAY;
    item(
        &db,
        "Atlas Mobile",
        "decision",
        "Use SQLite for the offline cache",
        "user_confirmed",
        "current",
        weeks_ago,
    );
    item(
        &db,
        "Atlas Mobile",
        "blocker",
        "Push notifications fail on Android 15",
        "agent_reported",
        "stale",
        weeks_ago,
    );
    item(
        &db,
        "Atlas Mobile",
        "blocker",
        "App Store review rejected the build",
        "agent_reported",
        "resolved",
        weeks_ago + DAY,
    );
    for (text, status) in [
        ("Kiwi build fails on launch", "stale"),
        ("Kiwi upload was refused", "resolved"),
    ] {
        item(
            &db,
            "Atlas Mobile",
            "blocker",
            text,
            "observed",
            status,
            weeks_ago,
        );
    }
    item(
        &db,
        "Atlas Mobile",
        "open_question",
        "Which crash reporter to adopt",
        "user_confirmed",
        "open",
        weeks_ago,
    );

    let understanding = project_understanding(&db, &rules(&db), &atlas.id, now(), Purpose::Ui)
        .unwrap()
        .unwrap();
    let texts = |items: &[crate::intelligence::understanding::UnderstandingItem]| {
        items
            .iter()
            .map(|item| item.text.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        texts(&understanding.stale),
        ["Push notifications fail on Android 15"]
    );
    assert_eq!(
        texts(&understanding.open),
        ["Which crash reporter to adopt"]
    );
    assert!(
        texts(&understanding.history).contains(&"App Store review rejected the build".to_string())
    );
    assert!(!texts(&understanding.open)
        .iter()
        .any(|text| text.contains("App Store")));

    let markdown = brief(&db, &atlas.id);
    assert!(
        markdown.contains("Use SQLite for the offline cache"),
        "{markdown}"
    );
    assert!(
        markdown.contains("Push notifications fail on Android 15 (no activity for three weeks)"),
        "{markdown}"
    );
    assert!(
        markdown.contains("Resolved: App Store review rejected the build"),
        "{markdown}"
    );
    // What was only guessed from activity comes back in neither list.
    let shown = serde_json::to_string(&understanding).unwrap();
    assert!(
        !shown.contains("Kiwi") && !markdown.contains("Kiwi"),
        "{markdown}"
    );
}

#[test]
fn scenario_i_without_a_model_projects_context_and_search_work_and_nothing_is_made_up() {
    // No model is loaded in tests: nothing here calls one.
    let db = Database::in_memory().unwrap();
    let project = create_project(&db, "Harbor Docs", Some("Docs site")).unwrap();
    save(
        &db,
        &project.id,
        ContextPatch {
            instructions: Some("Write in British English.".into()),
            ..Default::default()
        },
    );
    note(&db, &project.id, "Style guide: the pelican heading rules.");
    item(
        &db,
        "Harbor Docs",
        "decision",
        "Host on a static site generator",
        "user_confirmed",
        "current",
        now() - DAY,
    );

    let understanding = project_understanding(&db, &rules(&db), &project.id, now(), Purpose::Ui)
        .unwrap()
        .unwrap();
    assert!(
        understanding.narrative.is_none(),
        "no model summary, no narrative"
    );
    assert!(understanding.objective.is_none());
    let markdown = brief(&db, &project.id);
    // The header explains the markers; no line carries one.
    assert!(!markdown.contains("- [inferred]"), "{markdown}");
    assert!(markdown.contains("Write in British English."), "{markdown}");
    assert!(
        markdown.contains("Host on a static site generator"),
        "{markdown}"
    );
    assert!(project_search(&db, &project.id, "pelican").contains("pelican"));
    assert!(project_search(&db, &project.id, "static site").contains("static site"));
}
