//! What the calendar's page reads of the profile. The dates themselves, and when they are read
//! again, are up to `nuvio-gpui-tracking`.
use super::{Data, Result};
use nuvio_trackers::calendar::{CalendarUiState, CalendarViewMode};

pub struct CalendarData {
    pub state: CalendarUiState,
    /// Different once other series are followed.
    pub followed: String,
    pub mode: CalendarViewMode,
}

impl Data {
    pub fn native_calendar(&self) -> Result<CalendarData> {
        let schedule = self.tracking().schedule();
        let schedule = schedule.ok_or("The stored calendar could not be read.")?;
        Ok(CalendarData {
            state: schedule.state,
            followed: schedule.followed,
            mode: self.tracking().calendar_mode(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nuvio_trackers::calendar::iso_utc_timestamp;
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        sync::Arc,
        time::{Duration, Instant},
    };

    fn follow(data: &Data) {
        let series = nuvio_core::library::LibraryItem {
            id: "tt1200001".into(),
            kind: "series".into(),
            name: "Fixture series".into(),
            ..Default::default()
        };
        data.db.upsert_library_item(data.profile, &series).unwrap();
    }

    /// An addon that knows the series, with an episode that airs tomorrow.
    fn provider(data: &Data) {
        let sock = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", sock.local_addr().unwrap());
        let release = iso_utc_timestamp(crate::services::now() + 24 * 60 * 60 * 1000);
        let manifest = r#"{"id":"fixture.series","name":"Fixture schedules","version":"1.0.0","types":["series"],"resources":["meta"]}"#;
        let manifest = nuvio_addons::parse_manifest(&format!("{base}/manifest.json"), manifest).unwrap();
        data.addons().install_inspected(manifest, true).unwrap();
        let videos = serde_json::json!([{
            "id": "tt1200001:1:2", "title": "A new episode", "season": 1, "episode": 2, "released": release,
        }]);
        let response = serde_json::json!({"meta": {
            "id": "tt1200001", "type": "series", "name": "Fixture series", "videos": videos,
        }});
        let response = response.to_string();
        std::thread::spawn(move || {
            for client in sock.incoming() {
                let mut client = client.unwrap();
                client.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
                let mut lines = BufReader::new(&client).lines();
                while lines
                    .next()
                    .is_some_and(|line| line.is_ok_and(|line| !line.is_empty()))
                {}
                let head = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close";
                let length = response.len();
                let _ = write!(client, "{head}\r\nContent-Length: {length}\r\n\r\n{response}");
            }
        });
    }

    #[tokio::test]
    async fn a_followed_series_gets_its_dates_in_the_profile_that_follows_it() {
        let db = Arc::new(nuvio_storage::Database::open_in_memory().unwrap());
        let other = Data::new(db.clone(), 5, 1).unwrap();
        let untouched = other.native_calendar().unwrap();
        assert!(untouched.followed.is_empty() && untouched.state.days.is_empty());
        let data = Data::new(db, 6, 1).unwrap();
        follow(&data);
        provider(&data);
        assert_eq!(data.native_calendar().unwrap().followed, "tt1200001");
        let started = Instant::now();
        let found = loop {
            // Another test may open a profile meanwhile, and the process keeps one calendar.
            data.tracking().refresh_schedule(None);
            tokio::time::sleep(Duration::from_millis(60)).await;
            let now = data.native_calendar().unwrap();
            if !now.state.days.is_empty() {
                break now;
            }
            assert!(started.elapsed() < Duration::from_secs(12));
        };
        let mut entries = found.state.days.iter().flat_map(|day| &day.entries);
        let entry = entries.next().unwrap();
        assert_eq!(entry.episode.title.as_deref(), Some("A new episode"));
        data.tracking().set_calendar_mode(CalendarViewMode::Agenda);
        let kept = data.native_calendar().unwrap();
        assert_eq!(kept.mode, CalendarViewMode::Agenda);
        assert_eq!(other.tracking().calendar_mode(), CalendarViewMode::Month);
    }
}
