use super::*;
use nuvio_net::{HttpClient, NetConfig};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use zip::{ZipWriter, write::SimpleFileOptions};

fn archive(names: &[&str]) -> Vec<u8> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for name in names {
        writer.start_file(*name, SimpleFileOptions::default()).unwrap();
        writer.write_all(name.as_bytes()).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn addon(base: &str) -> ManagedAddon {
    let url = format!("{base}/manifest.json?config=1");
    let mut addon = ManagedAddon::pending(&url, true);
    addon.manifest = Some(crate::parse_manifest(&url, r#"{"id":"demo","name":"Example","version":"1.0.0","resources":[{"name":"subtitle","types":["tv"],"idPrefixes":["tt"]}]}"#).unwrap());
    addon
}

#[test]
fn filters_resources_and_preserves_query_and_extra_order() {
    let mut addons = [addon("https://example.invalid")];
    let hints = StreamBehaviorHints {
        video_hash: Some(" a/b ".into()),
        video_size: Some(12),
        ..Default::default()
    };
    let build = |addons: &[ManagedAddon], kind, video| {
        requests(
            addons,
            kind,
            video,
            &hints,
            "https://media.invalid/Test 1.mkv?ignore=1",
        )
    };
    assert_eq!(
        build(&addons, "TV", "tt1:1:2")[0].url,
        "https://example.invalid/subtitles/series/tt1%3A1%3A2/videoHash=a%2Fb&videoSize=12&filename=Test%201.mkv.json?config=1"
    );
    assert!(build(&addons, "series", "other").is_empty());
    assert!(build(&addons, "movie", "tt1").is_empty());
    addons[0].enabled = false;
    assert!(build(&addons, "series", "tt1").is_empty());
}

#[test]
fn refuses_wrong_episode_ambiguous_pack_unsafe_paths_and_corruption() {
    for names in [
        vec!["S01E20.srt"],
        vec!["a.srt", "b.srt"],
        vec!["../S01E02.srt"],
        vec!["S01E02.txt"],
    ] {
        assert!(unpack(archive(&names), "", Some((1, 2))).is_none());
    }
    assert!(unpack(b"PKbroken".to_vec(), "", None).is_none());
    assert!(unpack(vec![0; MAX_BYTES + 1], "", None).is_none());
}

#[test]
fn supports_direct_files_and_single_or_numbered_archives() {
    assert_eq!(
        unpack(b"WEBVTT".to_vec(), "cue.VTT", None).unwrap().extension,
        "vtt"
    );
    for name in ["sub.srt", "1x02.ass", "Show.S01E02.en.srt"] {
        assert_eq!(
            unpack(archive(&[name]), "", Some((1, 2))).unwrap().bytes,
            name.as_bytes()
        );
    }
}

#[tokio::test]
async fn loopback_discovery_download_and_pack_selection() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let listing = serde_json::json!({"subtitles":[null, {"url":"file:///private"}, {"locale":"eng", "url":format!("{base}/sub")} ]});
    let server = std::thread::spawn(move || {
        for (target, body) in [
            (
                "/subtitles/series/tt1%3A1%3A2.json?config=1",
                listing.to_string().into_bytes(),
            ),
            ("/sub", archive(&["S01E01.srt", "en/S01E02.ass"])),
        ] {
            let (mut socket, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(&socket);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            assert_eq!(line.split_whitespace().nth(1), Some(target));
            for header in reader.lines() {
                if header.unwrap().is_empty() {
                    break;
                }
            }
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                body.len()
            )
            .unwrap();
            socket.write_all(&body).unwrap();
        }
    });
    let client = AddonClient::new(HttpClient::new(NetConfig::default()).unwrap());
    let request = requests(&[addon(&base)], "series", "tt1:1:2", &Default::default(), "").remove(0);
    let items = request.fetch(&client).await;
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].id, "demo_2");
    assert_eq!(items[0].language, "en");
    assert_eq!(items[0].display, "English (Example)");
    let body = download(&client, &items[0].url, Some((1, 2))).await.unwrap();
    assert_eq!(body.bytes, b"en/S01E02.ass");
    assert_eq!(body.extension, "ass");
    server.join().unwrap();
}
