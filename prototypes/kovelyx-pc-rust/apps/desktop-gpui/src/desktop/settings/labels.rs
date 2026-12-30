//! Translate presentation only. Route keys, element IDs and stored preferences stay canonical.
use gpui::App;

pub(super) fn page<'a>(cx: &App, route: &'a str) -> &'a str {
    let (key, english) = match route {
        "Settings" => ("compose_settings_page_root", "Settings"),
        "Account" => ("compose_settings_page_account", "Account"),
        "Profiles" => ("profile_manage_profiles", "Manage Profiles"),
        "Switch Profile" => ("compose_settings_root_switch_profile_title", "Switch Profile"),
        "Appearance" => ("settings_appearance_title", "Appearance"),
        "Layout" => ("compose_settings_page_layout", "Layout"),
        "Home Layout" => ("compose_settings_page_homescreen", "Home Layout"),
        "Catalogs" => ("compose_settings_page_catalogs", "Catalogs"),
        "Continue Watching" => ("compose_settings_page_continue_watching", "Continue Watching"),
        "Hover preview" => ("compose_settings_page_hover_preview", "Hover preview"),
        "Poster customization" => (
            "compose_settings_page_poster_customization",
            "Poster customization",
        ),
        "Detail Page" => ("compose_settings_page_meta_screen", "Detail Page"),
        "Streams" => ("compose_settings_page_streams", "Streams"),
        "App language" => ("settings_appearance_app_language", "App language"),
        "Content discovery" | "Content & Discovery" => {
            ("compose_settings_page_content_discovery", "Content & Discovery")
        }
        "Playback" => ("compose_settings_page_playback", "Playback"),
        "Player" => ("settings_playback_page_player", "Player"),
        "Stream selection" => ("settings_playback_page_stream_selection", "Stream selection"),
        "Player interface" => ("settings_playback_page_interface", "Player interface"),
        "Video" => ("settings_playback_page_video", "Video"),
        "Audio" => ("settings_playback_page_audio", "Audio"),
        "Subtitles" => ("settings_playback_page_subtitles", "Subtitles"),
        "Skip segments" => ("settings_playback_page_skip", "Skip segments"),
        "Up Next" => ("settings_playback_page_up_next", "Up Next"),
        "P2P streaming" => ("settings_playback_page_p2p", "P2P streaming"),
        "Integrations" => ("compose_settings_page_integrations", "Integrations"),
        super::debrid::ROUTE => ("compose_settings_page_debrid", "Connected Services"),
        super::metadata::TMDB => ("compose_settings_page_tmdb_enrichment", "TMDB Enrichment"),
        super::metadata::RATINGS => ("compose_settings_page_mdblist_ratings", "MDBList Ratings"),
        super::plugins::ROUTE => ("compose_settings_page_plugins", "Plugins"),
        "Tracking" => ("compose_settings_page_tracking", "Tracking"),
        "Media servers" => ("compose_settings_page_media_servers", "Media servers"),
        super::servers::ONE => ("compose_settings_page_media_server", "Media server"),
        super::usenet::ALL => ("compose_settings_page_usenet", "Usenet"),
        super::usenet::SORTING => ("compose_settings_page_usenet_sorting", "Usenet sorting"),
        super::usenet::STATS => ("compose_settings_page_usenet_stats", "Usenet statistics"),
        super::usenet::DIAGNOSTICS => ("compose_settings_page_usenet_diagnostics", "Usenet diagnostics"),
        "Advanced" => ("compose_settings_page_advanced", "Advanced"),
        "About" => ("compose_settings_category_about", "About"),
        super::supporters::ROUTE => (
            "compose_settings_page_supporters_contributors",
            "Supporters & contributors",
        ),
        "Licenses & attributions" => (
            "compose_settings_page_licenses_attributions",
            "Licenses & attributions",
        ),
        "Gamepad" => ("settings_advanced_controller_input", "Controller Input"),
        "Addons" => ("compose_settings_page_addons", "Addons"),
        "Collections" => ("collections_header", "Collections"),
        "Watch party" => ("party_title", "Watch party"),
        _ => return route,
    };
    crate::locale::tr(cx, key, english)
}
