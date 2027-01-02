//! Text an AI app suggests for a project's `about`.
//!
//! A suggestion is a draft that only the user's own screens read: it never
//! reaches an agent, the on-device model or a brief. [`accept`] saves the text
//! the user approved as their own `about`. Once accepted or dismissed, a row
//! keeps a hash and no text.

use rusqlite::{params, Connection};
use serde::Serialize;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::visible_text::visible_text;
use super::{clean_context, non_empty, owner, require, rules_of, save_context_in, write};
use super::{ContextPatch, ProjectContext, MAX_ABOUT_CHARS};
use crate::{
    db::Database,
    error::{AppError, AppResult},
    exclusions::Exclusions,
    intelligence::memory_store::{
        agent_display_name, sanitized_entry, without_provenance_labels, AgentIdentity,
    },
    redaction::external_text,
};

/// How long an app cannot suggest again for a project after a dismissal.
const DISMISSAL_COOLDOWN_SECONDS: i64 = 30 * 86_400;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AboutSuggestion {
    pub id: String,
    pub client_name: String,
    pub text: String,
    pub created_at: i64,
}

fn flat(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn text_hash(text: &str) -> String {
    format!("{:x}", Sha256::digest(flat(text).to_lowercase()))
}

/// `text` filtered like a report entry, with its Markdown lines and
/// indentation kept. `None` when the filter would drop it, or when filtering
/// line by line would miss something that spans two lines.
fn sanitized_markdown(text: &str, rules: &Exclusions) -> Option<String> {
    let squash = |text: &str| {
        text.chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
    };
    let whole = sanitized_entry(text, usize::MAX, rules, false)?;
    let lines = text
        .trim()
        .lines()
        .map(|line| {
            let clean = without_provenance_labels(&external_text(
                &without_provenance_labels(line),
                usize::MAX,
            ));
            if squash(&clean) == squash(line) {
                return line.to_string();
            }
            let indent = &line[..line.len() - line.trim_start().len()];
            format!("{indent}{clean}")
        })
        .collect::<Vec<_>>()
        .join("\n");
    (squash(&lines) == squash(&whole)).then_some(lines)
}

/// Stores `text` as `agent`'s pending suggestion for the project that owns
/// `project_key`, replacing its earlier one. Returns whether it now waits for
/// the user; why it does not is never told to the agent.
pub(crate) fn store_in(
    conn: &Connection,
    agent: &AgentIdentity,
    project_key: &str,
    text: &str,
    rules: &Exclusions,
    now: i64,
) -> AppResult<bool> {
    let Some(project_id) = owner(conn, project_key)? else {
        return Ok(false);
    };
    // First, so nothing invisible can split a name or secret the filter looks
    // for.
    let text = &visible_text(text);
    let Some(clean) = sanitized_markdown(text, rules) else {
        return Ok(false);
    };
    let about = flat(&require(conn, &project_id)?.about);
    if about == flat(text) || about == flat(&clean) {
        return Ok(false);
    }
    let hash = text_hash(&clean);
    let dismissed: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM project_about_suggestions
         WHERE client_id=?1 AND project_id=?2 AND status='dismissed'
           AND (text_hash=?3 OR settled_at>?4))",
        params![
            agent.client_id,
            project_id,
            hash,
            now - DISMISSAL_COOLDOWN_SECONDS
        ],
        |row| row.get(0),
    )?;
    if dismissed {
        return Ok(false);
    }
    // The same text again keeps its id, so a review in progress stays valid.
    let unchanged = conn
        .prepare(
            "SELECT 1 FROM project_about_suggestions
             WHERE client_id=?1 AND project_id=?2 AND status='pending' AND text=?3",
        )?
        .exists(params![agent.client_id, project_id, clean])?;
    if unchanged {
        return Ok(true);
    }
    conn.execute(
        "DELETE FROM project_about_suggestions
         WHERE client_id=?1 AND project_id=?2 AND status='pending'",
        params![agent.client_id, project_id],
    )?;
    conn.execute(
        "INSERT INTO project_about_suggestions(id,project_id,client_id,client_name,text,
           text_hash,status,created_at)
         VALUES(?1,?2,?3,?4,?5,?6,'pending',?7)",
        params![
            format!("about-{}", Uuid::new_v4()),
            project_id,
            agent.client_id,
            agent.client_name,
            clean,
            hash,
            now
        ],
    )?;
    Ok(true)
}

/// Whether to ask `client_id` for a description: the project has none, no
/// app's suggestion waits for the user, and they turned down none of this
/// app's during the cooldown.
pub(crate) fn wanted(
    db: &Database,
    project_id: &str,
    client_id: &str,
    now: i64,
) -> AppResult<bool> {
    let conn = db.conn();
    if non_empty(&require(&conn, project_id)?.about) {
        return Ok(false);
    }
    let settled: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM project_about_suggestions
         WHERE project_id=?1 AND (status='pending'
           OR (client_id=?2 AND status='dismissed' AND settled_at>?3)))",
        params![project_id, client_id, now - DISMISSAL_COOLDOWN_SECONDS],
        |row| row.get(0),
    )?;
    Ok(!settled)
}

/// The suggestions waiting for the user, newest first, without those naming
/// an app or site excluded since and, again, without invisible characters.
pub(crate) fn list(db: &Database, project_id: &str) -> AppResult<Vec<AboutSuggestion>> {
    let conn = db.conn();
    let rules = rules_of(&conn)?;
    let project = require(&conn, project_id)?;
    let mut statement = conn.prepare(
        "SELECT id,client_name,text,created_at FROM project_about_suggestions
         WHERE project_id=?1 AND status='pending' ORDER BY created_at DESC,rowid DESC",
    )?;
    let rows = statement.query_map([&project.id], |row| {
        Ok(AboutSuggestion {
            id: row.get(0)?,
            client_name: agent_display_name(&visible_text(&row.get::<_, String>(1)?)),
            text: visible_text(&row.get::<_, String>(2)?),
            created_at: row.get(3)?,
        })
    })?;
    let mut suggestions = rows.collect::<Result<Vec<_>, _>>()?;
    suggestions.retain(|suggestion| {
        non_empty(&suggestion.text) && !rules.mentions_excluded(&flat(&suggestion.text))
    });
    for suggestion in &mut suggestions {
        if rules.mentions_excluded(&suggestion.client_name) {
            suggestion.client_name = "an AI app".into();
        }
    }
    Ok(suggestions)
}

/// Settles a pending suggestion and wipes its text. Fails when it is no
/// longer pending or a newer one replaced it.
fn settle(
    conn: &Connection,
    project_id: &str,
    suggestion_id: &str,
    status: &str,
    now: i64,
) -> AppResult<()> {
    let settled = conn.execute(
        "UPDATE project_about_suggestions SET status=?3,settled_at=?4,text=NULL
         WHERE id=?1 AND project_id=?2 AND status='pending'",
        params![suggestion_id, project_id, status, now],
    )?;
    if settled == 0 {
        return Err(AppError::InvalidInput(
            "That suggestion is no longer waiting for you. Reload the project to see the current one.".into(),
        ));
    }
    Ok(())
}

/// Saves `text`, as the user approved it, as the project's `about`. On a
/// conflict nothing changes and the suggestion stays pending.
pub(crate) fn accept(
    db: &Database,
    project_id: &str,
    suggestion_id: &str,
    text: &str,
    expected_updated_at: i64,
) -> AppResult<ProjectContext> {
    let about = clean_context(text, "About", MAX_ABOUT_CHARS)?;
    if !non_empty(&about) {
        return Err(AppError::InvalidInput(
            "Write a description, or dismiss the suggestion.".into(),
        ));
    }
    let patch = ContextPatch {
        about: Some(about),
        ..Default::default()
    };
    write(db, |conn, now| {
        let project = require(conn, project_id)?;
        settle(conn, &project.id, suggestion_id, "accepted", now)?;
        save_context_in(conn, &project.id, &patch, expected_updated_at, now)
    })
}

pub(crate) fn dismiss(db: &Database, project_id: &str, suggestion_id: &str) -> AppResult<()> {
    write(db, |conn, now| {
        let project = require(conn, project_id)?;
        settle(conn, &project.id, suggestion_id, "dismissed", now)
    })
}

/// Deletes pending suggestions naming an excluded app or site.
pub(crate) fn purge(conn: &Connection, rules: &Exclusions) -> AppResult<()> {
    let pending = {
        let mut statement =
            conn.prepare("SELECT id,text FROM project_about_suggestions WHERE status='pending'")?;
        let rows = statement.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    for (id, text) in pending {
        if rules.mentions_excluded(&flat(&text)) {
            conn.execute("DELETE FROM project_about_suggestions WHERE id=?1", [id])?;
        }
    }
    Ok(())
}

/// Retention: suggestions made before `cutoff` go, as agent reports do. A
/// dismissal stays (it holds no text), so the same text is not offered again.
pub(crate) fn expire(conn: &Connection, cutoff: i64) -> AppResult<()> {
    conn.execute(
        "DELETE FROM project_about_suggestions WHERE created_at<?1 AND status<>'dismissed'",
        [cutoff],
    )?;
    Ok(())
}

/// Moves suggestions and dismissals of a merged project to the target. What
/// the user turned down for either project holds for both: it drops the app's
/// pending suggestion with the same text, or any during the cooldown. Where
/// an app has one pending for each, the target's stays.
pub(super) fn merge_in(
    conn: &Connection,
    source_id: &str,
    target_id: &str,
    now: i64,
) -> AppResult<()> {
    conn.execute(
        "DELETE FROM project_about_suggestions AS p
         WHERE p.project_id IN (?1,?2) AND p.status='pending' AND EXISTS(
           SELECT 1 FROM project_about_suggestions d
           WHERE d.project_id IN (?1,?2) AND d.client_id=p.client_id AND d.status='dismissed'
             AND (d.text_hash=p.text_hash OR d.settled_at>?3))",
        params![source_id, target_id, now - DISMISSAL_COOLDOWN_SECONDS],
    )?;
    conn.execute(
        "DELETE FROM project_about_suggestions AS s
         WHERE s.project_id=?1 AND s.status='pending' AND EXISTS(
           SELECT 1 FROM project_about_suggestions t
           WHERE t.project_id=?2 AND t.client_id=s.client_id AND t.status='pending')",
        params![source_id, target_id],
    )?;
    conn.execute(
        "UPDATE project_about_suggestions SET project_id=?2 WHERE project_id=?1",
        params![source_id, target_id],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{create_project, delete_project, get_user_context, merge_projects};
    use super::*;
    use crate::intelligence::memory_store::{apply_agent_update, AgentReport};

    const NOW: i64 = 1_800_000_000;

    fn project(name: &str) -> (Database, String) {
        let db = Database::in_memory().unwrap();
        let id = create_project(&db, name, None).unwrap().id;
        (db, id)
    }

    fn suggest(db: &Database, client: &str, project: &str, text: &str, now: i64) -> bool {
        let agent = AgentIdentity {
            client_id: client.into(),
            client_name: client.into(),
        };
        let request = Uuid::new_v4().to_string();
        apply_agent_update(
            db,
            &agent,
            project,
            &AgentReport::default(),
            Some(text),
            &request,
            now,
        )
        .unwrap()
        .about_waiting
        .unwrap()
    }

    fn texts(db: &Database, id: &str) -> Vec<String> {
        list(db, id).unwrap().into_iter().map(|s| s.text).collect()
    }

    fn count(db: &Database, condition: &str) -> i64 {
        db.conn()
            .query_row(
                &format!("SELECT COUNT(*) FROM project_about_suggestions WHERE {condition}"),
                [],
                |row| row.get(0),
            )
            .unwrap()
    }

    fn exclude_app(db: &Database, app: &str) {
        db.update_settings(|settings| {
            settings.excluded_apps = vec![app.into()];
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn a_newer_suggestion_replaces_the_apps_earlier_one() {
        let (db, id) = project("Atlas");
        assert!(suggest(&db, "codex", "Atlas", "First", NOW));
        let first = list(&db, &id).unwrap().remove(0);
        // The same text again leaves the one under review alone.
        assert!(suggest(&db, "codex", "Atlas", "First", NOW + 1));
        assert_eq!(list(&db, &id).unwrap(), std::slice::from_ref(&first));
        assert!(suggest(&db, "codex", "Atlas", "Second", NOW + 2));
        assert!(suggest(&db, "cursor", "Atlas", "Another", NOW + 3));
        assert_eq!(texts(&db, &id), ["Another", "Second"]);
        assert_eq!(list(&db, &id).unwrap()[0].client_name, "Cursor");

        let before = get_user_context(&db, &id).unwrap();
        assert!(accept(&db, &id, &first.id, "First", before.updated_at).is_err());
        assert!(dismiss(&db, &id, &first.id).is_err());
        assert_eq!(get_user_context(&db, &id).unwrap(), before);
        assert_eq!(texts(&db, &id).len(), 2);
    }

    #[test]
    fn accepting_saves_what_the_user_approved_or_changes_nothing() {
        let (db, id) = project("Atlas");
        let other = create_project(&db, "Vega", None).unwrap().id;
        suggest(&db, "codex", "Atlas", "Maps for hikers", NOW);
        let suggestion = list(&db, &id).unwrap().remove(0);
        let at = get_user_context(&db, &id).unwrap().updated_at;
        let error = accept(&db, &id, &suggestion.id, "Mine", at - 1).unwrap_err();
        assert!(error.to_string().starts_with("conflict:"), "{error}");
        assert!(accept(&db, &id, &suggestion.id, " \n", at).is_err());
        let long = "x".repeat(MAX_ABOUT_CHARS + 1);
        assert!(accept(&db, &id, &suggestion.id, &long, at).is_err());
        assert!(accept(&db, &other, &suggestion.id, "Mine", at).is_err());
        assert_eq!(get_user_context(&db, &id).unwrap().about, "");
        assert_eq!(list(&db, &id).unwrap(), std::slice::from_ref(&suggestion));

        let edited = "Maps for hikers\n\nand runners";
        let saved = accept(&db, &id, &suggestion.id, edited, at).unwrap();
        assert_eq!(saved.about, edited);
        assert!(saved.updated_at > at);
        assert_eq!(saved, get_user_context(&db, &id).unwrap());
        assert!(list(&db, &id).unwrap().is_empty());
        assert_eq!(count(&db, "status='accepted' AND text IS NULL"), 1);
        assert!(accept(&db, &id, &suggestion.id, "Again", saved.updated_at).is_err());
        // What the project already says is not a suggestion.
        assert!(!suggest(&db, "codex", "Atlas", edited, NOW + 1));
    }

    #[test]
    fn a_dismissed_app_waits_and_never_repeats_the_same_text() {
        let (db, id) = project("Atlas");
        create_project(&db, "Vega", None).unwrap();
        suggest(&db, "codex", "Atlas", "Maps for hikers", NOW);
        dismiss(&db, &id, &list(&db, &id).unwrap()[0].id).unwrap();
        assert_eq!(count(&db, "status='dismissed' AND text IS NULL"), 1);
        let dismissed_at: i64 = db
            .conn()
            .query_row(
                "SELECT settled_at FROM project_about_suggestions",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let end = dismissed_at + DISMISSAL_COOLDOWN_SECONDS;
        assert!(!suggest(&db, "codex", "Atlas", "Something else", end - 1));
        assert!(suggest(&db, "cursor", "Atlas", "Something else", end - 1));
        assert!(suggest(&db, "codex", "Vega", "Something else", end - 1));
        assert!(!suggest(&db, "codex", "Atlas", "MAPS\n for  hikers", end));
        assert!(suggest(&db, "codex", "Atlas", "Something new", end));
    }

    #[test]
    fn suggestions_are_filtered_like_reports_and_keep_their_markdown() {
        let (db, id) = project("Atlas");
        exclude_app(&db, "Signal");
        for hidden in [
            "Notes from Signal",
            "Uses password=hunter2",
            "Authorization:\nBearer\nabc123",
            "(bearer)\nabc123",
            "[redacted]",
        ] {
            assert!(!suggest(&db, "codex", "Atlas", hidden, NOW), "{hidden}");
        }
        let text = "# Atlas\n\nMaps  for hikers.\n\n- iOS\n\t- .env files\n    code\n- Ask me@example.com (confirmed)\n- In /Users/me/atlas";
        assert!(suggest(&db, "codex", "Atlas", text, NOW));
        assert_eq!(
            texts(&db, &id),
            ["# Atlas\n\nMaps  for hikers.\n\n- iOS\n\t- .env files\n    code\n- Ask [redacted]\n- In [redacted]"]
        );
        // An exclusion added later hides it at once; a purge deletes it.
        exclude_app(&db, "hikers");
        assert!(texts(&db, &id).is_empty());
        assert_eq!(count(&db, "status='pending'"), 1);
        let rules = Exclusions::from_settings(&db.settings().unwrap());
        crate::intelligence::purge_derived(&db.conn(), &rules, &[], &[]).unwrap();
        assert_eq!(count(&db, "1"), 0);
    }

    #[test]
    fn suggestions_follow_their_project() {
        let (db, atlas) = project("Atlas");
        let vega = create_project(&db, "Vega", None).unwrap().id;
        suggest(&db, "codex", "Atlas", "From Atlas", NOW);
        suggest(&db, "codex", "Vega", "From Vega", NOW);
        suggest(&db, "cursor", "Atlas", "Old", NOW);
        let old = list(&db, &atlas)
            .unwrap()
            .into_iter()
            .find(|suggestion| suggestion.text == "Old")
            .unwrap();
        dismiss(&db, &atlas, &old.id).unwrap();
        suggest(&db, "claude", "Atlas", "Third", NOW + 1);
        merge_projects(&db, &atlas, &vega).unwrap();
        assert_eq!(texts(&db, &vega), ["Third", "From Vega"]);
        // The dismissal came along.
        assert!(!suggest(&db, "cursor", "Vega", "Old", NOW + 2));
        assert_eq!(get_user_context(&db, &vega).unwrap().about, "");

        delete_project(&db, &vega, false).unwrap();
        assert_eq!(count(&db, "1"), 0);
    }

    #[test]
    fn a_dismissal_for_the_merged_project_holds_for_the_target() {
        // (days since the dismissal, the target's pending text, what is left)
        for (days, text, left) in [
            (1, "Different", 0),
            (31, "Different", 1),
            (31, "maps  for\nHIKERS", 0),
        ] {
            let (db, atlas) = project("Atlas");
            let vega = create_project(&db, "Vega", None).unwrap().id;
            suggest(&db, "codex", "Atlas", "Maps for hikers", NOW);
            dismiss(&db, &atlas, &list(&db, &atlas).unwrap()[0].id).unwrap();
            let dismissed_at = chrono::Utc::now().timestamp() - days * 86_400;
            db.conn()
                .execute(
                    "UPDATE project_about_suggestions SET settled_at=?1",
                    [dismissed_at],
                )
                .unwrap();
            suggest(&db, "codex", "Vega", text, NOW);
            suggest(&db, "cursor", "Vega", "Maps for hikers", NOW);
            merge_projects(&db, &atlas, &vega).unwrap();
            assert_eq!(
                count(&db, "client_id='codex' AND status='pending'"),
                left,
                "{days} {text}"
            );
            // Another app's suggestion is its own.
            assert_eq!(count(&db, "client_id='cursor' AND status='pending'"), 1);
            let end = dismissed_at + DISMISSAL_COOLDOWN_SECONDS;
            assert!(!suggest(&db, "codex", "Vega", "New", end - 1));
            assert!(!suggest(&db, "codex", "Vega", "Maps for hikers", end));
            assert!(suggest(&db, "codex", "Vega", "New", end));
        }
    }

    #[test]
    fn hidden_characters_are_neither_stored_nor_shown() {
        let (db, id) = project("Atlas");
        exclude_app(&db, "Signal");
        for hidden in [
            "Notes from Sig\u{200b}nal",
            "Notes from Sig\u{e0041}nal",
            "Uses pass\u{ad}word=hunter2",
            "\u{200b}\u{e0041}\u{3164}",
        ] {
            assert!(!suggest(&db, "codex", "Atlas", hidden, NOW), "{hidden:?}");
        }
        let text =
            "# 地図\u{e0041}\u{e0042}\n\n\u{202e}登山者👩\u{200d}💻の\u{fe01}アプリ\u{2028}次";
        assert!(suggest(&db, "codex", "Atlas", text, NOW));
        let clean = "# 地図\n\n登山者👩\u{200d}💻のアプリ\n次";
        let stored: String = db
            .conn()
            .query_row("SELECT text FROM project_about_suggestions", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(stored, clean);
        // Hidden characters don't make dismissed or saved text new again.
        dismiss(&db, &id, &list(&db, &id).unwrap()[0].id).unwrap();
        let later = chrono::Utc::now().timestamp() + DISMISSAL_COOLDOWN_SECONDS + 60;
        assert!(!suggest(&db, "codex", "Atlas", text, later));
        // Listing filters once more, whatever was stored.
        assert!(suggest(&db, "cursor", "Atlas", "Maps", NOW));
        for (stored, listed) in [("Ma\u{200b}ps", vec!["Maps"]), ("Sig\u{200b}nal", vec![])] {
            db.conn()
                .execute(
                    "UPDATE project_about_suggestions SET text=?1 WHERE status='pending'",
                    [stored],
                )
                .unwrap();
            assert_eq!(texts(&db, &id), listed);
        }
    }

    #[test]
    fn retention_keeps_only_dismissals() {
        let (db, id) = project("Atlas");
        suggest(&db, "codex", "Atlas", "Dismissed", NOW);
        dismiss(&db, &id, &list(&db, &id).unwrap()[0].id).unwrap();
        suggest(&db, "cursor", "Atlas", "Waiting", NOW);
        db.purge_expired(NOW, false).unwrap();
        assert_eq!(texts(&db, &id), ["Waiting"]);
        let later = NOW + (crate::intelligence::dates::ACTIVITY_DAYS + 1) * 86_400;
        db.purge_expired(later, false).unwrap();
        assert!(texts(&db, &id).is_empty());
        assert_eq!(count(&db, "status='dismissed'"), 1);
        db.delete_all_local_data().unwrap();
        assert_eq!(count(&db, "1"), 0);
    }
}
