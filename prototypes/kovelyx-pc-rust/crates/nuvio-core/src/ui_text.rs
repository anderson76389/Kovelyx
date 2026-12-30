//! Text shown in the user's language where upstream reads a Compose string resource but the port
//! builds the message in Rust (command errors, status lines).
//!
//! Rust returns a marker of the form `\u{2}key\u{1f}arg…\u{3}`. The UI looks up the key and
//! fills the resource's `%1$s` / `%1$d` placeholders in order. A marker can sit inside a
//! longer message, like upstream's `"$defaultMessage ($status)"`.

/// Starts a marker.
pub const START: char = '\u{2}';
/// Separates the key and each argument.
pub const SEPARATOR: char = '\u{1f}';
/// Ends a marker.
pub const END: char = '\u{3}';

/// A marker for `key` without arguments.
pub fn marker(key: &str) -> String {
    format!("{START}{key}{END}")
}

/// A marker for `key` whose resource takes `args` (`%1$s`, `%2$d`, …).
pub fn marker_with(key: &str, args: &[&str]) -> String {
    let mut text = String::with_capacity(key.len() + 2 + args.iter().map(|arg| arg.len() + 1).sum::<usize>());
    text.push(START);
    text.push_str(key);
    for arg in args {
        text.push(SEPARATOR);
        // A nested marker cannot be represented; keep the readable part.
        text.extend(arg.chars().filter(|ch| !matches!(*ch, START | SEPARATOR | END)));
    }
    text.push(END);
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markers_carry_the_key_and_arguments() {
        assert_eq!(marker("server_error_auth"), "\u{2}server_error_auth\u{3}");
        assert_eq!(
            marker_with("server_error_http", &["502"]),
            "\u{2}server_error_http\u{1f}502\u{3}"
        );
    }

    #[test]
    fn arguments_cannot_break_out_of_a_marker() {
        let text = marker_with("player_error_torrent", &["bad\u{3}\u{2}value"]);
        assert_eq!(text, "\u{2}player_error_torrent\u{1f}badvalue\u{3}");
    }
}
