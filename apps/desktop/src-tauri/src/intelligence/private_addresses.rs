//! Email addresses the user typed into their own decisions.
//!
//! A decision's text is stored with addresses redacted, and that text is what
//! agents, briefs, prompts and drafts read. The addresses are kept apart, in
//! `private_addresses`, for the app's own screens only. The on-device model
//! gets a stand-in ("email-address-3") that the app swaps when it shows the
//! answer. Passwords, tokens and paths are never kept.
//!
//! Nothing that serves agents may read this module.

use std::collections::{BTreeMap, HashMap};

use rusqlite::{params, Connection};

use crate::{db::Database, error::AppResult, exclusions::Exclusions, redaction::external_text};

use super::{
    memory_store::MemoryItem,
    personal_facts::{Fact, SharedFact},
    understanding::UnderstandingItem,
};

const REDACTED: &str = "[redacted]";
const STAND_IN: &str = "email-address-";
/// Holds an address's place while the rest is redacted; no typed text has it.
const MARK: char = '\u{E000}';
const MAX_CHARS: usize = 10_000;

/// Whose words these are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Owner {
    /// A project decision.
    Item,
    /// A personal decision.
    Fact,
}

impl Owner {
    fn column(self) -> &'static str {
        match self {
            Self::Item => "item_id",
            Self::Fact => "fact_id",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum As {
    /// What the user typed, for the app's own screens.
    Typed,
    /// What the on-device model may see.
    StandIn,
}

/// The address in `word`, without the punctuation around it. Anything else
/// with an @ (a login in a URL, a handle) is not one.
fn address(word: &str) -> Option<&str> {
    let bare = word.trim_matches(|c: char| !c.is_alphanumeric() && !matches!(c, '_' | '+' | '-'));
    let (local, domain) = bare.split_once('@')?;
    let plain = |text: &str, also: &str| {
        !text.is_empty()
            && text
                .chars()
                .all(|c| c.is_alphanumeric() || also.contains(c))
    };
    (plain(local, "._%+-") && plain(domain, ".-") && domain.contains('.')).then_some(bare)
}

/// The words of `typed` with an address, each with which "[redacted]" of
/// `clean` it became. None when that can't be told for certain.
fn hidden(typed: &str, clean: &str) -> Vec<(i64, String)> {
    if typed.contains(MARK) {
        return Vec::new();
    }
    let mut words = Vec::new();
    let marked = typed
        .split_whitespace()
        .map(|word| {
            if address(word).is_some() {
                words.push(word.to_string());
                MARK.to_string()
            } else {
                word.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    let rendered = external_text(&marked, MAX_CHARS);
    if rendered.matches(MARK).count() != words.len() || rendered.replace(MARK, REDACTED) != clean {
        return Vec::new();
    }
    let mut words = words.into_iter();
    let mut place = 0;
    let mut found = Vec::new();
    let mut rest = rendered.as_str();
    while let Some(at) = rest.find([MARK, '[']) {
        let here = &rest[at..];
        if here.starts_with(MARK) {
            found.extend(words.next().map(|word| (place, word)));
            place += 1;
            rest = &here[MARK.len_utf8()..];
        } else if let Some(after) = here.strip_prefix(REDACTED) {
            place += 1;
            rest = after;
        } else {
            rest = &here[1..];
        }
    }
    found
}

/// Keeps the addresses of one field (`text`, `reason` or `ruled_out`) the user
/// just typed, in place of what it held. `clean` is the text stored for it.
pub(crate) fn keep(
    conn: &Connection,
    owner: Owner,
    id: &str,
    field: &str,
    typed: &str,
    clean: &str,
) -> AppResult<()> {
    let column = owner.column();
    conn.execute(
        &format!("DELETE FROM private_addresses WHERE {column}=?1 AND field=?2"),
        [id, field],
    )?;
    for (place, word) in hidden(typed, clean) {
        conn.execute(
            &format!(
                "INSERT INTO private_addresses({column},field,place,word) VALUES(?1,?2,?3,?4)"
            ),
            params![id, field, place, word],
        )?;
    }
    Ok(())
}

/// Forgets every address of a decision that starts over in new words.
pub(crate) fn forget(conn: &Connection, owner: Owner, id: &str) -> AppResult<()> {
    conn.execute(
        &format!("DELETE FROM private_addresses WHERE {}=?1", owner.column()),
        [id],
    )?;
    Ok(())
}

struct Entry {
    id: i64,
    place: usize,
    word: String,
}

/// The kept addresses, without those on a site the user excluded since.
#[derive(Default)]
pub(crate) struct Addresses {
    fields: HashMap<(String, String), Vec<Entry>>,
}

impl Addresses {
    pub(crate) fn load(db: &Database, owner: Owner) -> AppResult<Self> {
        let rules = Exclusions::from_settings(&db.settings()?);
        let conn = db.conn();
        let column = owner.column();
        let mut statement = conn.prepare(&format!(
            "SELECT {column},field,id,place,word FROM private_addresses WHERE {column} IS NOT NULL"
        ))?;
        let rows = statement.query_map([], |row| {
            Ok((
                (row.get(0)?, row.get(1)?),
                Entry {
                    id: row.get(2)?,
                    place: row.get::<_, i64>(3)? as usize,
                    word: row.get(4)?,
                },
            ))
        })?;
        let mut fields: HashMap<_, Vec<_>> = HashMap::new();
        for row in rows {
            let (key, entry) = row?;
            if !rules.mentions_excluded_site(&entry.word) {
                fields.entry(key).or_default().push(entry);
            }
        }
        Ok(Self { fields })
    }

    fn fill(&self, id: &str, field: &str, text: &mut String, form: As) {
        let Some(entries) = self.fields.get(&(id.to_string(), field.to_string())) else {
            return;
        };
        let mut filled = String::new();
        for (place, part) in text.split(REDACTED).enumerate() {
            if place > 0 {
                match entries.iter().find(|entry| entry.place == place - 1) {
                    Some(entry) => match (form, address(&entry.word)) {
                        (As::StandIn, Some(address)) => filled.push_str(&entry.word.replacen(
                            address,
                            &format!("{STAND_IN}{}", entry.id),
                            1,
                        )),
                        (As::StandIn, None) => filled.push_str(REDACTED),
                        (As::Typed, _) => filled.push_str(&entry.word),
                    },
                    None => filled.push_str(REDACTED),
                }
            }
            filled.push_str(part);
        }
        *text = filled;
    }

    fn fill_all(
        &self,
        id: &str,
        text: &mut String,
        reason: &mut Option<String>,
        ruled_out: &mut Option<String>,
        form: As,
    ) {
        self.fill(id, "text", text, form);
        for (field, value) in [("reason", reason), ("ruled_out", ruled_out)] {
            if let Some(value) = value {
                self.fill(id, field, value, form);
            }
        }
    }

    pub(crate) fn item(&self, item: &mut MemoryItem) {
        self.fill_all(
            &item.id,
            &mut item.text,
            &mut item.reason,
            &mut item.ruled_out,
            As::Typed,
        );
    }

    pub(crate) fn understood(&self, items: &mut [UnderstandingItem], form: As) {
        for item in items {
            self.fill_all(
                &item.id,
                &mut item.text,
                &mut item.reason,
                &mut item.ruled_out,
                form,
            );
        }
    }

    pub(crate) fn text(&self, id: &str, text: &mut String) {
        self.fill(id, "text", text, As::Typed);
    }

    pub(crate) fn facts(&self, facts: &mut [Fact]) {
        for fact in facts {
            self.fill_all(
                &fact.id,
                &mut fact.text,
                &mut fact.reason,
                &mut fact.ruled_out,
                As::Typed,
            );
        }
    }

    pub(crate) fn shared(&self, facts: &mut [SharedFact], form: As) {
        for fact in facts {
            self.fill_all(
                &fact.id,
                &mut fact.text,
                &mut fact.reason,
                &mut fact.ruled_out,
                form,
            );
        }
    }
}

/// The address behind each stand-in an answer uses. Numbers are never used
/// again, so one copied from an earlier turn can't become another address.
pub(crate) fn behind(db: &Database, answer: &str) -> AppResult<BTreeMap<String, String>> {
    let mut found = BTreeMap::new();
    let lowered = answer.to_ascii_lowercase();
    if !lowered.contains(STAND_IN) {
        return Ok(found);
    }
    for owner in [Owner::Item, Owner::Fact] {
        for entry in Addresses::load(db, owner)?.fields.into_values().flatten() {
            let stand_in = format!("{STAND_IN}{}", entry.id);
            let used = lowered.match_indices(&stand_in).any(|(at, _)| {
                !lowered[at + stand_in.len()..].starts_with(|c: char| c.is_ascii_digit())
            });
            if let Some(address) = address(&entry.word).filter(|_| used) {
                found.insert(stand_in, address.to_string());
            }
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_addresses_are_kept_and_each_with_its_own_place() {
        let typed = "Move /Users/me/a.txt, tell (me@example.com). and https://u:p@host.example/x or you+1@b.example";
        let clean = external_text(typed, 300);
        assert_eq!(
            hidden(typed, &clean),
            vec![
                (1, "(me@example.com).".to_string()),
                (3, "you+1@b.example".to_string())
            ]
        );
        for secret in [
            "bearer me@example.com",
            "password me@example.com",
            "@handle",
        ] {
            assert!(hidden(secret, &external_text(secret, 300)).is_empty());
        }
        // Text stored differently gets nothing put into it.
        assert!(hidden("Ask me@example.com", "Ask them").is_empty());
    }
}
