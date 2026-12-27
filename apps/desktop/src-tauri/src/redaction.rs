pub(crate) fn strip_absolute_local_paths(value: &str) -> String {
    value
        .split_whitespace()
        .map(|token| {
            let candidate = token.trim_matches(|character: char| {
                matches!(
                    character,
                    '"' | '\'' | '(' | ')' | '[' | ']' | '{' | '}' | ',' | ';'
                )
            });
            let lowered = candidate.to_ascii_lowercase();
            let windows_absolute = candidate.as_bytes().get(1) == Some(&b':')
                && matches!(candidate.as_bytes().get(2), Some(b'/') | Some(b'\\'));
            if lowered.starts_with("file://")
                || lowered.starts_with("~/")
                || lowered.starts_with("/users/")
                || lowered.starts_with("/home/")
                || lowered.starts_with("/private/")
                || lowered.starts_with("/var/folders/")
                || lowered.starts_with("/tmp/")
                || windows_absolute
            {
                "[local-path-redacted]".to_string()
            } else {
                token.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Display text with each absolute local path (`/Users/…`, `~/…`, `file://…`,
/// `C:\…`) shortened to its last segment ("…/ledger-api"), so window titles
/// stay readable without exposing where files live.
pub(crate) fn shorten_local_paths(value: &str) -> String {
    let redacted = strip_absolute_local_paths(value);
    if redacted == value.split_whitespace().collect::<Vec<_>>().join(" ") {
        return value.to_string();
    }
    value
        .split_whitespace()
        .zip(redacted.split_whitespace())
        .map(|(original, stripped)| {
            if !stripped.contains("[local-path-redacted]") {
                return original.to_string();
            }
            let last = original
                .trim_matches(|character: char| {
                    matches!(
                        character,
                        '"' | '\'' | '(' | ')' | '[' | ']' | '{' | '}' | ',' | ';'
                    )
                })
                .split(['/', '\\'])
                .rfind(|segment| !segment.is_empty() && *segment != "~")
                .unwrap_or_default();
            let short = if last.is_empty() || last.contains(':') {
                "…".to_string()
            } else {
                format!("…/{last}")
            };
            // Keep surrounding punctuation of the original token.
            let leading = original
                .chars()
                .take_while(|character| matches!(character, '"' | '\'' | '(' | '['))
                .collect::<String>();
            let trailing = original
                .chars()
                .rev()
                .take_while(|character| matches!(character, '"' | '\'' | ')' | ']' | ',' | ';'))
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<String>();
            format!("{leading}{short}{trailing}")
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Conservative text filtering for external context. Detect secrets before truncation.
pub(crate) fn external_text(value: &str, limit: usize) -> String {
    let lowered = value.to_ascii_lowercase();
    let secret_markers = [
        "authorization",
        "bearer ",
        "api_key",
        "apikey",
        "api-key",
        "password",
        "secret",
        "token=",
        "token:",
        "sk-ant-",
        "sk-proj-",
        "memoprism_mcp_",
        "hushprism_mcp_", // Credentials issued before the renames.
        "knov_mcp_",
        "ghp_",
        "github_pat_",
    ];
    if secret_markers.iter().any(|marker| lowered.contains(marker)) {
        return "[redacted]".into();
    }
    // Every token containing an @ is potentially an email or URL userinfo.
    let safe = value
        .split_whitespace()
        .map(|word| {
            let trimmed = word.trim_matches(|c: char| {
                matches!(c, '"' | '\'' | '(' | ')' | '[' | ']' | '{' | '}')
            });
            if trimmed.contains('@')
                || trimmed.starts_with('/')
                || trimmed.contains("/Users/")
                || trimmed.contains("/home/")
                || trimmed.contains("file://")
                || trimmed.contains("~/")
            {
                "[redacted]"
            } else {
                word
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    sanitize_text(&strip_absolute_local_paths(&safe), limit)
}

pub(crate) fn sanitize_text(value: &str, max_chars: usize) -> String {
    let credential_markers = [
        "authorization:",
        "bearer",
        "api_key",
        "apikey",
        "password=",
        "token=",
        "secret=",
    ];
    let mut result = Vec::<String>::new();
    let mut redact_next = false;
    for token in value.split_whitespace() {
        let trimmed = token.trim_matches(|c: char| {
            matches!(
                c,
                '"' | '\'' | '(' | ')' | '[' | ']' | '{' | '}' | ',' | ';'
            )
        });
        let lower = trimmed.to_ascii_lowercase();
        let windows_path = trimmed.as_bytes().get(1) == Some(&b':')
            && matches!(trimmed.as_bytes().get(2), Some(b'/') | Some(b'\\'));
        if redact_next {
            result.push("[redacted]".into());
            redact_next = matches!(lower.as_str(), "authorization:" | "bearer");
        } else if credential_markers
            .iter()
            .any(|marker| lower.contains(marker))
        {
            result.push("[redacted]".into());
            redact_next = matches!(
                lower.as_str(),
                "authorization:"
                    | "bearer"
                    | "api_key"
                    | "apikey"
                    | "password"
                    | "token"
                    | "secret"
            );
        } else if lower.starts_with("file://")
            || lower.starts_with("~/")
            || lower.starts_with("/users/")
            || lower.starts_with("/home/")
            || lower.starts_with("/private/")
            || lower.starts_with("/tmp/")
            || windows_path
        {
            result.push("[local-path-redacted]".into());
        } else if lower.starts_with("http://") || lower.starts_with("https://") {
            if let Some(domain) =
                crate::prediction::safe_domain(trimmed.trim_end_matches(['.', ',', ')', ']']))
            {
                result.push(domain);
            }
        } else {
            result.push(token.into());
        }
    }
    result
        .join(" ")
        .chars()
        .filter(|character| !character.is_control())
        .take(max_chars)
        .collect()
}
