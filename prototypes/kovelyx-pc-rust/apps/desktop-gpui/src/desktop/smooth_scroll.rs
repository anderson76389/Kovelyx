//! Moving a scroll container by itself: `animateScrollToItem(0)` when the selected tab is chosen
//! again.
use super::*;
use gpui::{ScrollHandle, point, px};

const LENGTH: Duration = Duration::from_millis(420);
const FRAME: Duration = Duration::from_millis(8);

/// The distance still to go after `elapsed`, out of `from`; it slows down towards the end.
fn left(from: f32, elapsed: Duration) -> f32 {
    let t = (elapsed.as_secs_f32() / LENGTH.as_secs_f32()).min(1.);
    from * (1. - t).powi(3)
}

impl Player {
    /// Glides back to the top, unless the user scrolls meanwhile.
    pub(super) fn scroll_to_top(&mut self, handle: ScrollHandle, cx: &mut Context<Self>) {
        let from = f32::from(handle.offset().y);
        if from >= 0. {
            return;
        }
        if cx.reduce_motion() {
            handle.set_offset(point(handle.offset().x, px(0.)));
            cx.notify();
            return;
        }
        cx.spawn(async move |this, cx| {
            let started = Instant::now();
            let mut placed = from;
            loop {
                cx.background_executor().timer(FRAME).await;
                let going = this
                    .update(cx, |_, cx| {
                        let at = handle.offset();
                        if (f32::from(at.y) - placed).abs() > 1. {
                            return false;
                        }
                        placed = left(from, started.elapsed());
                        handle.set_offset(point(at.x, px(placed)));
                        cx.notify();
                        placed < 0.
                    })
                    .unwrap_or(false);
                if !going {
                    break;
                }
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_glide_ends_exactly_at_the_top() {
        assert_eq!(left(-900., Duration::ZERO), -900.);
        assert!(left(-900., LENGTH / 2) > -450.);
        assert_eq!(left(-900., LENGTH), 0.);
        assert_eq!(left(-900., LENGTH * 3), 0.);
    }
}
