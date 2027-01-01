//! Text from an AI app reduced to what a person reviewing it can see.
//!
//! Characters that show nothing (tags, zero-width, bidi controls, fillers,
//! private use, variation selectors) could carry text past the review to the
//! agents that later read it. They are removed, except one joiner or emoji
//! selector at a time where it changes how the visible characters around it
//! look. Flags of regions (built from tags) and rare kanji variants fall back
//! to their plain form.

const ZWNJ: char = '\u{200c}';
const ZWJ: char = '\u{200d}';
const EMOJI_SELECTOR: char = '\u{fe0f}';
const KEYCAP: char = '\u{20e3}';

/// Characters with no glyph of their own, whatever surrounds them.
fn is_invisible(c: char) -> bool {
    c.is_control()
        || (c as u32) & 0xfffe == 0xfffe
        || matches!(c,
            '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{70f}' | '\u{115f}' | '\u{1160}'
            | '\u{17b4}' | '\u{17b5}' | '\u{180b}'..='\u{180f}'
            | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}'
            | '\u{3164}' | '\u{e000}'..='\u{f8ff}' | '\u{fdd0}'..='\u{fdef}'
            | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{ffa0}' | '\u{fff0}'..='\u{fffc}'
            | '\u{13430}'..='\u{1345f}' | '\u{1bca0}'..='\u{1bca3}' | '\u{1d159}'
            | '\u{1d173}'..='\u{1d17a}' | '\u{e0000}'..='\u{10ffff}')
}

fn is_emoji(c: char) -> bool {
    matches!(c,
        '©' | '®' | '\u{203c}' | '\u{2049}' | '\u{2122}' | '\u{2139}'
        | '\u{2190}'..='\u{21ff}' | '\u{2300}'..='\u{23ff}' | '\u{24c2}'
        | '\u{25a0}'..='\u{27bf}' | '\u{2934}' | '\u{2935}' | '\u{2b00}'..='\u{2bff}'
        | '\u{3030}' | '\u{303d}' | '\u{3297}' | '\u{3299}' | '\u{1f000}'..='\u{1faff}')
}

fn is_arabic(c: char) -> bool {
    matches!(c, '\u{620}'..='\u{6ff}' | '\u{750}'..='\u{77f}' | '\u{8a0}'..='\u{8ff}')
}

/// Arabic letters that never join the next one, so a non-joiner after them
/// shows nothing.
fn joins_no_next(c: char) -> bool {
    matches!(c, '\u{621}'..='\u{625}' | '\u{627}' | '\u{629}' | '\u{62f}'..='\u{632}' | '\u{648}'
        | '\u{671}'..='\u{673}' | '\u{675}'..='\u{677}' | '\u{688}'..='\u{699}'
        | '\u{6c0}' | '\u{6c3}'..='\u{6cb}' | '\u{6cd}' | '\u{6cf}' | '\u{6d2}'..='\u{6d5}')
}

fn is_indic(c: char) -> bool {
    matches!(c, '\u{900}'..='\u{dff}')
}

fn is_virama(c: char) -> bool {
    matches!(
        c,
        '\u{94d}'
            | '\u{9cd}'
            | '\u{a4d}'
            | '\u{acd}'
            | '\u{b4d}'
            | '\u{bcd}'
            | '\u{c4d}'
            | '\u{ccd}'
            | '\u{d4d}'
            | '\u{dca}'
    )
}

/// Whether the joiner or selector `c` changes how `before` (the last kept
/// character) and `after` look.
fn shapes(before: Option<char>, c: char, after: Option<char>) -> bool {
    let (Some(before), after) = (before, after.unwrap_or(' ')) else {
        return false;
    };
    let conjunct = is_indic(before) && is_indic(after) && (is_virama(before) || is_virama(after));
    match c {
        EMOJI_SELECTOR => {
            is_emoji(before) || (after == KEYCAP && matches!(before, '0'..='9' | '#' | '*'))
        }
        ZWJ => (is_emoji(before) || before == EMOJI_SELECTOR) && is_emoji(after) || conjunct,
        ZWNJ => is_arabic(before) && is_arabic(after) && !joins_no_next(before) || conjunct,
        _ => false,
    }
}

/// `text` without anything invisible: line separators become newlines, other
/// blanks become spaces (an ideographic space stays), and blanks at the end
/// of a line and repeated empty lines go.
pub(super) fn visible_text(text: &str) -> String {
    let mut seen = String::with_capacity(text.len());
    let mut before = None;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let kept = match c {
            '\n' | '\t' | ' ' | '\u{3000}' => c,
            '\u{2028}' | '\u{2029}' => '\n',
            '\u{2800}' => ' ',
            _ if c.is_whitespace() && !c.is_control() => ' ',
            _ if is_invisible(c) && !shapes(before, c, chars.peek().copied()) => continue,
            _ => c,
        };
        seen.push(kept);
        before = Some(kept);
    }
    let mut lines = Vec::new();
    for line in seen.lines().map(str::trim_end) {
        if !line.is_empty() || lines.last().is_some_and(|last: &&str| !last.is_empty()) {
            lines.push(line);
        }
    }
    lines.join("\n").trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::visible_text;

    #[test]
    fn readable_text_stays_as_it_is() {
        for text in [
            "# Atlas\n\nMaps  for hikers.\n\n- iOS\n\t- nested\n    code",
            "# 地図アプリ\n\n「登山者」のための、オフライン地図。\n　全角スペースとﾊﾝｶｸ、パーティー。",
            "Family 👨‍👩‍👧‍👦, 👩🏽‍💻, ❤️‍🔥, 🏳️‍🌈, 🇯🇵, 1️⃣, ☀️ and 🏃‍♀️",
            "می‌خواهم نقشه بسازم",
            "क्‍ष क्‌ष র‍্য",
            "Café, cafe\u{301}, 한국어, Ελληνικά, ไทย, עברית",
        ] {
            assert_eq!(visible_text(text), text);
        }
    }

    #[test]
    fn nothing_hidden_survives() {
        let tags = "secret orders"
            .chars()
            .map(|c| char::from_u32(0xe0000 + c as u32).unwrap())
            .collect::<String>();
        let selectors = ('\u{e0100}'..='\u{e01ef}').collect::<String>();
        for hidden in [
            tags.as_str(),
            &selectors,
            "\u{200b}\u{200c}\u{200d}\u{200e}\u{200f}\u{2060}\u{feff}",
            "\u{202a}\u{202b}\u{202c}\u{202d}\u{202e}\u{2066}\u{2067}\u{2068}\u{2069}\u{61c}",
            "\u{ad}\u{34f}\u{115f}\u{1160}\u{3164}\u{ffa0}\u{17b4}\u{180e}\u{206a}",
            "\u{fe00}\u{fe01}\u{fe0e}\u{fe0f}\u{fe0f}",
            "\u{e000}\u{f8ff}\u{f0000}\u{10fffd}\u{fff9}\u{fffc}\u{ffff}",
            "\u{0}\u{7}\u{1b}\u{85}\r",
        ] {
            assert_eq!(visible_text(&format!("地{hidden}図 a{hidden}b")), "地図 ab");
        }
        // At most one selector or joiner per visible character, where it shows.
        assert_eq!(
            visible_text("☀\u{fe0f}\u{fe0f}\u{fe01}\u{fe0f}!"),
            "☀\u{fe0f}!"
        );
        assert_eq!(
            visible_text("👩\u{200d}\u{200d}\u{200b}\u{200d}💻"),
            "👩\u{200d}💻"
        );
        assert_eq!(visible_text("👩\u{200d} a\u{200d}b 1\u{fe0f}2"), "👩 ab 12");
        assert_eq!(visible_text("د\u{200c}ر س\u{200d}م"), "در سم");
        assert_eq!(
            visible_text("a\u{2028}b\u{2029}c\u{a0}d\u{2003}e\u{2800}f"),
            "a\nb\nc d e f"
        );
        assert_eq!(visible_text("a \t \n \t\n\n\n\u{3000}\nb"), "a\n\nb");
    }
}
