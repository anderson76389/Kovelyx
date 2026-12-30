//! `ServerMessages.kt`: readable transcode reasons and failure helpers.
//!
//! The localized failure/play-method labels live in the UI dictionaries; this module keeps the
//! locale-independent helpers used by providers/tests.

/// `readableTranscodeReason`: inserts spaces between camel-case words and capitalizes the first.
pub fn readable_transcode_reason(reason: &str) -> String {
    let mut out = String::with_capacity(reason.len() + 4);
    let mut chars = reason.chars().peekable();
    while let Some(ch) = chars.next() {
        out.push(ch);
        if ch.is_ascii_lowercase() && chars.peek().is_some_and(|next| next.is_ascii_uppercase()) {
            out.push(' ');
        }
    }
    let lowered = out.to_ascii_lowercase();
    let mut chars = lowered.chars();
    match chars.next() {
        Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
        None => out,
    }
}
