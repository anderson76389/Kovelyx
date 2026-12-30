//! Stream badge rules and matching, ported from `StreamBadgeRules.kt`,
//! `StreamBadgeMatcher` and `StreamBadgePresentation.kt`.
//!
//! NuvioDesktop does not parse release names locally: the resolution/HDR/audio facts come from the
//! debrid resolver payload, and the editable badges come from imported rule sets (a JSON with regex
//! filters). This module reproduces the rule engine, the match candidates built from a
//! [`StreamItem`] and the file-size label of `StreamFileSizeBadge`.

use fancy_regex::Regex as FancyRegex;
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::streams::StreamItem;

/// `STREAM_BADGE_IMPORT_LIMIT`: at most three imported rule sets.
pub const STREAM_BADGE_IMPORT_LIMIT: usize = 3;

/// `StreamBadge`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamBadge {
    pub name: String,
    /// Kotlin field name `imageURL`; the alias keeps older camelCase payloads readable.
    #[serde(rename = "imageURL", alias = "imageUrl")]
    pub image_url: String,
    pub tag_color: String,
    pub tag_style: String,
    pub text_color: String,
    pub border_color: String,
}

impl StreamBadge {
    /// `dedupeKey`: the image URL when there is one, otherwise the name.
    pub fn dedupe_key(&self) -> String {
        let key = if self.image_url.trim().is_empty() {
            self.name.as_str()
        } else {
            self.image_url.as_str()
        };
        key.to_lowercase()
    }
}

/// `StreamBadgeFilter`: one regex of an imported rule set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StreamBadgeFilter {
    pub id: String,
    pub group_id: String,
    pub name: String,
    pub pattern: String,
    #[serde(rename = "imageURL", alias = "imageUrl")]
    pub image_url: String,
    pub is_enabled: bool,
    pub tag_color: String,
    pub tag_style: String,
    pub text_color: String,
    pub border_color: String,
}

impl Default for StreamBadgeFilter {
    fn default() -> Self {
        Self {
            id: String::new(),
            group_id: String::new(),
            name: String::new(),
            pattern: String::new(),
            image_url: String::new(),
            // `val isEnabled: Boolean = true`: a rule without the flag is enabled.
            is_enabled: true,
            tag_color: String::new(),
            tag_style: String::new(),
            text_color: String::new(),
            border_color: String::new(),
        }
    }
}

/// `StreamBadgeGroup`: the visual group a filter belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StreamBadgeGroup {
    pub id: String,
    pub name: String,
    pub color: String,
    pub is_expanded: bool,
}

impl Default for StreamBadgeGroup {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            color: String::new(),
            is_expanded: true,
        }
    }
}

/// `StreamBadgeImport`: one rule set downloaded from `source_url`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StreamBadgeImport {
    pub source_url: String,
    pub filters: Vec<StreamBadgeFilter>,
    pub groups: Vec<StreamBadgeGroup>,
    pub is_active: bool,
}

impl Default for StreamBadgeImport {
    fn default() -> Self {
        // `val isActive: Boolean = true`: an import without the flag is active.
        Self {
            source_url: String::new(),
            filters: Vec::new(),
            groups: Vec::new(),
            is_active: true,
        }
    }
}

impl StreamBadgeImport {
    /// A filter without `isEnabled` in its JSON is enabled, as the serializer's default says.
    pub fn enabled_filter_count(&self) -> usize {
        self.filters.iter().filter(|filter| filter.is_enabled).count()
    }
}

/// `StreamBadgeRules`: the persisted rule sets (`nuvio_stream_badge_rules`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StreamBadgeRules {
    pub imports: Vec<StreamBadgeImport>,
}

impl StreamBadgeRules {
    pub fn has_import(&self) -> bool {
        !self.imports.is_empty()
    }

    pub fn active_import(&self) -> Option<&StreamBadgeImport> {
        self.imports
            .iter()
            .find(|import| import.is_active)
            .or_else(|| self.imports.first())
    }

    pub fn enabled_filter_count(&self) -> usize {
        self.active_import()
            .map_or(0, StreamBadgeImport::enabled_filter_count)
    }

    /// `normalized`: drops blank URLs and empty rule sets, deduplicates by URL, caps at three and
    /// keeps exactly one active import.
    pub fn normalized(&self) -> Self {
        let mut normalized: Vec<StreamBadgeImport> = Vec::new();
        for import in &self.imports {
            let source_url = import.source_url.trim().to_string();
            if source_url.is_empty() || import.filters.is_empty() {
                continue;
            }
            let normalized_import = StreamBadgeImport {
                source_url: source_url.clone(),
                ..import.clone()
            };
            match normalized
                .iter_mut()
                .position(|existing| existing.source_url.eq_ignore_ascii_case(&source_url))
            {
                Some(index) => normalized[index] = normalized_import,
                None if normalized.len() < STREAM_BADGE_IMPORT_LIMIT => normalized.push(normalized_import),
                None => {}
            }
        }
        if normalized.is_empty() {
            return Self::default();
        }
        let active = normalized.iter().position(|import| import.is_active).unwrap_or(0);
        for (index, import) in normalized.iter_mut().enumerate() {
            import.is_active = index == active;
        }
        Self { imports: normalized }
    }

    /// `upsert`: replaces the rule set of the same URL (or appends it) and optionally activates it.
    pub fn upsert(&self, import: StreamBadgeImport, activate: bool) -> Self {
        let source_url = import.source_url.trim().to_string();
        if source_url.is_empty() {
            return self.normalized();
        }
        let mut next = self.imports.clone();
        let replaced = StreamBadgeImport {
            source_url: source_url.clone(),
            is_active: activate,
            ..import
        };
        match next
            .iter_mut()
            .find(|existing| existing.source_url.eq_ignore_ascii_case(&source_url))
        {
            Some(existing) => *existing = replaced,
            None => next.push(replaced),
        }
        if activate {
            for existing in &mut next {
                existing.is_active = existing.source_url.eq_ignore_ascii_case(&source_url);
            }
        }
        Self { imports: next }.normalized()
    }

    /// `setActiveSource`: activates a known source; an unknown URL falls back to `normalized`.
    pub fn set_active_source(&self, source_url: &str) -> Self {
        let source_url = source_url.trim();
        if source_url.is_empty()
            || !self
                .imports
                .iter()
                .any(|import| import.source_url.eq_ignore_ascii_case(source_url))
        {
            return self.normalized();
        }
        let mut next = self.clone();
        for import in &mut next.imports {
            import.is_active = import.source_url.eq_ignore_ascii_case(source_url);
        }
        next.normalized()
    }

    /// `forPlayer`: the rules of the source being played, or the normalized set.
    pub fn for_player(&self, source_url: &str) -> Self {
        if source_url.trim().is_empty() {
            self.normalized()
        } else {
            self.set_active_source(source_url)
        }
    }

    pub fn remove_source(&self, source_url: &str) -> Self {
        let source_url = source_url.trim();
        Self {
            imports: self
                .imports
                .iter()
                .filter(|import| !import.source_url.eq_ignore_ascii_case(source_url))
                .cloned()
                .collect(),
        }
        .normalized()
    }
}

/// `StreamBackgroundMode` (`Normal` / `Cinematic`), stored lowercase.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum StreamBackgroundMode {
    #[default]
    Normal,
    Cinematic,
}

impl StreamBackgroundMode {
    pub fn parse_storage(value: Option<&str>) -> Self {
        match value.map(str::trim) {
            Some(value) if value.eq_ignore_ascii_case("cinematic") => Self::Cinematic,
            _ => Self::Normal,
        }
    }

    pub const fn storage_value(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Cinematic => "cinematic",
        }
    }
}

/// `StreamBadgePlacement` (`TOP` / `BOTTOM`), stored with the enum name.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum StreamBadgePlacement {
    Top,
    #[default]
    Bottom,
}

impl StreamBadgePlacement {
    pub fn parse_storage(value: Option<&str>) -> Self {
        match value.map(str::trim) {
            Some(value) if value.eq_ignore_ascii_case("TOP") => Self::Top,
            _ => Self::Bottom,
        }
    }

    pub const fn storage_value(self) -> &'static str {
        match self {
            Self::Top => "TOP",
            Self::Bottom => "BOTTOM",
        }
    }
}

/// `StreamBadgeSettingsUiState`: the stream badge/display settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StreamBadgeSettings {
    pub rules: StreamBadgeRules,
    pub show_file_size_badges: bool,
    pub show_addon_logo: bool,
    pub show_in_player: bool,
    pub player_badge_source: String,
    pub badge_placement: StreamBadgePlacement,
    pub background_mode: StreamBackgroundMode,
}

impl Default for StreamBadgeSettings {
    fn default() -> Self {
        Self {
            rules: StreamBadgeRules::default(),
            show_file_size_badges: true,
            show_addon_logo: false,
            show_in_player: false,
            player_badge_source: String::new(),
            badge_placement: StreamBadgePlacement::Bottom,
            background_mode: StreamBackgroundMode::Normal,
        }
    }
}

/// `StreamBadgeSettingsUiState` fields the settings page updates (rules have their own commands).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StreamBadgePreferences {
    pub show_file_size_badges: bool,
    pub show_addon_logo: bool,
    pub show_in_player: bool,
    pub player_badge_source: String,
    pub badge_placement: StreamBadgePlacement,
    pub background_mode: StreamBackgroundMode,
}

impl Default for StreamBadgePreferences {
    fn default() -> Self {
        let defaults = StreamBadgeSettings::default();
        Self {
            show_file_size_badges: defaults.show_file_size_badges,
            show_addon_logo: defaults.show_addon_logo,
            show_in_player: defaults.show_in_player,
            player_badge_source: defaults.player_badge_source,
            badge_placement: defaults.badge_placement,
            background_mode: defaults.background_mode,
        }
    }
}

/// `StreamBadgeRulesParser.parse`: one rule set from a Fusion-style badge JSON payload.
pub fn parse_stream_badge_import(source_url: &str, payload: &str) -> Result<StreamBadgeImport, String> {
    let decoded: StreamBadgePayload =
        serde_json::from_str(payload).map_err(|error| format!("Invalid badge JSON: {error}"))?;
    let filters = decoded
        .filters
        .into_iter()
        .filter_map(|filter| {
            let name = filter.name.unwrap_or_default().trim().to_string();
            let pattern = filter.pattern.unwrap_or_default().trim().to_string();
            if name.is_empty() || pattern.is_empty() {
                return None;
            }
            Some(StreamBadgeFilter {
                id: filter.id.unwrap_or_default(),
                group_id: filter.group_id.unwrap_or_default(),
                name,
                pattern,
                image_url: filter.image_url.unwrap_or_default(),
                is_enabled: filter.is_enabled.unwrap_or(true),
                tag_color: filter.tag_color.unwrap_or_default(),
                tag_style: filter.tag_style.unwrap_or_default(),
                text_color: filter.text_color.unwrap_or_default(),
                border_color: filter.border_color.unwrap_or_default(),
            })
        })
        .collect::<Vec<_>>();
    if filters.is_empty() {
        return Err("Badge import did not contain any usable filters.".to_string());
    }
    let groups = decoded
        .groups
        .into_iter()
        .map(|group| StreamBadgeGroup {
            id: group.id.unwrap_or_default(),
            name: group.name.unwrap_or_default(),
            color: group.color.unwrap_or_default(),
            is_expanded: group.is_expanded.unwrap_or(true),
        })
        .collect();
    Ok(StreamBadgeImport {
        source_url: source_url.trim().to_string(),
        filters,
        groups,
        is_active: true,
    })
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct StreamBadgePayload {
    filters: Vec<StreamBadgeFilterPayload>,
    groups: Vec<StreamBadgeGroupPayload>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct StreamBadgeFilterPayload {
    id: Option<String>,
    group_id: Option<String>,
    name: Option<String>,
    pattern: Option<String>,
    #[serde(rename = "imageURL", alias = "imageUrl")]
    image_url: Option<String>,
    is_enabled: Option<bool>,
    tag_color: Option<String>,
    tag_style: Option<String>,
    text_color: Option<String>,
    border_color: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct StreamBadgeGroupPayload {
    id: Option<String>,
    name: Option<String>,
    color: Option<String>,
    is_expanded: Option<bool>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct LegacyStreamBadgeRules {
    source_url: String,
    filters: Vec<StreamBadgeFilter>,
    groups: Vec<StreamBadgeGroup>,
}

/// `StreamBadgeSettingsRepository.parseStreamBadgeRules`: the stored rules JSON, with the old
/// single-rule-set payload (`sourceUrl`/`filters`/`groups`) migrated into one import.
pub fn parse_stream_badge_rules(value: &str) -> Option<StreamBadgeRules> {
    if value.trim().is_empty() {
        return None;
    }
    let decoded = serde_json::from_str::<StreamBadgeRules>(value)
        .ok()
        .map(|rules| rules.normalized());
    if decoded.as_ref().is_some_and(StreamBadgeRules::has_import) {
        return decoded;
    }
    let legacy = serde_json::from_str::<LegacyStreamBadgeRules>(value)
        .ok()
        .map(|legacy| {
            StreamBadgeRules {
                imports: vec![StreamBadgeImport {
                    source_url: legacy.source_url,
                    filters: legacy.filters,
                    groups: legacy.groups,
                    is_active: true,
                }],
            }
            .normalized()
        })
        .filter(StreamBadgeRules::has_import);
    legacy.or(decoded)
}

/// `CompiledStreamBadgeFilter`: a filter whose pattern became a [`Regex`].
#[derive(Debug, Clone)]
pub struct CompiledStreamBadgeFilter {
    pub badge: StreamBadge,
    pub regex: FancyRegex,
    pub group_id: String,
}

/// `StreamBadgeMatcher.compile`: the enabled filters of the active import, skipping invalid regexes.
pub fn compile(rules: &StreamBadgeRules) -> Vec<CompiledStreamBadgeFilter> {
    if !rules.has_import() {
        return Vec::new();
    }
    rules
        .normalized()
        .imports
        .iter()
        .filter(|import| import.is_active)
        .flat_map(|import| import.filters.iter())
        .filter(|filter| {
            filter.is_enabled && !filter.name.trim().is_empty() && !filter.pattern.trim().is_empty()
        })
        .filter_map(|filter| {
            let regex = FancyRegex::new(&filter.pattern).ok()?;
            Some(CompiledStreamBadgeFilter {
                badge: StreamBadge {
                    name: filter.name.clone(),
                    image_url: filter.image_url.clone(),
                    tag_color: filter.tag_color.clone(),
                    tag_style: filter.tag_style.clone(),
                    text_color: filter.text_color.clone(),
                    border_color: filter.border_color.clone(),
                },
                regex,
                group_id: filter.group_id.clone(),
            })
        })
        .collect()
}

/// Raw fields `matchKey` reads, in order, so a stream's badges can be found again.
fn candidate_sources(stream: &StreamItem) -> [Option<&str>; 5] {
    [
        stream.behavior_hints.filename.as_deref(),
        stream.name.as_deref(),
        stream.title.as_deref(),
        stream.description.as_deref(),
        Some(stream.addon_name.as_str()),
    ]
}

/// `StreamBadgeMatcher.matchKey`.
pub fn match_key(stream: &StreamItem) -> String {
    candidate_sources(stream)
        .into_iter()
        .map(|value| value.unwrap_or(""))
        .collect::<Vec<_>>()
        .join("\u{0001}")
}

/// `StreamBadgePresentation.withBadges`.
pub fn with_badges(mut stream: StreamItem, badges: &[StreamBadge]) -> StreamItem {
    if badges.is_empty() {
        return stream;
    }
    let merged = merge_badges(&stream.badges, badges);
    if merged != stream.badges {
        stream.badges = merged;
    }
    stream
}

/// One rule set and its filters, compiled at most once (`StreamBadgePresentation.cachedRules` /
/// `cachedFilters`). Compiling a large badge pack takes most of a second with this regex engine
/// (each pattern becomes an automaton; the JVM's `Regex` only parses it), so it is never done per
/// stream, and [`CompiledBadgeRules::prepare`] does it off the caller's thread.
pub struct CompiledBadgeRules {
    rules: StreamBadgeRules,
    filters: std::sync::OnceLock<std::sync::Arc<Vec<CompiledStreamBadgeFilter>>>,
    preparing: std::sync::atomic::AtomicBool,
}

impl CompiledBadgeRules {
    fn new(rules: StreamBadgeRules) -> Self {
        Self {
            rules,
            filters: std::sync::OnceLock::new(),
            preparing: std::sync::atomic::AtomicBool::new(false),
        }
    }

    pub fn rules(&self) -> &StreamBadgeRules {
        &self.rules
    }

    /// The compiled filters, compiled here on first use. A caller that arrives while another
    /// thread compiles them waits for that one instead of compiling again.
    pub fn filters(&self) -> std::sync::Arc<Vec<CompiledStreamBadgeFilter>> {
        std::sync::Arc::clone(
            self.filters
                .get_or_init(|| std::sync::Arc::new(compile(&self.rules))),
        )
    }

    /// The compiled filters, if they are ready.
    pub fn ready(&self) -> Option<std::sync::Arc<Vec<CompiledStreamBadgeFilter>>> {
        self.filters.get().cloned()
    }

    /// Compiles the filters on a thread of their own, once, so the caller goes on at once.
    pub fn prepare(self: &std::sync::Arc<Self>) {
        if !self.rules.has_import()
            || self.filters.get().is_some()
            || self.preparing.swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            return;
        }
        let compiled = std::sync::Arc::clone(self);
        let spawned = std::thread::Builder::new()
            .name("nuvio-badge-rules".into())
            .spawn(move || {
                compiled.filters();
            });
        if spawned.is_err() {
            self.preparing.store(false, std::sync::atomic::Ordering::SeqCst);
        }
    }
}

/// `StreamBadgePresentation.compiledFilters`: the rule set compiled last. Every addon group, the
/// player's panels and each title opened later present with the same rules, so equal rules share
/// one compilation until they change (`adoptIfEqual`).
#[derive(Default)]
pub struct CompiledBadgeRulesCache {
    current: std::sync::Mutex<Option<std::sync::Arc<CompiledBadgeRules>>>,
}

impl CompiledBadgeRulesCache {
    pub fn get(&self, rules: &StreamBadgeRules) -> std::sync::Arc<CompiledBadgeRules> {
        let mut current = self.current.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(held) = current.as_ref()
            && held.rules == *rules
        {
            return std::sync::Arc::clone(held);
        }
        let fresh = std::sync::Arc::new(CompiledBadgeRules::new(rules.clone()));
        *current = Some(std::sync::Arc::clone(&fresh));
        fresh
    }
}

/// The app-wide [`CompiledBadgeRulesCache`] (upstream's `StreamBadgePresentation` object).
pub fn compiled_rules(rules: &StreamBadgeRules) -> std::sync::Arc<CompiledBadgeRules> {
    static CACHE: std::sync::OnceLock<CompiledBadgeRulesCache> = std::sync::OnceLock::new();
    CACHE.get_or_init(CompiledBadgeRulesCache::default).get(rules)
}

/// In-memory matched-badge cache keyed by `match_key`, reset when rules change (`MATCHED_CACHE_LIMIT` 1024).
pub struct StreamBadgeCache {
    compiled: std::sync::Arc<CompiledBadgeRules>,
    matched: std::collections::HashMap<String, Vec<StreamBadge>>,
    order: std::collections::VecDeque<String>,
}

impl StreamBadgeCache {
    /// Compiles nothing: the rules are compiled once, on the first match ([`compiled_rules`]).
    pub fn new(rules: StreamBadgeRules) -> Self {
        Self::with_compiled(compiled_rules(&rules))
    }

    fn with_compiled(compiled: std::sync::Arc<CompiledBadgeRules>) -> Self {
        Self {
            compiled,
            matched: std::collections::HashMap::new(),
            order: std::collections::VecDeque::new(),
        }
    }

    pub fn ensure_rules(&mut self, rules: &StreamBadgeRules) {
        if self.compiled.rules() != rules {
            self.compiled = compiled_rules(rules);
            self.matched.clear();
            self.order.clear();
        }
    }

    pub fn cached(&mut self, key: &str) -> Option<Vec<StreamBadge>> {
        let badges = self.matched.get(key)?.clone();
        if let Some(index) = self.order.iter().position(|item| item == key) {
            self.order.remove(index);
        }
        self.order.push_back(key.to_string());
        Some(badges)
    }

    pub fn insert(&mut self, key: String, badges: Vec<StreamBadge>) {
        if let Some(index) = self.order.iter().position(|item| item == &key) {
            self.order.remove(index);
        }
        self.order.push_back(key.clone());
        self.matched.insert(key, badges);
        while self.order.len() > 1024 {
            if let Some(oldest) = self.order.pop_front() {
                self.matched.remove(&oldest);
            }
        }
    }

    pub fn match_and_cache(&mut self, stream: &StreamItem) -> Vec<StreamBadge> {
        let key = match_key(stream);
        if let Some(cached) = self.cached(&key) {
            return cached;
        }
        let badges = matched_badges(stream, &self.compiled.filters());
        if let Some(index) = self.order.iter().position(|item| item == &key) {
            self.order.remove(index);
        }
        self.order.push_back(key.clone());
        self.matched.insert(key, badges.clone());
        while self.order.len() > 1024 {
            if let Some(oldest) = self.order.pop_front() {
                self.matched.remove(&oldest);
            }
        }
        badges
    }
}

/// `\s+`, compiled once: it runs for every stream and every candidate.
fn whitespace_regex() -> &'static Regex {
    static WHITESPACE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    WHITESPACE.get_or_init(|| Regex::new(r"\s+").expect("static regex"))
}

/// `badgeMatchCandidates`: every text field a rule may match, plus their concatenation.
pub fn badge_match_candidates(stream: &StreamItem) -> Vec<String> {
    let whitespace = whitespace_regex();
    let mut candidates: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for value in candidate_sources(stream).into_iter().flatten() {
        let candidate = whitespace.replace_all(value, " ").trim().to_string();
        if !candidate.is_empty() && seen.insert(candidate.clone()) {
            candidates.push(candidate);
        }
    }
    if candidates.len() <= 1 {
        return candidates;
    }
    let joined = candidates.join(" ");
    candidates.push(joined);
    candidates
}

/// `StreamBadgeMatcher.matchedBadges(stream, filters)`.
pub fn matched_badges(stream: &StreamItem, filters: &[CompiledStreamBadgeFilter]) -> Vec<StreamBadge> {
    matched_badges_from_candidates(&badge_match_candidates(stream), filters)
}

/// `StreamBadgeMatcher.matchedBadges(candidates, filters)`.
pub fn matched_badges_from_candidates(
    candidates: &[String],
    filters: &[CompiledStreamBadgeFilter],
) -> Vec<StreamBadge> {
    matched_badges_from_candidates_with_cancel(candidates, filters, &|| false)
}

/// `matchedBadges` with an `ensureActive` check before each filter (DeferredStreamBadges cancellation).
pub fn matched_badges_with_cancel(
    stream: &StreamItem,
    filters: &[CompiledStreamBadgeFilter],
    cancel: &dyn Fn() -> bool,
) -> Vec<StreamBadge> {
    matched_badges_from_candidates_with_cancel(&badge_match_candidates(stream), filters, cancel)
}

pub fn matched_badges_from_candidates_with_cancel(
    candidates: &[String],
    filters: &[CompiledStreamBadgeFilter],
    cancel: &dyn Fn() -> bool,
) -> Vec<StreamBadge> {
    if filters.is_empty() || candidates.is_empty() {
        return Vec::new();
    }
    let whitespace = whitespace_regex();
    let normalized: Vec<String> = candidates
        .iter()
        .map(|candidate| whitespace.replace_all(candidate, " ").into_owned())
        .collect();
    let mut matched: Vec<StreamBadge> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for filter in filters {
        if cancel() {
            return matched;
        }
        if normalized
            .iter()
            .any(|candidate| filter.regex.is_match(candidate).unwrap_or(false))
        {
            let key = filter.badge.dedupe_key();
            if seen.insert(key) {
                matched.push(filter.badge.clone());
            }
        }
    }
    matched
}

/// `matchedPlayerBadges`: the playback name wins, and a group already covered by it is not
/// matched again from the metadata candidates.
pub fn matched_player_badges(
    playback_candidate: Option<&str>,
    meta_candidates: &[String],
    filters: &[CompiledStreamBadgeFilter],
) -> Vec<StreamBadge> {
    if filters.is_empty() {
        return Vec::new();
    }
    let whitespace = whitespace_regex();
    let playback = playback_candidate.map(|value| whitespace.replace_all(value, " ").into_owned());
    let meta: Vec<String> = meta_candidates
        .iter()
        .map(|candidate| whitespace.replace_all(candidate, " ").into_owned())
        .collect();
    let playback_hits: Vec<bool> = filters
        .iter()
        .map(|filter| {
            playback
                .as_deref()
                .is_some_and(|playback| filter.regex.is_match(playback).unwrap_or(false))
        })
        .collect();
    let covered_groups: std::collections::HashSet<&str> = filters
        .iter()
        .zip(&playback_hits)
        .filter(|(filter, hit)| **hit && !filter.group_id.is_empty())
        .map(|(filter, _)| filter.group_id.as_str())
        .collect();
    let mut matched: Vec<StreamBadge> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (filter, playback_hit) in filters.iter().zip(playback_hits) {
        let hit = playback_hit
            || (filter.group_id.is_empty() || !covered_groups.contains(filter.group_id.as_str()))
                && meta
                    .iter()
                    .any(|candidate| filter.regex.is_match(candidate).unwrap_or(false));
        if hit && seen.insert(filter.badge.dedupe_key()) {
            matched.push(filter.badge.clone());
        }
    }
    matched
}

/// `mergeBadges`: keeps the addon badges and appends the new ones in rule order.
pub fn merge_badges(existing: &[StreamBadge], matched: &[StreamBadge]) -> Vec<StreamBadge> {
    let mut merged = existing.to_vec();
    let mut seen: std::collections::HashSet<String> = existing.iter().map(StreamBadge::dedupe_key).collect();
    for badge in matched {
        if seen.insert(badge.dedupe_key()) {
            merged.push(badge.clone());
        }
    }
    merged
}

/// `StreamFileSizeBadge`: GiB with one decimal from 1 GiB up, rounded MiB below.
pub fn format_file_size(bytes: i64) -> Option<String> {
    if bytes <= 0 {
        return None;
    }
    let gib = bytes as f64 / (1024.0 * 1024.0 * 1024.0);
    if gib >= 1.0 {
        let rounded = (gib * 10.0).round() / 10.0;
        Some(format!("{rounded:.1} GB"))
    } else {
        let mib = bytes as f64 / (1024.0 * 1024.0);
        Some(format!("{} MB", mib.round() as i64))
    }
}

pub type BadgeMatcherFn = std::sync::Arc<
    dyn Fn(&StreamItem, &StreamBadgeRules, &dyn Fn() -> bool) -> Vec<StreamBadge> + Send + Sync,
>;
pub type BadgesMatchedCallback =
    std::sync::Arc<dyn Fn(&std::collections::HashMap<String, Vec<StreamBadge>>) + Send + Sync>;

const BATCH_SIZE: usize = 8;

struct DeferredInner {
    compiled: std::sync::Arc<CompiledBadgeRules>,
    matcher: BadgeMatcherFn,
    on_matched: BadgesMatchedCallback,
    cache: std::sync::Mutex<StreamBadgeCache>,
    state: std::sync::Mutex<DeferredState>,
    cv: std::sync::Condvar,
    /// How long `present` waited for the rules to compile, in microseconds, since the last
    /// [`DeferredStreamBadges::take_compile_wait`].
    compile_wait_us: std::sync::atomic::AtomicU64,
}

struct DeferredState {
    pending: std::collections::HashMap<String, StreamItem>,
    order: std::collections::VecDeque<String>,
    active: bool,
    paused: bool,
    generation: u64,
}

/// Port of `DeferredStreamBadges`: one queue + worker per load; cached badges are applied
/// immediately, misses are queued in arrival order and matched in batches of 8 concurrently, so
/// a large badge pack never holds a group back. The rules are compiled once
/// ([`compiled_rules`]), on a thread of their own while the search starts.
pub struct DeferredStreamBadges {
    inner: std::sync::Arc<DeferredInner>,
}

impl Clone for DeferredStreamBadges {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
        }
    }
}

impl DeferredStreamBadges {
    pub fn new(
        rules: StreamBadgeRules,
        matcher: Option<BadgeMatcherFn>,
        on_matched: BadgesMatchedCallback,
    ) -> Self {
        // Upstream's constructor compiles nothing either; the first `present` would. Here the
        // compilation starts now, off this thread, so it is mostly done when the first group
        // arrives and never delays the search (TST-30).
        let compiled = compiled_rules(&rules);
        compiled.prepare();
        let matcher = matcher.unwrap_or_else(|| {
            let compiled = std::sync::Arc::clone(&compiled);
            std::sync::Arc::new(
                move |stream: &StreamItem, _rules: &StreamBadgeRules, cancel: &dyn Fn() -> bool| {
                    matched_badges_with_cancel(stream, &compiled.filters(), cancel)
                },
            )
        });
        let cache = StreamBadgeCache::with_compiled(std::sync::Arc::clone(&compiled));
        Self {
            inner: std::sync::Arc::new(DeferredInner {
                compiled,
                matcher,
                on_matched,
                cache: std::sync::Mutex::new(cache),
                state: std::sync::Mutex::new(DeferredState {
                    pending: std::collections::HashMap::new(),
                    order: std::collections::VecDeque::new(),
                    active: false,
                    paused: false,
                    generation: 0,
                }),
                cv: std::sync::Condvar::new(),
                compile_wait_us: std::sync::atomic::AtomicU64::new(0),
            }),
        }
    }

    /// How long `present` waited for the badge rules to compile since the last call: only a
    /// stream matched before it is shown (`match_now`) waits, and only while the rules compile.
    pub fn take_compile_wait(&self) -> std::time::Duration {
        std::time::Duration::from_micros(
            self.inner
                .compile_wait_us
                .swap(0, std::sync::atomic::Ordering::SeqCst),
        )
    }

    pub fn cached_badges(&self, key: &str) -> Option<Vec<StreamBadge>> {
        let mut cache = self.inner.cache.lock().unwrap_or_else(|e| e.into_inner());
        cache.cached(key)
    }

    /// Returns the stream with badges already known (cache or `match_now`) and queues misses.
    /// It never compiles the rules for a queued stream: the port compiled the whole badge pack
    /// for every stream here, about 0.8 s each on a tester's PC with a large pack, which held
    /// each addon group back for seconds to minutes (TST-30). Upstream's `hasFilters` reads the
    /// filters compiled once. Until they are ready, whether any is valid is not known yet, so
    /// the stream is queued and the worker finds out.
    pub fn present<F: Fn(&StreamItem) -> bool>(&self, stream: StreamItem, match_now: F) -> StreamItem {
        let compiled = &self.inner.compiled;
        if !compiled.rules().has_import() || compiled.ready().is_some_and(|filters| filters.is_empty()) {
            return stream;
        }
        let key = match_key(&stream);
        let cached = self.cached_badges(&key);
        if let Some(badges) = cached {
            return with_badges(stream, &badges);
        }
        if match_now(&stream) {
            // These badges are part of what is shown (debrid formatting), so upstream matches
            // them before the group is shown; that waits for the rules only while they compile.
            let compiling = compiled.ready().is_none().then(std::time::Instant::now);
            if compiling.is_some() && compiled.filters().is_empty() {
                return stream;
            }
            if let Some(started) = compiling {
                let waited = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
                self.inner
                    .compile_wait_us
                    .fetch_add(waited, std::sync::atomic::Ordering::SeqCst);
            }
            let cancel = || false;
            let badges = (self.inner.matcher)(&stream, compiled.rules(), &cancel);
            let mut cache = self.inner.cache.lock().unwrap_or_else(|e| e.into_inner());
            cache.insert(key, badges.clone());
            return with_badges(stream, &badges);
        }
        {
            let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
            if !state.pending.contains_key(&key) {
                state.order.push_back(key.clone());
                state.pending.insert(key, stream.clone());
            }
            let should_spawn = !state.active && !state.paused;
            let worker_generation = if should_spawn {
                state.active = true;
                state.generation = state.generation.wrapping_add(1);
                state.generation
            } else {
                0
            };
            drop(state);
            if should_spawn {
                self.spawn_worker(worker_generation);
            } else {
                self.inner.cv.notify_all();
            }
        }
        stream
    }

    /// Stops matching; queued streams stay queued.
    pub fn pause(&self) {
        let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        state.paused = true;
        state.generation = state.generation.wrapping_add(1);
        state.active = false;
        self.inner.cv.notify_all();
    }

    /// Matches queued streams again, if not already running.
    pub fn resume(&self) {
        let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        state.paused = false;
        if state.active || state.pending.is_empty() {
            return;
        }
        state.active = true;
        state.generation = state.generation.wrapping_add(1);
        let worker_generation = state.generation;
        drop(state);
        self.spawn_worker(worker_generation);
    }

    /// Stops matching and forgets queued streams.
    pub fn cancel(&self) {
        let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        state.pending.clear();
        state.order.clear();
        state.paused = false;
        state.generation = state.generation.wrapping_add(1);
        state.active = false;
        self.inner.cv.notify_all();
    }

    fn spawn_worker(&self, worker_generation: u64) {
        let inner = self.inner.clone();
        let _ = std::thread::Builder::new()
            .name("nuvio-deferred-badges".into())
            .spawn(move || {
                loop {
                    let (batch, generation) = {
                        let mut state = inner.state.lock().unwrap_or_else(|e| e.into_inner());
                        while state.order.is_empty() && state.active && state.generation == worker_generation
                        {
                            state = inner.cv.wait(state).unwrap_or_else(|e| e.into_inner());
                        }
                        if !state.active || state.generation != worker_generation {
                            return;
                        }
                        let generation = state.generation;
                        let keys: Vec<String> = state.order.iter().take(BATCH_SIZE).cloned().collect();
                        let batch: Vec<(String, StreamItem)> = keys
                            .into_iter()
                            .filter_map(|key| state.pending.get(&key).cloned().map(|stream| (key, stream)))
                            .collect();
                        (batch, generation)
                    };
                    if batch.is_empty() {
                        let mut state = inner.state.lock().unwrap_or_else(|e| e.into_inner());
                        if state.generation == generation {
                            state.active = false;
                        }
                        continue;
                    }
                    let cancel =
                        || inner.state.lock().unwrap_or_else(|e| e.into_inner()).generation != generation;
                    let results: Vec<(String, StreamItem, Vec<StreamBadge>)> = {
                        let mut out = Vec::with_capacity(batch.len());
                        std::thread::scope(|scope| {
                            let handles: Vec<_> = batch
                                .iter()
                                .map(|(key, stream)| {
                                    let inner = &inner;
                                    let key = key.clone();
                                    let stream = stream.clone();
                                    let cancel = &cancel;
                                    scope.spawn(move || {
                                        let cached = {
                                            let mut cache =
                                                inner.cache.lock().unwrap_or_else(|e| e.into_inner());
                                            cache.cached(&key)
                                        };
                                        let badges = match cached {
                                            Some(badges) => badges,
                                            None => (inner.matcher)(&stream, inner.compiled.rules(), cancel),
                                        };
                                        let badges = if cancel() { Vec::new() } else { badges };
                                        (key, stream, badges)
                                    })
                                })
                                .collect();
                            for handle in handles {
                                if let Ok(item) = handle.join() {
                                    out.push(item);
                                }
                            }
                        });
                        out
                    };
                    let mut matched = std::collections::HashMap::new();
                    let mut state = inner.state.lock().unwrap_or_else(|e| e.into_inner());
                    if state.generation != generation {
                        if state.generation == generation && state.pending.is_empty() {
                            state.active = false;
                        }
                        continue;
                    }
                    for (key, _stream, badges) in &results {
                        state.pending.remove(key);
                        state.order.retain(|item| item != key);
                        if !badges.is_empty() {
                            matched.insert(key.clone(), badges.clone());
                        }
                    }
                    drop(state);
                    {
                        let mut cache = inner.cache.lock().unwrap_or_else(|e| e.into_inner());
                        for (key, _stream, badges) in results {
                            let badges = matched.get(&key).cloned().unwrap_or(badges);
                            cache.insert(key, badges);
                        }
                    }
                    if !matched.is_empty() {
                        (inner.on_matched)(&matched);
                    }
                    let should_continue = {
                        let state = inner.state.lock().unwrap_or_else(|e| e.into_inner());
                        !state.order.is_empty() && state.active && state.generation == generation
                    };
                    if !should_continue {
                        let mut state = inner.state.lock().unwrap_or_else(|e| e.into_inner());
                        if state.generation == generation {
                            state.active = false;
                        }
                        return;
                    }
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::streams::{StreamBehaviorHints, StreamItem};

    fn filter(name: &str, pattern: &str) -> StreamBadgeFilter {
        StreamBadgeFilter {
            id: name.into(),
            group_id: String::new(),
            name: name.into(),
            pattern: pattern.into(),
            image_url: String::new(),
            is_enabled: true,
            ..StreamBadgeFilter::default()
        }
    }

    fn rules() -> StreamBadgeRules {
        StreamBadgeRules {
            imports: vec![StreamBadgeImport {
                source_url: "https://badges.invalid/rules.json".into(),
                filters: vec![
                    filter("4K", r"(?i)\b2160p\b"),
                    filter("HDR", r"(?i)\bHDR10?\b"),
                    filter("x265", r"(?i)x265"),
                    filter("Off", r"(?i)never"),
                ],
                groups: Vec::new(),
                is_active: true,
            }],
        }
    }

    fn stream(name: &str, filename: Option<&str>) -> StreamItem {
        StreamItem {
            name: Some(name.into()),
            behavior_hints: StreamBehaviorHints {
                filename: filename.map(str::to_string),
                ..StreamBehaviorHints::default()
            },
            addon_name: "Example".into(),
            ..StreamItem::default()
        }
    }

    #[test]
    fn matches_candidates_and_dedupes() {
        let compiled = compile(&rules());
        assert_eq!(compiled.len(), 4);
        let badges = matched_badges(&stream("4K HDR10", Some("Movie.2160p.HDR.x265.mkv")), &compiled);
        let names: Vec<&str> = badges.iter().map(|badge| badge.name.as_str()).collect();
        assert_eq!(names, vec!["4K", "HDR", "x265"]);
        // The concatenated candidate catches rules that span fields.
        assert!(!badge_match_candidates(&stream("4K", None)).is_empty());
        assert!(matched_badges(&StreamItem::default(), &compiled).is_empty());
    }

    #[test]
    fn player_matching_respects_groups() {
        let mut grouped = rules();
        grouped.imports[0].filters[0].group_id = "resolution".into();
        grouped.imports[0].filters.push(filter("1080p", r"(?i)\b1080p\b"));
        grouped.imports[0].filters[4].group_id = "resolution".into();
        let compiled = compile(&grouped);
        // The playback name covers the group, so the metadata must not add its badges.
        let badges = matched_player_badges(Some("Movie 2160p"), &["Movie 1080p".to_string()], &compiled);
        let names: Vec<&str> = badges.iter().map(|badge| badge.name.as_str()).collect();
        assert_eq!(names, vec!["4K"]);
        let from_meta = matched_player_badges(None, &["Movie 1080p".to_string()], &compiled);
        assert_eq!(from_meta.len(), 1);
        assert_eq!(from_meta[0].name, "1080p");
    }

    #[test]
    fn normalization_limits_dedupes_and_activates() {
        let mut rules = StreamBadgeRules::default();
        for (index, url) in ["a", "a", "b", "c", "d"].iter().enumerate() {
            rules = rules.upsert(
                StreamBadgeImport {
                    source_url: (*url).into(),
                    filters: vec![filter(&format!("f{index}"), "x")],
                    ..StreamBadgeImport::default()
                },
                false,
            );
        }
        let normalized = rules.normalized();
        assert_eq!(normalized.imports.len(), STREAM_BADGE_IMPORT_LIMIT);
        assert_eq!(normalized.imports[0].source_url, "a");
        assert!(normalized.imports[0].is_active);
        assert_eq!(normalized.imports.iter().filter(|i| i.is_active).count(), 1);
        let activated = normalized.set_active_source("B");
        assert_eq!(
            activated.active_import().map(|i| i.source_url.as_str()),
            Some("b")
        );
        assert!(
            activated
                .remove_source("a")
                .imports
                .iter()
                .all(|i| i.source_url != "a")
        );
        // Blank URLs are not imports.
        assert!(
            !StreamBadgeRules::default()
                .upsert(StreamBadgeImport::default(), true)
                .has_import()
        );
    }

    #[test]
    fn invalid_or_disabled_filters_are_skipped() {
        let mut rules = rules();
        rules.imports[0].filters.push(filter("broken", "("));
        rules.imports[0].filters[1].is_enabled = false;
        let compiled = compile(&rules);
        assert_eq!(compiled.len(), 3);
        assert!(compiled.iter().all(|filter| filter.badge.name != "HDR"));
    }

    #[test]
    fn merging_and_sizes_follow_the_ui() {
        let existing = vec![StreamBadge {
            name: "Addon".into(),
            ..StreamBadge::default()
        }];
        let matched = vec![
            StreamBadge {
                name: "Addon".into(),
                ..StreamBadge::default()
            },
            StreamBadge {
                name: "4K".into(),
                ..StreamBadge::default()
            },
        ];
        let merged = merge_badges(&existing, &matched);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[1].name, "4K");
        assert_eq!(format_file_size(1_610_612_736), Some("1.5 GB".to_string()));
        assert_eq!(
            format_file_size(2 * 1024 * 1024 * 1024),
            Some("2.0 GB".to_string())
        );
        assert_eq!(format_file_size(800 * 1024 * 1024), Some("800 MB".to_string()));
        assert_eq!(format_file_size(0), None);
    }

    #[test]
    fn kotlin_rule_payload_keeps_image_url_and_the_active_default() {
        let payload = r##"{
            "imports": [{
                "sourceUrl": "https://badges.invalid/rules.json",
                "filters": [{
                    "name": "4K",
                    "pattern": "(?i)2160p",
                    "imageURL": "https://badges.invalid/4k.png",
                    "tagColor": "#112233"
                }]
            }]
        }"##;
        let rules: StreamBadgeRules = serde_json::from_str(payload).unwrap();
        assert!(rules.imports[0].is_active);
        assert_eq!(
            rules.imports[0].filters[0].image_url,
            "https://badges.invalid/4k.png"
        );
        let compiled = compile(&rules);
        let badges = matched_badges(&stream("2160p", None), &compiled);
        assert_eq!(badges.len(), 1);
        assert_eq!(badges[0].image_url, "https://badges.invalid/4k.png");
        assert_eq!(badges[0].tag_color, "#112233");
    }

    #[test]
    fn import_parser_drops_blank_filters_and_reports_errors() {
        let import = parse_stream_badge_import(
            " https://badges.invalid/rules.json ",
            r##"{"filters":[
                {"name":"4K","pattern":" 2160p ","imageURL":"https://badges.invalid/4k.png"},
                {"name":" ","pattern":"HDR"},
                {"name":"HDR","pattern":"HDR","isEnabled":false,"tagStyle":"OUTLINED"}
            ],"groups":[{"id":"g1","name":"Group"},{"id":"g2","name":"Other","isExpanded":false}]}"##,
        )
        .unwrap();
        assert_eq!(import.source_url, "https://badges.invalid/rules.json");
        assert_eq!(import.filters.len(), 2);
        assert_eq!(import.filters[0].pattern, "2160p");
        assert!(import.filters[0].is_enabled);
        assert!(!import.filters[1].is_enabled);
        assert!(import.groups[0].is_expanded);
        assert!(!import.groups[1].is_expanded);
        assert_eq!(
            parse_stream_badge_import("https://x", "{bad").unwrap_err(),
            "Invalid badge JSON: key must be a string at line 1 column 2"
        );
        assert_eq!(
            parse_stream_badge_import("https://x", r#"{"filters":[{"name":"x"}]}"#).unwrap_err(),
            "Badge import did not contain any usable filters."
        );
    }

    #[test]
    fn stored_rules_migrate_the_legacy_single_import_payload() {
        let legacy = r##"{"sourceUrl":"https://badges.invalid/old.json","filters":[{"name":"4K","pattern":"2160p"}],"groups":[]}"##;
        let rules = parse_stream_badge_rules(legacy).unwrap();
        assert_eq!(rules.imports.len(), 1);
        assert_eq!(rules.imports[0].source_url, "https://badges.invalid/old.json");
        assert!(rules.imports[0].is_active);
        assert!(parse_stream_badge_rules("").is_none());
    }

    #[test]
    fn settings_defaults_and_storage_parsing_match_upstream() {
        let settings = StreamBadgeSettings::default();
        assert!(settings.show_file_size_badges);
        assert!(!settings.show_addon_logo);
        assert!(!settings.show_in_player);
        assert_eq!(settings.badge_placement, StreamBadgePlacement::Bottom);
        assert_eq!(settings.background_mode, StreamBackgroundMode::Normal);
        assert_eq!(
            StreamBadgePlacement::parse_storage(Some("top")),
            StreamBadgePlacement::Top
        );
        assert_eq!(
            StreamBackgroundMode::parse_storage(Some("Cinematic")),
            StreamBackgroundMode::Cinematic
        );
        assert_eq!(StreamBackgroundMode::Cinematic.storage_value(), "cinematic");
        assert_eq!(StreamBadgePlacement::Top.storage_value(), "TOP");
    }

    #[test]
    fn badge_regex_desktop_matches_constructs() {
        let matches = |pattern: &str, input: &str| {
            let rules = StreamBadgeRules {
                imports: vec![StreamBadgeImport {
                    source_url: "https://badges.invalid/rules.json".into(),
                    filters: vec![filter("X", pattern)],
                    groups: Vec::new(),
                    is_active: true,
                }],
            };
            let compiled = compile(&rules);
            assert_eq!(compiled.len(), 1, "{pattern}");
            !matched_badges(&stream("", Some(input)), &compiled).is_empty()
        };
        let remux = r"(?i)\bremux\b";
        assert!(matches(remux, "Movie.2026.2160p.REMUX-GRP"));
        assert!(!matches(remux, "Movie.2026.Remuxed-GRP"));
        let english = r"(?i)(?<![^\s\[(_\-.,])(english|eng)(?![ .\-_]?sub(title)?s?)(?=[\s\)\]_.\-,]|$)";
        assert!(matches(english, "Movie.2026.ENG.AAC-GRP"));
        assert!(!matches(english, "Movie.2026.ENG.Subs-GRP"));
        assert!(!matches(english, "Movie.Bengal.2026"));
        let extended = r"(?i)(?!.*\bExtended\s+Clip\b)(?:\u206d|\bExtended(?:[\s._-]?(?:Cut|Edition))?)";
        assert!(matches(extended, "Movie 2026 Extended Cut"));
        assert!(!matches(extended, "Movie 2026 Extended Clip"));
        let uhd = r"(?i)^(?=.*(?:2160[pi]?|4k|uhd))(?!.*(?:1080[pi]?|720[pi]?))";
        assert!(matches(uhd, "Movie.2026.2160p.WEB-DL"));
        assert!(!matches(uhd, "Movie.2026.2160p.1080p.WEB-DL"));
        let invalid = StreamBadgeRules {
            imports: vec![StreamBadgeImport {
                source_url: "https://badges.invalid/rules.json".into(),
                filters: vec![filter("Bad", "(unclosed")],
                groups: Vec::new(),
                is_active: true,
            }],
        };
        assert!(compile(&invalid).is_empty());
    }

    #[test]
    fn match_key_ignores_url_and_cache_tracks_rules() {
        let rules = single_filter_rules("CACHED", r"(?i)cached-release");
        let stream = stream("Movie.cached-release", Some("a.mp4"));
        let key = match_key(&stream);
        let mut cache = StreamBadgeCache::new(rules.clone());
        assert!(cache.cached(&key).is_none());
        assert_eq!(cache.match_and_cache(&stream).len(), 1);
        let same_text = StreamItem {
            url: Some("https://example.test/b.mp4".into()),
            ..stream.clone()
        };
        assert_eq!(match_key(&same_text), key);
        assert_eq!(cache.cached(&key).unwrap()[0].name, "CACHED");
        cache.ensure_rules(&single_filter_rules("OTHER", r"(?i)other"));
        assert!(cache.cached(&key).is_none());
    }

    fn single_filter_rules(name: &str, pattern: &str) -> StreamBadgeRules {
        StreamBadgeRules {
            imports: vec![StreamBadgeImport {
                source_url: format!("https://badges.invalid/{name}.json"),
                filters: vec![filter(name, pattern)],
                groups: Vec::new(),
                is_active: true,
            }],
        }
    }

    fn deferred_rules(name: &str, pattern: &str) -> StreamBadgeRules {
        StreamBadgeRules {
            imports: vec![StreamBadgeImport {
                source_url: format!("https://badges.invalid/{name}.json"),
                filters: vec![filter(name, pattern)],
                groups: Vec::new(),
                is_active: true,
            }],
        }
    }

    fn wait_until(mut done: impl FnMut() -> bool) {
        for _ in 0..200 {
            if done() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("condition not met");
    }

    fn deferred_stream(name: &str, url: &str) -> StreamItem {
        StreamItem {
            url: Some(url.into()),
            ..stream(name, None)
        }
    }

    /// A badge pack like a large imported one (TST-30): `count` different filters over
    /// resolution, HDR, codec, audio, source and language tags, every fourth one a list of
    /// release-group style tokens. This regex engine takes a while to compile it.
    fn large_badge_pack(source: &str, count: usize) -> StreamBadgeRules {
        const TAGS: [&str; 12] = [
            r"(?i)(?<![a-z0-9])(?:2160p|4k|uhd)(?![a-z0-9])",
            r"(?i)\b(?:hdr10\+|hdr10plus)\b",
            r"(?i)\b(?:dv|dovi|dolby[ ._-]?vision)\b",
            r"(?i)\b(?:x265|h[ ._]?265|hevc)\b",
            r"(?i)\batmos\b",
            r"(?i)\bdts[ ._-]?(?:hd[ ._-]?)?(?:ma|x)\b",
            r"(?i)\b(?:ddp?|e-?ac-?3)[ ._-]?(?:5[ ._]1|7[ ._]1)\b",
            r"(?i)\bremux\b",
            r"(?i)\b(?:blu[ ._-]?ray|bd[ ._-]?rip)\b",
            r"(?i)\bweb[ ._-]?(?:dl|rip)\b",
            r"(?i)\b(?:español|français|deutsch|italiano)\b",
            r"(?i)\b(?:multi|dual[ ._-]?audio)\b",
        ];
        let filters = (0..count)
            .map(|index| {
                let pattern = if index % 4 == 3 {
                    let tokens: Vec<String> = (0..24).map(|token| format!("GRP{index}X{token}")).collect();
                    format!(r"(?i)(?<=[-.\[ ])(?:{})(?=[\].\s]|$)", tokens.join("|"))
                } else {
                    format!("{}(?:{index})?", TAGS[index % TAGS.len()])
                };
                StreamBadgeFilter {
                    id: format!("f{index}"),
                    name: format!("TAG{index}"),
                    pattern,
                    ..StreamBadgeFilter::default()
                }
            })
            .collect();
        StreamBadgeRules {
            imports: vec![StreamBadgeImport {
                source_url: format!("https://badges.invalid/{source}.json"),
                filters,
                groups: Vec::new(),
                is_active: true,
            }],
        }
    }

    fn wait_within(limit: std::time::Duration, mut done: impl FnMut() -> bool) {
        let started = std::time::Instant::now();
        while !done() {
            assert!(started.elapsed() < limit, "condition not met within {limit:?}");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    /// `StreamBadgePresentation.compiledFilters` / `adoptIfEqual`: equal rules share one
    /// compilation, made on first use; other rules replace it.
    #[test]
    fn equal_rules_share_one_compilation_until_they_change() {
        let cache = CompiledBadgeRulesCache::default();
        let rules = single_filter_rules("SHARED", r"(?i)web-dl");
        let first = cache.get(&rules);
        let again = cache.get(&rules.clone());
        assert!(std::sync::Arc::ptr_eq(&first, &again));
        assert!(
            first.ready().is_none(),
            "nothing is compiled until a match needs it"
        );
        let filters = first.filters();
        assert_eq!(filters.len(), 1);
        assert!(std::sync::Arc::ptr_eq(&filters, &again.filters()));
        assert!(first.ready().is_some());
        let other = cache.get(&single_filter_rules("OTHER", r"(?i)remux"));
        assert!(!std::sync::Arc::ptr_eq(&first, &other));
        // Only the rules used last are held, as upstream holds one `cachedRules`.
        assert!(!std::sync::Arc::ptr_eq(&first, &cache.get(&rules)));
    }

    /// TST-30: `present` compiled the whole pack for every stream (and `new` twice), so with a
    /// large pack each stream of a group cost a full compilation before the group was shown.
    /// Now the streams go out at once and get their badges after.
    #[test]
    fn a_large_badge_pack_never_holds_back_the_streams_it_presents() {
        let rules = large_badge_pack("tst30-present", 24);
        let compiling = std::time::Instant::now();
        assert_eq!(compile(&rules).len(), 24);
        let one_compilation = compiling.elapsed();

        let matched = std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashSet::new()));
        let matched_cb = matched.clone();
        let started = std::time::Instant::now();
        let handle = DeferredStreamBadges::new(
            rules,
            None,
            std::sync::Arc::new(move |found| matched_cb.lock().unwrap().extend(found.keys().cloned())),
        );
        let shown: Vec<StreamItem> = (0..20)
            .map(|index| {
                handle.present(
                    deferred_stream(
                        &format!("Movie.2026.2160p.WEB-DL.REMUX.Atmos-GRP{index}"),
                        &format!("https://example.test/{index}.mkv"),
                    ),
                    |_| false,
                )
            })
            .collect();
        let presenting = started.elapsed();
        assert!(
            presenting < one_compilation / 4,
            "presenting 20 streams took {presenting:?}; one compilation takes {one_compilation:?}"
        );
        assert!(shown.iter().all(|stream| stream.badges.is_empty()));
        // The badges follow once the rules are compiled, off the presenting thread.
        wait_within(std::time::Duration::from_secs(60), || {
            matched.lock().unwrap().len() == 20
        });
    }

    /// A stream whose badges are part of what is shown (`match_now`) is matched before it is
    /// shown, as upstream does; it waits only while the rules compile, and says how long.
    #[test]
    fn a_stream_matched_before_it_is_shown_waits_only_for_the_first_compilation() {
        let handle = DeferredStreamBadges::new(
            large_badge_pack("tst30-match-now", 12),
            None,
            std::sync::Arc::new(|_| {}),
        );
        let first = handle.present(
            deferred_stream("Movie.2026.2160p.REMUX-GRP", "https://example.test/now1.mkv"),
            |_| true,
        );
        assert!(!first.badges.is_empty());
        let _ = handle.take_compile_wait();
        let second = handle.present(
            deferred_stream("Movie.2026.1080p.WEB-DL-GRP", "https://example.test/now2.mkv"),
            |_| true,
        );
        assert!(!second.badges.is_empty());
        assert_eq!(handle.take_compile_wait(), std::time::Duration::ZERO);
    }

    #[test]
    fn deferred_presents_cached_badges_without_recomputing() {
        let rules = deferred_rules("KNOWN-WEB", r"(?i)web-dl");
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let calls_matcher = calls.clone();
        let matcher: BadgeMatcherFn = std::sync::Arc::new(move |stream, _rules, cancel| {
            calls_matcher.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            matched_badges_with_cancel(
                stream,
                &compile(&deferred_rules("KNOWN-WEB", r"(?i)web-dl")),
                cancel,
            )
        });
        let matched = std::sync::Arc::new(std::sync::Mutex::new(0usize));
        let matched_cb = matched.clone();
        let handle = DeferredStreamBadges::new(
            rules,
            Some(matcher),
            std::sync::Arc::new(move |_| *matched_cb.lock().unwrap() += 1),
        );
        let first = handle.present(
            deferred_stream("Movie.2026.720p.WEB-DL-GRP", "https://example.test/a.mp4"),
            |_| false,
        );
        assert!(first.badges.is_empty());
        wait_until(|| *matched.lock().unwrap() == 1);
        let again = handle.present(
            deferred_stream("Movie.2026.720p.WEB-DL-GRP", "https://example.test/again.mp4"),
            |_| false,
        );
        assert_eq!(
            again
                .badges
                .iter()
                .map(|badge| badge.name.as_str())
                .collect::<Vec<_>>(),
            vec!["KNOWN-WEB"]
        );
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[test]
    fn deferred_matches_now_and_dedupes_queue_by_key() {
        let rules = deferred_rules("NOW-WEB", r"(?i)web-dl");
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let calls_matcher = calls.clone();
        let matcher: BadgeMatcherFn = std::sync::Arc::new(move |stream, _rules, cancel| {
            calls_matcher.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            matched_badges_with_cancel(
                stream,
                &compile(&deferred_rules("NOW-WEB", r"(?i)web-dl")),
                cancel,
            )
        });
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen_cb = seen.clone();
        let handle = DeferredStreamBadges::new(
            rules,
            Some(matcher),
            std::sync::Arc::new(move |matched| seen_cb.lock().unwrap().extend(matched.keys().cloned())),
        );
        let immediate = handle.present(
            deferred_stream(
                "Movie.2026.1080p.WEB-DL-GRP",
                "https://example.test/formatted.mp4",
            ),
            |stream| stream.url.as_deref() == Some("https://example.test/formatted.mp4"),
        );
        assert_eq!(
            immediate
                .badges
                .iter()
                .map(|badge| badge.name.as_str())
                .collect::<Vec<_>>(),
            vec!["NOW-WEB"]
        );
        let later = deferred_stream("Movie.2026.2160p.WEB-DL-GRP", "https://example.test/later.mp4");
        handle.present(later.clone(), |_| false);
        handle.present(later, |_| false);
        wait_until(|| seen.lock().unwrap().len() == 1);
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[test]
    fn deferred_pause_keeps_queue_resume_drains_cancel_forgets_and_batches() {
        let rules = deferred_rules("WEB", r"(?i)web-dl");
        let gate = std::sync::Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
        let started = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let matcher_gate = gate.clone();
        let matcher_started = started.clone();
        let matcher: BadgeMatcherFn = std::sync::Arc::new(move |stream, _rules, _cancel| {
            matcher_started.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let (lock, cv) = &*matcher_gate;
            let mut released = lock.lock().unwrap();
            while !*released {
                released = cv.wait(released).unwrap();
            }
            matched_badges_with_cancel(stream, &compile(&deferred_rules("WEB", r"(?i)web-dl")), &|| false)
        });
        let batches = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let batches_cb = batches.clone();
        let handle = DeferredStreamBadges::new(
            rules,
            Some(matcher),
            std::sync::Arc::new(move |matched| batches_cb.lock().unwrap().push(matched.len())),
        );
        for index in 0..10 {
            handle.present(
                deferred_stream(
                    &format!("Movie.2026.{index} WEB-DL"),
                    &format!("https://example.test/{index}.mp4"),
                ),
                |_| false,
            );
        }
        wait_until(|| started.load(std::sync::atomic::Ordering::SeqCst) > 0);
        handle.pause();
        {
            let (lock, cv) = &*gate;
            *lock.lock().unwrap() = true;
            cv.notify_all();
        }
        std::thread::sleep(std::time::Duration::from_millis(30));
        assert!(batches.lock().unwrap().is_empty());
        handle.resume();
        wait_until(|| batches.lock().unwrap().iter().sum::<usize>() == 10);
        assert_eq!(*batches.lock().unwrap(), vec![8, 2]);
        let cancelled_key = match_key(&deferred_stream(
            "Movie.2026.CANCEL WEB-DL",
            "https://example.test/c.mp4",
        ));
        handle.present(
            deferred_stream("Movie.2026.CANCEL WEB-DL", "https://example.test/c.mp4"),
            |_| false,
        );
        handle.cancel();
        handle.resume();
        std::thread::sleep(std::time::Duration::from_millis(30));
        assert!(handle.cached_badges(&cancelled_key).is_none());
    }
}
