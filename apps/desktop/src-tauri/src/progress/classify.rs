//! What kind of work a slice of time was: from the app or site, the file a
//! title names, and a few unambiguous words. Anything else is Unclassified.

use std::collections::HashSet;

use url::Url;

use super::WorkType;
use crate::{
    agent::normalize::{app_category, canonical_app_name, domain_category},
    intelligence::evidence::{is_search_title, is_search_url, EvidenceItem, EvidenceKind},
    work_threads::title_segments,
};

/// What an app or site is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Place {
    Code,
    Terminal,
    CodeHosting,
    Design,
    /// Chat, calls and mail.
    Talk,
    /// Calendars and task trackers.
    Planning,
    Writing,
    Sheet,
    Slides,
    /// Shows any file, also one's own (Preview).
    Viewer,
    /// Made for reading: books, papers, reference sites.
    Reading,
    Search,
    /// A page of a site that says nothing about the work.
    Web,
    Other,
}

/// Apps [`app_category`] does not know. Workflows read that list too, so it
/// is extended here instead of there.
const APPS: &[(&str, Place)] = &[
    ("code - insiders", Place::Code),
    ("vscodium", Place::Code),
    ("phpstorm", Place::Code),
    ("clion", Place::Code),
    ("rider", Place::Code),
    ("rubymine", Place::Code),
    ("datagrip", Place::Code),
    ("intellij idea ce", Place::Code),
    ("pycharm ce", Place::Code),
    ("textmate", Place::Code),
    ("macvim", Place::Code),
    ("neovide", Place::Code),
    ("emacs", Place::Code),
    ("github desktop", Place::CodeHosting),
    ("tower", Place::CodeHosting),
    ("sourcetree", Place::CodeHosting),
    ("gitkraken", Place::CodeHosting),
    ("simulator", Place::Terminal),
    ("instruments", Place::Terminal),
    ("postman", Place::Terminal),
    ("insomnia", Place::Terminal),
    ("tableplus", Place::Terminal),
    ("docker desktop", Place::Terminal),
    ("pixelmator", Place::Design),
    ("affinity", Place::Design),
    ("affinity photo", Place::Design),
    ("affinity publisher", Place::Design),
    ("affinity designer 2", Place::Design),
    ("affinity photo 2", Place::Design),
    ("affinity publisher 2", Place::Design),
    ("adobe illustrator", Place::Design),
    ("adobe indesign", Place::Design),
    ("adobe xd", Place::Design),
    ("adobe after effects", Place::Design),
    ("adobe premiere pro", Place::Design),
    ("final cut pro", Place::Design),
    ("davinci resolve", Place::Design),
    ("blender", Place::Design),
    ("cinema 4d", Place::Design),
    ("framer", Place::Design),
    ("facetime", Place::Talk),
    ("skype", Place::Talk),
    ("webex", Place::Talk),
    ("line", Place::Talk),
    ("wechat", Place::Talk),
    ("thunderbird", Place::Talk),
    ("airmail", Place::Talk),
    ("canary mail", Place::Talk),
    ("microsoft teams (work or school)", Place::Talk),
    ("omniplan", Place::Planning),
    ("trello", Place::Planning),
    ("asana", Place::Planning),
    ("clickup", Place::Planning),
    ("ticktick", Place::Planning),
    ("things", Place::Planning),
    ("scrivener", Place::Writing),
    ("ia writer", Place::Writing),
    ("typora", Place::Writing),
    ("texshop", Place::Writing),
    ("keynote", Place::Slides),
    ("microsoft powerpoint", Place::Slides),
    ("zotero", Place::Reading),
    ("mendeley reference manager", Place::Reading),
    ("kindle", Place::Reading),
    ("papers", Place::Reading),
];

/// Names sites end their page titles with. A browser window's title is all
/// that is recorded of its page.
const SITES: &[(&str, Place)] = &[
    ("figma", Place::Design),
    ("canva", Place::Design),
    ("miro", Place::Design),
    ("github", Place::CodeHosting),
    ("gitlab", Place::CodeHosting),
    ("bitbucket", Place::CodeHosting),
    ("google docs", Place::Writing),
    ("notion", Place::Writing),
    ("confluence", Place::Writing),
    ("google sheets", Place::Sheet),
    ("airtable", Place::Sheet),
    ("google slides", Place::Slides),
    ("linear", Place::Planning),
    ("jira", Place::Planning),
    ("trello", Place::Planning),
    ("asana", Place::Planning),
    ("clickup", Place::Planning),
    ("google calendar", Place::Planning),
    ("gmail", Place::Talk),
    ("outlook", Place::Talk),
    ("slack", Place::Talk),
    ("discord", Place::Talk),
    ("google meet", Place::Talk),
    ("microsoft teams", Place::Talk),
    ("stack overflow", Place::Reading),
    ("mdn web docs", Place::Reading),
    ("mdn", Place::Reading),
    ("wikipedia", Place::Reading),
    ("docs.rs", Place::Reading),
    ("google scholar", Place::Reading),
];

pub(super) fn is_browser(app: &str) -> bool {
    app_category(canonical_app_name(app)) == "browser"
}

/// Whether a title segment only names a site or a browser.
pub(super) fn names_site(segment: &str) -> bool {
    let lower = segment.to_lowercase();
    SITES.iter().any(|(name, _)| *name == lower) || is_browser(segment)
}

/// Whether it was a chat, call or mail app or site.
pub(crate) fn is_talk(item: &EvidenceItem) -> bool {
    place(item) == Place::Talk
}

pub(super) fn place(item: &EvidenceItem) -> Place {
    if item.kind == EvidenceKind::Search
        || item.url.as_deref().is_some_and(is_search_url)
        || (is_browser(&item.app) && item.title.as_deref().is_some_and(is_search_title))
    {
        return Place::Search;
    }
    if let Some(domain) = item.domain.as_deref() {
        let path = item
            .url
            .as_deref()
            .and_then(|url| Url::parse(url).ok())
            .map(|url| url.path().to_string())
            .unwrap_or_default();
        return match domain_category(domain, &path) {
            // File storage and forms, which are not for writing.
            "notes" if domain.ends_with("dropbox.com") || path.starts_with("/forms") => Place::Web,
            "notes" if path.starts_with("/presentation") => Place::Slides,
            "docs" => Place::Reading,
            category => of_category(category).unwrap_or(Place::Web),
        };
    }
    let app = canonical_app_name(&item.app).to_ascii_lowercase();
    if app == "preview" {
        return Place::Viewer;
    }
    match app_category(&app) {
        "browser" => item
            .title
            .as_deref()
            .into_iter()
            .flat_map(title_segments)
            .rev()
            .find_map(|segment| listed(SITES, &segment.to_lowercase()))
            .unwrap_or(Place::Web),
        "docs" => Place::Reading,
        category => of_category(category)
            // "Adobe Illustrator 2026": the year is not part of the name.
            .or_else(|| {
                listed(
                    APPS,
                    app.trim_end_matches(|c: char| c.is_ascii_digit()).trim(),
                )
            })
            .or_else(|| listed(APPS, &app))
            .unwrap_or(Place::Other),
    }
}

fn listed(list: &[(&str, Place)], name: &str) -> Option<Place> {
    list.iter()
        .find(|(known, _)| *known == name)
        .map(|(_, place)| *place)
}

fn of_category(category: &str) -> Option<Place> {
    Some(match category {
        "code" => Place::Code,
        "terminal" => Place::Terminal,
        "code-hosting" => Place::CodeHosting,
        "design" => Place::Design,
        "communication" | "email" => Place::Talk,
        "calendar" | "project" => Place::Planning,
        "notes" => Place::Writing,
        "spreadsheet" => Place::Sheet,
        _ => return None,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FileKind {
    Code,
    Design,
    Text,
    Sheet,
    Slides,
    /// A PDF, picture or recording: says what it is about, not what was done.
    Export,
}

/// Whether a word is a file name of a known type: "login.ts", not "login.example.com".
pub(crate) fn names_file(word: &str) -> bool {
    let word = word.trim_end_matches(|end: char| !end.is_alphanumeric());
    !word.contains('/')
        && word
            .rsplit_once('.')
            .is_some_and(|(stem, ending)| !stem.is_empty() && file_kind(ending).is_some())
}

fn file_kind(ending: &str) -> Option<FileKind> {
    Some(match ending.to_ascii_lowercase().as_str() {
        "rs" | "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "py" | "rb" | "go" | "java" | "kt"
        | "kts" | "swift" | "c" | "h" | "cc" | "cpp" | "hpp" | "m" | "mm" | "cs" | "php"
        | "scala" | "ex" | "exs" | "erl" | "clj" | "hs" | "lua" | "dart" | "sql" | "sh" | "zsh"
        | "vue" | "svelte" | "astro" | "html" | "htm" | "css" | "scss" | "sass" | "less"
        | "json" | "jsonc" | "yaml" | "yml" | "toml" | "xml" | "gradle" | "tf" | "proto"
        | "graphql" | "ipynb" | "lock" | "plist" => FileKind::Code,
        "fig" | "sketch" | "psd" | "psb" | "xd" | "indd" | "afdesign" | "afphoto" | "afpub"
        | "blend" | "aep" | "prproj" | "drp" | "svg" | "eps" => FileKind::Design,
        "md" | "mdx" | "markdown" | "txt" | "rtf" | "doc" | "docx" | "odt" | "pages" | "tex"
        | "rst" | "adoc" => FileKind::Text,
        "xls" | "xlsx" | "csv" | "tsv" | "numbers" | "ods" => FileKind::Sheet,
        "ppt" | "pptx" | "key" | "odp" => FileKind::Slides,
        "pdf" | "epub" | "png" | "jpg" | "jpeg" | "gif" | "webp" | "heic" | "tiff" | "mp4"
        | "mov" | "mp3" | "wav" => FileKind::Export,
        _ => return None,
    })
}

/// The file a title names: "Pricing v4.pdf" in "Pricing v4.pdf – Page 1 of 3",
/// "collector.rs" in "● src/collector.rs — memoprism".
pub(super) fn file_in(title: &str, place: Place) -> Option<(String, FileKind)> {
    title_segments(title).into_iter().find_map(|segment| {
        let segment = segment.trim_start_matches(|character: char| {
            character.is_whitespace() || matches!(character, '●' | '•' | '○' | '*')
        });
        segment.match_indices('.').find_map(|(dot, _)| {
            let ending = segment[dot + 1..]
                .split(|character: char| !character.is_alphanumeric())
                .next()
                .unwrap_or_default();
            let kind = file_kind(ending)?;
            let mut stem = &segment[..dot];
            if kind == FileKind::Code {
                // "Next.js" and "docs.rs" are names, and "3.c" a heading,
                // anywhere but where code is shown.
                let shows_code = matches!(place, Place::Code | Place::CodeHosting);
                if !shows_code && (place != Place::Other || ending.len() < 2) {
                    return None;
                }
                stem = stem.rsplit(char::is_whitespace).next().unwrap_or(stem);
            }
            let stem = stem.rsplit(['/', '\\']).next().unwrap_or(stem).trim();
            stem.chars()
                .any(char::is_alphanumeric)
                .then(|| (format!("{stem}.{ending}"), kind))
        })
    })
}

/// Words that make a document a plan.
const PLAN_WORDS: &[&str] = &[
    "plan",
    "planning",
    "roadmap",
    "agenda",
    "backlog",
    "sprint",
    "milestone",
    "milestones",
    "timeline",
    "schedule",
    "todo",
    "todos",
    "okr",
    "okrs",
];
/// The ones that also mean planning on any web page ("plans" are for sale).
const PLAN_PAGE_WORDS: &[&str] = &["roadmap", "backlog", "sprint", "kanban"];
const RESEARCH_WORDS: &[&str] = &["research", "documentation", "docs", "tutorial"];

/// `own` holds the project's name words: "Research Copilot" in a title names
/// the project, not the work.
pub(super) fn work_type(
    place: Place,
    file: Option<FileKind>,
    title: Option<&str>,
    own: &HashSet<String>,
) -> WorkType {
    let words = crate::work_threads::normalized_words(title.unwrap_or_default());
    let says = |list: &[&str]| {
        words
            .split(' ')
            .any(|word| list.contains(&word) && !own.contains(word))
    };
    match place {
        Place::Search | Place::Reading => return WorkType::Research,
        Place::Talk => return WorkType::Communication,
        Place::Planning => return WorkType::Planning,
        Place::Design => return WorkType::Design,
        Place::Terminal | Place::CodeHosting => return WorkType::Development,
        Place::Code if file != Some(FileKind::Text) => return WorkType::Development,
        _ => {}
    }
    match file {
        Some(FileKind::Code) => return WorkType::Development,
        Some(FileKind::Design) => return WorkType::Design,
        Some(FileKind::Text) if !says(PLAN_WORDS) => return WorkType::Writing,
        _ => {}
    }
    let document = file == Some(FileKind::Text) || matches!(place, Place::Writing | Place::Sheet);
    if says(if document {
        PLAN_WORDS
    } else {
        PLAN_PAGE_WORDS
    }) {
        WorkType::Planning
    } else if place == Place::Writing {
        WorkType::Writing
    } else if says(RESEARCH_WORDS) {
        WorkType::Research
    } else {
        WorkType::Unclassified
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        exclusions::Exclusions,
        intelligence::evidence::EvidenceSet,
        models::{ActivityEvent, ActivitySource},
    };

    fn classify(app: &str, title: &str, url: Option<&str>) -> (WorkType, Option<String>) {
        let event = ActivityEvent {
            id: Some(1),
            occurred_at: 100,
            ended_at: Some(200),
            duration_seconds: 100,
            app_name: app.into(),
            window_title: Some(title.into()),
            url: url.map(Into::into),
            page_title: None,
            search_query: None,
            browser_profile_id: None,
            source: if url.is_some() {
                ActivitySource::ChromeExtension
            } else {
                ActivitySource::AppFocus
            },
            is_bootstrap: false,
        };
        let set = EvidenceSet::from_parts(vec![event], Vec::new(), &Exclusions::default());
        let item = &set.items[0];
        let place = place(item);
        let file = item
            .title
            .as_deref()
            .and_then(|title| file_in(title, place));
        let own = HashSet::from(["research".to_string(), "copilot".to_string()]);
        (
            work_type(
                place,
                file.as_ref().map(|(_, kind)| *kind),
                item.title.as_deref(),
                &own,
            ),
            file.map(|(name, _)| name),
        )
    }

    #[test]
    fn work_types_come_from_the_app_the_file_the_site_and_clear_words() {
        use WorkType::*;
        for (app, title, url, expected) in [
            ("Figma", "Acme pricing v3", None, Design),
            ("Adobe Illustrator 2026", "Logo", None, Design),
            ("Code", "collector.rs — memoprism", None, Development),
            ("Cursor", "guide.md — docs", None, Writing),
            ("Terminal", "acme — zsh", None, Development),
            ("Slack", "general - Acme", None, Communication),
            ("Mail", "Re: roadmap", None, Communication),
            ("Linear", "ACM-12 Fix login", None, Planning),
            ("Notion", "Acme launch plan", None, Planning),
            ("Notion", "Acme press release", None, Writing),
            ("Zotero", "Retrieval evaluation", None, Research),
            (
                "Google Chrome",
                "Pricing v3 – Figma - Google Chrome",
                None,
                Design,
            ),
            (
                "Google Chrome",
                "acme layout - Google Search - Google Chrome",
                None,
                Research,
            ),
            (
                "Google Chrome",
                "Borrowing",
                Some("https://docs.rs/x"),
                Research,
            ),
            (
                "Google Chrome",
                "Deck",
                Some("https://docs.google.com/presentation/d/1"),
                Unclassified,
            ),
            (
                "Google Chrome",
                "Pull request 7",
                Some("https://github.com/a/b/pull/7"),
                Development,
            ),
        ] {
            assert_eq!(classify(app, title, url).0, expected, "{app}: {title}");
        }
    }

    #[test]
    fn anything_unclear_stays_unclassified() {
        for (app, title) in [
            ("Google Chrome", "Choose your plan - Netflix"),
            ("Google Chrome", "Next.js by Vercel"),
            ("Safari", "Acme"),
            ("Finder", "Research Copilot"),
            ("ChatGPT", "ChatGPT"),
            ("Preview", "Pricing v4.pdf"),
            ("TextEdit", "Untitled"),
            ("Numbers", "Budget"),
        ] {
            assert_eq!(
                classify(app, title, None).0,
                WorkType::Unclassified,
                "{title}"
            );
        }
    }

    #[test]
    fn a_title_names_a_file_only_where_it_can_be_one() {
        for (app, title, expected) in [
            (
                "Preview",
                "Pricing v4.pdf (page 2 of 5)",
                Some("Pricing v4.pdf"),
            ),
            (
                "Preview",
                "Acme — Pricing v4.pdf – Page 1 of 3",
                Some("Pricing v4.pdf"),
            ),
            (
                "Code",
                "● src/collector.test.ts — memoprism",
                Some("collector.test.ts"),
            ),
            ("Google Chrome", "Next.js by Vercel", None),
            ("Notion", "Next.js migration", None),
            ("Figma", "Acme pricing v3", None),
            ("Mail", "Notes from 3.c", None),
        ] {
            assert_eq!(classify(app, title, None).1.as_deref(), expected, "{title}");
        }
    }
}
