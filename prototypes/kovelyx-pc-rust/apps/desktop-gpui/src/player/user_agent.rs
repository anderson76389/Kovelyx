//! How a source is asked for (`player_host/user_agent.rs`): as a browser when the addon does not say
//! otherwise, and once more as the app when its host turns the browser away.
use nuvio_core::{
    PlayerInitConfig,
    playback_user_agent::{self as ua, Headers},
};

pub(super) struct Asked {
    /// What the addon wants to be sent, with the browser's name when it names none.
    wanted: Headers,
    sent: Headers,
    /// The host turned the browser away before.
    known: bool,
    again: bool,
    /// The host is one to remember once this plays.
    learnt: bool,
}

fn headers(lines: &[String]) -> Headers {
    let pair = |line: &String| {
        let (name, value) = line.split_once(':')?;
        Some((name.trim().to_owned(), value.trim().to_owned()))
    };
    lines.iter().filter_map(pair).collect()
}
fn lines(headers: &Headers) -> Vec<String> {
    let line = |(name, value): &(String, String)| format!("{name}: {value}");
    headers.iter().map(line).collect()
}

impl Asked {
    /// `None` for a file, which nobody is asked for.
    pub(super) fn of(cfg: &mut PlayerInitConfig) -> Option<Self> {
        let source = cfg.source_url.trim_start().to_ascii_lowercase();
        if !(source.starts_with("http://") || source.starts_with("https://")) {
            return None;
        }
        let wanted = ua::with_default_user_agent(&headers(&cfg.header_lines));
        let known = ua::uses_fallback_for_host(&cfg.source_url, &wanted);
        let sent = if known {
            ua::with_fallback_user_agent(&wanted)
        } else {
            wanted.clone()
        };
        cfg.header_lines = lines(&sent);
        Some(Self {
            wanted,
            sent,
            known,
            again: false,
            learnt: false,
        })
    }

    /// The source answered `status`: changes who asks, when that can help. It is tried once.
    pub(super) fn turned_away(&mut self, status: Option<i32>, cfg: &mut PlayerInitConfig) -> bool {
        let other = ua::retry_headers(status, &self.sent, &self.wanted, self.known, self.again);
        let Some(other) = other else { return false };
        if self.known {
            ua::forget_fallback_user_agent_host(&cfg.source_url);
        }
        (self.again, self.learnt) = (true, !self.known);
        cfg.header_lines = lines(&other);
        self.sent = other;
        true
    }

    pub(super) fn plays(&mut self, cfg: &PlayerInitConfig) {
        if std::mem::take(&mut self.learnt) {
            ua::remember_fallback_user_agent_host(&cfg.source_url);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(cfg: &PlayerInitConfig) -> String {
        ua::user_agent(&headers(&cfg.header_lines))
            .unwrap_or_default()
            .to_owned()
    }

    #[test]
    fn a_host_that_turns_the_browser_away_is_asked_once_more_and_remembered() {
        let config = |url: &str| PlayerInitConfig {
            source_url: url.into(),
            header_lines: vec!["Referer: https://page.invalid/a:b".into()],
            ..Default::default()
        };
        let mut cfg = config("https://turned-away.invalid/film.mkv");
        let mut asked = Asked::of(&mut cfg).unwrap();
        assert_eq!(agent(&cfg), ua::DEFAULT_USER_AGENT);
        assert_eq!(cfg.header_lines[0], "Referer: https://page.invalid/a:b");
        assert!(!asked.turned_away(Some(404), &mut cfg) && !asked.turned_away(None, &mut cfg));
        assert!(asked.turned_away(Some(403), &mut cfg));
        assert_eq!(agent(&cfg), ua::FALLBACK_USER_AGENT);
        assert_eq!(cfg.header_lines[0], "Referer: https://page.invalid/a:b");
        assert!(!asked.turned_away(Some(403), &mut cfg), "once");
        asked.plays(&cfg);

        // The next file of the host is asked for in the way that worked.
        let mut next = config("https://turned-away.invalid/other.mkv");
        let mut asked = Asked::of(&mut next).unwrap();
        assert_eq!(agent(&next), ua::FALLBACK_USER_AGENT);
        assert!(asked.turned_away(Some(403), &mut next));
        assert_eq!(agent(&next), ua::DEFAULT_USER_AGENT);

        // What the addon asks for stays, and a file is not asked for at all.
        let mut own = config("https://own.invalid/film.mkv");
        own.header_lines.push("user-agent: Own/1".into());
        let mut asked = Asked::of(&mut own).unwrap();
        assert_eq!(agent(&own), "Own/1");
        assert!(!asked.turned_away(Some(403), &mut own));
        assert!(Asked::of(&mut config("C:/Videos/film.mkv")).is_none());
    }
}
