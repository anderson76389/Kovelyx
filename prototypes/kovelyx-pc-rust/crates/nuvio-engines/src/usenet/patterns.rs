//! Regular expressions with lookaround, as upstream's `Regex` (java.util.regex) allows: a thin,
//! infallible wrapper over `fancy_regex`. A pattern that hits the backtracking limit counts as no
//! match. Every pattern here is fixed and bounded; patterns users write are `text::UserPattern`.

pub(crate) struct Fancy(fancy_regex::Regex);

impl Fancy {
    pub(crate) fn new(pattern: &str) -> Self {
        Self(fancy_regex::Regex::new(pattern).unwrap_or_else(|error| panic!("pattern {pattern}: {error}")))
    }

    pub(crate) fn is_match(&self, text: &str) -> bool {
        self.0.is_match(text).unwrap_or(false)
    }

    pub(crate) fn find<'t>(&self, text: &'t str) -> Option<fancy_regex::Match<'t>> {
        self.0.find(text).ok().flatten()
    }

    pub(crate) fn captures<'t>(&self, text: &'t str) -> Option<fancy_regex::Captures<'t>> {
        self.0.captures(text).ok().flatten()
    }

    pub(crate) fn find_iter<'t>(&self, text: &'t str) -> Vec<fancy_regex::Match<'t>> {
        self.0.find_iter(text).filter_map(Result::ok).collect()
    }

    pub(crate) fn captures_iter<'t>(&self, text: &'t str) -> Vec<fancy_regex::Captures<'t>> {
        self.0.captures_iter(text).filter_map(Result::ok).collect()
    }

    /// `find(text, startIndex)`: the first match from `start`, with what precedes it still seen by
    /// the lookbehinds.
    pub(crate) fn find_from<'t>(&self, text: &'t str, start: usize) -> Option<fancy_regex::Match<'t>> {
        self.0.find_from_pos(text, start).ok().flatten()
    }

    /// [`Self::find_from`] with the match's groups.
    pub(crate) fn captures_from<'t>(&self, text: &'t str, start: usize) -> Option<fancy_regex::Captures<'t>> {
        self.0.captures_from_pos(text, start).ok().flatten()
    }

    /// `Regex.replace(text, replacement)` with a literal replacement.
    pub(crate) fn replace_all(&self, text: &str, replacement: &str) -> String {
        self.0
            .replace_all(text, fancy_regex::NoExpand(replacement))
            .into_owned()
    }
}
