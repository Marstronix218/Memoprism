//! The one list of the user's projects.
//!
//! The stored project registry ([`crate::project_registry`]) is the source of
//! truth: [`resolved`] reads it. [`effective_projects`] (model-inferred names
//! combined with the user's typed corrections and notes) is only the input the
//! registry sync reads to discover and migrate names. Memory, Threads, MCP
//! `get_projects`, sessions and profile refresh all read [`resolved`].

use std::collections::{HashMap, HashSet};

use crate::{
    db::Database,
    error::AppResult,
    exclusions::Exclusions,
    models::{CorrectionKind, ProfileDocument, UserCorrection},
    work_threads::{normalized_words, project_retired_by},
};

/// Renames followed per name; a longer chain can only be a cycle.
const MAX_RENAME_STEPS: usize = 32;
/// Longest project name a correction may store.
pub const MAX_PROJECT_NAME_CHARS: usize = 120;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Project {
    /// Registry id (`prj_…`); empty for a project not read from the registry.
    pub id: String,
    /// Current name: thread ids and the Memory row use it.
    pub name: String,
    /// Earlier names (renamed or merged), matched against old activity.
    pub aliases: Vec<String>,
    /// The user-add correction behind this project, if the user added it.
    pub added_by: Option<String>,
    /// The rename correction that produced `name`, and the name it replaced.
    pub renamed: Option<(String, String)>,
    /// The model's own name for it, if the model inferred it (used to hide it).
    pub model_name: Option<String>,
    /// The user's folder, repository, domain and URL-prefix rules.
    pub associations: Vec<AssociationRule>,
}

/// A user-set association: evidence matching an `include` rule is attributed
/// to the project; evidence matching an `exclude` rule never is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssociationRule {
    /// `folder`, `repository`, `domain` or `urlPrefix`.
    pub kind: String,
    pub value: String,
    pub include: bool,
}

impl AssociationRule {
    /// The local path of a folder or repository rule (not a URL), without a
    /// trailing slash.
    fn local_path(&self) -> Option<&str> {
        (matches!(self.kind.as_str(), "folder" | "repository") && !self.value.contains("://"))
            .then(|| self.value.trim_end_matches('/'))
    }

    /// The last path component of a folder or repository rule: the
    /// workspace name editors put in their titles.
    fn base(&self) -> Option<&str> {
        let base = self
            .local_path()?
            .rsplit(['/', ':'])
            .next()
            .unwrap_or_default()
            .trim_end_matches(".git");
        (!base.is_empty()).then_some(base)
    }

    /// Whether `event` is evidence this rule names. Absolute paths are never
    /// stored for editor saves or commits (their titles read
    /// "<workspace> — …"), so a folder or repository also matches by its
    /// last path component as the workspace name, but only when the title
    /// carries no path of its own (a full path must match in full) and the
    /// name is not in `ambiguous` (see [`ambiguous_bases`]).
    pub fn matches(
        &self,
        event: &crate::models::ActivityEvent,
        ambiguous: &std::collections::HashSet<String>,
    ) -> bool {
        let url = event.url.as_deref().unwrap_or_default();
        match self.kind.as_str() {
            "domain" => url::Url::parse(url)
                .ok()
                .and_then(|parsed| parsed.host_str().map(str::to_ascii_lowercase))
                .is_some_and(|host| {
                    host == self.value || host.ends_with(&format!(".{}", self.value))
                }),
            "urlPrefix" => !url.is_empty() && url.starts_with(&self.value),
            "folder" | "repository" => {
                let Some(path) = self.local_path() else {
                    let prefix = self.value.trim_end_matches(".git");
                    return !url.is_empty() && url.starts_with(prefix);
                };
                let base = self.base().filter(|base| !ambiguous.contains(*base));
                let titles = [event.window_title.as_deref(), event.page_title.as_deref()];
                titles.into_iter().flatten().any(|title| {
                    if path.len() > 1 && contains_path(title, path) {
                        return true;
                    }
                    path_tokens(title).next().is_none()
                        && base.is_some_and(|base| title.starts_with(&format!("{base} — ")))
                })
            }
            _ => false,
        }
    }
}

/// Whether `title` contains `path` as a whole path (not a prefix of a
/// longer name: `/code/api` is not in `/code/api-v2`).
fn contains_path(title: &str, path: &str) -> bool {
    title.match_indices(path).any(|(at, _)| {
        title[at + path.len()..]
            .chars()
            .next()
            .is_none_or(|next| !(next.is_alphanumeric() || matches!(next, '-' | '_' | '.')))
    })
}

/// Absolute paths (`/…` or `~/…`) a title carries.
fn path_tokens(title: &str) -> impl Iterator<Item = &str> {
    title
        .split(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '(' | ')' | '[' | ']'))
        .map(|token| token.trim_end_matches([',', ';', ':']))
        .filter(|token| (token.starts_with('/') && token.len() > 1) || token.starts_with("~/"))
}

/// Workspace names a folder or repository rule must not match by alone:
/// two rules (of any projects) whose different paths share the last
/// component, or a rule whose last component also names a different folder
/// seen as a full path in `events`.
pub fn ambiguous_bases<'a>(
    rules: impl IntoIterator<Item = &'a AssociationRule>,
    events: &[crate::models::ActivityEvent],
) -> std::collections::HashSet<String> {
    let mut paths: std::collections::HashMap<&str, std::collections::HashSet<&str>> =
        std::collections::HashMap::new();
    for rule in rules {
        if let (Some(path), Some(base)) = (rule.local_path(), rule.base()) {
            paths.entry(base).or_default().insert(path);
        }
    }
    let seen = events
        .iter()
        .flat_map(|event| [event.window_title.as_deref(), event.page_title.as_deref()])
        .flatten()
        .flat_map(path_tokens)
        .collect::<std::collections::HashSet<_>>();
    paths
        .into_iter()
        .filter(|(base, rule_paths)| {
            rule_paths.len() > 1
                || seen.iter().any(|seen| {
                    let seen = seen.trim_end_matches('/');
                    let names_base = seen
                        .split('/')
                        .any(|part| part.trim_end_matches(".git") == *base);
                    names_base
                        && !rule_paths.iter().any(|path| {
                            seen == *path
                                || seen
                                    .strip_prefix(path)
                                    .is_some_and(|rest| rest.starts_with('/'))
                        })
                })
        })
        .map(|(base, _)| base.to_string())
        .collect()
}

/// A project the user retired; removing the correction restores it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetiredProject {
    pub correction_id: String,
    pub name: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResolvedProjects {
    /// Confirmed projects: listed, shared with agents (per allowlist).
    pub active: Vec<Project>,
    /// Retired names (archived projects), never shared or listed as current.
    pub retired: Vec<RetiredProject>,
    /// Suggested projects: used for session attribution only, so their
    /// evidence accumulates; never listed to agents or as confirmed.
    pub suggested: Vec<Project>,
    /// Archived projects: readable in the app, not served to agents, no new
    /// session attribution.
    pub archived: Vec<Project>,
}

impl ResolvedProjects {
    pub fn names(&self) -> Vec<String> {
        self.active
            .iter()
            .map(|project| project.name.clone())
            .collect()
    }
}

/// The normalized key two project names compare by (case and punctuation ignored).
pub(crate) fn project_key(name: &str) -> String {
    normalized_words(name)
}

/// Whether an agent's project allowlist (registry project ids; `None` =
/// every project) covers `project`. Ids survive renames, so a rename keeps
/// access; a recreated project has a new id, so it does not regain access.
pub(crate) fn allowlist_covers(allowlist: Option<&[String]>, project: &Project) -> bool {
    allowlist.is_none_or(|ids| !project.id.is_empty() && ids.contains(&project.id))
}

struct Rename<'a> {
    to: &'a str,
    id: &'a str,
}

/// Follows renames from `name`. Returns the final name, the names passed through
/// (aliases), and the last rename applied. In a cycle every member resolves to
/// the same one (the smallest name), so the cycle's projects merge instead of
/// swapping names; no rename is reported then because none is the final one.
fn follow<'a>(
    name: &'a str,
    renames: &'a HashMap<String, Rename<'a>>,
) -> (&'a str, Vec<&'a str>, Option<&'a Rename<'a>>) {
    let mut path = vec![name];
    let mut last = None;
    for _ in 0..MAX_RENAME_STEPS {
        let current = path[path.len() - 1];
        let Some(rename) = renames.get(&project_key(current)) else {
            break;
        };
        if let Some(start) = path
            .iter()
            .position(|seen| project_key(seen) == project_key(rename.to))
        {
            let canonical = *path[start..]
                .iter()
                .min_by_key(|value| project_key(value))
                .expect("a cycle has members");
            let passed = path
                .into_iter()
                .filter(|value| project_key(value) != project_key(canonical))
                .collect();
            return (canonical, passed, None);
        }
        path.push(rename.to);
        last = Some(rename);
    }
    let current = path.pop().expect("the path starts with the name");
    (current, path, last)
}

/// The user's effective projects.
///
/// - Model projects in model order, without hidden ones (`suppressed` profile ids)
///   or ones a note retires in words; user-added projects follow in the order added.
/// - Renames map a project (by original name, case-insensitively) to its new name,
///   keeping the old one as an alias; chains resolve transitively; cycles stop.
/// - Two projects that end up with one name merge (aliases are combined).
/// - A typed retirement of any name in the chain beats an add or rename.
/// - Names mentioning an excluded app or site are left out.
/// - Model output never removes a user-added project.
pub fn effective_projects(
    model_projects: &[String],
    corrections: &[UserCorrection],
    suppressed: &[String],
    rules: &Exclusions,
) -> ResolvedProjects {
    let typed = |kind: CorrectionKind| {
        corrections
            .iter()
            .filter(move |correction| correction.kind == kind)
            .filter(|correction| !correction.subject.trim().is_empty())
    };
    let notes = corrections
        .iter()
        .filter(|correction| correction.kind == CorrectionKind::Note)
        .cloned()
        .collect::<Vec<_>>();
    let retired_keys = typed(CorrectionKind::ProjectRetire)
        .map(|correction| project_key(&correction.subject))
        .collect::<HashSet<_>>();
    let renames = typed(CorrectionKind::ProjectRename)
        .filter_map(|correction| {
            let from = correction.target.as_deref()?.trim();
            (!from.is_empty() && project_key(from) != project_key(&correction.subject)).then(|| {
                (
                    project_key(from),
                    Rename {
                        to: correction.subject.trim(),
                        id: &correction.id,
                    },
                )
            })
        })
        .collect::<HashMap<_, _>>();

    let model = model_projects
        .iter()
        .filter(|value| {
            !suppressed.contains(&crate::commands::stable_profile_id("projects", value))
        })
        .map(|value| (value.trim(), None));
    let added = typed(CorrectionKind::ProjectAdd)
        .map(|correction| (correction.subject.trim(), Some(correction.id.as_str())));

    let mut active: Vec<Project> = Vec::new();
    for (candidate, added_by) in model.chain(added) {
        if candidate.is_empty() {
            continue;
        }
        let (name, passed, rename) = follow(candidate, &renames);
        let chain = passed.iter().copied().chain([name]).collect::<Vec<_>>();
        if chain
            .iter()
            .any(|value| retired_keys.contains(&project_key(value)))
            || chain.iter().any(|value| rules.mentions_excluded(value))
            || (added_by.is_none() && chain.iter().any(|value| project_retired_by(value, &notes)))
        {
            continue;
        }
        let aliases = passed.iter().map(|value| value.to_string());
        match active
            .iter_mut()
            .find(|project| project_key(&project.name) == project_key(name))
        {
            Some(existing) => {
                for alias in aliases {
                    if project_key(&alias) != project_key(&existing.name)
                        && !existing
                            .aliases
                            .iter()
                            .any(|known| project_key(known) == project_key(&alias))
                    {
                        existing.aliases.push(alias);
                    }
                }
                if existing.added_by.is_none() {
                    existing.added_by = added_by.map(str::to_string);
                }
                if existing.renamed.is_none() {
                    existing.renamed = rename.map(|r| (r.id.to_string(), passed_last(&passed)));
                }
                if existing.model_name.is_none() && added_by.is_none() {
                    existing.model_name = Some(candidate.to_string());
                }
            }
            None => {
                let mut unique = Vec::<String>::new();
                for alias in aliases {
                    if !unique
                        .iter()
                        .any(|known| project_key(known) == project_key(&alias))
                    {
                        unique.push(alias);
                    }
                }
                active.push(Project {
                    name: name.to_string(),
                    aliases: unique,
                    added_by: added_by.map(str::to_string),
                    renamed: rename.map(|r| (r.id.to_string(), passed_last(&passed))),
                    model_name: added_by.is_none().then(|| candidate.to_string()),
                    ..Default::default()
                });
            }
        }
    }

    let retired = typed(CorrectionKind::ProjectRetire)
        .map(|correction| RetiredProject {
            correction_id: correction.id.clone(),
            name: correction.subject.trim().to_string(),
        })
        .collect();
    ResolvedProjects {
        active,
        retired,
        ..Default::default()
    }
}

/// The name a rename replaced: the last name before the final one.
fn passed_last(passed: &[&str]) -> String {
    passed
        .last()
        .map(|value| value.to_string())
        .unwrap_or_default()
}

/// The profile and corrections Ask reads (memory retrieval and the chat context):
/// projects are the effective list, and typed project corrections are already
/// applied to it, so only notes are passed on. A retired project's name is not
/// repeated to the model.
pub fn ask_profile(db: &Database) -> AppResult<(ProfileDocument, Vec<UserCorrection>)> {
    let mut profile = db.profile()?;
    profile.active_projects = resolved(db)?.names();
    Ok((profile, notes(db.corrections()?)))
}

/// The user's projects from the registry, under the current exclusions.
pub fn resolved(db: &Database) -> AppResult<ResolvedProjects> {
    resolved_in(&db.conn())
}

/// [`resolved`] read on `conn`, e.g. inside a write transaction. Registry
/// projects in registry order (pinned first, then oldest first); a project
/// whose name names an excluded app or site is left out, and so are such
/// aliases. The legacy fields (`added_by`, `renamed`, `model_name`) are
/// filled from the matching [`effective_projects`] entry, for the Memory
/// page's correction controls.
pub(crate) fn resolved_in(conn: &rusqlite::Connection) -> AppResult<ResolvedProjects> {
    let settings = crate::db::read_settings(conn)?;
    let rules = Exclusions::from_settings(&settings);
    let corrections = crate::db::read_corrections(conn)?;
    let legacy = effective_projects(
        &crate::db::read_profile(conn)?.active_projects,
        &corrections,
        &settings.suppressed_profile_items,
        &rules,
    );
    let mut resolved = ResolvedProjects::default();
    for entry in crate::project_registry::entries_in(conn)? {
        if rules.mentions_excluded(&entry.name) {
            continue;
        }
        let keys = std::iter::once(&entry.name)
            .chain(&entry.aliases)
            .map(|name| project_key(name))
            .collect::<HashSet<_>>();
        let matching = legacy.active.iter().find(|project| {
            std::iter::once(&project.name)
                .chain(&project.aliases)
                .any(|name| keys.contains(&project_key(name)))
        });
        let project = Project {
            id: entry.id.clone(),
            name: entry.name.clone(),
            aliases: entry
                .aliases
                .iter()
                .filter(|alias| !rules.mentions_excluded(alias))
                .cloned()
                .collect(),
            added_by: matching.and_then(|project| project.added_by.clone()),
            renamed: matching.and_then(|project| project.renamed.clone()),
            model_name: matching.and_then(|project| project.model_name.clone()),
            associations: entry.associations.clone(),
        };
        match entry.status.as_str() {
            "active" => resolved.active.push(project),
            "suggested" => resolved.suggested.push(project),
            "archived" => {
                let correction_id = corrections
                    .iter()
                    .find(|correction| {
                        correction.kind == CorrectionKind::ProjectRetire
                            && keys.contains(&project_key(&correction.subject))
                    })
                    .map(|correction| correction.id.clone())
                    .unwrap_or_else(|| entry.id.clone());
                resolved.retired.push(RetiredProject {
                    correction_id,
                    name: entry.name.clone(),
                });
                resolved.archived.push(project);
            }
            _ => {}
        }
    }
    Ok(resolved)
}

/// The projects session reconstruction attributes evidence to: confirmed
/// projects first (they win ties), then suggested ones so their evidence
/// accumulates. Archived projects get no new attribution.
pub(crate) fn attribution_projects(db: &Database) -> AppResult<Vec<Project>> {
    let resolved = resolved(db)?;
    Ok(resolved
        .active
        .into_iter()
        .chain(resolved.suggested)
        .collect())
}

/// Free-text notes only. Memory, prompts and agents read projects from the
/// resolver; passing typed corrections on would present a retired project's
/// name, or a project name as a substring, as an authoritative preference.
pub fn notes(corrections: Vec<UserCorrection>) -> Vec<UserCorrection> {
    corrections
        .into_iter()
        .filter(|correction| correction.kind == CorrectionKind::Note)
        .collect()
}

/// Profile refresh keeps model projects the resolver would not drop as retired
/// or hidden. Renames and additions stay corrections, so regenerating the
/// profile cannot overwrite them.
pub fn keep_model_project(
    name: &str,
    corrections: &[UserCorrection],
    suppressed: &[String],
) -> bool {
    !effective_projects(
        &[name.to_string()],
        &corrections
            .iter()
            .filter(|correction| correction.kind != CorrectionKind::ProjectAdd)
            .cloned()
            .collect::<Vec<_>>(),
        suppressed,
        &Exclusions::default(),
    )
    .active
    .is_empty()
}

/// Typed project corrections as compact authoritative lines for the model.
pub fn project_truth(corrections: &[UserCorrection]) -> String {
    let list = |kind: CorrectionKind| {
        corrections
            .iter()
            .filter(|correction| correction.kind == kind)
            .map(|correction| match (&correction.target, kind) {
                (Some(from), CorrectionKind::ProjectRename) => {
                    format!("{from} → {}", correction.subject)
                }
                _ => correction.subject.clone(),
            })
            .collect::<Vec<_>>()
    };
    let line = |label: &str, values: Vec<String>| {
        format!(
            "{label}: {}",
            if values.is_empty() {
                "none".into()
            } else {
                values.join("; ")
            }
        )
    };
    [
        line("user-added projects", list(CorrectionKind::ProjectAdd)),
        line(
            "renamed projects (old → new; use the new name)",
            list(CorrectionKind::ProjectRename),
        ),
        line(
            "retired projects (never list these)",
            list(CorrectionKind::ProjectRetire),
        ),
    ]
    .join("\n")
}

/// Validates a typed project correction's name and target.
pub fn validate_project_correction(
    kind: CorrectionKind,
    name: &str,
    target: Option<&str>,
) -> Result<(String, Option<String>), String> {
    let clean = |value: &str, label: &str| {
        let value = value.trim();
        if value.is_empty() {
            Err(format!("{label} is required."))
        } else if value.chars().count() > MAX_PROJECT_NAME_CHARS {
            Err(format!(
                "{label} must be {MAX_PROJECT_NAME_CHARS} characters or fewer."
            ))
        } else if value.chars().any(char::is_control) {
            Err(format!("{label} cannot contain control characters."))
        } else {
            Ok(value.to_string())
        }
    };
    let name = clean(name, "Project name")?;
    match kind {
        CorrectionKind::Note => Err("Use a note correction for free text.".into()),
        CorrectionKind::ProjectRename => {
            let target = clean(
                target.ok_or("The project being renamed is required.")?,
                "The project being renamed",
            )?;
            if project_key(&target) == project_key(&name) {
                return Err("Choose a different name to rename the project.".into());
            }
            Ok((name, Some(target)))
        }
        CorrectionKind::ProjectAdd | CorrectionKind::ProjectRetire => {
            if target.is_some_and(|value| !value.trim().is_empty()) {
                return Err("Only a rename has an original project name.".into());
            }
            Ok((name, None))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn correction(
        id: &str,
        kind: CorrectionKind,
        subject: &str,
        target: Option<&str>,
    ) -> UserCorrection {
        UserCorrection {
            id: id.into(),
            kind,
            subject: subject.into(),
            target: target.map(Into::into),
            ..Default::default()
        }
    }

    fn add(id: &str, name: &str) -> UserCorrection {
        correction(id, CorrectionKind::ProjectAdd, name, None)
    }

    fn rename(id: &str, from: &str, to: &str) -> UserCorrection {
        correction(id, CorrectionKind::ProjectRename, to, Some(from))
    }

    fn retire(id: &str, name: &str) -> UserCorrection {
        correction(id, CorrectionKind::ProjectRetire, name, None)
    }

    fn model(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    fn resolve(projects: &[&str], corrections: &[UserCorrection]) -> ResolvedProjects {
        effective_projects(&model(projects), corrections, &[], &Exclusions::default())
    }

    fn summary(resolved: &ResolvedProjects) -> Vec<(String, Vec<String>)> {
        resolved
            .active
            .iter()
            .map(|project| (project.name.clone(), project.aliases.clone()))
            .collect()
    }

    fn owned(rows: &[(&str, &[&str])]) -> Vec<(String, Vec<String>)> {
        rows.iter()
            .map(|(name, aliases)| {
                (
                    name.to_string(),
                    aliases.iter().map(|alias| alias.to_string()).collect(),
                )
            })
            .collect()
    }

    #[test]
    fn model_order_then_user_additions_without_duplicates() {
        let resolved = resolve(
            &["Memoprism", "Atlas"],
            &[add("a1", "Orion"), add("a2", "memoprism")],
        );
        assert_eq!(resolved.names(), ["Memoprism", "Atlas", "Orion"]);
        assert_eq!(resolved.active[2].added_by.as_deref(), Some("a1"));
        // A user-added project the model also lists is marked as the user's.
        assert_eq!(resolved.active[0].added_by.as_deref(), Some("a2"));
    }

    #[test]
    fn hidden_retired_and_excluded_projects_are_dropped() {
        let suppressed = vec![crate::commands::stable_profile_id("projects", "Atlas")];
        let notes = vec![UserCorrection {
            id: "n".into(),
            subject: "I stopped working on Payroll".into(),
            ..Default::default()
        }];
        let corrections = [notes, vec![retire("r", "Orion")]].concat();
        let resolved = effective_projects(
            &model(&["Memoprism", "Atlas", "Payroll", "Orion", "Slack bot"]),
            &corrections,
            &suppressed,
            &Exclusions::new(&["Slack".into()], &[], &[]),
        );
        assert_eq!(resolved.names(), ["Memoprism"]);
        assert_eq!(
            resolved.retired,
            [RetiredProject {
                correction_id: "r".into(),
                name: "Orion".into()
            }]
        );
    }

    #[test]
    fn renames_keep_the_old_name_as_an_alias() {
        let resolved = resolve(
            &["Memoprism alpha"],
            &[rename("n1", "memoprism ALPHA", "Memoprism")],
        );
        assert_eq!(
            summary(&resolved),
            owned(&[("Memoprism", &["Memoprism alpha"])])
        );
        assert_eq!(
            resolved.active[0].renamed,
            Some(("n1".into(), "Memoprism alpha".into()))
        );
    }

    #[test]
    fn rename_chains_resolve_and_cycles_stop() {
        let chain = resolve(&["A"], &[rename("1", "A", "B"), rename("2", "B", "C")]);
        assert_eq!(summary(&chain), owned(&[("C", &["A", "B"])]));

        let cycle = resolve(&["A"], &[rename("1", "A", "B"), rename("2", "B", "A")]);
        assert_eq!(summary(&cycle), owned(&[("A", &["B"])]));
    }

    #[test]
    fn a_cycle_over_two_model_projects_merges_them_instead_of_swapping() {
        let cycle = [rename("1", "Atlas", "Orion"), rename("2", "Orion", "Atlas")];
        let resolved = resolve(&["Atlas", "Orion"], &cycle);
        assert_eq!(summary(&resolved), owned(&[("Atlas", &["Orion"])]));
        assert_eq!(resolved.active[0].renamed, None);
    }

    #[test]
    fn deleting_the_middle_link_of_a_chain_keeps_both_ends() {
        let chain = [
            rename("1", "A", "B"),
            rename("2", "B", "C"),
            rename("3", "C", "D"),
        ];
        assert_eq!(
            summary(&resolve(&["A"], &chain)),
            owned(&[("D", &["A", "B", "C"])])
        );
        let without_middle = [chain[0].clone(), chain[2].clone()];
        assert_eq!(
            summary(&resolve(&["A"], &without_middle)),
            owned(&[("B", &["A"])])
        );
        // A project already named C still follows the remaining link.
        assert_eq!(
            summary(&resolve(&["C"], &without_middle)),
            owned(&[("D", &["C"])])
        );
    }

    #[test]
    fn renaming_onto_an_existing_project_merges_them() {
        let resolved = resolve(
            &["Memoprism app", "Memoprism", "Memoprism site"],
            &[
                rename("1", "Memoprism app", "Memoprism"),
                rename("2", "Memoprism site", "Memoprism"),
            ],
        );
        assert_eq!(
            summary(&resolved),
            owned(&[("Memoprism", &["Memoprism app", "Memoprism site"])])
        );
    }

    #[test]
    fn retirement_beats_additions_and_renames_and_is_reversible() {
        let corrections = vec![
            add("a", "Orion"),
            retire("r1", "Orion"),
            rename("n", "Atlas", "Atlas 2"),
            retire("r2", "Atlas 2"),
        ];
        let resolved = resolve(&["Atlas", "Memoprism"], &corrections);
        assert_eq!(resolved.names(), ["Memoprism"]);

        // Removing the retirements restores both.
        let without_retirements = corrections
            .iter()
            .filter(|correction| correction.kind != CorrectionKind::ProjectRetire)
            .cloned()
            .collect::<Vec<_>>();
        let restored = resolve(&["Atlas", "Memoprism"], &without_retirements);
        assert_eq!(restored.names(), ["Atlas 2", "Memoprism", "Orion"]);
    }

    #[test]
    fn notes_never_drop_user_added_projects() {
        let corrections = vec![
            add("a", "Payroll"),
            UserCorrection {
                id: "n".into(),
                subject: "I stopped working on Payroll".into(),
                ..Default::default()
            },
        ];
        assert_eq!(resolve(&[], &corrections).names(), ["Payroll"]);
    }

    #[test]
    fn ask_sees_renamed_and_added_projects_but_not_retired_ones() {
        let db = Database::in_memory().unwrap();
        let profile = ProfileDocument {
            summary: "Builder".into(),
            active_projects: model(&["Atlas", "Payroll"]),
            ..Default::default()
        };
        db.commit_profile_refresh(&profile, &[], "2026-12-20", "manual", None)
            .unwrap();
        for correction in [
            rename("n", "Atlas", "Orion"),
            retire("r", "Payroll"),
            add("a", "Beacon"),
        ] {
            db.upsert_project_correction(&correction).unwrap();
        }
        db.upsert_correction(&UserCorrection {
            id: "note".into(),
            subject: "Prefers short answers".into(),
            ..Default::default()
        })
        .unwrap();

        let (profile, corrections) = ask_profile(&db).unwrap();
        assert_eq!(profile.active_projects, ["Orion", "Beacon"]);
        let context = crate::context::build_baseline_context(
            &profile,
            &corrections,
            &serde_json::json!({}),
            &[],
            &[],
            None,
        );
        assert!(context.contains("Orion") && context.contains("Beacon"));
        assert!(context.contains("Prefers short answers"));
        assert!(!context.contains("Atlas"), "{context}");
        assert!(!context.contains("Payroll"), "{context}");

        let memories = crate::memory::safe_local_search(&profile, &corrections, "Orion Payroll", 8);
        let texts = memories
            .iter()
            .map(|memory| memory.text.as_str())
            .collect::<Vec<_>>();
        assert!(texts.contains(&"Orion"), "{texts:?}");
        assert!(texts
            .iter()
            .all(|text| !text.contains("Payroll") && !text.contains("Atlas")));
    }

    #[test]
    fn refresh_keeps_only_model_projects_the_resolver_keeps() {
        let corrections = vec![retire("r", "Orion"), rename("n", "Atlas", "Atlas 2")];
        assert!(!keep_model_project("Orion", &corrections, &[]));
        assert!(keep_model_project("Atlas", &corrections, &[]));
        assert!(keep_model_project("Memoprism", &corrections, &[]));
    }

    #[test]
    fn project_truth_lists_typed_corrections_compactly() {
        let truth = project_truth(&[
            add("a", "Orion"),
            rename("n", "Atlas", "Atlas 2"),
            retire("r", "Payroll"),
        ]);
        assert_eq!(
            truth,
            "user-added projects: Orion\n\
             renamed projects (old → new; use the new name): Atlas → Atlas 2\n\
             retired projects (never list these): Payroll"
        );
    }

    #[test]
    fn validation_trims_caps_and_requires_a_different_rename_target() {
        assert_eq!(
            validate_project_correction(CorrectionKind::ProjectAdd, "  Orion ", None),
            Ok(("Orion".into(), None))
        );
        assert!(validate_project_correction(CorrectionKind::ProjectAdd, "  ", None).is_err());
        assert!(validate_project_correction(
            CorrectionKind::ProjectAdd,
            &"x".repeat(MAX_PROJECT_NAME_CHARS + 1),
            None
        )
        .is_err());
        assert!(validate_project_correction(CorrectionKind::ProjectRename, "B", None).is_err());
        assert!(validate_project_correction(
            CorrectionKind::ProjectRename,
            "Memoprism",
            Some(" memoprism ")
        )
        .is_err());
        assert_eq!(
            validate_project_correction(CorrectionKind::ProjectRename, "B", Some("A")),
            Ok(("B".into(), Some("A".into())))
        );
        assert!(
            validate_project_correction(CorrectionKind::ProjectRetire, "A", Some("B")).is_err()
        );
        assert!(validate_project_correction(CorrectionKind::Note, "A", None).is_err());
    }
}
