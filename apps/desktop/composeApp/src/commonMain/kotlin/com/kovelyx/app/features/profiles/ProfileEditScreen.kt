package com.kovelyx.app.features.profiles

import com.kovelyx.maintenance.ui.rememberProfileArtworkColor
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Person
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.kovelyx.app.core.ui.KovelyxAsyncImage as AsyncImage
import com.kovelyx.app.core.auth.AuthRepository
import com.kovelyx.app.core.auth.AuthState
import com.kovelyx.app.core.cloud.CloudflareAccountClient
import com.kovelyx.app.features.settings.AccountProfileSharingCard
import com.kovelyx.app.core.ui.KovelyxInputField
import com.kovelyx.app.core.ui.KovelyxPrimaryButton
import com.kovelyx.app.core.ui.KovelyxScreen
import com.kovelyx.app.core.ui.KovelyxScreenHeader
import com.kovelyx.app.core.ui.KovelyxStatusModal
import com.kovelyx.app.core.ui.KovelyxSurfaceCard
import com.kovelyx.app.core.ui.themePalette
import com.kovelyx.app.features.membership.CosmeticEntitlement
import com.kovelyx.app.features.membership.MemberAccessRepository
import com.kovelyx.app.features.membership.ProfileBackgroundRepository
import kotlinx.coroutines.launch
import nuvio.composeapp.generated.resources.*
import org.jetbrains.compose.resources.stringResource

@Composable
fun ProfileEditScreen(
    profile: NuvioProfile? = null,
    onBack: () -> Unit,
    onSaved: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val isNew = profile == null
    val scope = rememberCoroutineScope()
    val profileState by ProfileRepository.state.collectAsStateWithLifecycle()
    val currentProfile = remember(profile?.profileIndex, profileState.profiles, profile) {
        profile?.let { snapshot ->
            profileState.profiles.find { it.profileIndex == snapshot.profileIndex } ?: snapshot
        }
    }
    val fallbackColorHex = currentProfile?.avatarColorHex ?: PROFILE_COLORS.first()

    var name by rememberSaveable { mutableStateOf(currentProfile?.name ?: "") }
    var selectedAvatarId by rememberSaveable { mutableStateOf(currentProfile?.avatarId) }
    var avatarUrl by rememberSaveable { mutableStateOf(currentProfile?.avatarUrl.orEmpty()) }
    var selectedBackgroundId by rememberSaveable { mutableStateOf(currentProfile?.profileBackgroundId) }
    var selectedBackgroundUrl by rememberSaveable { mutableStateOf(currentProfile?.profileBackgroundUrl) }
    var usesPrimaryAddons by rememberSaveable { mutableStateOf(currentProfile?.usesPrimaryAddons ?: false) }
    var isSaving by remember { mutableStateOf(false) }
    var showContentCopy by remember(currentProfile?.id, profileState.activeProfile?.id) { mutableStateOf(false) }
    var showDeleteConfirm by remember { mutableStateOf(false) }
    var showPinSetup by remember { mutableStateOf(false) }
    var showPinClear by remember { mutableStateOf(false) }
    var localImageError by remember { mutableStateOf<String?>(null) }
    val cropper = rememberProfileCropper()
    var cropTarget by remember { mutableStateOf<Pair<String, Boolean>?>(null) }
    val canCropAvatar = remember(cropper, avatarUrl) { cropper?.accepts(avatarUrl) == true }
    val canCropBackground = remember(cropper, selectedBackgroundUrl) {
        selectedBackgroundUrl?.let { cropper?.accepts(it) == true } == true
    }
    val memberAccess by remember {
        MemberAccessRepository.ensureStarted()
        MemberAccessRepository.access
    }.collectAsStateWithLifecycle()
    val backgroundCatalog by ProfileBackgroundRepository.catalog.collectAsStateWithLifecycle()
    val hasMemberBackgrounds = !isNew && memberAccess.entitlements.includes(CosmeticEntitlement.PROFILE_BACKGROUNDS)
    val canChooseBackground = ProfileLocalImages.supported || hasMemberBackgrounds

    val avatars by AvatarRepository.avatars.collectAsStateWithLifecycle()
    LaunchedEffect(Unit) {
        AvatarRepository.refreshAvatars()
    }
    LaunchedEffect(hasMemberBackgrounds) {
        if (hasMemberBackgrounds) ProfileBackgroundRepository.preloadLandscapeImages()
    }
    LaunchedEffect(isNew, avatars, selectedAvatarId, avatarUrl) {
        if (isNew && avatarUrl.isBlank() && selectedAvatarId == null && avatars.isNotEmpty()) {
            selectedAvatarId = avatars.first().id
        }
    }

    val customAvatarUrl = remember(avatarUrl) { normalizedAvatarUrl(avatarUrl) }
    val avatarUrlIsInvalid = avatarUrl.isNotBlank() && customAvatarUrl == null
    val selectedAvatarItem = remember(selectedAvatarId, avatars) {
        selectedAvatarId?.let { id -> avatars.find { it.id == id } }
    }
    val visibleAvatarItem = if (customAvatarUrl == null) selectedAvatarItem else null
    val previewArtwork = customAvatarUrl ?: visibleAvatarItem?.let(::avatarImageUrl)
    val previewAccent = rememberProfileArtworkColor(previewArtwork, ::profileThumbnail)
        ?: remember(visibleAvatarItem, fallbackColorHex) {
            parseHexColor(visibleAvatarItem?.bgColor ?: fallbackColorHex)
        }

    val editingCrop = cropTarget
    if (editingCrop != null && cropper != null) {
        ProfileCropDialog(
            uri = editingCrop.first,
            background = editingCrop.second,
            cropper = cropper,
            onCancel = { cropTarget = null },
            onApply = { cropped ->
                if (editingCrop.second && selectedBackgroundUrl == editingCrop.first) {
                    selectedBackgroundId = null
                    selectedBackgroundUrl = cropped
                } else if (!editingCrop.second && avatarUrl == editingCrop.first) {
                    selectedAvatarId = null
                    avatarUrl = cropped
                }
                cropTarget = null
                localImageError = null
            },
        )
    }

    KovelyxScreen(modifier = modifier) {
        stickyHeader {
            KovelyxScreenHeader(
                title = if (isNew) {
                    stringResource(Res.string.profile_edit_add_title)
                } else {
                    stringResource(Res.string.profile_edit_edit_title)
                },
                onBack = onBack,
            )
        }

        item(key = "profile_section_identity-heading") {
            ProfileEditSectionHeading(stringResource(Res.string.profile_section_identity))
        }
        item(key = "profile-identity") {
            ProfileIdentityCard(
                name = name,
                isNew = isNew,
                profileIndex = currentProfile?.profileIndex,
                usesPrimaryAddons = usesPrimaryAddons,
                onNameChange = { name = it },
                selectedAvatar = visibleAvatarItem,
                customAvatarUrl = customAvatarUrl,
                accentColor = previewAccent,
                hasAvatarChoices = false,
            )
        }

        if (!isNew) {
            item(key = "profile_section_security-heading") {
                ProfileEditSectionHeading(stringResource(Res.string.profile_section_security))
            }
            item(key = "profile-security") {
                KovelyxSurfaceCard {
                    Column(verticalArrangement = Arrangement.spacedBy(14.dp)) {
                        Text(
                            text = if (currentProfile?.pinEnabled == true) {
                                stringResource(Res.string.profile_security_pin_enabled)
                            } else {
                                stringResource(Res.string.profile_security_pin_disabled)
                            },
                            style = MaterialTheme.typography.bodyMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                        if (currentProfile?.pinEnabled == true) {
                            KovelyxPrimaryButton(
                                text = stringResource(Res.string.profile_change_pin_lock),
                                onClick = { showPinSetup = true },
                            )
                            KovelyxPrimaryButton(
                                text = stringResource(Res.string.profile_remove_pin_lock),
                                onClick = { showPinClear = true },
                            )
                        } else {
                            KovelyxPrimaryButton(
                                text = stringResource(Res.string.profile_set_pin_lock),
                                onClick = { showPinSetup = true },
                            )
                        }
                    }
                }
            }
        }

        if (currentProfile != null && ProfileRepository.currentProfileIdentity(currentProfile) != null) {
            item(key = "profile_section_startup-heading") {
                ProfileEditSectionHeading(stringResource(Res.string.profile_section_startup))
            }
            item(key = "profile-device-startup") {
                KovelyxSurfaceCard {
                    Column(verticalArrangement = Arrangement.spacedBy(14.dp)) {
                        ProfileOptionRow(
                            title = stringResource(Res.string.settings_fixed_startup_profile),
                            description = stringResource(Res.string.settings_fixed_startup_profile_description, currentProfile.name),
                            checked = profileState.fixedStartupProfileKey == currentProfile.deviceStartupKey(),
                            onCheckedChange = { ProfileRepository.setFixedStartupProfileFor(currentProfile, it) },
                        )
                        ProfileOptionRow(
                            title = stringResource(Res.string.settings_advanced_remember_last_profile),
                            description = stringResource(Res.string.settings_advanced_remember_last_profile_description),
                            checked = profileState.rememberLastProfileEnabled,
                            onCheckedChange = ProfileRepository::setRememberLastProfileEnabled,
                        )
                    }
                }
            }
        }

        item(key = "profile_section_content-heading") {
            ProfileEditSectionHeading(stringResource(Res.string.profile_section_content))
        }
        item(key = "profile-addon-preference") {
            KovelyxSurfaceCard {
                ProfileOptionRow(
                    title = stringResource(Res.string.profile_use_primary_addons),
                    description = stringResource(Res.string.profile_use_primary_addons_description),
                    checked = usesPrimaryAddons,
                    onCheckedChange = { usesPrimaryAddons = it },
                )
            }
        }

        if (currentProfile != null && currentProfile.id.length == 36 &&
            profileState.activeProfile?.id?.length == 36 && CloudflareAccountClient.currentSession != null) {
            item(key = "copy-profile-content-" + currentProfile.id) {
                if (showContentCopy) {
                    AccountProfileSharingCard(
                        recipientId = currentProfile.id.takeUnless { it == profileState.activeProfile?.id },
                    )
                } else {
                    KovelyxSurfaceCard {
                        KovelyxPrimaryButton(
                            text = stringResource(Res.string.profile_copy_extensions_catalogues),
                            onClick = { showContentCopy = true },
                        )
                    }
                }
            }
        }

        item(key = "profile_section_appearance-heading") {
            ProfileEditSectionHeading(stringResource(Res.string.profile_section_appearance))
        }
        item(key = "profile-avatar") {
            KovelyxSurfaceCard {
                Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    Text(
                        text = stringResource(Res.string.profile_custom_avatar_url),
                        style = MaterialTheme.typography.titleLarge,
                        color = MaterialTheme.colorScheme.onSurface,
                    )
                    Text(
                        text = stringResource(Res.string.profile_custom_avatar_url_description),
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    if (ProfileLocalImages.supported) {
                        KovelyxPrimaryButton(
                            text = "Choisir une photo depuis mon PC",
                            onClick = {
                                scope.launch {
                                    try {
                                        ProfileLocalImages.chooseImage(background = false)?.let { selected ->
                                            avatarUrl = selected
                                            selectedAvatarId = null
                                            localImageError = null
                                        }
                                    } catch (error: Exception) {
                                        localImageError = error.message ?: "Impossible d'importer cette image."
                                    }
                                }
                            },
                        )
                        if (ProfileLocalImages.isManagedUri(avatarUrl)) {
                            Text(
                                text = "Photo personnelle enregistrée sur cet ordinateur.",
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                            Button(onClick = { avatarUrl = ""; selectedAvatarId = null }) {
                                Text("Retirer ma photo personnelle")
                            }
                        }
                    }
                    if (canCropAvatar) {
                        Button(onClick = { cropTarget = avatarUrl to false }, modifier = Modifier.fillMaxWidth()) {
                            Text("Recadrer la photo ou le GIF")
                        }
                    }
                    KovelyxInputField(
                        value = if (ProfileLocalImages.isManagedUri(avatarUrl)) "" else avatarUrl,
                        onValueChange = { value ->
                            avatarUrl = value
                            if (value.isNotBlank()) {
                                selectedAvatarId = null
                            }
                        },
                        placeholder = stringResource(Res.string.profile_custom_avatar_url_placeholder),
                    )
                    if (avatarUrlIsInvalid) {
                        Text(
                            text = stringResource(Res.string.profile_avatar_url_invalid),
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.error,
                        )
                    }
                }
            }
        }

        if (canChooseBackground) {
            item(key = "profile-background") {
                KovelyxSurfaceCard {
                    Column(verticalArrangement = Arrangement.spacedBy(14.dp)) {
                        Text(
                            text = stringResource(Res.string.profile_choose_background),
                            style = MaterialTheme.typography.titleLarge,
                            color = MaterialTheme.colorScheme.onSurface,
                        )
                        if (hasMemberBackgrounds) {
                            Text(
                                text = stringResource(Res.string.profile_background_member_note),
                                style = MaterialTheme.typography.bodyMedium,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                        if (ProfileLocalImages.supported) {
                            Text(
                                text = "Choisissez votre propre fond depuis votre ordinateur, sans abonnement.",
                                style = MaterialTheme.typography.bodyMedium,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                            KovelyxPrimaryButton(
                                text = "Choisir un fond depuis mon PC",
                                onClick = {
                                    scope.launch {
                                        try {
                                            ProfileLocalImages.chooseImage(background = true)?.let { selected ->
                                                selectedBackgroundId = null
                                                selectedBackgroundUrl = selected
                                                localImageError = null
                                            }
                                        } catch (error: Exception) {
                                            localImageError = error.message ?: "Impossible d'importer ce fond."
                                        }
                                    }
                                },
                            )
                        }
                        if (canCropBackground) {
                            Button(onClick = { selectedBackgroundUrl?.let { cropTarget = it to true } },
                                modifier = Modifier.fillMaxWidth()) { Text("Recadrer le fond") }
                        }
                        com.kovelyx.maintenance.ui.BackgroundPreview(selectedBackgroundUrl) { url ->
                            AsyncImage(model = url, contentDescription = null, modifier = Modifier.fillMaxSize(),
                                contentScale = com.kovelyx.maintenance.ui.ProfileBackgroundScale)
                        }
                        ProfileBackgroundPicker(
                            backgrounds = if (hasMemberBackgrounds) backgroundCatalog else emptyList(),
                            selectedBackgroundId = selectedBackgroundId,
                            selectedBackgroundUrl = selectedBackgroundUrl,
                            customBackgroundUrl = selectedBackgroundUrl?.takeIf(ProfileLocalImages::isManagedUri)
                                ?: currentProfile?.profileBackgroundUrl,
                            standardBackgroundColor = previewAccent,
                            onSelectionChange = { id, url ->
                                selectedBackgroundId = id
                                selectedBackgroundUrl = url
                            },
                        )
                    }
                }
            }
        }

        if (localImageError != null) {
            item {
                Text(
                    text = localImageError.orEmpty(),
                    color = MaterialTheme.colorScheme.error,
                    style = MaterialTheme.typography.bodyMedium,
                )
            }
        }

        item {
            Spacer(modifier = Modifier.height(8.dp))
            KovelyxPrimaryButton(
                text = if (isSaving) {
                    stringResource(Res.string.profile_saving)
                } else if (isNew) {
                    stringResource(Res.string.profile_create_profile)
                } else {
                    stringResource(Res.string.collections_editor_save_changes)
                },
                enabled = name.isNotBlank() && !avatarUrlIsInvalid && !isSaving,
                onClick = {
                    isSaving = true
                    scope.launch {
                        val avatarColorHex = visibleAvatarItem?.bgColor ?: fallbackColorHex
                        if (isNew) {
                            ProfileRepository.createProfile(
                                name = name,
                                avatarColorHex = avatarColorHex,
                                avatarId = if (customAvatarUrl == null) selectedAvatarId else null,
                                avatarUrl = customAvatarUrl,
                                profileBackgroundId = selectedBackgroundId,
                                profileBackgroundUrl = selectedBackgroundUrl,
                                usesPrimaryAddons = usesPrimaryAddons,
                            )
                        } else {
                            ProfileRepository.updateProfile(
                                profileIndex = currentProfile!!.profileIndex,
                                name = name,
                                avatarColorHex = avatarColorHex,
                                avatarId = if (customAvatarUrl == null) selectedAvatarId else null,
                                avatarUrl = customAvatarUrl,
                                profileBackgroundId = selectedBackgroundId,
                                profileBackgroundUrl = selectedBackgroundUrl,
                                usesPrimaryAddons = usesPrimaryAddons,
                            )
                        }
                        isSaving = false
                        onSaved()
                    }
                },
            )
        }

        if (!isNew && (currentProfile?.profileIndex ?: 0) > 1) {
            item(key = "profile_section_delete-heading") {
                ProfileEditSectionHeading(stringResource(Res.string.profile_section_delete))
            }
            item(key = "profile-delete") {
                Spacer(modifier = Modifier.height(8.dp))
                Button(
                    onClick = { showDeleteConfirm = true },
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(52.dp),
                    shape = RoundedCornerShape(16.dp),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = MaterialTheme.colorScheme.error.copy(alpha = 0.12f),
                        contentColor = MaterialTheme.colorScheme.error,
                    ),
                ) {
                    Text(
                        text = stringResource(Res.string.profile_delete_title),
                        style = MaterialTheme.typography.titleMedium,
                        textAlign = TextAlign.Center,
                    )
                }
            }
        }
    }

    KovelyxStatusModal(
        title = stringResource(Res.string.profile_delete_title),
        message = stringResource(
            Res.string.profile_delete_confirm_message,
            currentProfile?.name.orEmpty(),
        ),
        isVisible = showDeleteConfirm,
        destructive = true,
        confirmText = stringResource(Res.string.action_delete),
        dismissText = stringResource(Res.string.action_cancel),
        onConfirm = {
            showDeleteConfirm = false
            scope.launch {
                currentProfile?.let { ProfileRepository.deleteProfile(it.profileIndex) }
                onBack()
            }
        },
        onDismiss = { showDeleteConfirm = false },
    )

    if (showPinSetup && currentProfile != null) {
        PinSetupDialog(
            profileIndex = currentProfile.profileIndex,
            hasExistingPin = currentProfile.pinEnabled,
            onDone = {
                showPinSetup = false
            },
            onDismiss = { showPinSetup = false },
        )
    }

    if (showPinClear && currentProfile != null) {
        PinEntryDialog(
            profileName = stringResource(Res.string.profile_remove_pin_for, currentProfile.name),
            onVerify = { pin -> ProfileRepository.clearPin(currentProfile.profileIndex, pin) },
            onVerified = {
                showPinClear = false
            },
            onDismiss = {
                showPinClear = false
            },
        )
    }
}

@Composable
private fun ProfileIdentityCard(
    name: String,
    isNew: Boolean,
    profileIndex: Int?,
    usesPrimaryAddons: Boolean,
    onNameChange: (String) -> Unit,
    selectedAvatar: AvatarCatalogItem?,
    customAvatarUrl: String?,
    accentColor: Color,
    hasAvatarChoices: Boolean,
) {
    KovelyxSurfaceCard {
        Column(verticalArrangement = Arrangement.spacedBy(16.dp)) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(16.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Box(
                    modifier = Modifier
                        .size(88.dp)
                        .clip(CircleShape)
                        .background(
                            if (selectedAvatar != null || customAvatarUrl != null) {
                                accentColor
                            } else {
                                accentColor.copy(alpha = 0.18f)
                            },
                        )
                        .border(
                            width = 2.dp,
                            color = if (selectedAvatar == null && customAvatarUrl == null) {
                                accentColor.copy(alpha = 0.35f)
                            } else {
                                Color.Transparent
                            },
                            shape = CircleShape,
                        ),
                    contentAlignment = Alignment.Center,
                ) {
                    // Keep an instant readable fallback while the custom
                    // photo is decoding or a remote URL cannot be reached.
                    if (name.isNotBlank()) {
                        Text(
                            text = name.take(1).uppercase(),
                            style = MaterialTheme.typography.displayLarge,
                            color = accentColor,
                            fontWeight = FontWeight.Bold,
                        )
                    } else {
                        Icon(
                            imageVector = Icons.Rounded.Person,
                            contentDescription = null,
                            tint = accentColor,
                            modifier = Modifier.size(40.dp),
                        )
                    }
                    if (customAvatarUrl != null) {
                        AsyncImage(
                            model = customAvatarUrl,
                            contentDescription = name,
                            modifier = Modifier.size(88.dp).clip(CircleShape),
                            contentScale = ContentScale.Crop,
                        )
                    } else if (selectedAvatar != null) {
                        AsyncImage(
                            model = avatarImageUrl(selectedAvatar),
                            contentDescription = selectedAvatar.displayName,
                            modifier = Modifier.size(88.dp).clip(CircleShape),
                            contentScale = ContentScale.Crop,
                        )
                    }
                }

                Column(
                    modifier = Modifier.weight(1f),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Text(
                        text = name.ifBlank {
                            if (isNew) stringResource(Res.string.profile_new)
                            else stringResource(Res.string.profile_unnamed)
                        },
                        style = MaterialTheme.typography.titleLarge,
                        color = MaterialTheme.colorScheme.onSurface,
                        fontWeight = FontWeight.SemiBold,
                    )
                    Text(
                        text = listOf(
                            if (isNew) {
                                stringResource(Res.string.profile_new)
                            } else {
                                profileIndex?.let { stringResource(Res.string.profile_label_number, it) }
                                    ?: stringResource(Res.string.profile_unnamed)
                            },
                            if (usesPrimaryAddons) {
                                stringResource(Res.string.profile_primary_addons_on)
                            } else {
                                stringResource(Res.string.profile_primary_addons_off)
                            },
                        ).joinToString("  |  "),
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    Text(
                        text = when {
                            customAvatarUrl != null -> stringResource(Res.string.profile_custom_avatar_selected)
                            selectedAvatar != null -> stringResource(
                                Res.string.profile_avatar_selected,
                                selectedAvatar.displayName,
                            )
                            hasAvatarChoices -> stringResource(Res.string.profile_choose_avatar_below)
                            else -> stringResource(Res.string.profile_avatar_options_pending)
                        },
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }

            KovelyxInputField(
                value = name,
                onValueChange = onNameChange,
                placeholder = stringResource(Res.string.profile_name_placeholder),
            )
        }
    }
}


@Composable
private fun ProfileEditSectionHeading(title: String) {
    Text(
        text = title,
        modifier = Modifier.fillMaxWidth(),
        style = MaterialTheme.typography.titleMedium,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        fontWeight = FontWeight.SemiBold,
    )
}

@Composable
private fun ProfileOptionRow(
    title: String,
    description: String,
    checked: Boolean,
    onCheckedChange: (Boolean) -> Unit,
) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(
            modifier = Modifier.weight(1f),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Text(
                text = title,
                style = MaterialTheme.typography.bodyLarge,
                color = MaterialTheme.colorScheme.onSurface,
                fontWeight = FontWeight.Medium,
            )
            Text(
                text = description,
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        Spacer(modifier = Modifier.width(12.dp))
        Switch(
            checked = checked,
            onCheckedChange = onCheckedChange,
            colors = SwitchDefaults.colors(
                checkedThumbColor = MaterialTheme.colorScheme.onPrimary,
                checkedTrackColor = MaterialTheme.colorScheme.primary,
                uncheckedThumbColor = MaterialTheme.colorScheme.onSurfaceVariant,
                uncheckedTrackColor = MaterialTheme.colorScheme.outlineVariant,
            ),
        )
    }
}

@Composable
fun PinSetupDialog(
    profileIndex: Int,
    hasExistingPin: Boolean,
    onDone: () -> Unit,
    onDismiss: () -> Unit,
) {
    var step by remember { mutableStateOf(if (hasExistingPin) "current" else "new") }
    var currentPin by remember { mutableStateOf("") }
    val scope = rememberCoroutineScope()

    when (step) {
        "current" -> PinEntryDialog(
            profileName = stringResource(Res.string.profile_enter_current_pin),
            onVerify = { pin -> ProfileRepository.verifyPin(profileIndex, pin) },
            onVerified = { pin ->
                currentPin = pin
                step = "new"
            },
            onDismiss = onDismiss,
        )

        "new" -> PinEntryDialog(
            profileName = stringResource(Res.string.profile_enter_new_pin),
            onVerify = { pin ->
                ProfileRepository.setPin(
                    profileIndex = profileIndex,
                    pin = pin,
                    currentPin = currentPin.ifEmpty { null },
                )
            },
            onVerified = {
                onDone()
            },
            onDismiss = onDismiss,
        )
    }
}
