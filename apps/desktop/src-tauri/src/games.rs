//! Games and game stores. Playing is never project work on its own: it
//! belongs to a project only where the user says so, by linking the site to
//! the project or by moving the time there.

use std::collections::HashSet;

use crate::{
    agent::normalize::{app_category, canonical_app_name, domain_matches},
    models::ActivityEvent,
};

/// Lowercase app names. Tools for making games (Unity, Roblox Studio) are
/// work and stay off this list.
const GAME_APPS: &[&str] = &[
    "geforcenow",
    "geforce now",
    "nvidia geforce now",
    "steam",
    "steam helper",
    "steam_osx",
    "steam link",
    "counter-strike 2",
    "dota 2",
    "epic games launcher",
    "gog galaxy",
    "battle.net",
    "league of legends",
    "riot client",
    "minecraft",
    "minecraft launcher",
    "prism launcher",
    "roblox",
    "robloxplayer",
    "openemu",
    "ps remote play",
    "chess",
];

/// Stores, launchers and places to play, with their subdomains. Sites for
/// making games (partner.steampowered.com, create.roblox.com,
/// dev.epicgames.com, develop.battle.net) are work.
const GAME_SITES: &[&str] = &[
    "store.steampowered.com",
    "help.steampowered.com",
    "steamcommunity.com",
    "geforcenow.com",
    "store.epicgames.com",
    "shop.battle.net",
    "account.battle.net",
    "leagueoflegends.com",
    "playvalorant.com",
    "minecraft.net",
    "www.roblox.com",
    "store.playstation.com",
    "chess.com",
    "lichess.org",
];

/// Which of some events are in a game, a game launcher or a game store.
///
/// A browser window is recorded without its address. It is a game when its
/// title is one that only game pages among the events have.
pub(crate) struct Games<'a> {
    titles: HashSet<&'a str>,
}

impl<'a> Games<'a> {
    pub(crate) fn learn(events: &'a [ActivityEvent]) -> Self {
        let mut titles = HashSet::new();
        let mut elsewhere = HashSet::new();
        for event in events {
            let (Some(url), Some(title)) = (&event.url, page_title(event)) else {
                continue;
            };
            // "Sign in" is on every site.
            if on_game_site(url) {
                titles.insert(title);
            } else {
                elsewhere.insert(title);
            }
        }
        titles.retain(|title| !elsewhere.contains(title));
        Self { titles }
    }

    pub(crate) fn has(&self, event: &ActivityEvent) -> bool {
        if let Some(url) = &event.url {
            return on_game_site(url);
        }
        let app = event.app_name.trim();
        GAME_APPS.contains(&app.to_lowercase().as_str())
            || (!self.titles.is_empty()
                && app_category(canonical_app_name(app)) == "browser"
                && page_title(event).is_some_and(|title| self.titles.contains(title)))
    }
}

fn on_game_site(url: &str) -> bool {
    url::Url::parse(url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_lowercase))
        .is_some_and(|host| domain_matches(&host, GAME_SITES))
}

/// The page's title, without the browser's name after it.
pub(crate) fn page_title(event: &ActivityEvent) -> Option<&str> {
    let title = [event.page_title.as_deref(), event.window_title.as_deref()]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|title| !title.is_empty())?;
    let own = title
        .strip_suffix(event.app_name.trim())
        .and_then(|rest| rest.strip_suffix(" - ").or(rest.strip_suffix(" — ")))
        .unwrap_or(title);
    Some(own.trim()).filter(|title| !title.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::normalize::tests::{focus, visit};

    fn is_game(event: &ActivityEvent) -> bool {
        Games::learn(&[]).has(event)
    }

    #[test]
    fn playing_is_a_game_and_making_one_is_not() {
        for app in ["GeForceNOW", "Steam", "Roblox"] {
            assert!(is_game(&focus(1, 0, app, 60)), "{app}");
        }
        for app in ["RobloxStudio", "Unity", "Code", "Google Chrome"] {
            assert!(!is_game(&focus(1, 0, app, 60)), "{app}");
        }
        for url in [
            "https://store.steampowered.com/app/730",
            "https://static.prhs.geforcenow.com/",
            "https://www.roblox.com/home",
        ] {
            assert!(is_game(&visit(1, 0, url)), "{url}");
        }
        for url in [
            "https://partner.steamgames.com/doc/home",
            "https://partner.steampowered.com/",
            "https://develop.battle.net/documentation",
            "https://create.roblox.com/docs",
            "https://dev.epicgames.com/documentation",
            "https://notsteampowered.com/",
            "https://github.com/acme/steam",
        ] {
            assert!(!is_game(&visit(1, 0, url)), "{url}");
        }
    }

    #[test]
    fn a_browser_window_is_a_game_by_a_title_only_game_pages_have() {
        let titled = |mut event: ActivityEvent, title: &str| {
            event.window_title = Some(title.into());
            event.page_title = None;
            event
        };
        let store = "https://store.steampowered.com/app/730";
        let events = [
            titled(visit(1, 0, store), "Counter-Strike 2 on Steam"),
            titled(visit(2, 0, store), "Sign in"),
            titled(visit(3, 0, "https://github.com/login"), "Sign in"),
        ];
        let games = Games::learn(&events);
        let window = |app, title| titled(focus(4, 0, app, 60), title);
        let chrome = "Google Chrome";
        assert!(games.has(&window(chrome, "Counter-Strike 2 on Steam")));
        assert!(games.has(&window(chrome, "Counter-Strike 2 on Steam - Google Chrome")));
        assert!(!games.has(&window(chrome, "Sign in")));
        assert!(!games.has(&window("Notes", "Counter-Strike 2 on Steam")));
    }
}
