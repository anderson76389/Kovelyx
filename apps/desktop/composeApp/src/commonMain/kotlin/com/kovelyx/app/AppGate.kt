package com.kovelyx.app

import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.core.MutableTransitionState
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.scaleIn
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.zIndex
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.kovelyx.app.core.auth.AuthRepository
import com.kovelyx.app.core.auth.AuthState
import com.kovelyx.app.core.auth.isAnonymous
import com.kovelyx.app.core.auth.DeviceSessionRegistration
import com.kovelyx.app.core.network.NetworkCondition
import com.kovelyx.app.core.network.NetworkStatusRepository
import com.kovelyx.app.core.sync.ProfileSettingsSync
import com.kovelyx.app.core.sync.SyncManager
import com.kovelyx.app.core.ui.NativeProfileSwitcherController
import com.kovelyx.app.core.ui.NativeTabBridge
import com.kovelyx.app.core.ui.KovelyxTokens
import com.kovelyx.app.core.ui.PlatformBackHandler
import com.kovelyx.app.core.ui.nuvio
import com.kovelyx.app.features.addons.AddonRepository
import com.kovelyx.app.features.addons.enabledAddons
import com.kovelyx.app.features.auth.AuthScreen
import com.kovelyx.app.features.updater.AppUpdaterHost
import com.kovelyx.app.features.updater.rememberAppUpdaterController
import com.kovelyx.app.core.sync.AppForegroundMonitor
import com.kovelyx.app.core.sync.AppVisibility
import com.kovelyx.app.features.collection.CollectionRepository
import com.kovelyx.app.features.collection.CollectionSyncService
import com.kovelyx.app.features.downloads.DownloadsRepository
import com.kovelyx.app.features.home.HomeCatalogSettingsRepository
import com.kovelyx.app.features.library.LibraryRepository
import com.kovelyx.app.features.membership.MemberAccessRepository
import com.kovelyx.app.features.notifications.EpisodeReleaseNotificationsRepository
import com.kovelyx.app.features.p2p.P2pSettingsRepository
import com.kovelyx.app.features.player.PlayerSettingsRepository
import com.kovelyx.app.features.profiles.AvatarRepository
import com.kovelyx.app.features.profiles.NuvioProfile
import com.kovelyx.app.features.profiles.ProfileEditScreen
import com.kovelyx.app.features.profiles.ProfileRepository
import com.kovelyx.app.features.profiles.ProfileSelectionScreen
import com.kovelyx.app.features.profiles.profileAvatarImageUrl
import com.kovelyx.app.features.trakt.TraktAuthRepository
import com.kovelyx.app.features.trakt.TraktSettingsRepository
import com.kovelyx.app.features.watched.WatchedRepository
import com.kovelyx.app.features.watchprogress.ContinueWatchingPreferencesRepository
import com.kovelyx.app.features.watchprogress.ContinueWatchingEnrichmentCache
import com.kovelyx.app.features.watchprogress.WatchProgressRepository
import com.kovelyx.app.navigation.AppRoute
import com.kovelyx.maintenance.ui.WordmarkIntro
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

internal suspend fun warmProfileBoundRepositories() {
    withContext(Dispatchers.Default) {
        AddonRepository.initialize()
        CollectionRepository.initialize()
        val enabledAddons = AddonRepository.uiState.value.addons.enabledAddons()
        ContinueWatchingPreferencesRepository.ensureLoaded()
        DownloadsRepository.ensureLoaded()
        EpisodeReleaseNotificationsRepository.ensureLoaded()
        HomeCatalogSettingsRepository.syncCatalogs(enabledAddons)
        LibraryRepository.ensureLoaded()
        P2pSettingsRepository.ensureLoaded()
        PlayerSettingsRepository.ensureLoaded()
        TraktAuthRepository.ensureLoaded()
        TraktSettingsRepository.ensureLoaded()
        WatchedRepository.ensureLoaded()
        WatchProgressRepository.ensureLoaded()
        ContinueWatchingEnrichmentCache.warm(ProfileRepository.activeProfileId)
        CollectionSyncService.startObserving()
        ProfileSettingsSync.startObserving()
    }
}

private enum class AppGateScreen {
    Loading,
    Auth,
    ProfileSelection,
    ProfileEdit,
    Main,
}

@Composable
internal fun AppGate(
    initialTab: AppScreenTab,
    initialRoute: AppRoute,
    useNativeNavigation: Boolean,
    useNativeTabBar: Boolean,
    useTabletFloatingTabBar: Boolean,
    ownsAppRuntime: Boolean,
    bypassAppGate: Boolean,
    renderMainContent: Boolean,
    onNavigate: ((AppRoute, launchSingleTop: Boolean) -> Unit)?,
    onGoBack: (() -> Unit)?,
    onReplace: ((AppRoute) -> Unit)?,
    onActivate: ((AppScreenTab) -> Unit)?,
    onAppReady: ((Boolean) -> Unit)?,
    onMainContentMountChanged: ((Boolean) -> Unit)?,
    onMainContentVisibleChanged: ((Boolean) -> Unit)?,
    onTabTitles: ((home: String, search: String, library: String, profile: String, switchProfile: String, addProfile: String) -> Unit)?,
    nativeProfileSwitcherController: NativeProfileSwitcherController?,
    appGateController: AppGateController?,
) {
    if (bypassAppGate) {
        MainAppContent(
            initialTab = initialTab,
            initialRoute = initialRoute,
            useNativeNavigation = useNativeNavigation,
            useNativeTabBar = useNativeTabBar,
            useTabletFloatingTabBar = useTabletFloatingTabBar,
            ownsAppRuntime = ownsAppRuntime,
            showLaunchOverlay = appGateController == null,
            onNavigate = onNavigate,
            onGoBack = onGoBack,
            onReplace = onReplace,
            onActivate = onActivate,
            onTabTitles = onTabTitles,
            appGateController = appGateController,
            onRootContentReady = appGateController?.let { controller ->
                controller::reportMainContentReady
            },
            onSwitchProfile = appGateController?.let { controller ->
                controller::requestProfileSelection
            } ?: {},
        )
        return
    }

    LaunchedEffect(Unit) {
        if (!ownsAppRuntime) return@LaunchedEffect
        AuthRepository.initialize()
    }

    LaunchedEffect(Unit) {
        if (!ownsAppRuntime) return@LaunchedEffect
        NetworkStatusRepository.ensureStarted()
        MemberAccessRepository.ensureStarted()
        ProfileRepository.loadCachedProfiles()
        AvatarRepository.fetchAvatars()
    }

    val authState by AuthRepository.state.collectAsStateWithLifecycle()
    val profileState by ProfileRepository.state.collectAsStateWithLifecycle()
    val profileAvatars by AvatarRepository.avatars.collectAsStateWithLifecycle()
    val networkStatusUiState by remember {
        NetworkStatusRepository.uiState
    }.collectAsStateWithLifecycle()

    LaunchedEffect(authState) {
        if (!ownsAppRuntime) return@LaunchedEffect
        DeviceSessionRegistration.registerIfAuthenticated(force = true)
    }

    LaunchedEffect(
        profileState.activeProfile?.profileIndex,
        profileState.activeProfile?.name,
        profileState.activeProfile?.avatarColorHex,
        profileState.activeProfile?.avatarId,
        profileState.activeProfile?.avatarUrl,
        profileAvatars,
    ) {
        val activeProfile = profileState.activeProfile
        val avatarItem = activeProfile?.avatarId?.let { avatarId ->
            profileAvatars.find { it.id == avatarId }
        }
        NativeTabBridge.publishProfileTabIcon(
            name = activeProfile?.name,
            avatarColorHex = activeProfile?.avatarColorHex,
            avatarImageUrl = activeProfile?.let { profileAvatarImageUrl(it, avatarItem) },
            avatarBackgroundColorHex = avatarItem?.bgColor,
        )
    }

    var gateScreen by remember { mutableStateOf(AppGateScreen.Loading.name) }
    var editingProfile by remember { mutableStateOf<NuvioProfile?>(null) }
    var autoSkipProfileSelection by remember { mutableStateOf(false) }
    var startupPinsVerified by remember { mutableStateOf(false) }
    var profileSelectionLoading by remember { mutableStateOf(false) }
    var profileSelectionTransitionActive by remember { mutableStateOf(false) }
    var skipProfileSelectionEnterAnimation by remember { mutableStateOf(false) }
    var mainContentStarted by remember { mutableStateOf(false) }
    var switchingProfile by remember { mutableStateOf<NuvioProfile?>(null) }
    val gateScope = rememberCoroutineScope()
    val externalMainContentReady = if (!renderMainContent && appGateController != null) {
        val ready by appGateController.mainContentReady.collectAsStateWithLifecycle()
        ready
    } else {
        false
    }

    LaunchedEffect(gateScreen, onAppReady) {
        if (gateScreen != AppGateScreen.Main.name) {
            onAppReady?.invoke(false)
        }
    }

    suspend fun selectProfile(profile: NuvioProfile, sync: Boolean) {
        if (!renderMainContent) {
            appGateController?.beginContentReload()
        }
        switchingProfile = profile
        try {
            ProfileRepository.switchToProfile(profile.profileIndex)
            warmProfileBoundRepositories()
            if (sync) {
                withContext(Dispatchers.Default) {
                    SyncManager.pullAllForProfile(profile.profileIndex)
                }
            }
        } finally {
            switchingProfile = null
        }
    }


    LaunchedEffect(gateScreen, renderMainContent, onMainContentMountChanged) {
        if (renderMainContent) return@LaunchedEffect
        when (gateScreen) {
            AppGateScreen.Main.name -> {
                mainContentStarted = true
                onMainContentMountChanged?.invoke(true)
            }
            AppGateScreen.Loading.name,
            AppGateScreen.Auth.name,
            -> {
                mainContentStarted = false
                appGateController?.reportMainContentReady(false)
                onMainContentMountChanged?.invoke(false)
            }
            else -> onMainContentMountChanged?.invoke(mainContentStarted)
        }
    }

    LaunchedEffect(appGateController, renderMainContent) {
        if (renderMainContent) return@LaunchedEffect
        appGateController?.profileSelectionRequests?.collect {
            val account = AuthRepository.state.value as? AuthState.Authenticated ?: return@collect
            if (account.isAnonymous || com.kovelyx.app.core.cloud.CloudflareAccountClient.currentSession?.userId != account.userId) return@collect
            autoSkipProfileSelection = false
            profileSelectionLoading = false
            profileSelectionTransitionActive = false
            skipProfileSelectionEnterAnimation = true
            gateScreen = AppGateScreen.ProfileSelection.name
        }
    }

    LaunchedEffect(nativeProfileSwitcherController, appGateController, renderMainContent) {
        if (renderMainContent || appGateController == null) return@LaunchedEffect
        nativeProfileSwitcherController?.requestedManageProfiles?.collect {
            appGateController.requestProfileSelection()
        }
    }

    LaunchedEffect(nativeProfileSwitcherController, appGateController, renderMainContent) {
        if (renderMainContent || appGateController == null) return@LaunchedEffect
        nativeProfileSwitcherController?.selectedProfileIndices?.collect { profileIndex ->
            val account = AuthRepository.state.value as? AuthState.Authenticated ?: return@collect
            if (account.isAnonymous || com.kovelyx.app.core.cloud.CloudflareAccountClient.currentSession?.userId != account.userId) return@collect
            if (profileIndex == ProfileRepository.state.value.activeProfile?.profileIndex) return@collect
            val profile = ProfileRepository.state.value.profiles
                .firstOrNull { it.profileIndex == profileIndex }
                ?: return@collect
            if (ProfileRepository.entryPinRequired(profile) != false) {
                autoSkipProfileSelection = false
                profileSelectionLoading = false
                profileSelectionTransitionActive = false
                gateScreen = AppGateScreen.ProfileSelection.name
                return@collect
            }
            autoSkipProfileSelection = false
            profileSelectionLoading = true
            profileSelectionTransitionActive = true
            skipProfileSelectionEnterAnimation = true
            selectProfile(profile, sync = true)
            gateScreen = AppGateScreen.Main.name
            onActivate?.invoke(AppScreenTab.Home)
        }
    }

    LaunchedEffect(externalMainContentReady, renderMainContent) {
        if (!renderMainContent && externalMainContentReady) {
            profileSelectionLoading = false
        }
    }

    LaunchedEffect(
        renderMainContent,
        gateScreen,
        externalMainContentReady,
        onMainContentVisibleChanged,
    ) {
        if (!renderMainContent) {
            onMainContentVisibleChanged?.invoke(
                gateScreen == AppGateScreen.Main.name && externalMainContentReady,
            )
        }
    }

    fun rememberedStartupTarget(profiles: List<NuvioProfile>): NuvioProfile? {
        val currentProfileState = ProfileRepository.state.value
        return com.kovelyx.app.features.profiles.resolveDeviceStartupTarget(
            profiles = profiles,
            fixedKey = currentProfileState.fixedStartupProfileKey,
            rememberLast = currentProfileState.rememberLastProfileEnabled,
            hasSelected = currentProfileState.hasEverSelectedProfile,
            activeIndex = ProfileRepository.activeProfileId,
        )
    }

    fun rememberedStartupProfile(profiles: List<NuvioProfile>): NuvioProfile? =
        rememberedStartupTarget(profiles)?.takeUnless { it.pinEnabled }


    suspend fun enterProfileGate(profiles: List<NuvioProfile>, syncOnEnter: Boolean) {
        profileSelectionLoading = false
        profileSelectionTransitionActive = false
        if (!startupPinsVerified || profiles.isEmpty()) {
            autoSkipProfileSelection = true
            gateScreen = AppGateScreen.ProfileSelection.name
            return
        }

        rememberedStartupProfile(profiles)?.let { profile ->
            selectProfile(profile, sync = syncOnEnter)
            gateScreen = AppGateScreen.Main.name
            autoSkipProfileSelection = false
            return
        }

        autoSkipProfileSelection = true
        if (profiles.size == 1 && ProfileRepository.state.value.fixedStartupProfileKey == null) {
            val onlyProfile = profiles.first()
            if (onlyProfile.pinEnabled) {
                gateScreen = AppGateScreen.ProfileSelection.name
                return
            }
            selectProfile(onlyProfile, sync = syncOnEnter)
            gateScreen = AppGateScreen.Main.name
            autoSkipProfileSelection = false
        } else {
            gateScreen = AppGateScreen.ProfileSelection.name
        }
    }

    LaunchedEffect(authState, networkStatusUiState.condition, profileState.profiles.map { it.profileIndex to it.id }) {
        when (authState) {
            is AuthState.Loading -> {
                // A cached profile can have acquired a PIN on another device.
                // Do not mount content before the account/lock state is known.
                startupPinsVerified = false
                gateScreen = AppGateScreen.Loading.name
            }
            is AuthState.Unauthenticated -> {
                startupPinsVerified = false
                ProfileRepository.clearInMemory()
                profileSelectionLoading = false
                profileSelectionTransitionActive = false
                gateScreen = AppGateScreen.Auth.name
            }
            is AuthState.Authenticated -> {
                val authenticatedState = authState as AuthState.Authenticated
                if (authenticatedState.isAnonymous ||
                    com.kovelyx.app.core.cloud.CloudflareAccountClient.currentSession?.userId != authenticatedState.userId
                ) {
                    startupPinsVerified = false
                    ProfileRepository.clearInMemory()
                    profileSelectionLoading = false
                    profileSelectionTransitionActive = false
                    gateScreen = AppGateScreen.Auth.name
                    return@LaunchedEffect
                }
                ProfileRepository.ensureLoaded(authenticatedState.userId)
                val entering = gateScreen == AppGateScreen.Loading.name || gateScreen == AppGateScreen.Auth.name
                if (entering || (autoSkipProfileSelection && gateScreen == AppGateScreen.ProfileSelection.name && !startupPinsVerified)) {
                    val flags = ProfileRepository.refreshProfileEntryPinStates()
                    if (AuthRepository.state.value != authenticatedState) return@LaunchedEffect
                    val profiles = ProfileRepository.state.value.profiles
                    startupPinsVerified = flags != null &&
                        profiles.all { it.id.isNotBlank() && flags.containsKey(it.id) }
                    if (entering) enterProfileGate(profiles, syncOnEnter = true)
                }
            }
        }
    }

    val sessionVerified by com.kovelyx.app.core.cloud.CloudflareAccountClient.sessionVerified
        .collectAsStateWithLifecycle()
    var openedWithoutServer by remember { mutableStateOf(false) }

    LaunchedEffect(networkStatusUiState.condition) {
        if (ownsAppRuntime && networkStatusUiState.condition == NetworkCondition.Online) {
            AuthRepository.requestSessionCheck()
        }
    }

    LaunchedEffect((authState as? AuthState.Authenticated)?.userId, sessionVerified) {
        val authenticatedState = authState as? AuthState.Authenticated ?: return@LaunchedEffect
        if (authenticatedState.isAnonymous ||
            com.kovelyx.app.core.cloud.CloudflareAccountClient.currentSession?.userId != authenticatedState.userId
        ) return@LaunchedEffect
        ProfileRepository.ensureLoaded(authenticatedState.userId)
        if (!sessionVerified) {
            // Keep the local copy until the account server confirms this session.
            openedWithoutServer = true
            return@LaunchedEffect
        }
        ProfileRepository.pullProfiles()
        if (openedWithoutServer) {
            openedWithoutServer = false
            if (ownsAppRuntime && gateScreen == AppGateScreen.Main.name) {
                SyncManager.pullAllForProfile(ProfileRepository.activeProfileId)
            }
        }
    }

    LaunchedEffect(
        gateScreen,
        autoSkipProfileSelection,
        startupPinsVerified,
        profileState.profiles,
        profileState.hasEverSelectedProfile,
        profileState.rememberLastProfileEnabled,
        profileState.fixedStartupProfileKey,
        profileState.activeProfile?.profileIndex,
        profileState.activeProfile?.pinEnabled,
    ) {
        if (
            autoSkipProfileSelection && startupPinsVerified &&
            gateScreen == AppGateScreen.ProfileSelection.name
        ) {
            rememberedStartupProfile(profileState.profiles)?.let { profile ->
                selectProfile(profile, sync = true)
                gateScreen = AppGateScreen.Main.name
                autoSkipProfileSelection = false
                return@LaunchedEffect
            }

            if (profileState.fixedStartupProfileKey != null || profileState.profiles.size != 1) return@LaunchedEffect

            val onlyProfile = profileState.profiles.first()
            if (onlyProfile.pinEnabled) return@LaunchedEffect

            selectProfile(onlyProfile, sync = true)
            gateScreen = AppGateScreen.Main.name
            autoSkipProfileSelection = false
        }
    }

    val profileOverlayVisible =
        (gateScreen == AppGateScreen.ProfileSelection.name && !WordmarkIntro.playing) || profileSelectionLoading
    val profileOverlayState = remember {
        MutableTransitionState(profileOverlayVisible)
    }
    profileOverlayState.targetState = profileOverlayVisible
    // The launch animation starts with the app and always plays to its end.
    val launchOverlayVisible =
        gateScreen == AppGateScreen.Loading.name ||
            WordmarkIntro.playing ||
            (!renderMainContent && gateScreen == AppGateScreen.Main.name && !externalMainContentReady)
    val launchOverlayState = remember {
        MutableTransitionState(launchOverlayVisible)
    }
    launchOverlayState.targetState = launchOverlayVisible

    LaunchedEffect(
        renderMainContent,
        gateScreen,
        externalMainContentReady,
        profileSelectionLoading,
        profileOverlayState.currentState,
        profileOverlayState.isIdle,
        launchOverlayState.currentState,
        launchOverlayState.isIdle,
        onAppReady,
    ) {
        if (renderMainContent) return@LaunchedEffect
        val overlaysHidden =
            profileOverlayState.isIdle &&
                !profileOverlayState.currentState &&
                launchOverlayState.isIdle &&
                !launchOverlayState.currentState
        onAppReady?.invoke(
            gateScreen == AppGateScreen.Main.name &&
                externalMainContentReady &&
                !profileSelectionLoading &&
                overlaysHidden,
        )
    }

    Box(modifier = Modifier.fillMaxSize()) {
        AnimatedContent(
            targetState = gateScreen,
            label = "app_gate",
            transitionSpec = {
                (fadeIn(tween(400)) + scaleIn(tween(400), initialScale = 0.94f))
                    .togetherWith(fadeOut(tween(250)))
            },
        ) { currentGate ->
            when (currentGate) {
                AppGateScreen.Loading.name -> {
                    Box(
                        modifier = Modifier
                            .fillMaxSize()
                            .background(MaterialTheme.nuvio.colors.background),
                    )
                }
                AppGateScreen.Auth.name -> {
                    // Public release metadata is independent of authentication.
                    val updater = rememberAppUpdaterController()
                    LaunchedEffect(updater) {
                        AppForegroundMonitor.events().collect { visibility ->
                            if (visibility == AppVisibility.Foreground) updater.requestForegroundCheck()
                        }
                    }
                    AppUpdaterHost(controller = updater, modifier = Modifier.fillMaxSize()) {
                        AuthScreen(modifier = Modifier.fillMaxSize())
                    }
                }
                AppGateScreen.ProfileSelection.name -> {
                    Box(
                        modifier = Modifier
                            .fillMaxSize()
                            .background(MaterialTheme.nuvio.colors.background),
                    )
                }
                AppGateScreen.ProfileEdit.name -> {
                    PlatformBackHandler(enabled = gateScreen == AppGateScreen.ProfileEdit.name) {
                        gateScreen = AppGateScreen.ProfileSelection.name
                    }
                    ProfileEditScreen(
                        profile = editingProfile,
                        onBack = { gateScreen = AppGateScreen.ProfileSelection.name },
                        onSaved = { gateScreen = AppGateScreen.ProfileSelection.name },
                        modifier = Modifier.fillMaxSize(),
                    )
                }
                AppGateScreen.Main.name -> {
                    if (renderMainContent) {
                        MainAppContent(
                            initialTab = initialTab,
                            initialRoute = initialRoute,
                            useNativeNavigation = useNativeNavigation,
                            useNativeTabBar = useNativeTabBar,
                            useTabletFloatingTabBar = useTabletFloatingTabBar,
                            ownsAppRuntime = ownsAppRuntime,
                            showLaunchOverlay = !profileSelectionLoading,
                            onNavigate = onNavigate,
                            onGoBack = onGoBack,
                            onReplace = onReplace,
                            onActivate = onActivate,
                            onTabTitles = onTabTitles,
                            appGateController = appGateController,
                            onRootContentReady = { ready ->
                                if (ready) {
                                    profileSelectionLoading = false
                                }
                                onAppReady?.invoke(
                                    ready && gateScreen == AppGateScreen.Main.name,
                                )
                            },
                            onSwitchProfile = {
                                autoSkipProfileSelection = false
                                profileSelectionLoading = false
                                profileSelectionTransitionActive = false
                                skipProfileSelectionEnterAnimation = false
                                gateScreen = AppGateScreen.ProfileSelection.name
                            },
                        )
                    }
                }
            }
        }

        androidx.compose.animation.AnimatedVisibility(
            visibleState = launchOverlayState,
            enter = fadeIn(tween(400)),
            exit = fadeOut(tween(400)),
            modifier = Modifier.fillMaxSize(),
        ) {
            AppLaunchOverlay(
                profile = switchingProfile
                    ?: profileState.activeProfile
                    ?: profileState.profiles.firstOrNull(),
                modifier = Modifier.fillMaxSize(),
            )
        }

        androidx.compose.animation.AnimatedVisibility(
            visibleState = profileOverlayState,
            enter = if (skipProfileSelectionEnterAnimation) {
                androidx.compose.animation.EnterTransition.None
            } else {
                fadeIn(tween(400))
            },
            exit = fadeOut(tween(400)),
            modifier = Modifier
                .fillMaxSize()
                .zIndex(KovelyxTokens.Z.dialog),
        ) {
            Box(modifier = Modifier.fillMaxSize()) {
                val onBack: (() -> Unit)? = if (!autoSkipProfileSelection) {
                    {
                        skipProfileSelectionEnterAnimation = false
                        gateScreen = AppGateScreen.Main.name
                    }
                } else {
                    null
                }
                PlatformBackHandler(
                    enabled = gateScreen == AppGateScreen.ProfileSelection.name && !profileSelectionLoading,
                ) {
                    onBack?.invoke()
                }
                ProfileSelectionScreen(
                    onProfileSelected = { profile ->
                        if (
                            !profileSelectionLoading &&
                            (autoSkipProfileSelection || profile.profileIndex != ProfileRepository.state.value.activeProfile?.profileIndex)
                        ) {
                            WordmarkIntro.replay()
                            profileSelectionLoading = true
                            profileSelectionTransitionActive = true
                            skipProfileSelectionEnterAnimation = false
                            gateScope.launch {
                                selectProfile(
                                    profile = profile,
                                    sync = authState is AuthState.Authenticated,
                                )
                                autoSkipProfileSelection = false
                                gateScreen = AppGateScreen.Main.name
                                if (!renderMainContent) {
                                    onActivate?.invoke(AppScreenTab.Home)
                                }
                            }
                        }
                    },
                    onEditProfile = { profile ->
                        editingProfile = profile
                        skipProfileSelectionEnterAnimation = false
                        gateScreen = AppGateScreen.ProfileEdit.name
                    },
                    onAddProfile = {
                        editingProfile = null
                        skipProfileSelectionEnterAnimation = false
                        gateScreen = AppGateScreen.ProfileEdit.name
                    },
                    interactionEnabled = !profileSelectionLoading,
                    onBack = onBack,
                    activeProfileIndex = if (autoSkipProfileSelection) null else profileState.activeProfile?.profileIndex,
                    contentVisible = !profileSelectionTransitionActive,
                    initialPinProfileIndex = if (autoSkipProfileSelection && startupPinsVerified &&
                        gateScreen == AppGateScreen.ProfileSelection.name)
                        rememberedStartupTarget(profileState.profiles)?.takeIf { it.pinEnabled }?.profileIndex
                    else null,
                    modifier = Modifier.fillMaxSize(),
                )
                androidx.compose.animation.AnimatedVisibility(
                    visible = profileSelectionTransitionActive,
                    enter = fadeIn(tween(180)),
                    exit = fadeOut(tween(180)),
                    modifier = Modifier.fillMaxSize(),
                ) {
                    AppLoadingContent(modifier = Modifier.fillMaxSize())
                }
            }
        }
    }
}
