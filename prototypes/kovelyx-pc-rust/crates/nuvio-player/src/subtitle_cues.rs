use regex::Regex;
use serde::Serialize;
use std::sync::LazyLock;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Cue {
    pub index: usize,
    pub time_ms: i64,
    pub time_label: String,
    pub text: String,
}

impl Cue {
    pub fn delay(&self, captured_ms: i64) -> i32 {
        captured_ms
            .saturating_sub(self.time_ms)
            .saturating_sub(300)
            .clamp(-60000, 60000) as i32
    }
}

pub(crate) fn timestamp(value: &str) -> Option<i64> {
    let value = value.split_whitespace().next()?;
    for (unit, multiplier) in [("ms", 1.), ("s", 1000.), ("m", 60000.), ("h", 3600000.)] {
        if let Some(number) = value.strip_suffix(unit) {
            let ms = number.parse::<f64>().ok()? * multiplier;
            return (0.0..1e15).contains(&ms).then_some(ms as i64);
        }
    }
    static CLOCK: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:([0-9]{1,8}):)?([0-9]{1,2}):([0-9]{2})(?:[.,]([0-9]+)|:([0-9]{1,2}))?$").unwrap()
    });
    let parts = CLOCK.captures(value)?;
    let hours = parts
        .get(1)
        .map_or("0", |part| part.as_str())
        .parse::<i64>()
        .ok()?;
    let minutes = parts[2].parse::<i64>().ok()?;
    let seconds = parts[3].parse::<i64>().ok()?;
    let millis = if let Some(frames) = parts.get(5) {
        frames.as_str().parse::<i64>().ok()? * 1000 / 30
    } else {
        let fraction = parts.get(4).map_or("", |part| part.as_str());
        fraction
            .bytes()
            .chain(std::iter::repeat(b'0'))
            .take(3)
            .fold(0i64, |acc, digit| acc * 10 + i64::from(digit - b'0'))
    };
    Some(((hours * 60 + minutes) * 60 + seconds) * 1000 + millis)
}

fn clean(text: &str) -> String {
    static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^<>\n]*>|\{\\[^{}\n]*\}").unwrap());
    TAG.replace_all(text, "")
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn nearest(raw: &str, captured_ms: i64) -> Vec<Cue> {
    let text = raw
        .trim_start_matches('\u{feff}')
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let mut cues = Vec::new();
    let mut add = |start: Option<i64>, end: Option<i64>, body: &str| {
        let (Some(start), Some(end)) = (start, end) else {
            return;
        };
        if end <= start {
            return;
        }
        let key = (start.abs_diff(captured_ms), start);
        let at = cues.partition_point(|cue: &Cue| (cue.time_ms.abs_diff(captured_ms), cue.time_ms) <= key);
        if at >= 5 {
            return;
        }
        let body = clean(body);
        if body.is_empty() {
            return;
        }
        cues.insert(
            at,
            Cue {
                index: 0,
                time_ms: start,
                time_label: format!("{}:{:02}", start / 60000, start / 1000 % 60),
                text: body,
            },
        );
        cues.truncate(5);
    };
    if text.contains("Dialogue:") && !text.contains("-->") {
        let mut layout = (1, 2, 9);
        for line in text.lines().map(str::trim) {
            if let Some(fields) = line.strip_prefix("Format:") {
                let fields: Vec<_> = fields.split(',').map(str::trim).collect();
                let index = |name: &str| fields.iter().position(|field| field.eq_ignore_ascii_case(name));
                if let (Some(start), Some(end), Some(body)) = (index("Start"), index("End"), index("Text")) {
                    layout = (start, end, body);
                }
            }
            if let Some(payload) = line.strip_prefix("Dialogue:") {
                let (start, end, body) = layout;
                let parts: Vec<_> = payload.splitn(body + 1, ',').collect();
                if let (Some(start), Some(end), Some(body)) =
                    (parts.get(start), parts.get(end), parts.get(body))
                {
                    add(
                        timestamp(start),
                        timestamp(end),
                        &body.replace("\\N", "\n").replace("\\n", "\n").replace("\\h", " "),
                    );
                }
            }
        }
    } else if text.contains("-->") {
        let mut lines = text.lines().map(str::trim);
        while let Some(line) = lines.next() {
            if matches!(line.split_whitespace().next(), Some("NOTE" | "STYLE" | "REGION")) {
                lines.by_ref().take_while(|line| !line.is_empty()).for_each(drop);
            } else if let Some((start, end)) = line.split_once("-->") {
                let body = lines
                    .by_ref()
                    .take_while(|line| !line.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n");
                add(timestamp(start), timestamp(end), &body);
            }
        }
    } else {
        static PARA: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?is)<p\b([^>]*)>(.*?)</p\s*>").unwrap());
        static ATTR: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r#"(?i)\b(begin|end)\s*=\s*["']([^"']+)["']"#).unwrap());
        static BREAK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)<br\s*/?>").unwrap());
        for paragraph in PARA.captures_iter(&text) {
            let mut start = None;
            let mut end = None;
            for attr in ATTR.captures_iter(&paragraph[1]) {
                if attr[1].eq_ignore_ascii_case("begin") {
                    start = timestamp(&attr[2]);
                } else {
                    end = timestamp(&attr[2]);
                }
            }
            add(
                start,
                end.or_else(|| start.map(|time| time + 3000)),
                &BREAK.replace_all(&paragraph[2], "\n"),
            );
        }
    }
    for (index, cue) in cues.iter_mut().enumerate() {
        cue.index = index;
    }
    cues
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearest_five_use_capture_not_adjusted_playback_time() {
        let text = (1..=7)
            .map(|second| {
                format!("{second}\r\n00:00:0{second},000 --> 00:00:09,000\r\n<i>Line {second}</i>\r\n\r\n")
            })
            .collect::<String>();
        let cues = nearest(&text, 4000);
        assert_eq!(
            cues.iter().map(|cue| cue.time_ms).collect::<Vec<_>>(),
            [4000, 3000, 5000, 2000, 6000]
        );
        assert_eq!(cues[1].text, "Line 3");
        assert_eq!(cues[1].delay(4000), 700);
        assert_eq!(cues[2].delay(4000), -1300);
        assert_eq!(cues[2].delay(90000), 60000);
    }

    #[test]
    fn webvtt_skips_notes_and_reversed_times() {
        let cues = nearest(
            "WEBVTT\n\nNOTE test\n00:01.0 --> 00:02.0\nignored\n\n00:02.9 --> 00:01.0\nbad\n\n00:03.45 --> 00:04.0 align:start\nA &amp; B",
            0,
        );
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].time_ms, 3450);
        assert_eq!(cues[0].text, "A & B");
    }

    #[test]
    fn ass_and_ttml_keep_line_breaks_and_long_minutes() {
        let cues = nearest(
            "[Events]\nFormat: Start, End, Text\nDialogue: 1:02:03.40,1:02:05.00,{\\i1}One, two\\NThree",
            0,
        );
        assert_eq!(cues[0].time_label, "62:03");
        assert_eq!(cues[0].text, "One, two\nThree");
        assert_eq!(cues[0].delay(0), -60000);
        let cues = nearest("<tt><p begin='1.5s' end='3000ms'>One<br/>Two</p></tt>", 0);
        assert_eq!(cues[0].time_ms, 1500);
        assert_eq!(cues[0].text, "One\nTwo");
    }
}
