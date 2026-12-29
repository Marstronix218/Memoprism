//! Recognizes private (incognito) browser windows, so the foreground sampler
//! and screen context never record them.
//!
//! - Chromium browsers, Vivaldi, Opera and Arc are asked through Apple Events
//!   for their window `mode`.
//! - Firefox and Safari mark a private window's title.
//! - Other browsers Memoprism knows cannot say, so only their time is kept.
//!
//! A browser counts as showing a normal window only when it says so. Whatever
//! else happens (no answer, an unexpected one, no title), the window is
//! [`WindowPrivacy::Unknown`] and its title and text are not kept.

#[cfg(all(target_os = "macos", not(feature = "e2e")))]
use std::process::Command;

#[cfg(feature = "e2e")]
use crate::e2e::run_script;

/// Whether a browser window is private.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WindowPrivacy {
    /// Not a browser, or a normal window.
    Normal,
    Private,
    /// A browser that could not say, e.g. because Automation permission was
    /// refused. Its title and text must not be kept.
    Unknown,
}

/// How a browser shows that a window is private.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Marker {
    /// Its AppleScript windows have a `mode` of "normal" or "incognito".
    Mode,
    /// Like [`Marker::Mode`], but its scripted windows may not include every
    /// window on screen, so "normal" counts only with no private one open.
    ModeOfAll,
    /// A private window's title ends with one of these.
    Title(&'static [&'static str]),
    /// It does not show it.
    Nothing,
}

/// Every browser Memoprism knows, by lowercase bundle id prefix.
const BROWSERS: &[(&str, Marker)] = &[
    ("com.google.chrome", Marker::Mode),
    ("com.brave.browser", Marker::Mode),
    ("com.microsoft.edgemac", Marker::Mode),
    ("org.chromium.chromium", Marker::Mode),
    ("com.vivaldi.", Marker::Mode),
    ("com.operasoftware.", Marker::Mode),
    ("company.thebrowser.", Marker::ModeOfAll),
    ("org.mozilla.", Marker::Title(FIREFOX_PRIVATE_TITLES)),
    ("com.apple.safari", Marker::Title(SAFARI_PRIVATE_TITLES)),
    ("app.zen-browser.", Marker::Nothing),
    ("com.kagi.kagimacos", Marker::Nothing),
];

/// Whether the browser named `app` says if a window is private once macOS
/// allows Memoprism to ask, so that windows without a title mean it did not
/// answer. Arc is left out: it also withholds them for another window.
pub(crate) fn answers_when_allowed(app: &str) -> bool {
    [
        "google chrome",
        "brave browser",
        "microsoft edge",
        "vivaldi",
        "opera",
    ]
    .contains(&app.to_lowercase().as_str())
}

/// Firefox's localized "Private Browsing" title suffixes. On macOS Firefox
/// joins title parts with " — " and ends a private window's title with this.
const FIREFOX_PRIVATE_TITLES: &[&str] = &["— Private Browsing", "— プライベートブラウジング"];

/// How Safari marks a private window's title in each of its languages (read
/// from Safari 27.2 in all of them): "Example Domain, Private Browsing". Thai
/// is the only one that puts it first ([`SAFARI_PRIVATE_BEGINNING`]).
const SAFARI_PRIVATE_TITLES: &[&str] = &[
    "، التصفح الخاص",
    ", navegació privada",
    ", anonymní procházení",
    ", privat browser",
    ", „Privates Surfen“",
    ", Ιδιωτική περιήγηση",
    ", Private Browsing",
    ", navegación privada",
    " con navegación privada",
    ", yksityinen selaus",
    ", navigation privée",
    ", בגלישה פרטית",
    ", गोपनीय ब्राउज़िंग",
    ", privatno pretraživanje",
    ", privát böngészés",
    ", Penelusuran Pribadi",
    ", navigazione privata",
    "、プライベートブラウズ",
    ", 개인정보 보호 브라우징",
    ", Pelayaran Peribadi",
    ", privémodus",
    ", Privat nettlesing",
    ", przeglądanie prywatne",
    ", Navegação Privada",
    ", navegação privada",
    ", navigare privată",
    ", частный доступ",
    ", anonymné prezeranie",
    ", zasebno brskanje",
    ", privat surfning",
    ", Özel Dolaşma",
    ", приватний перегляд",
    ", Duyệt riêng tư",
    "，无痕浏览",
    "，「私密瀏覽」",
    "，私密瀏覽",
];
const SAFARI_PRIVATE_BEGINNING: &str = "ท่องเว็บแบบส่วนตัวเรื่อง";

/// The marker of the browser `bundle_id`. Only ids found here are put in a
/// script, so they are also limited to the characters bundle ids allow.
fn marker(bundle_id: &str) -> Option<Marker> {
    if !bundle_id
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
    {
        return None;
    }
    let id = bundle_id.to_ascii_lowercase();
    BROWSERS
        .iter()
        .find(|(prefix, _)| id.starts_with(prefix))
        .map(|(_, marker)| *marker)
}

fn marks_private(title: &str, endings: &[&str]) -> bool {
    let title = title.trim_end();
    title.starts_with(SAFARI_PRIVATE_BEGINNING)
        || endings.iter().any(|ending| title.ends_with(ending))
}

/// Whether a window title of the browser with one of these bundle ids marks a
/// private window.
pub(crate) fn is_private_title(identity: &[String], title: &str) -> bool {
    identity
        .iter()
        .filter_map(|id| marker(id))
        .any(|marker| matches!(marker, Marker::Title(endings) if marks_private(title, endings)))
}

/// Classifies the frontmost window of the app `bundle_id`, whose title is
/// `title`. `ask` runs a script and returns its answer; it is a parameter so
/// tests need no browser.
fn classify_front_window(
    bundle_id: Option<&str>,
    title: Option<&str>,
    ask: impl FnOnce(&str) -> Option<String>,
) -> WindowPrivacy {
    let Some((bundle_id, marker)) = bundle_id.and_then(|id| Some((id, marker(id)?))) else {
        return WindowPrivacy::Normal;
    };
    let script = match marker {
        Marker::Nothing => return WindowPrivacy::Unknown,
        Marker::Title(endings) => {
            return match title {
                Some(title) if marks_private(title, endings) => WindowPrivacy::Private,
                Some(_) => WindowPrivacy::Normal,
                None => WindowPrivacy::Unknown,
            }
        }
        Marker::Mode => {
            // Both are read from the same window, whatever comes to the front.
            format!(
                "tell application id \"{bundle_id}\"\n\
                 set shown to front window\n\
                 set answer to (mode of shown) as text\n\
                 try\n\
                 set answer to answer & linefeed & (title of shown)\n\
                 end try\n\
                 return answer\n\
                 end tell"
            )
        }
        Marker::ModeOfAll => format!(
            "tell application id \"{bundle_id}\"\n\
             set shown to mode of front window\n\
             if shown is \"normal\" and (count (windows whose mode is not \"normal\")) > 0 then \
             return \"another window is private\"\n\
             return shown\n\
             end tell"
        ),
    };
    match ask(&script).as_deref().map(str::trim) {
        Some("normal") => WindowPrivacy::Normal,
        Some("incognito") => WindowPrivacy::Private,
        _ => WindowPrivacy::Unknown,
    }
}

/// The privacy of the frontmost window of the app `bundle_id`, and the title
/// the browser itself gives a normal one: Chromium browsers often leave it out
/// of what Accessibility reads (`title`).
pub(crate) fn front_window(
    bundle_id: Option<&str>,
    title: Option<&str>,
) -> (WindowPrivacy, Option<String>) {
    read_front_window(bundle_id, title, run_script)
}

fn read_front_window(
    bundle_id: Option<&str>,
    title: Option<&str>,
    ask: impl FnOnce(&str) -> Option<String>,
) -> (WindowPrivacy, Option<String>) {
    let mut own_title = None;
    let privacy = classify_front_window(bundle_id, title, |script| {
        let answer = ask(script)?;
        let (mode, title) = answer.split_once('\n').unwrap_or((&answer, ""));
        own_title = Some(title.trim().to_string()).filter(|title| !title.is_empty());
        Some(mode.to_string())
    });
    (
        privacy,
        own_title.filter(|_| privacy == WindowPrivacy::Normal),
    )
}

/// Whether a window of the app `bundle_id` may be private with nothing in its
/// title to show it: true for a scripted browser that has a private window
/// open or did not answer, and for one that cannot say. Used to skip a
/// browser's windows read from other displays, which cannot be matched to its
/// scripted windows one by one.
pub(crate) fn may_have_private_window(bundle_id: &str) -> bool {
    any_private_window(bundle_id, run_script)
}

fn any_private_window(bundle_id: &str, ask: impl FnOnce(&str) -> Option<String>) -> bool {
    match marker(bundle_id) {
        // A marked title is checked with the window that was read.
        None | Some(Marker::Title(_)) => false,
        Some(Marker::Nothing) => true,
        Some(Marker::Mode | Marker::ModeOfAll) => ask(&format!(
            "tell application id \"{bundle_id}\" to count (windows whose mode is not \"normal\")"
        ))
        .and_then(|count| count.trim().parse::<u32>().ok())
        .is_none_or(|count| count > 0),
    }
}

/// Runs a short AppleScript and returns its output. The app is frontmost or
/// showing a window, so `tell application id` never launches it.
#[cfg(all(target_os = "macos", not(feature = "e2e")))]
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

#[cfg(all(not(target_os = "macos"), not(feature = "e2e")))]
fn run_script(_script: &str) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn never(_: &str) -> Option<String> {
        panic!("this app is not scripted")
    }

    fn answers(value: &'static str) -> impl Fn(&str) -> Option<String> {
        move |_| Some(format!("{value}\n"))
    }

    const SCRIPTED: &[&str] = &[
        "com.google.Chrome",
        "com.google.Chrome.canary",
        "com.brave.Browser",
        "com.microsoft.edgemac",
        "org.chromium.Chromium",
        "com.vivaldi.Vivaldi",
        "com.operasoftware.Opera",
        "company.thebrowser.Browser",
    ];

    #[test]
    fn scripted_windows_follow_their_mode() {
        for id in SCRIPTED {
            let classify = |answer| classify_front_window(Some(id), Some("Inbox"), answers(answer));
            assert_eq!(classify("incognito"), WindowPrivacy::Private, "{id}");
            assert_eq!(classify("normal"), WindowPrivacy::Normal, "{id}");
        }
    }

    #[test]
    fn only_a_normal_window_gives_its_own_title() {
        let chrome = Some("com.google.Chrome");
        let read = |answer: &'static str| read_front_window(chrome, None, answers(answer));
        assert_eq!(
            read("normal\nInbox - Mail"),
            (WindowPrivacy::Normal, Some("Inbox - Mail".into()))
        );
        assert_eq!(read("normal"), (WindowPrivacy::Normal, None));
        assert_eq!(read("normal\n"), (WindowPrivacy::Normal, None));
        assert_eq!(read("incognito\nSecret"), (WindowPrivacy::Private, None));
        assert_eq!(read("\nSecret"), (WindowPrivacy::Unknown, None));
        assert_eq!(
            read_front_window(chrome, None, |_| None),
            (WindowPrivacy::Unknown, None)
        );
    }

    #[test]
    fn a_scripted_browser_that_does_not_say_normal_is_unknown() {
        for id in SCRIPTED {
            assert_eq!(
                classify_front_window(Some(id), Some("Inbox"), |_| None),
                WindowPrivacy::Unknown,
                "{id}"
            );
            for answer in ["", "private", "missing value", "another window is private"] {
                assert_eq!(
                    classify_front_window(Some(id), Some("Inbox"), answers(answer)),
                    WindowPrivacy::Unknown,
                    "{id} {answer}"
                );
            }
        }
    }

    #[test]
    fn private_windows_are_recognized_by_title() {
        let (firefox, safari) = ("org.mozilla.firefox", "com.apple.Safari");
        for (id, title) in [
            (firefox, "Inbox — Private Browsing"),
            (firefox, "Mozilla Firefox — Private Browsing"),
            (firefox, "受信トレイ — プライベートブラウジング"),
            (safari, "Start Page, Private Browsing"),
            (safari, "スタートページ、プライベートブラウズ"),
            (
                "com.apple.SafariTechnologyPreview",
                "Inbox, Private Browsing",
            ),
        ] {
            assert_eq!(
                classify_front_window(Some(id), Some(title), never),
                WindowPrivacy::Private,
                "{title}"
            );
            assert!(is_private_title(&["Browser".into(), id.into()], title));
        }
        for id in [firefox, safari] {
            for title in ["Inbox", "What is Private Browsing? - Help"] {
                assert_eq!(
                    classify_front_window(Some(id), Some(title), never),
                    WindowPrivacy::Normal
                );
                assert!(!is_private_title(&[id.into()], title));
            }
            // Without a title nothing shows whether the window is private.
            assert_eq!(
                classify_front_window(Some(id), None, never),
                WindowPrivacy::Unknown
            );
        }
        // Another app's title is not a browser's.
        assert!(!is_private_title(
            &["com.apple.TextEdit".into()],
            "Notes, Private Browsing"
        ));
    }

    #[test]
    fn safari_private_windows_are_recognized_in_every_language_it_has() {
        // Titles of a private window on its start page, as Safari shows them.
        for title in [
            "Aloitussivu, yksityinen selaus",
            "Başlangıç Sayfası, Özel Dolaşma",
            "Halaman Mula, Pelayaran Peribadi",
            "Halaman Mulai, Penelusuran Pribadi",
            "Naslovna stranica, privatno pretraživanje",
            "Nyitóoldal, privát böngészés",
            "Page de démarrage, navigation privée",
            "Pagina de pornire, navigare privată",
            "Pagina di apertura, navigazione privata",
            "Pàgina principal, navegació privada",
            "Página de Entrada, Navegação Privada",
            "Página de entrada, navegação privada",
            "Página principal con navegación privada",
            "Página principal, navegación privada",
            "Start Page, Private Browsing",
            "Startpagina, privémodus",
            "Startseite, „Privates Surfen“",
            "Startsida, privat surfning",
            "Startside, Privat nettlesing",
            "Startside, privat browser",
            "Strona początkowa, przeglądanie prywatne",
            "Trang bắt đầu, Duyệt riêng tư",
            "Začetna stran, zasebno brskanje",
            "Úvodná stránka, anonymné prezeranie",
            "Úvodní stránka, anonymní procházení",
            "Σελίδα έναρξης, Ιδιωτική περιήγηση",
            "Начальная страница, частный доступ",
            "Початкова сторінка, приватний перегляд",
            "आरंभ पृष्ठ, गोपनीय ब्राउज़िंग",
            "ท่องเว็บแบบส่วนตัวเรื่องหน้าเริ่มต้น",
            "‏עמוד הפתיחה, בגלישה פרטית",
            "‏صفحة البداية، التصفح الخاص",
            "スタートページ、プライベートブラウズ",
            "起始頁面，私密瀏覽",
            "起始页，无痕浏览",
            "開始頁面，「私密瀏覽」",
            "시작 페이지, 개인정보 보호 브라우징",
        ] {
            let private = classify_front_window(Some("com.apple.Safari"), Some(title), never);
            assert_eq!(private, WindowPrivacy::Private, "{title}");
        }
    }

    #[test]
    fn a_browser_that_cannot_say_is_unknown() {
        for id in ["app.zen-browser.zen", "com.kagi.kagimacOS"] {
            assert_eq!(
                classify_front_window(Some(id), Some("Inbox"), never),
                WindowPrivacy::Unknown
            );
            assert!(any_private_window(id, never));
        }
    }

    #[test]
    fn other_apps_are_never_scripted() {
        for id in [
            Some("com.apple.Terminal"),
            Some("Safari"),
            Some("com.google.Chrome\" & x"),
            None,
        ] {
            assert_eq!(
                classify_front_window(id, Some("Inbox — Private Browsing"), never),
                WindowPrivacy::Normal
            );
            assert!(!any_private_window(id.unwrap_or_default(), never));
        }
    }

    #[test]
    fn windows_on_other_displays_are_skipped_unless_every_window_is_normal() {
        for id in SCRIPTED {
            assert!(!any_private_window(id, answers("0")), "{id}");
            assert!(any_private_window(id, answers("1")), "{id}");
            assert!(any_private_window(id, |_| None), "{id}");
            assert!(any_private_window(id, answers("?")), "{id}");
        }
        assert!(!any_private_window("com.apple.Safari", never));
    }
}
