//! Read-only GPUI update discovery. Keep the executable out of the installation trust chain.
use super::*;

const BUILT_RELEASE_PAGE: Option<&str> = option_env!("NUVIO_GPUI_RELEASE_PAGE");

const RELEASE_PAGE: &str = "https://github.com/anderson76389/Kovelyx/releases";
const RELEASE_API: &str = "https://api.github.com/repos/anderson76389/Kovelyx/releases?per_page=10";

fn release_page(config: Option<&str>) -> Option<&str> {
    config.filter(|&page| page == RELEASE_PAGE)
}

const MAX_RESPONSE: usize = 512 * 1024;
const REQUEST_TIME: std::time::Duration = std::time::Duration::from_secs(8);
const REQUEST_FAILED: &str = "Could not read the Kovelyx-Essai beta releases.";

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct BetaVersion(u32, u32, u32, u32);
impl BetaVersion {
    fn number(part: &str) -> Option<u32> {
        if part.is_empty()
            || part.len() > 10
            || (part.len() > 1 && part.starts_with('0'))
            || !part.bytes().all(|c| c.is_ascii_digit())
        {
            return None;
        }
        part.parse().ok()
    }

    fn parse(value: &str) -> Option<Self> {
        let (base, beta) = value.strip_prefix('v').unwrap_or(value).split_once("-beta.")?;
        let mut parts = base.split('.');
        let version = Self(
            Self::number(parts.next()?)?,
            Self::number(parts.next()?)?,
            Self::number(parts.next()?)?,
            Self::number(beta)?,
        );
        parts.next().is_none().then_some(version)
    }

    // The untagged development build predates the first numbered beta.
    fn installed(value: &str) -> Option<Self> {
        Self::parse(value).or_else(|| Self::parse(&format!("{value}-beta.0")))
    }
}
impl std::fmt::Display for BetaVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}-beta.{}", self.0, self.1, self.2, self.3)
    }
}

/// How this copy was installed on Linux, which the package says in a file beside the program.
fn package() -> Option<String> {
    let program = std::env::current_exe().ok()?;
    let form = std::fs::read_to_string(program.parent()?.join("package")).ok()?;
    Some(form.trim().to_owned())
}

/// The files of a release that this copy could be updated with. `package` is how it was installed; a copy
/// that does not know it could be any of them.
fn platform_installers(os: &str, arch: &str, package: Option<&str>, version: BetaVersion) -> Vec<String> {
    match (os, arch) {
        ("linux", "x86_64" | "aarch64") => {
            let debian = if arch == "aarch64" { "arm64" } else { "amd64" };
            let forms = [
                ("deb", format!("kovelyx-essai_{version}_{debian}.deb")),
                ("rpm", format!("kovelyx-essai-{version}.{arch}.rpm")),
                ("appimage", format!("Kovelyx-Essai-{version}-{arch}.AppImage")),
                ("flatpak", format!("Kovelyx-Essai-{version}-{arch}.flatpak")),
            ];
            let own = |form: &str| package.is_none_or(|package| package == form);
            forms
                .into_iter()
                .filter(|(form, _)| own(form))
                .map(|(_, name)| name)
                .collect()
        }
        ("windows", "x86_64") => vec![format!("Kovelyx-Essai-{version}-x64-Setup.exe")],
        ("windows", "aarch64") => vec![format!("Kovelyx-Essai-{version}-arm64-Setup.exe")],
        ("macos", "x86_64" | "aarch64") => {
            let arch = if arch == "aarch64" { "arm64" } else { arch };
            vec![
                format!("Kovelyx-Essai-{version}-{arch}.dmg"),
                format!("Kovelyx-Essai-{version}-universal.dmg"),
            ]
        }
        _ => Vec::new(),
    }
}

#[derive(serde::Deserialize)]
struct GitHubRelease {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<GitHubAsset>,
}
#[derive(serde::Deserialize)]
struct GitHubAsset {
    name: String,
    state: String,
    size: u64,
}
impl GitHubAsset {
    fn uploaded(&self) -> bool {
        self.state == "uploaded" && self.size > 0
    }
}

#[derive(Debug, Eq, PartialEq)]
enum Status {
    Available(BetaVersion),
    Current(BetaVersion),
    NoCandidate,
}

fn compare_releases(
    raw: &str,
    current: BetaVersion,
    os: &str,
    arch: &str,
    package: Option<&str>,
) -> Result<Status> {
    let rows: Vec<GitHubRelease> = serde_json::from_str(raw).map_err(|_| REQUEST_FAILED.to_owned())?;
    let found = rows
        .into_iter()
        .filter(|r| !r.draft && r.prerelease)
        .filter_map(|row| {
            let version = BetaVersion::parse(&row.tag_name)?;
            let names = platform_installers(os, arch, package, version);
            let ready = row.assets.iter().filter(|a| a.uploaded());
            // Require the dedicated stage's inventory marker and exact platform-specific GPUI
            // filename. Do not fetch the inventory or assets, trust their contents, or expose URLs.
            (ready.clone().any(|a| a.name == "gpui-release.json")
                && ready.clone().any(|a| names.contains(&a.name)))
            .then_some(version)
        })
        .max();
    Ok(match found {
        Some(found) if found > current => Status::Available(found),
        Some(found) => Status::Current(found),
        None => Status::NoCandidate,
    })
}

async fn read_release_status(
    http: &nuvio_net::HttpClient,
    endpoint: &str,
    current: BetaVersion,
    os: &str,
    arch: &str,
    package: Option<&str>,
) -> Result<Status> {
    let resp = http
        .request_limited(
            "GET",
            endpoint,
            &[
                ("Accept".into(), "application/vnd.github+json".into()),
                (
                    "User-Agent".into(),
                    concat!("Kovelyx-Essai/", env!("CARGO_PKG_VERSION")).into(),
                ),
                ("X-GitHub-Api-Version".into(), "2022-11-28".into()),
            ],
            None,
            REQUEST_TIME,
            MAX_RESPONSE,
        )
        .await
        .map_err(|_| REQUEST_FAILED.to_owned())?;
    if resp.status != 200 || resp.url != endpoint || resp.location.is_some() {
        return Err(REQUEST_FAILED.into());
    }
    compare_releases(&resp.body, current, os, arch, package)
}

async fn check(page: &str) -> Result<Status> {
    release_page(Some(page)).ok_or(REQUEST_FAILED)?;
    let endpoint = RELEASE_API;
    let guard = nuvio_net::target_guard::LocalTargetGuard::new();
    let url = url::Url::parse(endpoint).map_err(|_| REQUEST_FAILED)?;
    guard.check_url(&url).map_err(|_| REQUEST_FAILED)?;
    let current =
        BetaVersion::installed(env!("CARGO_PKG_VERSION")).ok_or("Unrecognized Kovelyx-Essai build version.")?;
    let http = nuvio_net::HttpClient::guarded_no_redirect(
        nuvio_net::NetConfig {
            timeout: REQUEST_TIME,
            ..Default::default()
        },
        &guard,
    )
    .map_err(|_| REQUEST_FAILED)?;
    read_release_status(
        &http,
        endpoint,
        current,
        std::env::consts::OS,
        std::env::consts::ARCH,
        package().as_deref(),
    )
    .await
}

/// What a build with a channel of its own offers in About.
pub(super) fn rows(a: &Desktop, cx: &Context<Player>) -> Option<Div> {
    use super::controls::{Row, card};
    let page = release_page(BUILT_RELEASE_PAGE)?;
    let check = move |v: &mut Player, cx: &mut Context<Player>| {
        if v.app().loading {
            return;
        }
        v.job(check(page), cx, |v, status, _| {
            v.app().notice = Some(match status {
                Status::Available(version) => format!("Kovelyx-Essai {version} is listed for this platform. Check the publisher and platform signature before installing."),
                Status::Current(version) => format!("No newer Kovelyx-Essai beta was found. The latest for this platform is {version}."),
                Status::NoCandidate => "No Kovelyx-Essai beta package for this platform was found among the recent releases.".into(),
            });
        });
    };
    let about = "Checks GitHub for Kovelyx-Essai betas. You choose whether to download and install them.";
    let rows = vec![
        Row::open("gpui-release-check", "Check for updates", about, check),
        Row::open(
            "gpui-release-notes",
            "Open Kovelyx-Essai releases",
            "",
            move |_, cx| cx.open_url(page),
        ),
    ];
    Some(card(rows, a, cx))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_public_project_can_be_opened() {
        assert_eq!(release_page(Some(RELEASE_PAGE)), Some(RELEASE_PAGE));
        for wrong in [
            "https://github.com/NuvioMedia/NuvioDesktop/releases",
            "https://github.com/other/NuvioDesktop-rs/releases",
            "https://github.com/anderson76389/Kovelyx/releases/download/file.exe",
            "https://github.com/anderson76389/Kovelyx/releases?token=x",
            "https://github.com@wrong/anderson76389/Kovelyx/releases",
            "http://github.com/anderson76389/Kovelyx/releases",
            "file:///tmp/NuvioDesktop-rs/releases",
        ] {
            assert_eq!(release_page(Some(wrong)), None, "{wrong}");
        }
        assert_eq!(release_page(None), None);
    }

    #[test]
    fn only_numbered_betas_are_candidates() {
        for invalid in [
            "",
            "1.0.0",
            "1.0.0-beta",
            "01.0.0-beta.2",
            "1.0.0-rc.3",
            "1.0.0-beta.01",
            "1.0.0-beta.+1",
            "v1.0.0-beta.2+build",
            "1.0.0-beta.1.2",
            "1.0.0-beta.4294967296",
        ] {
            assert!(BetaVersion::parse(invalid).is_none(), "{invalid}");
        }
        assert_eq!(BetaVersion::installed("0.1.0"), Some(BetaVersion(0, 1, 0, 0)));
        assert_eq!(
            BetaVersion::installed("0.1.0-beta.2"),
            Some(BetaVersion(0, 1, 0, 2))
        );
        assert_eq!(BetaVersion::installed("0.1.0-rc.2"), None);
    }

    #[test]
    fn native_update_requires_a_published_beta_marker_and_exact_installer() {
        let release = |tag: &str, installer: &str| {
            serde_json::json!({
                "tag_name": tag, "draft": false, "prerelease": true,
                "assets": [
                    {"name": installer, "size": 5, "state": "uploaded",
                     "browser_download_url": "http://127.0.0.1:1/must-not-request"},
                    {"name": "gpui-release.json", "size": 5, "state": "uploaded"}]
            })
        };
        let mut invalid = release("v8.0.0-beta.1", "kovelyx-essai_8.0.0-beta.1_amd64.deb");
        let mut rows = vec![
            release("v2.1.0-beta.10", "kovelyx-essai_2.1.0-beta.10_amd64.deb"),
            release("v2.1.0-beta.2", "kovelyx-essai_2.1.0-beta.2_amd64.deb"),
            release("v6.0.0-beta.1", "kovelyx-essai_6.0.0-beta.1_arm64.deb"),
            release("v5.0.0", "kovelyx-essai_5.0.0_amd64.deb"),
            release("v7.0.0-beta.1", "nuvio-gpui_7.0.0-beta.1_amd64.deb"),
        ];
        for (path, value) in [
            ("/draft", serde_json::json!(true)),
            ("/prerelease", serde_json::json!(false)),
            ("/assets/0/state", serde_json::json!("new")),
            ("/assets/0/size", serde_json::json!(0)),
            ("/assets/1/name", serde_json::json!("other.json")),
            ("/assets/1/size", serde_json::json!(0)),
        ] {
            let item = invalid.pointer_mut(path).unwrap();
            let saved = std::mem::replace(item, value);
            rows.push(invalid.clone());
            *invalid.pointer_mut(path).unwrap() = saved;
        }
        let body = serde_json::to_string(&rows).unwrap();
        let latest = BetaVersion(2, 1, 0, 10);
        assert_eq!(
            compare_releases(&body, BetaVersion(2, 1, 0, 2), "linux", "x86_64", None).unwrap(),
            Status::Available(latest)
        );
        assert_eq!(
            compare_releases(&body, latest, "linux", "x86_64", None).unwrap(),
            Status::Current(latest)
        );
        assert_eq!(
            compare_releases(&body, latest, "macos", "aarch64", None).unwrap(),
            Status::NoCandidate
        );
        let win = release("v2.1.0-beta.10", "Kovelyx-Essai-2.1.0-beta.10-x64-Setup.exe");
        let body = serde_json::to_string(&[win]).unwrap();
        assert_eq!(
            compare_releases(&body, latest, "windows", "x86_64", None).unwrap(),
            Status::Current(latest)
        );
    }

    #[test]
    fn a_linux_copy_is_told_only_of_the_package_it_came_in() {
        let release = |tag: &str, names: &[&str]| {
            let mut assets: Vec<_> = names
                .iter()
                .map(|name| serde_json::json!({"name": name, "size": 5, "state": "uploaded"}))
                .collect();
            assets.push(serde_json::json!({"name": "gpui-release.json", "size": 5, "state": "uploaded"}));
            serde_json::json!({"tag_name": tag, "draft": false, "prerelease": true, "assets": assets})
        };
        let rows = [
            release("v0.1.0-beta.3", &["kovelyx-essai_0.1.0-beta.3_amd64.deb"]),
            release(
                "v0.1.0-beta.2",
                &[
                    "kovelyx-essai-0.1.0-beta.2.x86_64.rpm",
                    "Kovelyx-Essai-0.1.0-beta.2-x86_64.AppImage",
                    "Kovelyx-Essai-0.1.0-beta.2-x86_64.AppImage.zsync",
                    "Kovelyx-Essai-0.1.0-beta.2-x86_64.flatpak",
                ],
            ),
        ];
        let body = serde_json::to_string(&rows).unwrap();
        let newest = |package| compare_releases(&body, BetaVersion(0, 1, 0, 1), "linux", "x86_64", package);
        for package in [Some("deb"), None] {
            assert_eq!(newest(package), Ok(Status::Available(BetaVersion(0, 1, 0, 3))));
        }
        for package in ["rpm", "appimage", "flatpak"] {
            assert_eq!(
                newest(Some(package)),
                Ok(Status::Available(BetaVersion(0, 1, 0, 2))),
                "{package}"
            );
        }
        assert_eq!(newest(Some("another")), Ok(Status::NoCandidate));
    }

    #[test]
    fn native_update_loopback_uses_read_only_bounded_http_and_never_redirects() {
        use std::{
            io::{BufRead, BufReader, Write},
            net::TcpListener,
            time::{Duration, Instant},
        };
        let backend = TcpListener::bind("127.0.0.1:0").unwrap();
        backend.set_nonblocking(true).unwrap();
        let base = format!("http://{}", backend.local_addr().unwrap());
        let target = TcpListener::bind("127.0.0.1:0").unwrap();
        target.set_nonblocking(true).unwrap();
        let trap_origin = format!("http://{}", target.local_addr().unwrap());
        let trap = format!("{trap_origin}/not-an-approved-repository");
        let worker = std::thread::spawn(move || {
            for i in 0..3 {
                let started = Instant::now();
                let mut socket = loop {
                    match backend.accept() {
                        Ok((socket, _)) => break socket,
                        Err(err)
                            if err.kind() == std::io::ErrorKind::WouldBlock
                                && started.elapsed() < Duration::from_secs(8) =>
                        {
                            std::thread::sleep(Duration::from_millis(5))
                        }
                        Err(err) => panic!("missing fixture release request: {err}"),
                    }
                };
                socket.set_nonblocking(false).unwrap();
                socket.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                let mut reader = BufReader::new(&socket);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                assert!(line.starts_with("GET /repos/anderson76389/Kovelyx/releases?per_page=10 "));
                let mut intended = false;
                loop {
                    line.clear();
                    if reader.read_line(&mut line).unwrap() == 0 || line.trim().is_empty() {
                        break;
                    }
                    let lower = line.to_ascii_lowercase();
                    assert!(!lower.starts_with("authorization:") && !lower.starts_with("cookie:"));
                    intended |= lower.starts_with("user-agent: kovelyx-essai/");
                }
                assert!(intended);
                match i {
                    0 => {
                        let body = r#"[{"tag_name":"v1.4.0-beta.2","draft":false,"prerelease":true,"assets":[{"name":"Kovelyx-Essai-1.4.0-beta.2-universal.dmg","size":10,"state":"uploaded"},{"name":"gpui-release.json","size":20,"state":"uploaded"}]}]"#;
                        write!(
                            socket,
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                        .unwrap();
                    }
                    1 => write!(
                        socket,
                        "HTTP/1.1 302 Found\r\nLocation: {trap}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    )
                    .unwrap(),
                    2 => {
                        let body = vec![b' '; MAX_RESPONSE + 1];
                        write!(
                            socket,
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        )
                        .unwrap();
                        let _ = socket.write_all(&body);
                    }
                    _ => unreachable!(),
                }
            }
        });
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let origins = vec![base.clone(), trap_origin];
                let guard =
                    nuvio_net::target_guard::LocalTargetGuard::with_source(std::sync::Arc::new(move || {
                        origins.clone()
                    }));
                let http = nuvio_net::HttpClient::guarded_no_redirect(Default::default(), &guard).unwrap();
                let endpoint = format!("{base}/repos/anderson76389/Kovelyx/releases?per_page=10");
                let current = BetaVersion(1, 0, 0, 1);
                assert_eq!(
                    read_release_status(&http, &endpoint, current, "macos", "aarch64", None)
                        .await
                        .unwrap(),
                    Status::Available(BetaVersion(1, 4, 0, 2))
                );
                assert!(
                    read_release_status(&http, &endpoint, current, "macos", "aarch64", None)
                        .await
                        .is_err()
                );
                assert!(
                    read_release_status(&http, &endpoint, current, "macos", "aarch64", None)
                        .await
                        .is_err()
                );
            });
        worker.join().unwrap();
        assert_eq!(
            target.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
}
