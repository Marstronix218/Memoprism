use super::{
    goals::GoalReview,
    models::{WorkflowOccurrence, WorkflowStats, WorkflowStep},
    workflows::MinedWorkflow,
};
use crate::{
    db::{map_activity, Database},
    error::{AppError, AppResult},
    models::ActivityEvent,
};
use rusqlite::{params, Row};
use std::collections::{HashMap, HashSet};
const AGENT_EVENT_LIMIT: i64 = 80_000;
#[derive(Debug, Clone)]
pub(crate) struct StoredWorkflow {
    pub id: String,
    pub generated_title: String,
    pub user_title: Option<String>,
    pub model_title: Option<String>,
    pub model_summary: Option<String>,
    pub model_input: Option<String>,
    pub status: String,
    pub active: bool,
    pub steps: Vec<WorkflowStep>,
    pub stats: WorkflowStats,
    pub evidence: Vec<WorkflowOccurrence>,
    pub first_seen_at: i64,
    pub last_seen_at: i64,
    pub updated_at: i64,
}

impl Database {
    pub(crate) fn agent_events(&self, start_at: i64, end_at: i64) -> AppResult<Vec<ActivityEvent>> {
        let conn = self.conn();
        let mut statement = conn.prepare(
            "SELECT id,occurred_at,ended_at,duration_seconds,app_name,window_title,url,page_title,
                    search_query,browser_profile_id,source,is_bootstrap
             FROM activity_events WHERE occurred_at BETWEEN ?1 AND ?2
             ORDER BY occurred_at ASC LIMIT ?3",
        )?;
        let rows =
            statement.query_map(params![start_at, end_at, AGENT_EVENT_LIMIT], map_activity)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(AppError::from)
    }

    pub(crate) fn store_mined_workflows(&self, mined: &[MinedWorkflow], now: i64) -> AppResult<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        for workflow in mined {
            tx.execute(
                "INSERT INTO workflows (id,generated_title,status,active,steps_json,stats_json,evidence_json,
                   first_seen_at,last_seen_at,updated_at)
                 VALUES (?1,?2,'discovered',1,?3,?4,?5,?6,?7,?8)
                 ON CONFLICT(id) DO UPDATE SET generated_title=excluded.generated_title,active=1,
                   steps_json=excluded.steps_json,stats_json=excluded.stats_json,
                   evidence_json=excluded.evidence_json,
                   first_seen_at=MIN(workflows.first_seen_at,excluded.first_seen_at),
                   last_seen_at=MAX(workflows.last_seen_at,excluded.last_seen_at),
                   updated_at=excluded.updated_at",
                params![
                    workflow.id,
                    workflow.generated_title,
                    serde_json::to_string(&workflow.steps)?,
                    serde_json::to_string(&workflow.stats)?,
                    serde_json::to_string(&workflow.evidence)?,
                    workflow.first_seen_at,
                    workflow.last_seen_at,
                    now
                ],
            )?;
        }
        let current = mined
            .iter()
            .map(|workflow| workflow.id.as_str())
            .collect::<HashSet<_>>();
        let existing = {
            let mut statement = tx.prepare("SELECT id,status FROM workflows")?;
            let rows = statement.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        for (id, status) in existing {
            if current.contains(id.as_str()) {
                continue;
            }
            // Unreviewed patterns that no longer recur disappear; reviewed ones
            // keep the user's decision but drop expired evidence.
            if status == "discovered" {
                tx.execute("DELETE FROM workflows WHERE id=?1", [&id])?;
            } else {
                tx.execute(
                    "UPDATE workflows SET active=0,evidence_json='[]',updated_at=?2 WHERE id=?1",
                    params![id, now],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn stored_workflows(&self) -> AppResult<Vec<StoredWorkflow>> {
        let conn = self.conn();
        let mut statement = conn.prepare(
            "SELECT id,generated_title,user_title,status,active,steps_json,stats_json,evidence_json,
                    first_seen_at,last_seen_at,updated_at,model_title,model_summary,model_input
             FROM workflows",
        )?;
        let read = |row: &Row<'_>| -> rusqlite::Result<StoredWorkflow> {
            Ok(StoredWorkflow {
                id: row.get(0)?,
                generated_title: row.get(1)?,
                user_title: row.get(2)?,
                status: row.get(3)?,
                active: row.get(4)?,
                steps: json_column(row, 5)?,
                stats: json_column(row, 6)?,
                evidence: json_column(row, 7)?,
                first_seen_at: row.get(8)?,
                last_seen_at: row.get(9)?,
                updated_at: row.get(10)?,
                model_title: row.get(11)?,
                model_summary: row.get(12)?,
                model_input: row.get(13)?,
            })
        };
        // An unreadable row is logged and skipped, so it cannot hide the others.
        let rows = statement.query_map([], |row| Ok((row.get::<_, String>(0)?, read(row))))?;
        let mut workflows = Vec::new();
        for row in rows {
            let (id, workflow) = row?;
            match workflow {
                Ok(workflow) => workflows.push(workflow),
                Err(error) => eprintln!("workflow {id} could not be read: {error}"),
            }
        }
        Ok(workflows)
    }

    /// Records the local model's name for a workflow. When the model's output
    /// was rejected, any earlier name (made from a different payload) is
    /// cleared so the rule-based title shows, and the hash is still stored so
    /// the same payload is not sent again. A user-named workflow is left alone.
    pub(crate) fn set_workflow_model_name(
        &self,
        id: &str,
        name: Option<(&str, Option<&str>)>,
        input: &str,
    ) -> AppResult<bool> {
        let (title, summary) = match name {
            Some((title, summary)) => (Some(title), summary),
            None => (None, None),
        };
        let changed = self.conn().execute(
            "UPDATE workflows SET model_title=?2,model_summary=?3,model_input=?4
             WHERE id=?1 AND user_title IS NULL",
            params![id, title, summary, input],
        )?;
        Ok(changed == 1)
    }

    pub(crate) fn set_workflow_review(
        &self,
        id: &str,
        status: &str,
        user_title: Option<&str>,
        now: i64,
    ) -> AppResult<bool> {
        let changed = self.conn().execute(
            "UPDATE workflows SET status=?2,
               user_title=CASE WHEN ?3 IS NULL THEN user_title ELSE NULLIF(TRIM(?3),'') END,
               updated_at=?4 WHERE id=?1",
            params![id, status, user_title, now],
        )?;
        Ok(changed == 1)
    }

    pub(crate) fn goal_reviews(&self) -> AppResult<HashMap<String, GoalReview>> {
        let conn = self.conn();
        let mut statement = conn.prepare("SELECT id,status,user_title FROM goal_reviews")?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                GoalReview {
                    status: row.get(1)?,
                    user_title: row.get(2)?,
                },
            ))
        })?;
        rows.collect::<Result<HashMap<_, _>, _>>()
            .map_err(AppError::from)
    }

    pub(crate) fn set_goal_review(
        &self,
        id: &str,
        status: &str,
        user_title: Option<&str>,
        now: i64,
    ) -> AppResult<()> {
        if status == "inferred" {
            self.conn()
                .execute("DELETE FROM goal_reviews WHERE id=?1", [id])?;
            return Ok(());
        }
        self.conn().execute(
            "INSERT INTO goal_reviews (id,status,user_title,updated_at) VALUES (?1,?2,NULLIF(TRIM(?3),''),?4)
             ON CONFLICT(id) DO UPDATE SET status=excluded.status,
               user_title=COALESCE(excluded.user_title,goal_reviews.user_title),updated_at=excluded.updated_at",
            params![id, status, user_title, now],
        )?;
        Ok(())
    }
}

fn json_column<T: serde::de::DeserializeOwned>(row: &Row<'_>, index: usize) -> rusqlite::Result<T> {
    let raw: String = row.get(index)?;
    serde_json::from_str(&raw).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            index,
            rusqlite::types::Type::Text,
            Box::new(error),
        )
    })
}
