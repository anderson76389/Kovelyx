//! Port of Parental Guide (`ParentalGuideRepository.kt`) at `upstream/Dev` @ `3bc13a527`.

use nuvio_net::HttpClient;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::Duration;

pub const PARENTAL_GUIDE_BASE_URL: &str = "https://api.tiffara.com";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(12);

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParentalGuideResult {
    pub nudity: Option<String>,
    pub violence: Option<String>,
    pub profanity: Option<String>,
    pub alcohol: Option<String>,
    pub frightening: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParentalWarning {
    pub label: String,
    pub severity: String,
}

#[derive(Debug, Deserialize)]
struct ParentsGuideResponse {
    #[serde(rename = "parentsGuide", default)]
    parents_guide: Vec<ParentsGuideCategory>,
}

#[derive(Debug, Deserialize)]
struct ParentsGuideCategory {
    #[serde(default)]
    category: String,
    #[serde(rename = "severityBreakdowns", default)]
    severity_breakdowns: Vec<SeverityBreakdown>,
}

#[derive(Debug, Deserialize)]
struct SeverityBreakdown {
    #[serde(rename = "severityLevel", default)]
    severity_level: String,
    #[serde(rename = "voteCount", default)]
    vote_count: i32,
}

pub fn extract_imdb_id(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i + 2 < bytes.len() {
        if &bytes[i..i + 2] == b"tt" && bytes[i + 2].is_ascii_digit() {
            let mut end = i + 2;
            while end < bytes.len() && bytes[end].is_ascii_digit() {
                end += 1;
            }
            return Some(raw[i..end].to_string());
        }
        i += 1;
    }
    None
}

/// `extractParentalGuideTmdbId`: a bare number, `tmdb:<id>[:…]`, or the token after `tmdb`.
pub fn extract_tmdb_id(raw: &str) -> Option<i64> {
    let normalized = raw.trim();
    if normalized.is_empty() {
        return None;
    }
    if normalized.bytes().all(|byte| byte.is_ascii_digit()) {
        return normalized.parse().ok();
    }
    let tokens: Vec<&str> = normalized.split([':', '/', '|']).collect();
    // `indexOfFirst` is -1 without a `tmdb` token, so the first token is tried then.
    let index = tokens
        .iter()
        .position(|token| token.eq_ignore_ascii_case("tmdb"))
        .map_or(0, |index| index + 1);
    tokens.get(index)?.parse().ok()
}

fn resolve_severity(category: Option<&ParentsGuideCategory>) -> Option<String> {
    let breakdowns = &category?.severity_breakdowns;
    let none_votes = breakdowns
        .iter()
        .find(|b| b.severity_level.eq_ignore_ascii_case("none"))
        .map(|b| b.vote_count)
        .unwrap_or(0);
    let dominant = breakdowns
        .iter()
        .filter(|b| !b.severity_level.eq_ignore_ascii_case("none"))
        .max_by_key(|b| b.vote_count)?;
    if dominant.vote_count <= none_votes {
        return None;
    }
    Some(dominant.severity_level.to_ascii_lowercase())
}

pub fn build_parental_warnings(guide: &ParentalGuideResult) -> Vec<ParentalWarning> {
    let severity_rank = |sev: &str| match sev.to_ascii_lowercase().as_str() {
        "severe" => 0,
        "moderate" => 1,
        "mild" => 2,
        _ => 3,
    };
    let severity_label = |sev: &str| match sev.to_ascii_lowercase().as_str() {
        "severe" => "Severe".to_string(),
        "moderate" => "Moderate".to_string(),
        "mild" => "Mild".to_string(),
        other => other.to_string(),
    };
    let mut items: Vec<(&str, &str)> = Vec::new();
    if let Some(s) = guide.nudity.as_deref() {
        items.push(("Nudity", s));
    }
    if let Some(s) = guide.violence.as_deref() {
        items.push(("Violence", s));
    }
    if let Some(s) = guide.profanity.as_deref() {
        items.push(("Profanity", s));
    }
    if let Some(s) = guide.alcohol.as_deref() {
        items.push(("Alcohol/Drugs", s));
    }
    if let Some(s) = guide.frightening.as_deref() {
        items.push(("Frightening", s));
    }
    items.sort_by_key(|(_, sev)| severity_rank(sev));
    items
        .into_iter()
        .take(5)
        .map(|(label, sev)| ParentalWarning {
            label: label.to_string(),
            severity: severity_label(sev),
        })
        .collect()
}

pub async fn fetch_parental_guide(
    http: &HttpClient,
    base_url: &str,
    raw_id: &str,
) -> Option<Vec<ParentalWarning>> {
    let imdb_id = extract_imdb_id(raw_id)?;
    let base = base_url.trim().trim_end_matches('/');
    if base.is_empty() {
        return None;
    }
    let url = format!("{base}/titles/{imdb_id}/parentsGuide");
    let headers = vec![("Accept".to_string(), "application/json".to_string())];
    let resp = http
        .request("GET", &url, &headers, None, REQUEST_TIMEOUT)
        .await
        .ok()?;
    if !(200..300).contains(&resp.status) || resp.body.trim().is_empty() {
        return None;
    }
    let body: ParentsGuideResponse = serde_json::from_str(&resp.body).ok()?;
    if body.parents_guide.is_empty() {
        return None;
    }
    let map: HashMap<String, &ParentsGuideCategory> = body
        .parents_guide
        .iter()
        .map(|c| (c.category.to_ascii_uppercase(), c))
        .collect();
    let result = ParentalGuideResult {
        nudity: resolve_severity(map.get("SEXUAL_CONTENT").copied()),
        violence: resolve_severity(map.get("VIOLENCE").copied()),
        profanity: resolve_severity(map.get("PROFANITY").copied()),
        alcohol: resolve_severity(map.get("ALCOHOL_DRUGS").copied()),
        frightening: resolve_severity(map.get("FRIGHTENING_INTENSE_SCENES").copied()),
    };
    let warnings = build_parental_warnings(&result);
    if warnings.is_empty() { None } else { Some(warnings) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nuvio_net::NetConfig;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn extracts_imdb_and_orders_warnings_by_severity() {
        assert_eq!(extract_imdb_id("tt0903747:1:2").as_deref(), Some("tt0903747"));
        assert_eq!(extract_tmdb_id("TMDB:1396:1:2"), Some(1396));
        assert_eq!(extract_tmdb_id(" 1396 "), Some(1396));
        assert_eq!(extract_tmdb_id("tv/tmdb/1396"), Some(1396));
        assert_eq!(extract_tmdb_id("kitsu:7:5"), None);
        assert_eq!(extract_tmdb_id(""), None);
        let warnings = build_parental_warnings(&ParentalGuideResult {
            nudity: Some("mild".into()),
            violence: Some("severe".into()),
            profanity: Some("moderate".into()),
            alcohol: None,
            frightening: None,
        });
        assert_eq!(warnings.len(), 3);
        assert_eq!(warnings[0].label, "Violence");
        assert_eq!(warnings[0].severity, "Severe");
        assert_eq!(warnings[1].severity, "Moderate");
        assert_eq!(warnings[2].severity, "Mild");
    }

    #[tokio::test]
    async fn fetches_and_filters_parental_guide_against_mock_server() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let n = socket.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            assert!(req.starts_with("GET /titles/tt0133093/parentsGuide "));
            let body = r#"{"parentsGuide":[
                {"category":"VIOLENCE","severityBreakdowns":[{"severityLevel":"NONE","voteCount":2},{"severityLevel":"SEVERE","voteCount":25}]},
                {"category":"SEXUAL_CONTENT","severityBreakdowns":[{"severityLevel":"NONE","voteCount":40},{"severityLevel":"MILD","voteCount":5}]}
            ]}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(resp.as_bytes()).await.unwrap();
        });

        let http = HttpClient::new(NetConfig::default()).unwrap();
        let warnings = fetch_parental_guide(&http, &format!("http://{addr}"), "tt0133093")
            .await
            .unwrap();
        // SEXUAL_CONTENT has more NONE votes than MILD votes, so it is filtered out.
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].label, "Violence");
        assert_eq!(warnings[0].severity, "Severe");
        server.await.unwrap();
    }
}
