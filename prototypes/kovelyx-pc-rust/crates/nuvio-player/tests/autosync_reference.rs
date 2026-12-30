use nuvio_player::autosync::{Preferences, Status, align_source as align_source_with_runtime};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::OnceLock;

fn test_runtime() -> &'static tokio::runtime::Handle {
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RUNTIME
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .unwrap()
        })
        .handle()
}

/// The embedded index cache is process-wide and keeps two sources (`MAX_CACHE_ENTRIES`): HTTP
/// index tests run one at a time so they do not evict each other's entries.
async fn http_index_lock() -> tokio::sync::MutexGuard<'static, ()> {
    static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    LOCK.lock().await
}

fn align_source(
    source: &str,
    headers: &[(String, String)],
    bytes: &[u8],
    preferences: Preferences,
) -> (Status, Option<Vec<u8>>) {
    align_source_with_runtime(source, headers, bytes, preferences, test_runtime())
}

fn element(id: &[u8], body: &[u8]) -> Vec<u8> {
    let length = body.len() as u32;
    [id, &(length | 0x10000000).to_be_bytes(), body].concat()
}

fn track(number: u8, codec: &[u8], extra: &[Vec<u8>]) -> Vec<u8> {
    element(
        &[0xae],
        &[
            &[
                element(&[0xd7], &[number]),
                element(&[0x83], &[17]),
                element(&[0x86], codec),
            ][..],
            extra,
        ]
        .concat()
        .concat(),
    )
}

/// Irregular dialogue starts (ms): periodic fixtures tie at every period and are rejected
/// by the upstream activity margin, as real dialogue never is.
const STARTS: [u32; 12] = [
    0, 4_300, 11_900, 15_200, 24_800, 31_100, 33_900, 45_600, 52_200, 61_700, 66_300, 78_900,
];

/// 60 irregular starts (gaps 5-12 s) for the estimated-duration fixture. Shorter gaps let the
/// estimated ends (next start, at most 4 s) cover the whole timeline, which upstream rejects as
/// an ambiguous activity margin.
fn long_starts() -> Vec<u32> {
    let mut time = 0;
    (0..60u32)
        .map(|index| {
            time += 5_000 + (index * 7_919 + 3_301) % 7_000;
            time
        })
        .collect()
}

fn duration(index: usize) -> u32 {
    900 + (index as u32 * 370) % 1_500
}

fn stamp(time: u32) -> String {
    format!(
        "{:02}:{:02}:{:02},{:03}",
        time / 3_600_000,
        time / 60_000 % 60,
        time / 1000 % 60,
        time % 1000
    )
}

fn fixture() -> Vec<u8> {
    let tracks = element(&[0x16, 0x54, 0xae, 0x6b], &track(2, b"S_TEXT/UTF8", &[]));
    let mut cues = Vec::new();
    for (index, start) in STARTS.iter().enumerate() {
        let time = element(&[0xb3], &start.to_be_bytes());
        let position = element(
            &[0xb7],
            &[
                element(&[0xf7], &[2]),
                element(&[0xb2], &duration(index).to_be_bytes()),
            ]
            .concat(),
        );
        cues.extend(element(&[0xbb], &[time, position].concat()));
    }
    let contents = [
        element(&[0x15, 0x49, 0xa9, 0x66], &[]),
        tracks,
        element(&[0x1f, 0x43, 0xb6, 0x75], &vec![0; 700_000]),
        element(&[0x1c, 0x53, 0xbb, 0x6b], &cues),
    ]
    .concat();
    [
        element(&[0x1a, 0x45, 0xdf, 0xa3], &[]),
        element(&[0x18, 0x53, 0x80, 0x67], &contents),
    ]
    .concat()
}

fn subtitles() -> String {
    STARTS
        .iter()
        .enumerate()
        .map(|(index, start)| {
            let start = start + 1_000;
            format!(
                "{index}\n{} --> {}\nText\n\n",
                stamp(start),
                stamp(start + duration(index))
            )
        })
        .collect()
}

#[test]
fn local_mkv_uses_indexed_text_durations() {
    let path = std::env::temp_dir().join(format!("nuvio-reference-{}.mkv", std::process::id()));
    let mut file = std::fs::File::create_new(&path).unwrap();
    file.write_all(&fixture()).unwrap();
    drop(file);
    let result = align_source(
        path.to_str().unwrap(),
        &[],
        subtitles().as_bytes(),
        Preferences::default(),
    );
    std::fs::remove_file(path).unwrap();
    assert_eq!(result.0, Status::Synced);
    assert!(
        String::from_utf8(result.1.unwrap())
            .unwrap()
            .contains("00:01:18,900 --> 00:01:20,870")
    );
}

#[tokio::test]
async fn remote_mkv_skips_cluster_and_preserves_playback_headers() {
    let _index = http_index_lock().await;
    let socket = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/play", socket.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let data = fixture();
        for request in 0..2 {
            let (mut stream, _) = socket.accept().unwrap();
            let headers = BufReader::new(&stream)
                .lines()
                .map(Result::unwrap)
                .take_while(|line| !line.is_empty())
                .collect::<Vec<_>>()
                .join("\n")
                .to_ascii_lowercase();
            assert!(headers.contains("x-fixture: playback"));
            assert!(headers.contains("accept-encoding: identity"));
            let range = headers
                .lines()
                .find_map(|line| line.strip_prefix("range: bytes="))
                .unwrap();
            let (start, end) = range.split_once('-').unwrap();
            let start = start.parse::<usize>().unwrap();
            let end = end.parse::<usize>().unwrap().min(data.len() - 1);
            if request == 0 {
                assert_eq!((start, end), (0, 524287));
            } else {
                // `findAndParseCuesNearFileEnd`: the tail probe starts after the initial probe.
                assert_eq!((start, end), (524_288, data.len() - 1));
            }
            write!(stream,"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",data.len(),end-start+1).unwrap();
            stream.write_all(&data[start..=end]).unwrap();
        }
    });
    let result = tokio::task::spawn_blocking(move || {
        align_source(
            &url,
            &[
                ("X-Fixture".into(), "playback".into()),
                ("Range".into(), "bytes=1-2".into()),
            ],
            subtitles().as_bytes(),
            Preferences::default(),
        )
    })
    .await
    .unwrap();
    assert_eq!(result.0, Status::Synced);
    server.join().unwrap();
}

#[tokio::test]
async fn mismatched_or_unusable_http_responses_report_no_reference() {
    let _index = http_index_lock().await;
    // The subtitle loads; only the reference cannot be read (`NO_USABLE_REFERENCE` -> `NoReference`).
    for status in ["200 OK", "206 Partial Content\r\nContent-Range: bytes 1-3/4"] {
        let socket = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/play", socket.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut stream, _) = socket.accept().unwrap();
            let _ = BufReader::new(&stream)
                .lines()
                .map(Result::unwrap)
                .take_while(|line| !line.is_empty())
                .count();
            write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Length: 3\r\nConnection: close\r\n\r\nbad"
            )
            .unwrap();
        });
        let result = tokio::task::spawn_blocking(move || {
            align_source(&url, &[], subtitles().as_bytes(), Preferences::default())
        })
        .await
        .unwrap();
        assert_eq!(result, (Status::NoReference, None));
        server.join().unwrap();
    }
}

fn seek(id: &[u8], position: u32) -> Vec<u8> {
    element(
        &[0x4d, 0xbb],
        &[
            element(&[0x53, 0xab], id),
            element(&[0x53, 0xac], &position.to_be_bytes()),
        ]
        .concat(),
    )
}

/// Two chained SeekHeads, a forced track, a PGS track and a full track without CueDuration.
fn multi_track_fixture() -> Vec<u8> {
    let tracks = element(
        &[0x16, 0x54, 0xae, 0x6b],
        &[
            track(3, b"S_TEXT/UTF8", &[element(&[0x55, 0xaa], &[1])]),
            track(4, b"S_HDMV/PGS", &[]),
            track(5, b"S_TEXT/UTF8", &[element(&[0x53, 0x6e], b"English")]),
        ]
        .concat(),
    );
    let mut cues = Vec::new();
    for (index, start) in long_starts().iter().enumerate() {
        let mut positions = vec![element(&[0xb7], &element(&[0xf7], &[5]))];
        if index % 3 == 0 {
            positions.push(element(
                &[0xb7],
                &[element(&[0xf7], &[3]), element(&[0xb2], &500u32.to_be_bytes())].concat(),
            ));
            positions.push(element(&[0xb7], &element(&[0xf7], &[4])));
        }
        let time = element(&[0xb3], &(start + 2000).to_be_bytes());
        cues.extend(element(&[0xbb], &[time, positions.concat()].concat()));
    }
    let cues = element(&[0x1c, 0x53, 0xbb, 0x6b], &cues);
    let cluster = element(&[0x1f, 0x43, 0xb6, 0x75], &vec![0; 4096]);
    // Layout: SeekHead(Tracks, SeekHead2) | Tracks | Cluster | SeekHead2(Cues) | Cues.
    let head_len = element(
        &[0x11, 0x4d, 0x9b, 0x74],
        &[
            seek(&[0x16, 0x54, 0xae, 0x6b], 0),
            seek(&[0x11, 0x4d, 0x9b, 0x74], 0),
        ]
        .concat(),
    )
    .len() as u32;
    let second_at = head_len + tracks.len() as u32 + cluster.len() as u32;
    let second_len = element(&[0x11, 0x4d, 0x9b, 0x74], &seek(&[0x1c, 0x53, 0xbb, 0x6b], 0)).len() as u32;
    let head = element(
        &[0x11, 0x4d, 0x9b, 0x74],
        &[
            seek(&[0x16, 0x54, 0xae, 0x6b], head_len),
            seek(&[0x11, 0x4d, 0x9b, 0x74], second_at),
        ]
        .concat(),
    );
    let second = element(
        &[0x11, 0x4d, 0x9b, 0x74],
        &seek(&[0x1c, 0x53, 0xbb, 0x6b], second_at + second_len),
    );
    let contents = [head, tracks, cluster, second, cues].concat();
    [
        element(&[0x1a, 0x45, 0xdf, 0xa3], &[]),
        element(&[0x18, 0x53, 0x80, 0x67], &contents),
    ]
    .concat()
}

#[test]
fn local_mkv_ranks_full_track_and_estimates_missing_durations() {
    let path = std::env::temp_dir().join(format!("nuvio-reference-multi-{}.mkv", std::process::id()));
    std::fs::write(&path, multi_track_fixture()).unwrap();
    let starts = long_starts();
    let subtitles: String = starts
        .iter()
        .enumerate()
        .map(|(index, start)| {
            format!(
                "{index}\n{} --> {}\nText\n\n",
                stamp(start + 3_000),
                stamp(start + 6_800)
            )
        })
        .collect();
    let result = align_source(
        path.to_str().unwrap(),
        &[],
        subtitles.as_bytes(),
        Preferences::default(),
    );
    std::fs::remove_file(path).unwrap();
    assert_eq!(result.0, Status::Synced);
    let text = String::from_utf8(result.1.unwrap()).unwrap();
    let (first, last) = (starts[0] + 2_000, starts[59] + 2_000);
    assert!(
        text.starts_with(&format!("0\n{} --> {}", stamp(first), stamp(first + 3_800))),
        "{text}"
    );
    assert!(text.contains(&format!("{} --> {}", stamp(last), stamp(last + 3_800))));
}

fn mp4_int(value: i64) -> [u8; 4] {
    (value as i32).to_be_bytes()
}

fn mp4_box(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len() + 8);
    out.extend_from_slice(&((payload.len() + 8) as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(payload);
    out
}

fn mp4_full(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut payload = vec![0, 0, 0, 0];
    payload.extend_from_slice(body);
    mp4_box(kind, &payload)
}

fn mp4_short(value: i64) -> [u8; 2] {
    (value as i16).to_be_bytes()
}

/// One `tx3g` track whose cues are 3.8 s samples separated by 2-byte gap samples, followed by a
/// trailing `moov` after a large `mdat`.
fn mp4_fixture(mdat_bytes: usize) -> Vec<u8> {
    let starts = mp4_starts();
    let count = starts.len();
    let mut durations: Vec<i64> = Vec::new();
    let mut sizes: Vec<i64> = Vec::new();
    for (index, start) in starts.iter().enumerate() {
        durations.push(3_800);
        sizes.push(20);
        if index + 1 < count {
            durations.push(i64::from(starts[index + 1] - start) - 3_800);
            sizes.push(2);
        }
    }
    let sample_count = durations.len();

    let mut tkhd_body = Vec::new();
    tkhd_body.extend_from_slice(&mp4_int(0));
    tkhd_body.extend_from_slice(&mp4_int(0));
    tkhd_body.extend_from_slice(&mp4_int(1));
    tkhd_body.extend_from_slice(&mp4_int(0));
    tkhd_body.extend_from_slice(&mp4_int(1_000));
    tkhd_body.extend_from_slice(&[0; 60]);
    let tkhd = mp4_full(b"tkhd", &tkhd_body);

    // "eng" packed into the 15-bit mdhd language field.
    let packed = (i64::from(b'e' - 0x60) << 10) | (i64::from(b'n' - 0x60) << 5) | i64::from(b'g' - 0x60);
    let mut mdhd_body = Vec::new();
    mdhd_body.extend_from_slice(&mp4_int(0));
    mdhd_body.extend_from_slice(&mp4_int(0));
    mdhd_body.extend_from_slice(&mp4_int(1_000));
    mdhd_body.extend_from_slice(&mp4_int(0));
    mdhd_body.extend_from_slice(&mp4_short(packed));
    mdhd_body.extend_from_slice(&mp4_short(0));
    let mdhd = mp4_full(b"mdhd", &mdhd_body);

    let mut hdlr_body = Vec::new();
    hdlr_body.extend_from_slice(&mp4_int(0));
    hdlr_body.extend_from_slice(b"text");
    hdlr_body.extend_from_slice(&[0; 13]);
    let hdlr = mp4_full(b"hdlr", &hdlr_body);

    let mut stsd_body = Vec::new();
    stsd_body.extend_from_slice(&mp4_int(1));
    stsd_body.extend_from_slice(&mp4_box(b"tx3g", &[0; 16]));
    let stsd = mp4_full(b"stsd", &stsd_body);

    let mut stts_body = Vec::new();
    stts_body.extend_from_slice(&mp4_int(sample_count as i64));
    for duration in &durations {
        stts_body.extend_from_slice(&mp4_int(1));
        stts_body.extend_from_slice(&mp4_int(*duration));
    }
    let stts = mp4_full(b"stts", &stts_body);

    let mut stsc_body = Vec::new();
    stsc_body.extend_from_slice(&mp4_int(1));
    stsc_body.extend_from_slice(&mp4_int(1));
    stsc_body.extend_from_slice(&mp4_int(sample_count as i64));
    stsc_body.extend_from_slice(&mp4_int(1));
    let stsc = mp4_full(b"stsc", &stsc_body);

    let mut stsz_body = Vec::new();
    stsz_body.extend_from_slice(&mp4_int(0));
    stsz_body.extend_from_slice(&mp4_int(sample_count as i64));
    for size in &sizes {
        stsz_body.extend_from_slice(&mp4_int(*size));
    }
    let stsz = mp4_full(b"stsz", &stsz_body);

    let mut stco_body = Vec::new();
    stco_body.extend_from_slice(&mp4_int(1));
    stco_body.extend_from_slice(&mp4_int(32));
    let stco = mp4_full(b"stco", &stco_body);

    let stbl = mp4_box(b"stbl", &[stsd, stts, stsc, stsz, stco].concat());
    let minf = mp4_box(b"minf", &stbl);
    let mdia = mp4_box(b"mdia", &[mdhd, hdlr, minf].concat());
    let trak = mp4_box(b"trak", &[tkhd, mdia].concat());

    let mut mvhd_body = Vec::new();
    mvhd_body.extend_from_slice(&mp4_int(0));
    mvhd_body.extend_from_slice(&mp4_int(0));
    mvhd_body.extend_from_slice(&mp4_int(1_000));
    mvhd_body.extend_from_slice(&mp4_int(0));
    mvhd_body.extend_from_slice(&[0; 80]);
    let mvhd = mp4_full(b"mvhd", &mvhd_body);

    let moov = mp4_box(b"moov", &[mvhd, trak].concat());
    let ftyp = mp4_box(b"ftyp", b"isom\x00\x00\x02\x00isom");
    let mdat = mp4_box(b"mdat", &vec![0u8; mdat_bytes]);
    [ftyp, mdat, moov].concat()
}

/// The sample starts of the MP4 fixture: the first sample starts at zero, so the reference
/// timeline is `long_starts()` shifted by its first value.
fn mp4_starts() -> Vec<u32> {
    let starts = long_starts();
    let base = starts[0];
    starts.iter().map(|start| start - base).collect()
}

fn mp4_subtitles() -> String {
    let starts = mp4_starts();
    starts
        .iter()
        .enumerate()
        .map(|(index, start)| {
            format!(
                "{index}\n{} --> {}\nText\n\n",
                stamp(start + 2_000),
                stamp(start + 5_800)
            )
        })
        .collect()
}

#[test]
fn local_mp4_uses_the_trailing_moov_sample_table() {
    let path = std::env::temp_dir().join(format!("nuvio-reference-{}.mp4", std::process::id()));
    std::fs::write(&path, mp4_fixture(300_000)).unwrap();
    let starts = mp4_starts();
    let result = align_source(
        path.to_str().unwrap(),
        &[],
        mp4_subtitles().as_bytes(),
        Preferences::default(),
    );
    std::fs::remove_file(path).unwrap();
    assert_eq!(result.0, Status::Synced);
    let text = String::from_utf8(result.1.unwrap()).unwrap();
    assert!(
        text.starts_with(&format!(
            "0\n{} --> {}",
            stamp(starts[0]),
            stamp(starts[0] + 3_800)
        )),
        "{text}"
    );
    assert!(text.contains(&format!(
        "{} --> {}",
        stamp(starts[59]),
        stamp(starts[59] + 3_800)
    )));
}

#[tokio::test]
async fn remote_mp4_fetches_the_moov_after_the_mdat() {
    let _index = http_index_lock().await;
    let data = mp4_fixture(1024 * 1024);
    let total = data.len();
    let socket = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/movie.mp4", socket.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        for request in 0..2 {
            let (mut stream, _) = socket.accept().unwrap();
            let headers = BufReader::new(&stream)
                .lines()
                .map(Result::unwrap)
                .take_while(|line| !line.is_empty())
                .collect::<Vec<_>>()
                .join("\n")
                .to_ascii_lowercase();
            let range = headers
                .lines()
                .find_map(|line| line.strip_prefix("range: bytes="))
                .unwrap();
            let (start, end) = range.split_once('-').unwrap();
            let start = start.parse::<usize>().unwrap();
            let end = end.parse::<usize>().unwrap().min(total - 1);
            if request == 0 {
                assert_eq!((start, end), (0, 524_287));
            } else {
                assert!(start > 1_024 * 1_024);
                assert_eq!(end, total - 1);
            }
            write!(
                stream,
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{total}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                end - start + 1
            )
            .unwrap();
            stream.write_all(&data[start..=end]).unwrap();
        }
    });
    let result = tokio::task::spawn_blocking(move || {
        align_source(&url, &[], mp4_subtitles().as_bytes(), Preferences::default())
    })
    .await
    .unwrap();
    assert_eq!(result.0, Status::Synced);
    server.join().unwrap();
}

#[tokio::test]
async fn remote_mkv_follows_redirects_and_accepts_200_at_zero() {
    let _index = http_index_lock().await;
    let data = fixture();
    let total = data.len();
    let socket = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = socket.local_addr().unwrap();
    let url = format!("http://{addr}/play");
    let server = std::thread::spawn(move || {
        for request in 0..3 {
            let (mut stream, _) = socket.accept().unwrap();
            let headers = BufReader::new(&stream)
                .lines()
                .map(Result::unwrap)
                .take_while(|line| !line.is_empty())
                .collect::<Vec<_>>()
                .join("\n")
                .to_ascii_lowercase();
            if request == 0 {
                write!(
                    stream,
                    "HTTP/1.1 302 Found\r\nLocation: http://{addr}/real\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                )
                .unwrap();
                continue;
            }
            let range = headers
                .lines()
                .find_map(|line| line.strip_prefix("range: bytes="))
                .unwrap();
            let (start, end) = range.split_once('-').unwrap();
            let start = start.parse::<usize>().unwrap();
            let end = end.parse::<usize>().unwrap().min(total - 1);
            if request == 1 {
                assert_eq!(start, 0);
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n"
                )
                .unwrap();
                let _ = stream.write_all(&data);
            } else {
                assert_eq!(start, 524_288);
                write!(
                    stream,
                    "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{total}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    end - start + 1
                )
                .unwrap();
                stream.write_all(&data[start..=end]).unwrap();
            }
        }
    });
    let result = tokio::task::spawn_blocking(move || {
        align_source(&url, &[], subtitles().as_bytes(), Preferences::default())
    })
    .await
    .unwrap();
    assert_eq!(result.0, Status::Synced);
    server.join().unwrap();
}

/// Cues before the cluster keeps the complete index inside the first 512 KiB probe.
fn small_fixture_with_cues_first() -> Vec<u8> {
    let tracks = element(&[0x16, 0x54, 0xae, 0x6b], &track(2, b"S_TEXT/UTF8", &[]));
    let mut cues = Vec::new();
    for (index, start) in STARTS.iter().enumerate() {
        let time = element(&[0xb3], &start.to_be_bytes());
        let position = element(
            &[0xb7],
            &[
                element(&[0xf7], &[2]),
                element(&[0xb2], &duration(index).to_be_bytes()),
            ]
            .concat(),
        );
        cues.extend(element(&[0xbb], &[time, position].concat()));
    }
    let contents = [
        element(&[0x15, 0x49, 0xa9, 0x66], &[]),
        tracks,
        element(&[0x1c, 0x53, 0xbb, 0x6b], &cues),
        element(&[0x1f, 0x43, 0xb6, 0x75], &vec![0; 200_000]),
    ]
    .concat();
    let file = [
        element(&[0x1a, 0x45, 0xdf, 0xa3], &[]),
        element(&[0x18, 0x53, 0x80, 0x67], &contents),
    ]
    .concat();
    assert!(file.len() < 512 * 1024);
    file
}

#[test]
fn mkv_tracks_without_cue_entries_report_no_reference() {
    let tracks = element(&[0x16, 0x54, 0xae, 0x6b], &track(2, b"S_TEXT/UTF8", &[]));
    let contents = [
        element(&[0x15, 0x49, 0xa9, 0x66], &[]),
        tracks,
        element(&[0x1c, 0x53, 0xbb, 0x6b], &[]),
        element(&[0x1f, 0x43, 0xb6, 0x75], &vec![0; 1_000]),
    ]
    .concat();
    let file = [
        element(&[0x1a, 0x45, 0xdf, 0xa3], &[]),
        element(&[0x18, 0x53, 0x80, 0x67], &contents),
    ]
    .concat();
    let path = std::env::temp_dir().join(format!("nuvio-reference-no-cues-{}.mkv", std::process::id()));
    std::fs::write(&path, file).unwrap();
    let result = align_source(
        path.to_str().unwrap(),
        &[],
        subtitles().as_bytes(),
        Preferences::default(),
    );
    std::fs::remove_file(path).unwrap();
    assert_eq!(result, (Status::NoReference, None));
}

#[test]
fn mkv_cues_for_non_subtitle_tracks_report_no_reference() {
    // Cue points reference track 1, which is not a subtitle track, so subtitle track 2 has no
    // cue entries (`matroska-cues-no-subtitle-entries`) and the loader reports `NoReference`.
    let tracks = element(&[0x16, 0x54, 0xae, 0x6b], &track(2, b"S_TEXT/UTF8", &[]));
    let mut cues = Vec::new();
    for start in STARTS.iter() {
        let time = element(&[0xb3], &start.to_be_bytes());
        let position = element(&[0xb7], &[element(&[0xf7], &[1])].concat());
        cues.extend(element(&[0xbb], &[time, position].concat()));
    }
    let contents = [
        element(&[0x15, 0x49, 0xa9, 0x66], &[]),
        tracks,
        element(&[0x1c, 0x53, 0xbb, 0x6b], &cues),
        element(&[0x1f, 0x43, 0xb6, 0x75], &vec![0; 1_000]),
    ]
    .concat();
    let file = [
        element(&[0x1a, 0x45, 0xdf, 0xa3], &[]),
        element(&[0x18, 0x53, 0x80, 0x67], &contents),
    ]
    .concat();
    let path = std::env::temp_dir().join(format!(
        "nuvio-reference-non-subtitle-cues-{}.mkv",
        std::process::id()
    ));
    std::fs::write(&path, file).unwrap();
    let result = align_source(
        path.to_str().unwrap(),
        &[],
        subtitles().as_bytes(),
        Preferences::default(),
    );
    std::fs::remove_file(path).unwrap();
    assert_eq!(result, (Status::NoReference, None));
}

#[tokio::test]
async fn remote_mkv_without_total_length_aligns() {
    let _index = http_index_lock().await;
    let data = small_fixture_with_cues_first();
    let total = data.len();
    for partial in [false, true] {
        let data = data.clone();
        let socket = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/play", socket.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut stream, _) = socket.accept().unwrap();
            let headers = BufReader::new(&stream)
                .lines()
                .map(Result::unwrap)
                .take_while(|line| !line.is_empty())
                .collect::<Vec<_>>()
                .join("\n")
                .to_ascii_lowercase();
            assert!(headers.contains("range: bytes=0-524287"));
            let head = if partial {
                format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-{}/*\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n",
                    total - 1
                )
            } else {
                // No `Content-Length`: the body is delimited by the closed connection.
                "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n".to_string()
            };
            write!(stream, "{head}").unwrap();
            stream.write_all(&data).unwrap();
        });
        let result = tokio::task::spawn_blocking(move || {
            align_source(&url, &[], subtitles().as_bytes(), Preferences::default())
        })
        .await
        .unwrap();
        assert_eq!(result.0, Status::Synced, "partial={partial}");
        server.join().unwrap();
    }
}

#[tokio::test]
async fn remote_mkv_seekhead_cues_align_without_total_length() {
    let _index = http_index_lock().await;
    // Cues are reachable only through the SeekHead chain; an unknown total must not stop the
    // SeekHead/initial-position MKV load (only the 4 MiB tail probe is skipped).
    let data = multi_track_fixture();
    let starts = long_starts();
    let subtitles: String = starts
        .iter()
        .enumerate()
        .map(|(index, start)| {
            format!(
                "{index}\n{} --> {}\nText\n\n",
                stamp(start + 3_000),
                stamp(start + 6_800)
            )
        })
        .collect();
    for partial in [false, true] {
        let data = data.clone();
        let subtitles = subtitles.clone();
        let socket = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/play", socket.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut stream, _) = socket.accept().unwrap();
            let headers = BufReader::new(&stream)
                .lines()
                .map(Result::unwrap)
                .take_while(|line| !line.is_empty())
                .collect::<Vec<_>>()
                .join("\n")
                .to_ascii_lowercase();
            assert!(headers.contains("range: bytes=0-524287"));
            let head = if partial {
                format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-{}/*\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    data.len() - 1,
                    data.len()
                )
            } else {
                "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n".to_string()
            };
            write!(stream, "{head}").unwrap();
            stream.write_all(&data).unwrap();
        });
        let result = tokio::task::spawn_blocking(move || {
            align_source(&url, &[], subtitles.as_bytes(), Preferences::default())
        })
        .await
        .unwrap();
        assert_eq!(result.0, Status::Synced, "partial={partial}");
        server.join().unwrap();
    }
}

/// (path, lower-cased headers) of each request a [`route_server`] answered.
type RequestLog = std::sync::Arc<std::sync::Mutex<Vec<(String, String)>>>;

/// Serves `routes` (path -> status, body) on parallel connections and records each request's
/// path and lower-cased headers.
fn route_server(routes: Vec<(&'static str, u16, String)>) -> (String, RequestLog) {
    use std::sync::{Arc, Mutex};
    let socket = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", socket.local_addr().unwrap());
    let log = Arc::new(Mutex::new(Vec::new()));
    let seen = log.clone();
    let routes = Arc::new(routes);
    std::thread::spawn(move || {
        for stream in socket.incoming() {
            let Ok(mut stream) = stream else { break };
            let routes = routes.clone();
            let seen = seen.clone();
            std::thread::spawn(move || {
                let lines = BufReader::new(&stream)
                    .lines()
                    .map_while(Result::ok)
                    .take_while(|line| !line.is_empty())
                    .collect::<Vec<_>>();
                let path = lines
                    .first()
                    .and_then(|line| line.split(' ').nth(1))
                    .unwrap_or_default()
                    .to_string();
                seen.lock()
                    .unwrap()
                    .push((path.clone(), lines[1..].join("\n").to_ascii_lowercase()));
                let (status, body) = routes
                    .iter()
                    .find(|route| route.0 == path)
                    .map_or((404, String::new()), |route| (route.1, route.2.clone()));
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            });
        }
    });
    (base, log)
}

/// `findTimelineRetime` waits for the candidate provider while it is still filling
/// (`FALLBACK_CANDIDATE_POLL_MS` / `FALLBACK_CANDIDATE_WAIT_MS`, `AutomaticSubtitleSync.kt:
/// 424-459`) and downloads alternatives with empty headers (`AutomaticSubtitleSync.kt:334, 490,
/// 674`).
#[tokio::test]
async fn timeline_search_polls_the_provider_and_downloads_alternatives_without_headers() {
    use nuvio_player::autosync::{
        AutoSyncSubtitleCandidate, CancelToken, TimelineRequest, find_timeline_retime,
    };
    use std::sync::Arc;
    use std::time::{Duration, Instant};
    let path = std::env::temp_dir().join(format!("nuvio-pipeline-{}.mkv", std::process::id()));
    let _ = std::fs::remove_file(&path);
    std::fs::write(&path, fixture()).unwrap();
    let (base, log) = route_server(vec![("/alt.srt", 200, subtitles())]);
    let selected_url = format!("{base}/selected.srt");
    let alt_url = format!("{base}/alt.srt");
    let started = Instant::now();
    let late = alt_url.clone();
    let provider: nuvio_player::autosync::CandidateProvider = Arc::new(move || {
        if started.elapsed() < Duration::from_millis(600) {
            return Vec::new();
        }
        vec![AutoSyncSubtitleCandidate {
            url: late.clone(),
            language: "en".into(),
            name: None,
            headers: vec![("X-Candidate".into(), "yes".into())],
        }]
    });
    let request = TimelineRequest {
        source: path.to_string_lossy().into_owned(),
        source_headers: Vec::new(),
        selected_url: selected_url.clone(),
        selected_headers: vec![("X-Selected".into(), "yes".into())],
        preferred_language: Some("en".into()),
        alternatives: Vec::new(),
        provider: Some(provider),
        aggressive: true,
    };
    let client = nuvio_net::HttpClient::new(Default::default()).unwrap();
    let result = tokio::task::spawn_blocking(move || {
        find_timeline_retime(&client, test_runtime(), &request, &CancelToken::new())
    })
    .await
    .unwrap();
    let _ = std::fs::remove_file(&path);
    let resolved = result.unwrap_or_else(|outcome| panic!("no timeline: {outcome:?}"));
    assert_eq!(resolved.subtitle_url, alt_url);
    assert!(resolved.subtitle_headers.is_empty());
    let log = log.lock().unwrap();
    let selected = log
        .iter()
        .find(|entry| entry.0 == "/selected.srt")
        .expect("selected request");
    assert!(selected.1.contains("x-selected: yes"));
    let alt = log
        .iter()
        .find(|entry| entry.0 == "/alt.srt")
        .expect("alternative request");
    assert!(
        !alt.1.contains("x-selected") && !alt.1.contains("x-candidate"),
        "{}",
        alt.1
    );
}

/// Upstream `EmbeddedSubtitleTimelineLoader.load` keeps the last two indexed timelines per source
/// and headers (`EmbeddedSubtitleTimelineLoader.kt:62-63, 110-176`), so a second AutoSync run on
/// the same source issues no new range requests.
#[tokio::test]
async fn second_run_on_same_source_reuses_the_indexed_timeline() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let _index = http_index_lock().await;
    let socket = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/play", socket.local_addr().unwrap());
    let count = Arc::new(AtomicUsize::new(0));
    let served = count.clone();
    std::thread::spawn(move || {
        let data = fixture();
        for stream in socket.incoming() {
            let Ok(mut stream) = stream else { break };
            let headers = BufReader::new(&stream)
                .lines()
                .map(Result::unwrap)
                .take_while(|line| !line.is_empty())
                .collect::<Vec<_>>()
                .join("\n")
                .to_ascii_lowercase();
            served.fetch_add(1, Ordering::SeqCst);
            let range = headers
                .lines()
                .find_map(|line| line.strip_prefix("range: bytes="))
                .unwrap();
            let (start, end) = range.split_once('-').unwrap();
            let start = start.parse::<usize>().unwrap();
            let end = end.parse::<usize>().unwrap().min(data.len() - 1);
            write!(
                stream,
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                data.len(),
                end - start + 1
            )
            .unwrap();
            stream.write_all(&data[start..=end]).unwrap();
        }
    });
    let first_url = url.clone();
    let first = tokio::task::spawn_blocking(move || {
        align_source(&first_url, &[], subtitles().as_bytes(), Preferences::default())
    })
    .await
    .unwrap();
    let after_first = count.load(Ordering::SeqCst);
    let second = tokio::task::spawn_blocking(move || {
        align_source(&url, &[], subtitles().as_bytes(), Preferences::default())
    })
    .await
    .unwrap();
    let after_second = count.load(Ordering::SeqCst);
    assert_eq!(first.0, Status::Synced);
    assert_eq!(second.0, Status::Synced);
    assert_eq!(after_first, 2, "the first run reads the probe and the Cues");
    assert_eq!(
        after_second, after_first,
        "the second run reuses the cached index"
    );
}

/// `AutoSyncMpvCoordinator.cancel` cancels the job: a search waiting for the candidate provider
/// (up to 10 s) stops at its next check instead.
#[tokio::test]
async fn cancelled_timeline_search_stops_waiting() {
    use nuvio_player::autosync::{CancelToken, TimelineRequest, find_timeline_retime};
    use std::sync::Arc;
    use std::time::{Duration, Instant};
    let path = std::env::temp_dir().join(format!("nuvio-pipeline-cancel-{}.mkv", std::process::id()));
    let _ = std::fs::remove_file(&path);
    std::fs::write(&path, fixture()).unwrap();
    let (base, _log) = route_server(Vec::new());
    let request = TimelineRequest {
        source: path.to_string_lossy().into_owned(),
        source_headers: Vec::new(),
        selected_url: format!("{base}/missing.srt"),
        selected_headers: Vec::new(),
        preferred_language: Some("en".into()),
        alternatives: Vec::new(),
        provider: Some(Arc::new(Vec::new)),
        aggressive: true,
    };
    let token = CancelToken::new();
    let canceller = token.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(500));
        canceller.cancel();
    });
    let client = nuvio_net::HttpClient::new(Default::default()).unwrap();
    let started = Instant::now();
    let result =
        tokio::task::spawn_blocking(move || find_timeline_retime(&client, test_runtime(), &request, &token))
            .await
            .unwrap();
    let elapsed = started.elapsed();
    let _ = std::fs::remove_file(&path);
    assert!(result.is_err());
    assert!(elapsed < Duration::from_secs(4), "stopped after {elapsed:?}");
}
