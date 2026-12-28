package com.kovelyx.tv.ui.screens.settings

import com.kovelyx.maintenance.ui.foldSettingText
import com.kovelyx.maintenance.ui.settingAliases
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Search
import androidx.compose.material3.Icon
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import com.kovelyx.tv.R

internal fun matchesSetting(text: String, query: String): Boolean {
    val index = text.foldSettingText()
    return query.foldSettingText().split(' ').all { it in index }
}

private fun SettingsCategory.topics() = when (this) {
    SettingsCategory.ACCOUNT -> listOf(R.string.settings_account_section_subtitle)
    SettingsCategory.PROFILES -> listOf(R.string.profile_pin_title, R.string.profile_add, R.string.profile_avatar_color)
    SettingsCategory.APPEARANCE -> listOf(R.string.appearance_language, R.string.appearance_color_theme, R.string.appearance_app_icon_and_banner)
    SettingsCategory.LAYOUT -> listOf(R.string.layout_section_home, R.string.layout_landscape_posters)
    SettingsCategory.CONTENT_DISCOVERY -> listOf(R.string.addon_title, R.string.settings_plugins)
    SettingsCategory.PLAYBACK -> listOf(R.string.playback_section_player_title, R.string.playback_section_subtitles,
        R.string.audio_preferred_lang, R.string.sub_text_color, R.string.sub_size, R.string.settings_p2p_title)
    SettingsCategory.INTEGRATION -> listOf(R.string.tmdb_more_like_this_title, R.string.tmdb_language_dialog_title, R.string.mdblist_title,
        R.string.settings_org_debrid_title, R.string.settings_animeskip_subtitle)
    SettingsCategory.TRACKING -> listOf(R.string.trakt_more_like_this_source_title, R.string.mdblist_trakt_title, R.string.trakt_watch_progress_title, R.string.trakt_library_source_title)
    SettingsCategory.ADVANCED -> listOf(R.string.advanced_section_cache, R.string.settings_network, R.string.experience_mode_group_title)
    SettingsCategory.ABOUT -> listOf(R.string.update_title, R.string.about_update_banner_title)
    else -> emptyList()
}

@Composable
internal fun SettingsFinderButton(open: () -> Unit) {
    var focused by remember { mutableStateOf(false) }
    Row(
        Modifier.padding(bottom = 10.dp).fillMaxWidth().heightIn(min = 52.dp)
            .background(if (focused) Color.White else Color(0xFF29243F), RoundedCornerShape(24.dp))
            .onFocusChanged { focused = it.isFocused }.clickable(onClick = open)
            .padding(horizontal = 22.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(14.dp)
    ) {
        val ink = if (focused) Color(0xFF201538) else Color.White
        Icon(Icons.Default.Search, null, Modifier.size(24.dp), tint = ink)
        Text(stringResource(R.string.settings_search_toggle), color = ink, fontSize = 18.sp)
    }
}

@Composable
internal fun SettingsFinder(
    sections: List<SettingsSectionSpec>,
    onDismiss: () -> Unit,
    select: (SettingsSectionSpec) -> Unit
) {
    var query by remember { mutableStateOf("") }
    val field = remember { FocusRequester() }
    Dialog(onDismissRequest = onDismiss, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Column(Modifier.widthIn(max = 720.dp).fillMaxWidth(.8f).fillMaxHeight(.85f)
            .background(Color(0xFF171426), RoundedCornerShape(22.dp)).padding(20.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp)) {
            OutlinedTextField(
                value = query, onValueChange = { query = it }, singleLine = true,
                label = { Text(stringResource(R.string.settings_search_toggle), color = Color.White) },
                modifier = Modifier.fillMaxWidth().focusRequester(field),
                colors = OutlinedTextFieldDefaults.colors(focusedTextColor = Color.White,
                    unfocusedTextColor = Color.White, focusedBorderColor = Color(0xFFC9AEFF),
                    cursorColor = Color.White)
            )
            LaunchedEffect(Unit) { field.requestFocus() }
            val results = sections.map { section ->
                val labels = section.category.topics().map { stringResource(it) }
                val keywords = when (section.category) {
                    SettingsCategory.PLAYBACK -> settingAliases("playback") + " autoplay"
                    SettingsCategory.ADVANCED -> settingAliases("sync-status")
                    SettingsCategory.INTEGRATION -> settingAliases("tmdb-api-key") + " " + settingAliases("tmdb-more-like-this") + " TMDB IMDb Anime Skip metadata"
                    SettingsCategory.TRACKING -> settingAliases("tracking") + " " + settingAliases("trakt-more-like-this-source") + " trakt simkl"
                    SettingsCategory.ACCOUNT -> settingAliases("account") + " connexion"
                    SettingsCategory.PROFILES -> settingAliases("switch-profile")
                    SettingsCategory.CONTENT_DISCOVERY -> settingAliases("collections") + " " + settingAliases("addons")
                    else -> ""
                }
                section to (labels + keywords)
            }.filter { (section, labels) -> matchesSetting(section.title + " " + labels.joinToString(" "), query) }
            if (results.isEmpty()) Text(stringResource(R.string.search_no_results_title), color = Color.White)
            LazyColumn(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                items(results, key = { it.first.category.name }) { (section, labels) ->
                    var focused by remember { mutableStateOf(false) }
                    val hints = labels.dropLast(1).sortedByDescending { matchesSetting(it, query) }
                    Column(Modifier.fillMaxWidth()
                        .background(if (focused) Color(0xFF6644B2) else Color(0xFF28233C), RoundedCornerShape(12.dp))
                        .onFocusChanged { focused = it.isFocused }.clickable { select(section) }
                        .padding(horizontal = 14.dp, vertical = 10.dp)) {
                        Text(section.title, color = Color.White, fontSize = 17.sp)
                        if (hints.isNotEmpty()) Text(hints.take(3).joinToString(" · "), color = Color(0xFFE0D9F6), fontSize = 13.sp)
                    }
                }
            }
        }
    }
}
