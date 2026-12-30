//! Tune connections (`UsenetProviderTuneDialog.svelte`): measures a saved provider and offers the
//! port and the connections that were fastest. A run can use some gigabytes, which the dialog says
//! before it starts, and nothing is saved until the user applies it.
use super::*;
use nuvio_engines::usenet::{
    nntp::tester::UsenetProviderTestResult,
    tuning::{TuneFailure, TuneOutcome, TuneReading, TuneResult},
};
use nuvio_gpui_tracking::{TunePhase, TuneProgress};
use std::sync::atomic::{AtomicU64, Ordering};

pub(super) struct Tune {
    provider: String,
    /// The number of the run that is measuring.
    run: Option<u64>,
    stopped: bool,
    outcome: Option<TuneOutcome>,
}
impl Drop for Tune {
    fn drop(&mut self) {
        if let Some(run) = self.run {
            nuvio_gpui_tracking::stop_tuning(run);
        }
    }
}

pub(super) fn open(v: &mut Player, provider: String, cx: &mut Context<Player>) {
    v.app().native_settings.usenet.tune = Some(Tune {
        provider,
        run: None,
        stopped: false,
        outcome: None,
    });
    v.ask_until(shown, |v, _| v.app().native_settings.usenet.tune = None, cx);
}

fn start(v: &mut Player, cx: &mut Context<Player>) {
    static RUNS: AtomicU64 = AtomicU64::new(1);
    let a = v.app();
    let Some(data) = a.data.clone() else { return };
    let Some(tune) = &mut a.native_settings.usenet.tune else {
        return;
    };
    let run = RUNS.fetch_add(1, Ordering::Relaxed);
    if let Some(before) = tune.run.replace(run) {
        nuvio_gpui_tracking::stop_tuning(before);
    }
    (tune.stopped, tune.outcome) = (false, None);
    let provider = tune.provider.clone();
    let measured = rt().spawn(async move { data.tracking().usenet().tune(&provider, run).await });
    cx.spawn(async move |this, cx| {
        let outcome = match measured.await {
            // It was stopped.
            Ok(Ok(None)) => return,
            Ok(Ok(Some(outcome))) => outcome,
            Ok(Err(_)) | Err(_) => TuneOutcome::failed(TuneFailure::Connect),
        };
        let _ = this.update(cx, |v, cx| {
            let tune = v
                .desktop
                .as_mut()
                .and_then(|a| a.native_settings.usenet.tune.as_mut());
            if let Some(tune) = tune.filter(|tune| tune.run == Some(run)) {
                tune.run = None;
                tune.outcome = Some(outcome);
                cx.notify();
            }
        });
    })
    .detach();
    cx.notify();
}
/// Whether there was a run to stop.
pub(super) fn stop(v: &mut Player, cx: &mut Context<Player>) -> bool {
    let Some(tune) = &mut v.app().native_settings.usenet.tune else {
        return false;
    };
    let Some(run) = tune.run.take() else { return false };
    nuvio_gpui_tracking::stop_tuning(run);
    tune.stopped = true;
    cx.notify();
    true
}

fn apply(v: &mut Player, cx: &mut Context<Player>) {
    let a = v.app();
    let ui = &a.native_settings.usenet;
    let Some(Tune {
        provider,
        outcome: Some(TuneOutcome::Success { result }),
        ..
    }) = &ui.tune
    else {
        return;
    };
    let saved = ui.saved.as_ref().map(|saved| &saved.sources.providers);
    let Some(known) = saved.and_then(|all| all.iter().find(|one| one.id == *provider)) else {
        return;
    };
    let tuned = UsenetProvider {
        port: result.port,
        tls: result.tls,
        connections: result.connections,
        ..known.clone()
    };
    let new = tuned.clone();
    let put = move |config: &mut UsenetSourceConfiguration| {
        if let Some(one) = config.providers.iter_mut().find(|one| one.id == new.id) {
            *one = new;
        }
    };
    let then = move |v: &mut Player, done: Result<()>, cx: &mut Context<Player>| {
        if done.is_ok() {
            sources::applied(v, &tuned, cx);
        }
        if v.app().native_settings.usenet.tune.is_some() {
            v.drop_setting_dialog(cx);
        }
    };
    v.change_usenet(put, then, cx);
}

/// Whether the measured settings are others than the saved ones.
fn changes(result: &TuneResult, saved: &UsenetProvider) -> bool {
    (result.port, result.tls, result.connections) != (saved.port, saved.tls, saved.connections)
}
fn mbps(value: f64) -> String {
    let value = if value.is_finite() { value.round() } else { 0. };
    format!("{value:.0}")
}
/// `dataSize`: megabytes, or gigabytes once there are a thousand.
fn data_size(bytes: i64) -> String {
    let mb = bytes as f64 / 1_000_000.;
    if mb >= 1000. {
        format!("{} GB", measured::decimal(mb / 1000., 2))
    } else {
        format!("{} MB", measured::decimal(mb, 0))
    }
}
/// The average speed of the fewest connections near the best, on the chosen port.
fn fastest(result: &TuneResult) -> f64 {
    let same = result.readings.iter().filter(|one| {
        (one.port, one.tls, one.connections) == (result.port, result.tls, result.fastest_connections)
    });
    let same: Vec<_> = same.map(|one| one.mbps).collect();
    same.iter().sum::<f64>() / same.len() as f64
}
fn progress_text(now: Option<&TuneProgress>, cx: &gpui::App) -> String {
    let Some(now) = now else {
        return say(cx, "usenet_provider_tune_preparing").to_owned();
    };
    let connections = Arg::Number(now.connections);
    match now.phase {
        TunePhase::Limit => fill(cx, "usenet_provider_tune_limit_running", &[connections]),
        TunePhase::Port => fill(
            cx,
            "usenet_provider_tune_port_running",
            &[Arg::Number(now.port), connections],
        ),
        TunePhase::Connections => fill(cx, "usenet_provider_tune_connections_running", &[connections]),
    }
}
fn failure_text(reason: TuneFailure, connect: Option<UsenetProviderTestResult>) -> &'static str {
    match reason {
        TuneFailure::Connect => {
            sources::test_message(connect.unwrap_or(UsenetProviderTestResult::Unreachable), false)
        }
        TuneFailure::TestData => "usenet_provider_tune_test_data",
        TuneFailure::MissingArticles => "usenet_provider_tune_missing",
        TuneFailure::TooSlow => "usenet_provider_tune_too_slow",
    }
}
fn summary(result: &TuneResult, saved: &UsenetProvider, cx: &gpui::App) -> Vec<String> {
    let number = Arg::Number;
    let mut lines = vec![match result.limit {
        Some(limit) => fill(cx, "usenet_provider_tune_limit", &[number(limit)]),
        None => fill(cx, "usenet_provider_tune_no_limit", &[number(result.tried)]),
    }];
    if result.limit.is_some_and(|limit| saved.connections > limit) {
        let now = [number(saved.connections)];
        lines.push(fill(cx, "usenet_provider_tune_over_limit", &now));
    }
    let speed = mbps(fastest(result));
    let best = [number(result.fastest_connections), Arg::Text(&speed)];
    lines.push(fill(cx, "usenet_provider_tune_fastest", &best));
    lines.push(if changes(result, saved) {
        let numbers = [result.port, result.connections, saved.port, saved.connections].map(number);
        fill(cx, "usenet_provider_tune_recommended", &numbers)
    } else {
        say(cx, "usenet_provider_tune_unchanged").to_owned()
    });
    lines
}

fn shown(a: &Desktop, cx: &Context<Player>) -> Dialog {
    let ui = &a.native_settings.usenet;
    let (Some(tune), Some(saved)) = (&ui.tune, &ui.saved) else {
        return Dialog::default();
    };
    let Some(provider) = saved.sources.providers.iter().find(|one| one.id == tune.provider) else {
        return Dialog::default();
    };
    let progress = tune.run.and_then(nuvio_gpui_tracking::tuning);
    let body = |text: String| words(14., 20.).child(text);
    let small = |text: String| parts::small(text, dialog::MUTED);
    let mut lines = vec![];
    let mut readings: &[TuneReading] = progress.as_ref().map_or(&[], |progress| &progress.readings);
    let mut applies = false;
    match (&tune.outcome, tune.run) {
        (_, Some(_)) => lines.push(body(progress_text(progress.as_ref(), cx))),
        (Some(TuneOutcome::Success { result }), None) => {
            lines.extend(summary(result, provider, cx).into_iter().map(body));
            let used = data_size(result.downloaded_bytes);
            lines.push(small(fill(cx, "usenet_provider_tune_data", &[Arg::Text(&used)])));
            readings = &result.readings;
            applies = changes(result, provider);
        }
        (Some(TuneOutcome::Failed { reason, connect }), None) => {
            lines.push(body(say(cx, failure_text(*reason, *connect)).to_owned()));
        }
        (None, None) if tune.stopped => lines.push(body(say(cx, "usenet_provider_tune_stopped").to_owned())),
        (None, None) => {
            lines.push(body(say(cx, "usenet_provider_tune_intro").to_owned()));
            let warning = body(say(cx, "usenet_provider_tune_data_warning").to_owned());
            lines.push(
                warning
                    .text_color(rgb(dialog::DANGER))
                    .font_weight(FontWeight::MEDIUM),
            );
        }
    }
    lines.extend(readings.iter().map(|one| {
        let speed = mbps(one.mbps);
        let with = [
            Arg::Number(one.port),
            Arg::Number(one.connections),
            Arg::Text(&speed),
        ];
        small(fill(cx, "usenet_provider_tune_reading", &with))
    }));
    let column = div()
        .id("usenet-tune-lines")
        .max_h(px(420.))
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap(px(6.))
        .children(lines);
    let close = |v: &mut Player, window: &mut Window, cx: &mut Context<Player>| {
        v.close_setting_dialog(window, cx);
    };
    let cancel = || dialog::Button::plain(say(cx, "usenet_cancel"), close);
    let buttons = if tune.run.is_some() {
        vec![dialog::Button::accent(
            say(cx, "usenet_provider_tune_stop"),
            |v, _, cx| {
                stop(v, cx);
            },
        )]
    } else if applies {
        let apply = |v: &mut Player, _: &mut Window, cx: &mut Context<Player>| apply(v, cx);
        vec![
            cancel(),
            dialog::Button::accent(say(cx, "usenet_provider_tune_apply"), apply),
        ]
    } else if tune.outcome.is_some() || tune.stopped {
        vec![
            dialog::Button::plain(say(cx, "usenet_provider_tune_again"), |v, _, cx| start(v, cx)),
            dialog::Button::accent(say(cx, "usenet_provider_tune_close"), close),
        ]
    } else {
        let start = |v: &mut Player, _: &mut Window, cx: &mut Context<Player>| start(v, cx);
        vec![
            cancel(),
            dialog::Button::accent(say(cx, "usenet_provider_tune_start"), start),
        ]
    };
    let name = if provider.name.trim().is_empty() {
        &provider.host
    } else {
        &provider.name
    };
    Dialog {
        title: fill(cx, "usenet_provider_tune_title", &[Arg::Text(name)]),
        extra: Some(column.into_any_element()),
        buttons,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_result_is_worded_with_its_own_numbers() {
        assert_eq!(data_size(12_400_000), "12 MB");
        assert_eq!(data_size(1_234_000_000), "1.23 GB");
        assert_eq!(mbps(f64::NAN), "0");
        let reading = |connections, mbps| TuneReading {
            port: 563,
            tls: true,
            connections,
            mbps,
        };
        let result = TuneResult {
            limit: Some(30),
            tried: 31,
            port: 563,
            tls: true,
            connections: 20,
            fastest_connections: 10,
            mbps: 420.,
            readings: vec![reading(10, 400.), reading(10, 410.), reading(20, 420.)],
            downloaded_bytes: 0,
        };
        assert_eq!(fastest(&result), 405.);
        let saved = UsenetProvider::default();
        assert!(!changes(&result, &saved));
        assert!(changes(
            &TuneResult {
                connections: 10,
                ..result
            },
            &saved
        ));
    }
}
