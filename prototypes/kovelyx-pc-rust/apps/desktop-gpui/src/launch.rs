//! Separate application links from playable inputs before initializing a window or decoder.
//! No route is logged: addon URLs and party invitations may contain private information.
use nuvio_core::deep_link::{AppDeepLink, parse_app_deep_link};
use std::ffi::OsString;
use url::Url;

pub(crate) enum Launch {
    Help,
    App(Option<AppDeepLink>),
    Media(String),
}
pub(crate) fn app_link(s: &str) -> Option<AppDeepLink> {
    if s.len() > 8192 || s.chars().any(char::is_control) {
        return None;
    }
    let input = Url::parse(s).ok()?;
    if !input.username().is_empty() || input.password().is_some() {
        return None;
    }
    let normalized;
    let value = if input.scheme() == "nuvio-gpui" {
        normalized = format!("nuvio:{}", s.split_once(':')?.1);
        &normalized
    } else {
        s
    };
    let link = parse_app_deep_link(value)?;
    if let AppDeepLink::Meta { id, .. } = &link
        && (id.len() > 512 || id.chars().any(char::is_control))
    {
        return None;
    }
    Some(link)
}
pub(crate) fn parse(mut args: impl Iterator<Item = OsString>) -> Result<Launch, &'static str> {
    let Some(first) = args.next() else {
        return Ok(Launch::App(None));
    };
    let first = first.into_string().map_err(|_| "Unsupported filename.")?;
    if first == "--open-uri" {
        return args
            .next()
            .and_then(|v| v.into_string().ok())
            .filter(|_| args.next().is_none())
            .and_then(|s| app_link(&s))
            .map(|l| Launch::App(Some(l)))
            .ok_or("Expected one supported Nuvio application link.");
    }
    if args.next().is_some() {
        return Err("Expected one file, media URL or Nuvio link.");
    }
    if first == "-h" || first == "--help" {
        return Ok(Launch::Help);
    }
    if let Some(link) = app_link(&first) {
        return Ok(Launch::App(Some(link)));
    }
    if first.starts_with('-')
        || Url::parse(&first).ok().is_some_and(|u| {
            matches!(u.scheme(), "nuvio" | "nuvio-gpui" | "stremio")
                || (u.host_str() == Some("nuvio.tv") && u.path().starts_with("/party/"))
        })
    {
        return Err("Unsupported Nuvio route or option.");
    }
    Ok(Launch::Media(first))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn args(xs: &[&str]) -> impl Iterator<Item = OsString> {
        xs.iter().map(OsString::from)
    }
    #[test]
    fn cold_app_urls_never_become_decodable_inputs() {
        for link in [
            "nuvio://auth/callback?token=private",
            "nuvio-gpui://no-such-route",
            "stremio://detail/x",
            "https://nuvio.tv/party/!",
        ] {
            assert!(parse(args(&[link])).is_err());
            assert!(parse(args(&["--open-uri", link])).is_err());
        }
        assert!(parse(args(&["--open-uri", "https://example.test/video.mkv"])).is_err());
        assert!(parse(args(&["--open-uri", "nuvio-gpui://downloads", "extra"])).is_err());
        assert!(app_link("nuvio-gpui://user:pw@addon.example/manifest.json").is_none());
        assert!(app_link("nuvio-gpui://movie/tt%0Ax").is_none());
    }
    #[test]
    fn distinguishes_direct_media_and_user_selected_app_links() {
        assert!(matches!(parse(args(&[])), Ok(Launch::App(None))));
        assert!(matches!(parse(args(&["--help"])), Ok(Launch::Help)));
        for m in [
            "clip.mkv",
            "https://example.test/clip.mp4",
            "C:\\Videos\\Film.mkv",
        ] {
            assert!(matches!(parse(args(&[m])),Ok(Launch::Media(v)) if v==m));
        }
        assert!(
            matches!(app_link("https://nuvio.tv/party/K7M2QX"),Some(AppDeepLink::Party{code}) if code=="K7M2QX")
        );
        assert!(matches!(
            parse(args(&["--open-uri", "NuViO-GpUi://downloads"])),
            Ok(Launch::App(Some(AppDeepLink::Downloads)))
        ));
    }
}
