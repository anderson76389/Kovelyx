@file:Suppress("INVISIBLE_REFERENCE", "INVISIBLE_MEMBER")

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.width
import androidx.compose.ui.Alignment
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
import com.nuvio.app.core.auth.DeviceLinkAuthState
import com.nuvio.app.features.auth.DeviceLinkAuthSection
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import com.nuvio.app.LaunchScreen
import com.nuvio.app.features.auth.AuthScreen
import com.nuvio.app.features.profiles.NuvioProfile
import com.nuvio.app.features.profiles.ProfileEditScreen
import com.nuvio.app.features.profiles.ProfileSelectionScreen
import com.nuvio.app.features.settings.SettingsScreen

internal fun isAuthFixture(mode: String): Boolean =
    mode.startsWith("auth-") || mode.startsWith("profile-form-") ||
        mode in listOf("profile-pin", "account-signout")

@Composable
internal fun AuthReferenceView(mode: String, profile: NuvioProfile) {
    when {
        mode == "auth-link-waiting-component" -> Box(
            Modifier.fillMaxSize().background(Color(0xFF21153B)),
            contentAlignment = Alignment.Center,
        ) {
            Column(Modifier.width(352.dp)) {
                DeviceLinkAuthSection(
                    state = DeviceLinkAuthState.Waiting("FIX-TUR", "https://nuvio.tv/link?code=FIXTUR", false),
                    enabled = true, height = 54.dp, scale = 1f, onStart = {}, onCancel = {},
                )
            }
        }
        mode.startsWith("auth-") -> AuthScreen(Modifier.fillMaxSize())
        mode == "profile-form-create" -> ProfileEditScreen(
            profile = null, onBack = {}, onSaved = {}, modifier = Modifier.fillMaxSize(),
        )
        mode == "profile-form-edit" -> ProfileEditScreen(
            profile = profile, onBack = {}, onSaved = {}, modifier = Modifier.fillMaxSize(),
        )
        mode == "profile-pin" -> LaunchScreen(
            profile = profile, backdropVisible = true, showProfiles = true, playIntro = false,
            onIntroFinished = {}, onLoadingShown = {}, modifier = Modifier.fillMaxSize(),
        ) {
            ProfileSelectionScreen(
                onProfileSelected = {}, onEditProfile = {}, onAddProfile = {},
                startupUnlockProfileIndex = profile.profileIndex,
                modifier = Modifier.fillMaxSize(),
            )
        }
        mode == "account-signout" -> SettingsScreen(
            modifier = Modifier.fillMaxSize(), initialPageName = "Account",
            requestedPageName = "Account", rootActionsEnabled = false,
        )
        else -> error("Unknown auth fixture: $mode")
    }
}
