//! Looking for a setting (`settingsSearch.ts`): every page and every setting of a page is found by its
//! name, what is said about it, its page, its section and its category.
use super::controls::{Row, card, group, say, titled, words};
use super::*;
use gpui::{rgba, svg};

/// Where a result leads.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Place {
    About,
    Account,
    Addons,
    Advanced,
    Appearance,
    Audio,
    Catalogs,
    Collections,
    ContentDiscovery,
    ContinueWatching,
    HomeLayout,
    HoverPreview,
    Integrations,
    Interface,
    Layout,
    Licenses,
    MdbList,
    MediaServers,
    MetaScreen,
    P2p,
    Playback,
    Player,
    Plugins,
    Poster,
    SkipSegments,
    StreamSelection,
    Streams,
    Subtitles,
    Supporters,
    SwitchProfile,
    Tmdb,
    Tracking,
    UpNext,
    Usenet,
    Video,
}
use Place::*;

impl Place {
    /// The native page, its icon, its title and the category it is under.
    fn page(self) -> (&'static str, &'static str, &'static str, &'static str) {
        const LOOK: &str = "settings_group_look";
        const WATCH: &str = "settings_group_watch";
        const SERVICES: &str = "settings_group_services";
        const SYSTEM: &str = "settings_group_system";
        // The pages of playback are found under its name.
        const PLAYBACK: &str = "compose_settings_page_playback";
        match self {
            About => (
                "About",
                "material:info",
                "compose_settings_category_about",
                SYSTEM,
            ),
            Account => (
                "Account",
                "material:person",
                "compose_settings_page_account",
                "settings_group_you",
            ),
            Addons => (
                "Addons",
                "material:extension",
                "compose_settings_page_addons",
                WATCH,
            ),
            Advanced => (
                "Advanced",
                "material:build",
                "compose_settings_page_advanced",
                SYSTEM,
            ),
            Appearance => (
                "Appearance",
                "material:palette",
                "settings_appearance_title",
                LOOK,
            ),
            Audio => ("Audio", "material:volumeUp", PLAYBACK, WATCH),
            Catalogs => (
                catalogs::ROUTE,
                "material:grid",
                "compose_settings_page_layout",
                LOOK,
            ),
            Collections => (
                "Collections",
                "material:style",
                "compose_settings_page_layout",
                LOOK,
            ),
            ContentDiscovery => (
                "Content discovery",
                "material:explore",
                "compose_settings_page_content_discovery",
                WATCH,
            ),
            ContinueWatching => (
                "Continue Watching",
                "material:history",
                "compose_settings_page_continue_watching",
                LOOK,
            ),
            HomeLayout => (
                "Home Layout",
                "material:dashboard",
                "compose_settings_page_homescreen",
                LOOK,
            ),
            HoverPreview => (
                "Hover preview",
                "material:style",
                "compose_settings_page_hover_preview",
                LOOK,
            ),
            Integrations => (
                "Integrations",
                "material:link",
                "compose_settings_page_integrations",
                SERVICES,
            ),
            Interface => ("Player interface", "material:layers", PLAYBACK, WATCH),
            Layout => ("Layout", "material:grid", "compose_settings_page_layout", LOOK),
            Licenses => (
                "Licenses & attributions",
                "material:info",
                "compose_settings_page_licenses_attributions",
                SYSTEM,
            ),
            MdbList => (
                metadata::RATINGS,
                "material:link",
                "compose_settings_page_mdblist_ratings",
                SERVICES,
            ),
            MediaServers => (
                "Media servers",
                "material:dns",
                "compose_settings_page_media_servers",
                WATCH,
            ),
            MetaScreen => (
                "Detail Page",
                "material:description",
                "compose_settings_page_meta_screen",
                LOOK,
            ),
            P2p => ("P2P streaming", "material:hub", PLAYBACK, WATCH),
            Playback => ("Playback", "material:play", PLAYBACK, WATCH),
            Player => ("Player", "material:smartDisplay", PLAYBACK, WATCH),
            Plugins => (
                "Plugins",
                "material:power",
                "compose_settings_page_plugins",
                WATCH,
            ),
            Poster => (
                "Poster customization",
                "material:roundedCorner",
                "compose_settings_page_poster_customization",
                LOOK,
            ),
            SkipSegments => ("Skip segments", "material:fastForward", PLAYBACK, WATCH),
            StreamSelection => ("Stream selection", "material:playlistPlay", PLAYBACK, WATCH),
            Streams => (
                "Streams",
                "material:viewList",
                "compose_settings_page_streams",
                LOOK,
            ),
            Subtitles => ("Subtitles", "material:subtitles", PLAYBACK, WATCH),
            Supporters => (
                "Supporters & contributors",
                "material:favorite",
                "compose_settings_page_supporters_contributors",
                SYSTEM,
            ),
            SwitchProfile => (
                "Profiles",
                "material:people",
                "compose_settings_page_account",
                "settings_group_you",
            ),
            Tmdb => (
                metadata::TMDB,
                "material:link",
                "compose_settings_page_tmdb_enrichment",
                SERVICES,
            ),
            Tracking => (
                "Tracking",
                "material:sync",
                "compose_settings_page_tracking",
                SERVICES,
            ),
            UpNext => ("Up Next", "material:queuePlayNext", PLAYBACK, WATCH),
            Usenet => ("Usenet", "material:dns", "compose_settings_page_usenet", SERVICES),
            Video => ("Video", "material:videoSettings", PLAYBACK, WATCH),
        }
    }
    fn open(self, v: &mut super::Player, cx: &mut Context<super::Player>) {
        match self {
            Addons => v.section(Section::Addons, cx),
            Collections => v.open_collections(cx),
            place => v.open_setting(place.page().0, cx),
        }
    }
}

/// Its place, its name, what is said about it and its section, in the order they are found in. More
/// than one text can be said about it, or be its name. What this app does not have yet is not here.
#[rustfmt::skip]
const ENTRIES: &[(Place, &str, &str, &str)] = &[
    (SwitchProfile, "compose_settings_root_switch_profile_title", "compose_settings_root_switch_profile_description", "compose_settings_root_account_section"),
    (Account, "compose_settings_page_account", "compose_settings_root_account_description", ""),
    (Tracking, "compose_settings_page_tracking", "compose_settings_root_tracking_description", ""),
    (Appearance, "settings_appearance_title", "settings_appearance_description", ""),
    (Layout, "compose_settings_page_layout", "compose_settings_root_layout_description", ""),
    (About, "compose_settings_category_about", "compose_settings_root_about_description", ""),
    (Player, "settings_playback_page_player", "settings_playback_page_player_description", "settings_playback_page_player"),
    (StreamSelection, "settings_playback_page_stream_selection", "settings_playback_page_stream_selection_description", "settings_playback_page_stream_selection"),
    (UpNext, "settings_playback_page_up_next", "settings_playback_page_up_next_description", "settings_playback_page_up_next"),
    (SkipSegments, "settings_playback_page_skip", "settings_playback_page_skip_description", "settings_playback_page_skip"),
    (Interface, "settings_playback_page_interface", "settings_playback_page_interface_description", "settings_playback_page_interface"),
    (Audio, "settings_playback_page_audio", "settings_playback_page_audio_description", "settings_playback_page_audio"),
    (Subtitles, "settings_playback_page_subtitles", "settings_playback_page_subtitles_description", "settings_playback_page_subtitles"),
    (Video, "settings_playback_page_video", "settings_playback_page_video_description", "settings_playback_page_video"),
    (P2p, "settings_playback_page_p2p", "settings_playback_page_p2p_description", "settings_playback_page_p2p"),
    (Advanced, "compose_settings_page_advanced", "compose_settings_root_advanced_description", ""),
    (ContentDiscovery, "compose_settings_page_content_discovery", "compose_settings_root_content_discovery_description", ""),
    (ContentDiscovery, "settings_content_discovery_recent_searches", "settings_content_discovery_recent_searches_description", "settings_content_discovery_section_search"),
    (Playback, "compose_settings_page_playback", "settings_playback_subtitle", ""),
    (Streams, "compose_settings_page_streams", "compose_settings_root_streams_description", ""),
    (Integrations, "compose_settings_page_integrations", "compose_settings_root_integrations_description", ""),
    (Supporters, "compose_settings_page_supporters_contributors", "about_supporters_contributors_subtitle", ""),
    (Licenses, "compose_settings_page_licenses_attributions", "about_licenses_attributions_subtitle", ""),
    (Licenses, "settings_licenses_attributions_nuvio_title", "settings_licenses_attributions_nuvio_license", "compose_settings_root_about_section"),
    (Licenses, "settings_licenses_attributions_tmdb_title", "settings_licenses_attributions_tmdb_body", "compose_settings_root_about_section"),
    (Licenses, "settings_licenses_attributions_trakt_title", "settings_licenses_attributions_trakt_body", "compose_settings_root_about_section"),
    (Licenses, "settings_licenses_attributions_simkl_title", "settings_licenses_attributions_simkl_body", "compose_settings_root_about_section"),
    (Licenses, "settings_licenses_attributions_premiumize_title", "settings_licenses_attributions_premiumize_body", "compose_settings_root_about_section"),
    (Licenses, "settings_licenses_attributions_torbox_title", "settings_licenses_attributions_torbox_body", "compose_settings_root_about_section"),
    (Licenses, "settings_licenses_attributions_mdblist_title", "settings_licenses_attributions_mdblist_body", "compose_settings_root_about_section"),
    (Licenses, "settings_licenses_attributions_introdb_title", "settings_licenses_attributions_introdb_body", "compose_settings_root_about_section"),
    (Licenses, "settings_licenses_attributions_imdb_title", "settings_licenses_attributions_imdb_body", "compose_settings_root_about_section"),
    (Licenses, "settings_licenses_attributions_exoplayer_title", "settings_licenses_attributions_exoplayer_license", "compose_settings_root_about_section"),
    (Account, "settings_account_status", "", "compose_settings_page_account"),
    (Account, "settings_account_sign_out", "", "compose_settings_page_account"),
    (Appearance, "settings_appearance_section_theme", "", "settings_appearance_section_theme"),
    (Appearance, "settings_appearance_amoled_black", "settings_appearance_amoled_description", "settings_appearance_section_display"),
    (Layout, "settings_appearance_nav_bar_style", "", "settings_appearance_nav_bar_style"),
    (Appearance, "settings_appearance_app_language", "", "settings_appearance_section_display"),
    (Advanced, "settings_advanced_remember_last_profile", "settings_advanced_remember_last_profile_description", "settings_advanced_section_startup"),
    #[cfg(windows)]
    (Advanced, "settings_advanced_close_to_tray", "settings_advanced_close_to_tray_description", "settings_advanced_section_window_behavior"),
    (Advanced, "settings_advanced_controller_input", "settings_advanced_controller_input_description", "settings_advanced_section_controller"),
    (Advanced, "settings_advanced_controller_sounds", "settings_advanced_controller_sounds_description", "settings_advanced_section_controller"),
    (Advanced, "settings_advanced_clear_cw_cache", "settings_advanced_clear_cw_cache_subtitle", "settings_advanced_section_cache"),
    (ContinueWatching, "compose_settings_page_continue_watching", "settings_appearance_continue_watching_description", ""),
    (Poster, "compose_settings_page_poster_customization", "settings_appearance_poster_customization_description", ""),
    (HomeLayout, "settings_meta_background_mode_normal settings_meta_background_mode_cinematic settings_meta_background_mode_dominant", "settings_homescreen_background_mode_description", "settings_homescreen_section_hero"),
    (Poster, "settings_poster_show_library_badge", "settings_appearance_poster_customization_description", "settings_appearance_section_home"),
    (HoverPreview, "compose_settings_page_hover_preview", "settings_appearance_hover_preview_description", ""),
    (Addons, "compose_settings_page_addons", "settings_content_discovery_addons_description", ""),
    (MediaServers, "compose_settings_page_media_servers", "settings_content_discovery_media_servers_description", ""),
    (Plugins, "compose_settings_page_plugins", "settings_content_discovery_plugins_description", ""),
    (HomeLayout, "compose_settings_page_homescreen", "settings_content_discovery_homescreen_description", ""),
    (MetaScreen, "compose_settings_page_meta_screen", "settings_content_discovery_meta_screen_description", ""),
    (Catalogs, "compose_settings_page_catalogs", "settings_content_discovery_catalogs_description", "settings_content_discovery_section_home"),
    (Catalogs, "settings_homescreen_follow_addons_order", "settings_homescreen_follow_addons_order_description", "settings_content_discovery_section_home"),
    (Collections, "collections_header", "settings_content_discovery_collections_description", "settings_appearance_section_home"),
    (Streams, "settings_stream_addon_logo_title", "settings_stream_addon_logo_description", "settings_stream_display_section"),
    (Streams, "settings_stream_size_badges_title", "settings_stream_size_badges_description", "settings_stream_badges_section"),
    (Streams, "settings_stream_badge_position_title", "settings_stream_badge_position_description", "settings_stream_badges_section"),
    (Streams, "settings_stream_badge_urls_title", "settings_stream_badge_urls_search_description", "settings_stream_badges_section"),
    (Interface, "settings_playback_show_loading_overlay", "settings_playback_show_loading_overlay_description", "settings_playback_page_interface"),
    (Interface, "settings_playback_pause_overlay", "settings_playback_pause_overlay_description", "settings_playback_page_interface"),
    (Interface, "settings_playback_exo_chapters", "settings_playback_chapters_description", "settings_playback_page_interface"),
    (Interface, "settings_playback_chapter_title", "settings_playback_chapter_title_description", "settings_playback_page_interface"),
    (Audio, "settings_playback_preferred_audio_language", "", "settings_playback_page_audio"),
    (Audio, "settings_playback_secondary_audio_language", "", "settings_playback_page_audio"),
    (Subtitles, "subtitle_font", "subtitle_font_import_hint", "settings_playback_page_subtitles"),
    (Subtitles, "subtitle_background_opacity", "", "settings_playback_page_subtitles"),
    (Subtitles, "subtitle_background_roundness", "", "settings_playback_page_subtitles"),
    (Subtitles, "subtitle_shadow", "subtitle_shadow_description", "settings_playback_page_subtitles"),
    (Subtitles, "settings_playback_preferred_subtitle_language", "", "settings_playback_page_subtitles"),
    (Subtitles, "settings_playback_secondary_subtitle_language", "", "settings_playback_page_subtitles"),
    (StreamSelection, "settings_playback_reuse_last_link", "settings_playback_reuse_last_link_description", "settings_playback_page_stream_selection"),
    (StreamSelection, "settings_playback_last_link_cache_duration", "", "settings_playback_page_stream_selection"),
    (StreamSelection, "settings_playback_stream_selection_mode", "", "settings_playback_page_stream_selection"),
    (StreamSelection, "settings_playback_regex_pattern", "", "settings_playback_page_stream_selection"),
    (StreamSelection, "settings_playback_stream_timeout", "settings_playback_stream_timeout_description", "settings_playback_page_stream_selection"),
    (StreamSelection, "settings_playback_source_scope", "", "settings_playback_page_stream_selection"),
    (StreamSelection, "settings_playback_allowed_addons", "", "settings_playback_page_stream_selection"),
    (StreamSelection, "settings_playback_allowed_plugins", "", "settings_playback_page_stream_selection"),
    (Video, "settings_playback_decoder_priority", "", "settings_playback_page_video"),
    (Audio, "settings_playback_remember_audio_delay", "settings_playback_remember_audio_delay_description", "settings_playback_page_audio"),
    (Audio, "settings_playback_downmix", "settings_playback_downmix_description", "settings_playback_page_audio"),
    (SkipSegments, "settings_playback_skip_intro_outro_recap", "settings_playback_skip_intro_outro_recap_description", "settings_playback_page_skip"),
    (SkipSegments, "settings_playback_anime_skip", "settings_playback_anime_skip_description", "settings_playback_page_skip"),
    (SkipSegments, "settings_playback_anime_skip_client_id", "settings_playback_anime_skip_client_id_description", "settings_playback_page_skip"),
    (SkipSegments, "settings_playback_intro_submit_enabled", "settings_playback_intro_submit_enabled_description", "settings_playback_page_skip"),
    (SkipSegments, "settings_playback_introdb_api_key", "settings_playback_introdb_api_key_description", "settings_playback_page_skip"),
    (UpNext, "settings_playback_auto_play_next_episode", "settings_playback_auto_play_next_episode_description", "settings_playback_page_up_next"),
    (UpNext, "settings_playback_still_watching", "settings_playback_still_watching_description", "settings_playback_page_up_next"),
    (UpNext, "settings_playback_still_watching_threshold", "", "settings_playback_page_up_next"),
    (UpNext, "settings_playback_prefer_binge_group", "settings_playback_prefer_binge_group_description", "settings_playback_page_up_next"),
    (UpNext, "settings_playback_threshold_mode", "", "settings_playback_page_up_next"),
    (UpNext, "settings_playback_threshold_percentage", "settings_playback_threshold_percentage_description", "settings_playback_page_up_next"),
    (UpNext, "settings_playback_minutes_before_end", "settings_playback_minutes_before_end_description", "settings_playback_page_up_next"),
    (ContinueWatching, "settings_continue_watching_show_title", "settings_continue_watching_show_description", "settings_continue_watching_section_visibility"),
    (ContinueWatching, "settings_continue_watching_use_episode_thumbnails_title", "settings_continue_watching_use_episode_thumbnails_description", "settings_continue_watching_section_up_next_behavior"),
    (ContinueWatching, "settings_continue_watching_up_next_title", "settings_continue_watching_up_next_description", "settings_continue_watching_section_up_next_behavior"),
    (ContinueWatching, "settings_continue_watching_show_unaired_next_up_title", "settings_continue_watching_show_unaired_next_up_description", "settings_continue_watching_section_up_next_behavior"),
    (ContinueWatching, "settings_continue_watching_blur_next_up_title", "settings_continue_watching_blur_next_up_description", "settings_continue_watching_section_up_next_behavior"),
    (ContinueWatching, "settings_continue_watching_click_action_title", "settings_continue_watching_click_action_description", "settings_continue_watching_section_up_next_behavior"),
    (ContinueWatching, "settings_continue_watching_resume_prompt_title", "settings_continue_watching_resume_prompt_description", "settings_continue_watching_section_on_launch"),
    (Poster, "settings_poster_card_width", "", "settings_poster_card_style"),
    (Poster, "settings_poster_card_radius", "", "settings_poster_card_style"),
    (Poster, "settings_poster_landscape_mode", "", "settings_poster_card_style"),
    (Poster, "settings_poster_hide_labels", "", "settings_poster_card_style"),
    (Poster, "settings_card_depth_title", "settings_card_depth_description", "settings_card_depth_title"),
    (Poster, "settings_card_depth_edge", "", "settings_card_depth_title"),
    (Poster, "settings_card_depth_sheen", "", "settings_card_depth_title"),
    (HomeLayout, "settings_homescreen_show_hero", "settings_homescreen_show_hero_description", "settings_homescreen_section_hero"),
    (HomeLayout, "layout_catalog_type", "layout_catalog_type_sub", "settings_homescreen_section_hero"),
    (HomeLayout, "layout_hide_unreleased", "layout_hide_unreleased_sub", "settings_homescreen_section_hero"),
    (HomeLayout, "settings_homescreen_section_hero_sources", "", "settings_homescreen_section_hero"),
    (HomeLayout, "settings_homescreen_section_catalogs", "", "settings_homescreen_section_hero"),
    (MetaScreen, "settings_meta_background_mode", "settings_meta_background_mode_description", "settings_meta_section_appearance"),
    (MetaScreen, "settings_meta_tab_layout", "settings_meta_tab_layout_description", "settings_meta_section_appearance"),
    (MetaScreen, "layout_overall_ratings", "layout_overall_ratings_sub_on layout_overall_ratings_sub_off", "settings_meta_section_appearance"),
    (MetaScreen, "layout_episode_ratings", "layout_episode_ratings_sub layout_ratings_show layout_ratings_hide layout_ratings_hide_unwatched", "settings_meta_section_appearance"),
    (MetaScreen, "settings_meta_episode_cards", "settings_meta_episode_cards_description", "settings_meta_section_appearance"),
    (MetaScreen, "random_episode_title", "layout_random_episode_sub", "settings_meta_section_appearance"),
    (MetaScreen, "settings_meta_blur_unwatched_episodes", "settings_meta_blur_unwatched_episodes_description", "settings_meta_section_appearance"),
    (MetaScreen, "settings_meta_overview", "settings_meta_overview_description", "settings_meta_section_sections"),
    (MetaScreen, "settings_meta_actions", "settings_meta_actions_description", "settings_meta_section_sections"),
    (MetaScreen, "settings_meta_details", "settings_meta_details_description", "settings_meta_section_sections"),
    (MetaScreen, "settings_meta_trailers", "settings_meta_trailers_description", "settings_meta_section_sections"),
    (MetaScreen, "settings_meta_cast", "settings_meta_cast_description", "settings_meta_section_sections"),
    (MetaScreen, "settings_meta_episodes", "settings_meta_episodes_description", "settings_meta_section_sections"),
    (MetaScreen, "settings_meta_production", "settings_meta_production_description", "settings_meta_section_sections"),
    (MetaScreen, "settings_meta_more_like_this", "settings_meta_more_like_this_description", "settings_meta_section_sections"),
    (MetaScreen, "settings_meta_collection", "settings_meta_collection_description", "settings_meta_section_sections"),
    (MetaScreen, "settings_meta_comments", "settings_meta_comments_description", "settings_meta_section_sections"),
    (Tmdb, "compose_settings_page_tmdb_enrichment", "settings_integrations_tmdb_description", ""),
    (MdbList, "compose_settings_page_mdblist_ratings", "settings_integrations_mdblist_description", ""),
    (Usenet, "compose_settings_page_usenet", "settings_integrations_usenet_description", ""),
    (Tmdb, "settings_tmdb_enable_enrichment", "settings_tmdb_enable_enrichment_description", "settings_tmdb_section_title"),
    (Tmdb, "settings_tmdb_personal_api_key", "settings_tmdb_api_key_override_description", "settings_tmdb_section_title"),
    (Tmdb, "settings_tmdb_preferred_language", "settings_tmdb_preferred_language_description", "settings_tmdb_section_localization"),
    (Tmdb, "settings_tmdb_module_trailers", "settings_tmdb_module_trailers_description", "settings_tmdb_section_modules"),
    (Tmdb, "settings_tmdb_module_artwork", "settings_tmdb_module_artwork_description", "settings_tmdb_section_modules"),
    (Tmdb, "settings_tmdb_module_basic_info", "settings_tmdb_module_basic_info_description", "settings_tmdb_section_modules"),
    (Tmdb, "settings_tmdb_module_details", "settings_tmdb_module_details_description", "settings_tmdb_section_modules"),
    (Tmdb, "settings_tmdb_module_credits", "settings_tmdb_module_credits_description", "settings_tmdb_section_modules"),
    (Tmdb, "settings_tmdb_module_production_companies", "settings_tmdb_module_production_companies_description", "settings_tmdb_section_modules"),
    (Tmdb, "settings_tmdb_module_networks", "settings_tmdb_module_networks_description", "settings_tmdb_section_modules"),
    (Tmdb, "settings_tmdb_module_episodes", "settings_tmdb_module_episodes_description", "settings_tmdb_section_modules"),
    (Tmdb, "settings_tmdb_module_season_posters", "settings_tmdb_module_season_posters_description", "settings_tmdb_section_modules"),
    (Tmdb, "settings_tmdb_module_more_like_this", "settings_tmdb_module_more_like_this_description", "settings_tmdb_section_modules"),
    (Tmdb, "settings_tmdb_module_collections", "settings_tmdb_module_collections_description", "settings_tmdb_section_modules"),
    (MdbList, "settings_mdb_enable_ratings", "settings_mdb_enable_ratings_description", "settings_mdb_section_title"),
    (MdbList, "settings_mdb_show_on_hero", "settings_mdb_show_on_hero_description", "settings_mdb_section_title"),
    (MdbList, "settings_mdb_api_key_title", "settings_mdb_api_key_description", "settings_mdb_section_api_key"),
    (MdbList, "source_imdb", "", "settings_mdb_section_rating_providers"),
    (MdbList, "source_tmdb", "", "settings_mdb_section_rating_providers"),
    (MdbList, "source_rotten_tomatoes", "", "settings_mdb_section_rating_providers"),
    (MdbList, "source_metacritic", "", "settings_mdb_section_rating_providers"),
    (MdbList, "source_trakt", "", "settings_mdb_section_rating_providers"),
    (MdbList, "source_letterboxd", "", "settings_mdb_section_rating_providers"),
    (MdbList, "source_audience_score", "", "settings_mdb_section_rating_providers"),
    (Tracking, "trakt_library_source_trakt", "settings_trakt_intro_description", "settings_tracking_services"),
    (Tracking, "tracking_source_simkl", "settings_simkl_sign_in_description", "settings_tracking_services"),
    (Tracking, "tracking_source_mdblist", "settings_mdblist_sign_in_description", "settings_tracking_services"),
    (Tracking, "trakt_library_source_title", "trakt_library_source_subtitle", "settings_tracking_features"),
    (Tracking, "trakt_watch_progress_title", "trakt_watch_progress_subtitle", "settings_tracking_features"),
    (Tracking, "trakt_continue_watching_window", "trakt_continue_watching_subtitle", "settings_tracking_features"),
    (Tracking, "settings_trakt_comments", "settings_trakt_comments_description", "settings_tracking_features"),
    (Tracking, "trakt_more_like_this_source_title", "trakt_more_like_this_source_subtitle", "settings_tracking_features"),
];

struct Entry {
    place: Place,
    title: String,
    about: String,
    page: &'static str,
    section: &'static str,
    category: &'static str,
}
impl Entry {
    fn matches(&self, words: &[&str]) -> bool {
        let text = [
            self.title.as_str(),
            self.about.as_str(),
            self.page,
            self.section,
            self.category,
        ];
        let text = text.join(" ").to_lowercase();
        words.iter().all(|word| text.contains(word))
    }
    /// What is said about it, or else where it is.
    fn described(self) -> String {
        if !self.about.trim().is_empty() {
            return self.about;
        }
        let mut place = vec![self.page, self.section];
        place.retain(|part| !part.trim().is_empty());
        place.dedup();
        place.join(" - ")
    }
}

/// What there is to find, in the interface's language.
fn entries(
    account: bool,
    usenet: bool,
    say: impl Fn(&'static str) -> &'static str,
) -> impl Iterator<Item = Entry> {
    let (_, _, page, category) = Advanced.page();
    let (page, category) = (say(page), say(category));
    let cache = performance::search(account).map(move |title| Entry {
        place: Advanced,
        title: title.to_owned(),
        about: String::new(),
        page,
        category,
        section: performance::TITLE,
    });
    ENTRIES
        .iter()
        .filter_map(move |&(place, title, about, section)| {
            let there = match place {
                SwitchProfile => account,
                Account => account || title != "settings_account_sign_out",
                Usenet => usenet,
                _ => true,
            };
            let text = |key: &'static str| if key.is_empty() { "" } else { say(key) };
            let texts = |keys: &'static str, between| {
                let texts: Vec<_> = keys.split_whitespace().map(text).collect();
                texts.join(between)
            };
            there.then(|| {
                let (_, _, page, category) = place.page();
                Entry {
                    place,
                    title: texts(title, " · "),
                    about: texts(about, " "),
                    page: text(page),
                    section: text(section),
                    category: text(category),
                }
            })
        })
        .chain(cache)
}
fn found(query: &str, entries: impl Iterator<Item = Entry>) -> Vec<Entry> {
    let query = query.trim().to_lowercase();
    let words: Vec<_> = query.split_whitespace().collect();
    entries.filter(|entry| entry.matches(&words)).collect()
}

pub(super) fn results(query: &str, a: &Desktop, cx: &Context<super::Player>) -> Div {
    let account = matches!(a.host, Some(Host::Cloud(..)));
    let usenet = a
        .data
        .as_ref()
        .is_some_and(|data| data.engines.usenet.installed());
    let found = found(query, entries(account, usenet, |key| say(cx, key)));
    let results = titled(say(cx, "settings_search_results_section"));
    if found.is_empty() {
        let none = words(16., 24.)
            .px(px(20.))
            .around(18.)
            .text_color(rgb(dialog::TEXT))
            .font_weight(FontWeight::MEDIUM)
            .child(say(cx, "settings_search_empty"));
        return results.child(group(a).child(none));
    }
    let row = |(i, entry): (usize, Entry)| {
        let (place, title) = (entry.place, entry.title.clone());
        Row::open(
            format!("setting-hit-{i}"),
            title,
            entry.described(),
            move |v, cx| place.open(v, cx),
        )
        .icon(place.page().1)
    };
    results.child(card(found.into_iter().enumerate().map(row).collect(), a, cx))
}

/// The field at the top of the first page.
pub(super) fn field(a: &Desktop, cx: &Context<super::Player>) -> Div {
    let field = Field::SettingsSearch;
    let active = a.fields.focus == Some(field);
    let hint = say(cx, "settings_search_placeholder");
    let input = super::super::view::input(field, "settings-search", hint, a, cx)
        .max_w_full()
        .h(px(56.))
        .py(px(0.))
        .pl(px(if active { 52. } else { 53. }))
        .pr(px(48.))
        .flex()
        .items_center()
        .rounded(px(16.))
        .bg(rgb(shell::colors(a).background_card.to_rgb_u32()))
        .when(active, |s| {
            let ring = shell::colors(a).focus_ring.to_rgb_u32();
            s.border_2().border_color(rgb(ring))
        })
        .when(!active, |s| s.border_color(rgba(0x49454f6b)))
        .text_size(px(15. * dialog::SCALE))
        .line_height(px(22. * dialog::SCALE));
    let glass = svg()
        .path("material:search")
        .absolute()
        .left(px(12.))
        .top(px(16.))
        .size(px(24.))
        .text_color(rgb(dialog::MUTED));
    let clear = (!a.fields.get(field).trim().is_empty()).then(|| {
        controls::icon_button(
            "settings-search-clear".into(),
            say(cx, "compose_search_clear"),
            "material:roundedClose",
            rgb(dialog::MUTED),
            cx,
            move |v, cx| {
                v.app().fields.get_mut(field).clear();
                v.app().fields.focus_on(field);
                cx.notify();
            },
        )
        .absolute()
        .top(px(4.))
        .right(px(0.))
    });
    let whole = div()
        .relative()
        .w_full()
        .child(input)
        .child(glass)
        .children(clear);
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    let whole = whole.child(pieces::marked("Search settings".into()));
    whole
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The names of the texts say enough about them.
    fn hits(query: &str, account: bool) -> Vec<Place> {
        let found = found(query, entries(account, true, |key| key));
        found.into_iter().map(|entry| entry.place).collect()
    }

    #[test]
    fn every_word_has_to_be_somewhere_in_a_setting() {
        assert_eq!(hits("  AMOLED ", false), [Appearance]);
        assert_eq!(hits("card_depth sheen", false), [Poster]);
        assert!(hits("sheen amoled", false).is_empty());
        // The pages of playback are found under its name.
        assert!(hits("page_playback downmix", false).contains(&Audio));
    }

    #[test]
    fn every_text_is_one_of_the_interface() {
        let known: Vec<_> = include_str!("../../../locales.keys").lines().collect();
        for (place, title, about, section) in ENTRIES {
            let (_, _, page, category) = place.page();
            for key in [title, about, section, page, category]
                .join(" ")
                .split_whitespace()
            {
                assert!(known.contains(&key), "{key}");
            }
        }
    }

    #[test]
    fn what_needs_an_account_is_found_with_one() {
        assert_eq!(hits("switch_profile", true), [SwitchProfile]);
        assert!(hits("switch_profile", false).is_empty());
        assert!(hits("sign_out", false).is_empty());
    }

    #[test]
    fn a_setting_without_a_text_says_where_it_is() {
        let about = |query: &str| {
            let mut found = found(query, entries(true, true, |key| key));
            found.remove(0).described()
        };
        assert_eq!(
            about("app_language"),
            "settings_appearance_title - settings_appearance_section_display"
        );
        assert_eq!(about("account_status"), "compose_settings_page_account");
    }
}
