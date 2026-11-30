@file:OptIn(ExperimentalTvMaterial3Api::class)

package com.kovelyx.tv.ui.screens.settings

import com.kovelyx.tv.ui.theme.KovelyxTheme

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.hilt.navigation.compose.hiltViewModel
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.res.stringResource
import androidx.tv.material3.ExperimentalTvMaterial3Api
import com.kovelyx.tv.R

@Composable
internal fun ProfileSettingsContent(
    onManageProfiles: () -> Unit,
    initialFocusRequester: FocusRequester? = null,
    viewModel: ProfileSettingsViewModel = hiltViewModel(),
) {
    val preference by viewModel.startupPreference.collectAsStateWithLifecycle()
    val profiles by viewModel.profiles.collectAsStateWithLifecycle()
    val activeId by viewModel.activeProfileId.collectAsStateWithLifecycle()
    val fixed = preference?.fixedKey != null
    val activeName = profiles.firstOrNull { it.id == activeId }?.name.orEmpty()
    Column(
        modifier = Modifier.fillMaxSize(),
        verticalArrangement = Arrangement.spacedBy(KovelyxTheme.spacing.md)
    ) {
        SettingsDetailHeader(
            title = stringResource(R.string.profile_title),
            subtitle = stringResource(R.string.profile_subtitle)
        )
        SettingsGroupCard(modifier = Modifier.fillMaxWidth()) {
            SettingsActionRow(
                title = stringResource(R.string.profile_manage_button),
                subtitle = null,
                onClick = onManageProfiles,
                modifier = if (initialFocusRequester != null) {
                    Modifier.focusRequester(initialFocusRequester)
                } else {
                    Modifier
                }
            )
            SettingsActionRow(
                title = stringResource(if (fixed) R.string.profile_fixed_startup_disable else R.string.profile_fixed_startup_enable),
                subtitle = stringResource(R.string.profile_fixed_startup_description,
                    viewModel.fixedProfileName(preference?.fixedKey, profiles) ?: activeName),
                onClick = { viewModel.setFixedStartupProfileEnabled(!fixed) },
            )
            SettingsActionRow(
                title = stringResource(if (preference?.rememberLast == true) R.string.profile_last_startup_disable else R.string.profile_last_startup_enable),
                subtitle = null,
                onClick = { viewModel.setRememberLastProfileEnabled(preference?.rememberLast != true) },
            )
        }
    }
}
