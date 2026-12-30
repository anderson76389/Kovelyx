//! Pure rendering policy only. The saved preference is never changed.
pub(crate) fn sidebar_for_width(prefers_sidebar: bool, outer_width: f32) -> bool {
    prefers_sidebar && outer_width >= 768.0
}

#[cfg(test)]
mod tests {
    use super::sidebar_for_width;

    #[test]
    fn original_sidebar_boundary_and_explicit_topbar() {
        for width in [360., 700., 767., 767.999] {
            assert!(!sidebar_for_width(true, width));
            assert!(!sidebar_for_width(false, width));
        }
        for width in [768., 1024., 1280., 1680., 2560.] {
            assert!(sidebar_for_width(true, width));
            assert!(!sidebar_for_width(false, width));
        }
    }

    #[test]
    fn resizing_does_not_change_preference() {
        let saved = true;
        let outcomes = [1280., 700., 768., 767., 1280.].map(|w| sidebar_for_width(saved, w));
        assert_eq!(outcomes, [true, false, true, false, true]);
    }

    #[test]
    fn original_settings_split_boundaries() {
        for (outer, expected) in [
            (959., false),
            (960., true),
            (1024., false),
            (1028., true),
            (1151., false),
            (1152., true),
        ] {
            let (prefers_sidebar, expanded) = match outer {
                959. | 960. => (false, false),
                1024. | 1028. => (true, false),
                _ => (true, true),
            };
            let rail = if sidebar_for_width(prefers_sidebar, outer) {
                if expanded { 192. } else { 68. }
            } else {
                0.
            };
            assert_eq!(outer - rail >= 960., expected);
        }
        assert_eq!(
            700. - if sidebar_for_width(true, 700.) {
                68.
            } else {
                0.
            },
            700.
        );
    }
}
