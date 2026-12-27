//! One Apple Mail message explicitly selected for a local import preview.
//! No background reads, mailbox traversal, attachments or recipient lists.

use serde::Serialize;

#[cfg(any(test, not(feature = "e2e")))]
use crate::error::AppError;
use crate::error::AppResult;

#[derive(Debug, Serialize)]
pub(crate) struct MailPreview {
    title: String,
    text: String,
}

#[cfg(all(target_os = "macos", not(feature = "e2e")))]
const SCRIPT: &str = r#"
if application "Mail" is not running then error "Open Mail first."
with timeout of 15 seconds
    tell application "Mail"
        set pickedMessages to selection
        if (count of pickedMessages) is not 1 then error "Select exactly one message."
        set pickedMessage to item 1 of pickedMessages
        set messageSubject to subject of pickedMessage as text
        set messageSender to sender of pickedMessage as text
        set messageDate to date received of pickedMessage as text
        set messageBody to content of pickedMessage as text
        if (count characters of messageBody) > 200000 then error "Choose a shorter message."
        set separator to ASCII character 31
        return messageSubject & separator & messageSender & separator & messageDate & separator & messageBody
    end tell
end timeout
"#;

#[cfg(all(target_os = "macos", not(feature = "e2e")))]
pub(crate) fn preview_selected() -> AppResult<MailPreview> {
    use std::{
        io::Read,
        process::{Command, Stdio},
        thread,
        time::{Duration, Instant},
    };

    let mut child = Command::new("/usr/bin/osascript")
        .args(["-e", SCRIPT])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let stdout = child.stdout.take().ok_or_else(|| {
        AppError::InvalidInput("Memoprism couldn't open the Mail preview.".into())
    })?;
    let reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout
            .take(crate::project_resources::MAX_FILE_BYTES + 1)
            .read_to_end(&mut bytes)?;
        Ok::<_, std::io::Error>(bytes)
    });
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) if started.elapsed() < Duration::from_secs(20) => {
                thread::sleep(Duration::from_millis(25));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break Err(AppError::InvalidInput(
                    "Mail didn't respond. Select one message in Mail and try again.".into(),
                ));
            }
        }
    };
    let bytes = reader.join().map_err(|_| {
        AppError::InvalidInput("Memoprism couldn't read the Mail preview.".into())
    })??;
    if !status?.success() {
        return Err(AppError::InvalidInput(
            "Open Mail and select exactly one message. Allow Mail access in System Settings > Privacy & Security > Automation, then try again. For large messages, paste the relevant text instead.".into(),
        ));
    }
    parse_preview(&bytes)
}

#[cfg(feature = "e2e")]
pub(crate) fn preview_selected() -> AppResult<MailPreview> {
    let preview = MailPreview {
        title: "Kyoto booking".into(),
        text: "From: Host <host@example.test>\nSubject: Kyoto booking\n\nDecision: Stay in Gion.\nPlease confirm by Friday.\nPrivate background.".into(),
    };
    crate::project_resources::validate_import_text(&preview.title, &preview.text)?;
    Ok(preview)
}

#[cfg(all(not(target_os = "macos"), not(feature = "e2e")))]
pub(crate) fn preview_selected() -> AppResult<MailPreview> {
    Err(AppError::InvalidInput(
        "Selecting a message from Apple Mail is available on macOS. Import an .eml export or paste its text instead.".into(),
    ))
}

#[cfg(any(test, all(target_os = "macos", not(feature = "e2e"))))]
fn parse_preview(bytes: &[u8]) -> AppResult<MailPreview> {
    if bytes.len() as u64 > crate::project_resources::MAX_FILE_BYTES {
        return Err(AppError::InvalidInput(
            "This message is too large. Paste the relevant text instead.".into(),
        ));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| {
        AppError::InvalidInput("Mail returned text Memoprism couldn't read.".into())
    })?;
    let fields: Vec<_> = text.splitn(4, '\u{1f}').collect();
    if fields.len() != 4 || fields[3].trim().is_empty() {
        return Err(AppError::InvalidInput(
            "This message has no readable text. Select another message or paste its text.".into(),
        ));
    }
    let header = |value: &str| value.split_whitespace().collect::<Vec<_>>().join(" ");
    let subject = header(fields[0]);
    let title: String = if subject.is_empty() {
        "Mail message"
    } else {
        &subject
    }
    .chars()
    .take(200)
    .collect();
    let text = format!(
        "From: {}\nSubject: {}\nDate: {}\n\n{}",
        header(fields[1]),
        subject,
        header(fields[2]),
        fields[3].trim()
    );
    crate::project_resources::validate_import_text(&title, &text)?;
    Ok(MailPreview { title, text })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_mail_preserves_body_and_normalizes_headers() {
        let preview = parse_preview(
            "旅程\n変更\u{1f}Host <host@example.test>\u{1f}2026-12-27\u{1f}Decision: Stay in Gion.\nPlease confirm by Friday.\n".as_bytes()
        ).unwrap();
        assert_eq!(preview.title, "旅程 変更");
        assert_eq!(preview.text, "From: Host <host@example.test>\nSubject: 旅程 変更\nDate: 2026-12-27\n\nDecision: Stay in Gion.\nPlease confirm by Friday.");
    }

    #[test]
    fn selected_mail_rejects_empty_malformed_large_or_secret_text() {
        for input in [
            "No fields".to_owned(),
            "Subject\u{1f}Sender\u{1f}Date\u{1f} \n".to_owned(),
            "Subject\u{1f}Sender\u{1f}Date\u{1f}ghp_abcdefghijklmnopqrstuvwxyz0123".to_owned(),
            "Subject\u{1f}Sender\u{1f}Date\u{1f}body\0".to_owned(),
            format!("Subject\u{1f}Sender\u{1f}Date\u{1f}{}", "a".repeat(200_001)),
        ] {
            assert!(parse_preview(input.as_bytes()).is_err());
        }
        assert!(parse_preview(&[255]).is_err());
        assert!(parse_preview(&vec![b'a'; 1_048_577]).is_err());
    }

    #[test]
    fn selected_mail_has_a_bounded_default_title() {
        assert_eq!(
            parse_preview(b"\x1fSender\x1fDate\x1fBody").unwrap().title,
            "Mail message"
        );
        let preview = parse_preview(
            format!("{}\u{1f}Sender\u{1f}Date\u{1f}Body", "a".repeat(201)).as_bytes(),
        )
        .unwrap();
        assert_eq!(preview.title.len(), 200);
    }
}
