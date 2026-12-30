@file:Suppress("INVISIBLE_REFERENCE", "INVISIBLE_MEMBER")

import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Home
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.unit.dp
import com.nuvio.app.core.ui.DesktopNavigationBar
import com.nuvio.app.core.ui.FloatingNavigationItem
import com.nuvio.app.features.profiles.ProfileSwitcherTab
import com.nuvio.app.features.settings.NavBarStyle
import nuvio.composeapp.generated.resources.Res
import nuvio.composeapp.generated.resources.sidebar_library
import nuvio.composeapp.generated.resources.sidebar_search

@Composable
fun DesktopNavigationReference(mode: String, width: Int) {
    var selected by remember { mutableStateOf(0) }
    val expanded = mode == "topbar-expanded"
    val iconSize = if (width < 800) 26 else 28
    DesktopNavigationBar(
        items = listOf(
            FloatingNavigationItem(selected = selected == 0, onClick = { selected = 0 },
                icon = Icons.Filled.Home, label = "Home"),
            FloatingNavigationItem(selected = selected == 1, onClick = { selected = 1 },
                drawable = Res.drawable.sidebar_search, label = "Search"),
            FloatingNavigationItem(selected = selected == 2, onClick = { selected = 2 },
                drawable = Res.drawable.sidebar_library, label = "Library"),
            FloatingNavigationItem(selected = selected == 3, onClick = { selected = 3 },
                label = "Settings", content = { onClick ->
                    ProfileSwitcherTab(selected = selected == 3, onClick = onClick,
                        onProfileSelected = {}, onAddProfileRequested = {},
                        avatarSize = iconSize, popupBelowAnchor = true)
                }),
        ),
        navBarStyle = if (expanded) NavBarStyle.EXPANDED else NavBarStyle.ADAPTIVE,
        isHeroEnabled = true,
        windowWidth = width.dp,
    )
}
