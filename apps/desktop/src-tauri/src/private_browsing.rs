//! Recognizes private (incognito) browser windows, so the foreground sampler
//! and screen context never record them.
//!
//! Chromium browsers are asked through Apple Events for their window `mode`.
//! Firefox puts a "Private Browsing" suffix on its macOS window titles. Safari,
//! Arc, Vivaldi and Opera expose neither, so their private windows cannot be
//! told apart and are treated like any other window.

#[cfg(target_os = "macos")]
use std::process::Command;

/// Whether a browser window is private.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WindowPrivacy {
    /// Not a browser with detectable private windows, or a normal window.
    Normal,
    Private,
    /// A Chromium browser that did not answer, e.g. because Automation
    /// permission was refused. Its title and text must not be kept.
    Unknown,
}

/// Bundle ids (lowercase prefixes) of Chromium browsers whose AppleScript
/// dictionary has a window `mode` of "normal" or "incognito".
const CHROMIUM_BUNDLE_PREFIXES: &[&str] = &[
    "com.google.chrome",
    "com.brave.browser",
    "com.microsoft.edgemac",
    "org.chromium.chromium",
];

/// Firefox's localized "Private Browsing" title suffixes. On macOS Firefox
/// joins title parts with " — " and ends a private window's title with this.
const FIREFOX_PRIVATE_SUFFIXES: &[&str] = &["Private Browsing", "プライベートブラウジング"];

/// Whether `bundle_id` is a Chromium browser's. Only such ids are put in a
/// script, so they are also limited to the characters bundle ids allow.
fn is_chromium(bundle_id: &str) -> bool {
    if !bundle_id
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
    {
        return false;
    }
    let id = bundle_id.to_ascii_lowercase();
    CHROMIUM_BUNDLE_PREFIXES
        .iter()
        .any(|prefix| id.starts_with(prefix))
}

fn is_firefox(bundle_id: &str) -> bool {
    bundle_id.to_ascii_lowercase().starts_with("org.mozilla.")
}

/// Whether a Firefox window title marks a private window.
pub(crate) fn is_firefox_private_title(title: &str) -> bool {
    let title = title.trim_end();
    FIREFOX_PRIVATE_SUFFIXES
        .iter()
        .any(|suffix| title.ends_with(&format!("— {suffix}")))
}

/// Classifies the frontmost window of the app `bundle_id`, whose title is
/// `title`. `chromium_mode` asks a Chromium browser for its front window's
/// mode; it is a parameter so tests need no browser.
pub(crate) fn classify_front_window(
    bundle_id: Option<&str>,
    title: Option<&str>,
    chromium_mode: impl FnOnce(&str) -> Option<String>,
) -> WindowPrivacy {
    let Some(bundle_id) = bundle_id else {
        return WindowPrivacy::Normal;
    };
    if is_firefox(bundle_id) {
        return if title.is_some_and(is_firefox_private_title) {
            WindowPrivacy::Private
        } else {
            WindowPrivacy::Normal
        };
    }
    if !is_chromium(bundle_id) {
        return WindowPrivacy::Normal;
    }
    match chromium_mode(bundle_id).as_deref().map(str::trim) {
        Some("normal") => WindowPrivacy::Normal,
        Some("incognito") => WindowPrivacy::Private,
        _ => WindowPrivacy::Unknown,
    }
}

/// The privacy of the frontmost window of the app `bundle_id`.
pub(crate) fn front_window_privacy(bundle_id: Option<&str>, title: Option<&str>) -> WindowPrivacy {
    classify_front_window(bundle_id, title, |id| {
        run_script(&format!(
            "tell application id \"{id}\" to get mode of front window"
        ))
    })
}

/// Whether any window of the app `bundle_id` may be private: true when it is
/// a Chromium browser that has an incognito window or did not answer. Used to
/// skip a browser's windows read from other displays, which cannot be matched
/// to its scripted windows one by one.
pub(crate) fn may_have_private_window(bundle_id: &str) -> bool {
    if !is_chromium(bundle_id) {
        return false;
    }
    run_script(&format!(
        "tell application id \"{bundle_id}\" to count (windows whose mode is \"incognito\")"
    ))
    .and_then(|count| count.trim().parse::<u32>().ok())
    .is_none_or(|count| count > 0)
}

/// Runs a short AppleScript and returns its output. The app is frontmost or
/// showing a window, so `tell application id` never launches it.
#[cfg(target_os = "macos")]
fn run_script(script: &str) -> Option<String> {
    let output = Command::new("/usr/bin/osascript")
        .args(["-e", script])
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(not(target_os = "macos"))]
fn run_script(_script: &str) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chromium_windows_follow_their_mode() {
        let mode = |value: &'static str| move |_: &str| Some(format!("{value}\n"));
        for id in [
            "com.google.Chrome",
            "com.google.Chrome.canary",
            "com.brave.Browser",
            "com.microsoft.edgemac",
            "org.chromium.Chromium",
        ] {
            assert_eq!(
                classify_front_window(Some(id), Some("Inbox"), mode("incognito")),
                WindowPrivacy::Private,
                "{id}"
            );
            assert_eq!(
                classify_front_window(Some(id), Some("Inbox"), mode("normal")),
                WindowPrivacy::Normal,
                "{id}"
            );
        }
    }

    #[test]
    fn an_unanswered_chromium_browser_is_unknown() {
        assert_eq!(
            classify_front_window(Some("com.google.Chrome"), Some("Inbox"), |_| None),
            WindowPrivacy::Unknown
        );
        assert_eq!(
            classify_front_window(Some("com.google.Chrome"), Some("Inbox"), |_| {
                Some("something else".into())
            }),
            WindowPrivacy::Unknown
        );
    }

    #[test]
    fn firefox_private_windows_are_recognized_by_title() {
        let never = |_: &str| -> Option<String> { panic!("Firefox is not scripted") };
        for title in [
            "Inbox — Private Browsing",
            "Mozilla Firefox — Private Browsing",
            "受信トレイ — プライベートブラウジング",
        ] {
            assert_eq!(
                classify_front_window(Some("org.mozilla.firefox"), Some(title), never),
                WindowPrivacy::Private,
                "{title}"
            );
        }
        assert_eq!(
            classify_front_window(Some("org.mozilla.firefox"), Some("Inbox"), never),
            WindowPrivacy::Normal
        );
        assert_eq!(
            classify_front_window(Some("org.mozilla.firefox"), None, never),
            WindowPrivacy::Normal
        );
    }

    #[test]
    fn other_apps_are_never_scripted() {
        let never = |_: &str| -> Option<String> { panic!("not a Chromium browser") };
        for id in [Some("com.apple.Safari"), Some("com.apple.Terminal"), None] {
            assert_eq!(
                classify_front_window(id, Some("Inbox — Private Browsing"), never),
                WindowPrivacy::Normal
            );
        }
        assert!(!may_have_private_window("com.apple.Safari"));
        assert_eq!(
            classify_front_window(Some("com.google.Chrome\" & x"), None, never),
            WindowPrivacy::Normal
        );
    }
}
