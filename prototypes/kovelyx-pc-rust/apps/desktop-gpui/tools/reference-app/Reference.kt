@file:Suppress("INVISIBLE_REFERENCE", "INVISIBLE_MEMBER")
@file:OptIn(androidx.compose.ui.ExperimentalComposeUiApi::class, androidx.compose.ui.InternalComposeUiApi::class, kotlinx.coroutines.ExperimentalCoroutinesApi::class)
import com.nuvio.app.features.collection.Collection as SavedCollection
import com.nuvio.app.features.collection.CollectionFolder
import com.nuvio.app.features.collection.CollectionRepository
import com.nuvio.app.features.collection.CollectionEditorRepository
import com.nuvio.app.features.collection.CollectionEditorScreen
import com.nuvio.app.features.details.MetaVideo
import com.nuvio.app.features.details.components.EpisodeWatchedActionSheet
import com.nuvio.app.features.details.components.SeasonWatchedActionSheet
import com.nuvio.app.features.watched.previousReleasedEpisodesBefore
import com.nuvio.app.features.watched.releasedEpisodesForSeason
import com.nuvio.app.features.watched.releasedPlayableEpisodes
import kotlinx.coroutines.runBlocking
import androidx.compose.material3.Surface
import com.nuvio.app.features.calendar.*
import com.nuvio.app.core.time.isoEpochDay
import com.nuvio.app.core.build.AppFeaturePolicy
import com.nuvio.app.features.notifications.EpisodeReleaseNotificationsUiState
import com.nuvio.app.features.settings.notificationsSettingsContent
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.ui.unit.dp
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.pointer.PointerButton
import androidx.compose.ui.input.pointer.PointerEventType
import androidx.compose.ui.input.key.toComposeEvent
import java.awt.Canvas
import java.awt.event.KeyEvent as AwtKeyEvent
import com.nuvio.app.core.auth.AuthRepository
import com.nuvio.app.core.auth.AuthState
import androidx.compose.ui.ImageComposeScene
import androidx.compose.ui.unit.Density
import androidx.lifecycle.LifecycleRegistry
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.ui.graphics.Color
import com.nuvio.app.features.details.MetaDetails
import com.nuvio.app.features.details.MetaDetailsRepository
import com.nuvio.app.features.details.MetaDetailsScreen
import com.nuvio.app.features.details.MetaDetailsUiState
import com.nuvio.app.features.streams.AddonStreamGroup
import com.nuvio.app.features.streams.StreamItem
import com.nuvio.app.features.streams.StreamsRepository
import com.nuvio.app.features.streams.StreamsScreen
import com.nuvio.app.features.streams.StreamsUiState
import com.nuvio.app.features.home.*
import com.nuvio.app.features.addons.*
import com.nuvio.app.features.catalog.CatalogTarget
import com.nuvio.app.features.downloads.DownloadItem
import com.nuvio.app.features.downloads.DownloadStatus
import com.nuvio.app.features.downloads.DownloadsRepository
import com.nuvio.app.features.downloads.DownloadsScreen
import com.nuvio.app.features.downloads.DownloadsUiState
import com.nuvio.app.features.library.LibraryItem
import com.nuvio.app.features.library.LibraryRepository
import com.nuvio.app.features.library.LibraryScreen
import com.nuvio.app.features.library.LibrarySection
import com.nuvio.app.features.library.LibraryUiState
import com.nuvio.app.features.search.DiscoverCatalogOption
import com.nuvio.app.features.search.DiscoverUiState
import com.nuvio.app.features.search.SearchRepository
import com.nuvio.app.features.search.SearchScreen
import com.nuvio.app.features.search.SearchUiState
import com.nuvio.app.features.search.SearchEmptyStateReason
import com.nuvio.app.features.settings.SettingsScreen
import com.nuvio.app.AppScreenTab
import com.nuvio.app.LaunchScreen
import androidx.compose.material3.MaterialTheme
import kotlinx.coroutines.test.TestCoroutineScheduler
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import com.nuvio.app.DesktopHoverSidebar
import com.nuvio.app.core.ui.NuvioTheme
import com.nuvio.app.core.ui.PosterCardStyleRepository
import com.nuvio.app.features.profiles.AvatarRepository
import kotlin.time.TimeSource
import com.nuvio.app.features.profiles.ProfileRepository
import com.nuvio.app.features.profiles.ProfileSelectionScreen
import com.nuvio.app.features.profiles.ProfileState
import com.nuvio.app.features.profiles.NuvioProfile
import kotlinx.coroutines.flow.MutableStateFlow
import java.io.File
import org.jetbrains.skia.EncodedImageFormat
// Production responsive layout paints a completed deterministic local cache projection.
@androidx.compose.runtime.Composable
private fun CalendarReference(mode: String, compact: Boolean) {
    val today = isoEpochDay("2026-12-20")
    val output = remember {
        buildCalendarUiState(
            if(mode.endsWith("-empty")) emptyList() else listOf(
                CalendarSeries(
                    contentId="tt1200001",contentType="series",name="Fixture series",
                    fetchedAt=0,nextRefreshAt=0,episodes=listOf(
                        CalendarEpisode("tt1200001:1:2",1,2,"A new episode","2026-12-21T12:00:00Z"),
                    ),
                ),
            ),
            today=today,isRefreshing=false,hasRefreshed=true,
            artwork=CalendarArtwork(blurUnwatchedEpisodes=true,useEpisodeThumbnails=false),
        )
    }
    var view by remember { mutableStateOf(if(mode.contains("agenda")) CalendarViewMode.AGENDA else CalendarViewMode.MONTH) }
    var day by remember { mutableStateOf(if(mode.endsWith("-selected")) today+1 else today) }
    var month by remember { mutableStateOf(CalendarMonth.of(day)) }
    val chooseMonth: (CalendarMonth) -> Unit = {
        month=it
        day=if(it==CalendarMonth.of(today)) today else it.firstDay
    }
    val chooseDay: (Long) -> Unit = { day=it; month=CalendarMonth.of(it) }
    if (compact) CalendarCompactLayout(output,view,month,day,7,{ view=it },chooseMonth,chooseDay,{}, {})
    else CalendarWideLayout(output,view,month,day,7,{ view=it },chooseMonth,chooseDay,{}, {})
}

private val isolatedEpisodeMeta = MetaDetails(id="tt1234567",type="series",name="Synthetic episode decisions",
    videos=listOf(
        MetaVideo(id="tt1234567:1:1",title="First",season=1,episode=1,released="2005-01-01",available=true),
        MetaVideo(id="tt1234567:1:2",title="Second",season=1,episode=2,released="2005-01-02",available=true),
        MetaVideo(id="tt1234567:1:3",title="Future",season=1,episode=3,released="2099-01-01",available=true),
        MetaVideo(id="tt1234567:2:1",title="Another season",season=2,episode=1,released="2006-01-01",available=true),
    )
)

@androidx.compose.runtime.Composable
private fun EpisodeWatchedReference(mode: String) {
    val frozenToday="2026-12-20"
    val shelf=isolatedEpisodeMeta
    val episode=shelf.videos[if(mode.endsWith("-first")) 0 else 1]
    val seen=when {
        mode.endsWith("-all-marked")->setOf("tt1234567:1:1","tt1234567:1:2")
        mode.endsWith("-previous-marked") || mode.endsWith("-previous-seasons-marked")->setOf("tt1234567:1:1","tt1234567:1:2").let{
            if (mode.endsWith("-previous-marked")) setOf("tt1234567:1:1") else it
        }
        else->emptySet()
    }
    fun entire(group:List<MetaVideo>)=group.isNotEmpty() && group.all { it.id in seen }
    Box {
        MetaDetailsScreen(type="series",id=shelf.id,onBack={},
            onPlay={_,_,_,_,_,_,_,_,_,_,_,_,_,_ -> },onPlayManually=null,onOpenMeta={})
        if (mode.startsWith("episode-watched-season")) {
            val season=if(mode.endsWith("-first-season")) 1 else 2
            val prior=shelf.releasedPlayableEpisodes(frozenToday).filter { (it.season ?: 0) in 1 until season }
            check(prior.none { it.episode == 3 && it.season == 1 })
            SeasonWatchedActionSheet(
                seasonLabel="Season $season",isSeasonWatched=entire(shelf.releasedEpisodesForSeason(season,frozenToday)),
                canMarkPreviousSeasons=prior.any{it.id !in seen},
                onDismiss={},onToggleSeasonWatched={},onMarkPreviousSeasonsWatched={},
            )
        } else {
            val previous=shelf.previousReleasedEpisodesBefore(episode,frozenToday)
            val season=shelf.releasedEpisodesForSeason(1,frozenToday)
            check(season.map{it.id}==listOf("tt1234567:1:1","tt1234567:1:2"))
            EpisodeWatchedActionSheet(
                episode=episode,seasonLabel="Season 1",isEpisodeWatched=episode.id in seen,
                canMarkPreviousEpisodes=previous.isNotEmpty(),arePreviousEpisodesWatched=entire(previous),
                isSeasonWatched=entire(season),
                onDismiss={},onToggleWatched={},onTogglePreviousWatched={},onToggleSeasonWatched={},
                showPlayManually=false,ratingMedia=null,
            )
        }
    }
}

private fun set(owner: Any, name: String, value: Any) {
    owner.javaClass.getDeclaredField(name).apply { isAccessible=true }.set(owner,value)
}
@Suppress("UNCHECKED_CAST")
private fun <T> state(owner:Any,name:String,value:T) {
    val flow=owner.javaClass.getDeclaredField(name).apply{isAccessible=true}.get(owner) as MutableStateFlow<T>
    flow.value=value
}
// Seed only state at the public UI boundary. All shape, text, gradients and artwork
// placement are produced by the packaged Compose scene, not by this driver.
private fun homeFixture(poster: String, hover: Boolean = false) {
    val url="http://127.0.0.1:1/manifest.json"
    val catalog=AddonCatalog("movie","featured","Featured")
    val types = listOf("movie", "series")
    val manifest = AddonManifest(
        id = "fixture.nav",
        name = "Fixture catalog",
        description = "",
        version = "1.0.0",
        resources = listOf("catalog", "meta", "stream").map { AddonResource(it, types) },
        types = types,
        catalogs = listOf(catalog),
        transportUrl = url,
    )
    set(AddonRepository,"initialized",true)
    state(AddonRepository,"_uiState",AddonsUiState(listOf(ManagedAddon(url,manifest))))
    val item=MetaPreview(id="tt0000001",type="movie",name="Fixture movie",poster=poster)
    val rail=HomeCatalogSection(key="fixture",title="Featured",subtitle="Movies",addonName=manifest.name,target=CatalogTarget.Addon(url,"movie","featured"),items=listOf(item))
    set(HomeCatalogSettingsRepository,"hasLoaded",true)
    state(HomeCatalogSettingsRepository,"_uiState",HomeCatalogSettingsUiState(heroEnabled=!hover,items=listOf(HomeCatalogSettingsItem("fixture","Featured",manifest.name))))
    state(HomeRepository,"_uiState",HomeUiState(heroItems=if (hover) emptyList() else listOf(item),sections=listOf(rail)))
    if (hover) state(PosterCardStyleRepository,"_uiState",PosterCardStyleRepository.uiState.value.copy(
        widthDp=126, heightDp=189, cornerRadiusDp=12,
        hoverPreviewEnabled=true, hoverPreviewOpenDelayMillis=500, hoverPreviewTrailerEnabled=false,
    ))
}

private val heroKeys = listOf("first","second","third")
private val heroNames = listOf("First catalog","Second catalog","Third catalog")
private val heroMovieIds = listOf("tt0000011","tt0000022","tt0000033")
private fun seedHeroSources(): List<ManagedAddon> {
    val url="http://127.0.0.1:1/manifest.json"
    val types=listOf("movie")
    val manifest=AddonManifest(id="fixture.hero",name="Hero fixture",description="",version="1.0.0",
        resources=listOf(AddonResource("catalog",types)),types=types,
        catalogs=heroKeys.zip(heroNames){ key,name->AddonCatalog("movie",key,name) },transportUrl=url)
    val addons=listOf(ManagedAddon(url,manifest))
    set(AddonRepository,"initialized",true)
    state(AddonRepository,"_uiState",AddonsUiState(addons))
    HomeCatalogSettingsRepository.onProfileChanged()
    // Write only to the fixture's isolated packager storage; no push is invoked.
    HomeCatalogSettingsStorage.savePayload(
        """{"heroEnabled":true,"showCatalogType":true,"items":[
        {"key":"fixture.hero:movie:first","enabled":false,"heroSourceEnabled":true,"order":0},
        {"key":"fixture.hero:movie:second","enabled":true,"heroSourceEnabled":true,"order":1},
        {"key":"fixture.hero:movie:third","enabled":true,"heroSourceEnabled":false,"order":2}]}""".trimIndent(),
    )
    val definitions=buildHomeCatalogDefinitions(addons)
    runBlocking { HomeCatalogSettingsRepository.syncCatalogs(addons,definitions) }
    HomeRepository.clear()
    val cache=definitions.mapIndexed{ index,def->
        val meta=MetaPreview(id=heroMovieIds[index],type="movie",name="${heroKeys[index].replaceFirstChar{it.uppercase()}} fixture movie")
        def.cacheKey to HomeCatalogSection(key=def.key,title=def.defaultTitle,subtitle=def.addonName,
            addonName=def.addonName,target=CatalogTarget.Addon(url,"movie",def.catalogId),items=listOf(meta))
    }.toMap()
    val requestKey=definitions.map{it.cacheKey}.sorted().joinToString("|")
    set(HomeRepository,"cachedSections",cache)
    set(HomeRepository,"loadedRequestKey",requestKey)
    HomeRepository.refresh(addons,force=false,definitions=definitions)
    check(HomeCatalogSettingsRepository.uiState.value.items.filter{it.heroSourceEnabled}.map{it.key} ==
        heroKeys.take(2).map{"fixture.hero:movie:$it"})
    check(HomeRepository.uiState.value.sections.none{it.key=="fixture.hero:movie:first"})
    check(HomeRepository.uiState.value.heroItems.map{it.id}.toSet()==heroMovieIds.take(2).toSet())
    return addons
}

private fun routeFixture(mode: String, poster: String) {
    val id = "tt0000001"
    if (mode in listOf("search","search-results","search-no-results","addons","addons-delete","streams") || mode.startsWith("details")) homeFixture(poster)
    if (mode in listOf("search", "discover-menu")) {
        val catalog = DiscoverCatalogOption("fixture","Fixture catalog","http://127.0.0.1:1/manifest.json",
            "movie","featured","Featured",
            genreOptions = if (mode == "discover-menu") listOf("Drama", "Comedy") else emptyList())
        val item = MetaPreview(id=id,type="movie",name="Fixture movie",poster=poster)
        state(SearchRepository,"_discoverUiState",DiscoverUiState(typeOptions=listOf("movie"),
            selectedType="movie",catalogOptions=listOf(catalog),selectedCatalogKey=catalog.key,items=listOf(item)))
    }
    if (mode == "search-no-results") {
        state(SearchRepository, "_uiState", SearchUiState(
            emptyStateReason=SearchEmptyStateReason.NoResults))
    }
    if (mode == "search-results") {
        val url = "http://127.0.0.1:1/manifest.json"
        val item = MetaPreview(id=id, type="movie", name="Owl in the Forest", poster=poster)
        state(SearchRepository, "_uiState", SearchUiState(
            sections=listOf(HomeCatalogSection(key="fixture.search:movie:featured",
                title="Featured • Movies",subtitle="Fixture catalog", addonName="Fixture catalog",
                target=CatalogTarget.Addon(url,"movie","featured"),items=listOf(item)))
        ))
    }
    if (mode.startsWith("downloads")) {
        set(DownloadsRepository,"hasLoaded",true)
        val item=DownloadItem(
            id="fixture-completed",contentType="movie",parentMetaId="tt0000001",parentMetaType="movie",
            videoId="tt0000001",title="Completed fixture",streamTitle="Fixture stream",providerName="Fixture catalog",
            sourceUrl="",localFileUri="file:///disposable-fixture.mp4",fileName="fixture.mp4",
            status=DownloadStatus.Completed,downloadedBytes=4,totalBytes=4,createdAtEpochMs=0,updatedAtEpochMs=0
        )
        val episodes=(1..3).map { ep ->
            item.copy(id="episode-$ep",contentType="series",parentMetaId="tt0000002",parentMetaType="series",
                videoId="tt0000002:1:$ep",title="Series fixture",seasonNumber=1,episodeNumber=ep,episodeTitle="Episode $ep")
        }
        state(DownloadsRepository,"_uiState",DownloadsUiState(items=if(mode.startsWith("downloads-series")) episodes else listOf(item)))
    }
    if (mode.startsWith("library")) {
        val facets = mode.startsWith("library-facets")
        val entry = LibraryItem(id=id,type="movie",name="Fixture movie",poster=poster,
            description="An isolated navigation and playback fixture.",savedAtEpochMs=0,
            genres=if(facets) listOf("Drama", "Mystery") else emptyList(),
            releaseInfo=if(facets) "2020" else null)
        val section = LibrarySection("movie","Movies",listOf(entry))
        state(LibraryRepository,"_uiState",LibraryUiState(items=listOf(entry),
            sections=listOf(section),isLoaded=true))
    }
    if (mode.startsWith("episode-watched-")) {
        state(MetaDetailsRepository,"_uiState",MetaDetailsUiState(meta=isolatedEpisodeMeta))
    }
    if (mode.startsWith("details")) {
        val meta = MetaDetails(id=id,type="movie",name="Fixture movie",poster=poster,
            description="An isolated navigation and playback fixture.")
        state(MetaDetailsRepository,"_uiState",MetaDetailsUiState(meta=meta))
    }
    if (mode.startsWith("streams")) {
        val item = StreamItem(name="Fixture stream",url="http://127.0.0.1:1/clip.mp4",
            addonName="Fixture catalog", addonId="fixture.nav")
        val group = AddonStreamGroup("Fixture catalog","fixture.nav",listOf(item))
        state(StreamsRepository,"_uiState",StreamsUiState(groups=listOf(group),
            activeAddonIds=setOf(group.addonId), autoPlayDecided=true))
    }
}

private fun fixturePoster(work: File): String {
    val poster=File(work,"fixture-poster.png")
    org.jetbrains.skia.Surface.makeRasterN32Premul(160,240).use { surface ->
        surface.canvas.clear(0xff5297c4.toInt())
        surface.makeImageSnapshot().use { image ->
            poster.writeBytes(image.encodeToData(EncodedImageFormat.PNG)!!.use { it.bytes })
        }
    }
    return poster.toURI().toASCIIString()
}

private fun clickFixture(scene: ImageComposeScene, x: Float, y: Float) {
    val point = Offset(x,y)
    scene.sendPointerEvent(PointerEventType.Press, point, button=PointerButton.Primary)
    scene.sendPointerEvent(PointerEventType.Release, point, button=PointerButton.Primary)
}
private fun typeFixture(scene: ImageComposeScene, text: String) {
    val source = Canvas()
    for (ch in text) {
        val awt = AwtKeyEvent(source,AwtKeyEvent.KEY_TYPED,1L,0,AwtKeyEvent.VK_UNDEFINED,ch)
        scene.sendKeyEvent(awt.toComposeEvent())
    }
}

fun main(args: Array<String>) {
    val avatarFresh=AvatarRepository::class.java.getDeclaredField("lastStandardRefresh").apply { isAccessible=true }
    avatarFresh.set(AvatarRepository,TimeSource.Monotonic.markNow())
    val profile = NuvioProfile(profileIndex=1,name="fixture",avatarColorHex="#A459D1")
    val second = NuvioProfile(profileIndex=2,name="Second guest",avatarColorHex="#A459D1")
    val field = ProfileRepository::class.java.getDeclaredField("_state").apply { isAccessible = true }
    @Suppress("UNCHECKED_CAST")
    val state = field.get(ProfileRepository) as MutableStateFlow<ProfileState>
    state.value=ProfileState(listOf(profile,second), profile, true)
    val lifecycle = object : LifecycleOwner {
        override val lifecycle = LifecycleRegistry.createUnsafe(this).apply { currentState = Lifecycle.State.RESUMED }
    }
    val poster=fixturePoster(File(args[1]))
    val modes = args.drop(2).ifEmpty {
        listOf("shell","profiles","home","settings-576","settings-860","settings-split",
            "details","details-tall","details-menu","streams","addons","search","library")
    }
    for (mode in modes) {
        if (mode == "profiles-hover")
            state.value=ProfileState(listOf(profile,second.copy(avatarColorHex="#41C79F")),profile,true)
        else if (mode == "profile-pin") state.value=ProfileState(listOf(profile.copy(pinEnabled = true), second), profile, true)
        else if (mode.startsWith("profile-form-")) state.value=ProfileState(listOf(profile, second), profile, true)
        else if (mode == "home-hover") state.value=ProfileState(listOf(profile,second),profile,true)
        else if (mode !in listOf("shell","profiles")) state.value=ProfileState(isLoaded=true)
        if (mode == "home" || mode == "home-hover") homeFixture(poster,mode == "home-hover")
        if (mode == "account-signout" || mode.startsWith("profile-form-"))
            state<AuthState>(AuthRepository, "_state", AuthState.Authenticated("synthetic-profile-test", null, true))
        if (mode.startsWith("auth-")) state<AuthState>(AuthRepository,"_state",AuthState.Unauthenticated)
        routeFixture(mode,poster)
        if (mode.startsWith("collection-edit-")) {
            val folder = CollectionFolder(id="fixture-festival", title="Festival")
            set(CollectionRepository,"hasLoaded",true)
            state(CollectionRepository,"_collections",listOf(
                SavedCollection(id="fixture-drama",title="drama",folders=listOf(folder)),
            ))
            CollectionEditorRepository.initialize("fixture-drama")
            if (mode.contains("-folder")) CollectionEditorRepository.editFolder(folder.id)
        }
        val addonsForHero=if(mode.startsWith("hero-sources-")) seedHeroSources() else null
        var showSelectedHome by mutableStateOf(false)
        val clock=TestCoroutineScheduler()
        val width=if(mode.startsWith("episode-watched-")) 1150 else when(mode) {"settings-split","settings-watch","settings-playback","hero-sources-wide"->1100;"auth-compact"->700;"startup-wait-narrow"->720;"topbar-expanded","series-season-two"->720;else->1024}
        val height=if(mode.startsWith("episode-watched-")) 1000 else if(mode.endsWith("-tall") && mode.startsWith("collection-edit-")) 860 else if(mode.startsWith("calendar-") && !mode.contains("compact") || mode=="notifications-policy") 760 else if(mode in listOf("settings-860","settings-split","settings-watch","settings-playback","hero-sources-wide","addons-delete","details-tall","details-menu")) 860 else 576
        val dispatcher = if (mode.startsWith("series-season-")) StandardTestDispatcher(clock) else UnconfinedTestDispatcher(clock)
        val scene = ImageComposeScene(width,height,Density(1f,1f), coroutineContext=dispatcher) {
            CompositionLocalProvider(LocalLifecycleOwner provides lifecycle) {
                NuvioTheme(darkTheme=true,desktopUiScale=1f) {
                    Surface(Modifier.fillMaxSize(), color=MaterialTheme.colorScheme.background) {
                        if (mode == "shell") DesktopHoverSidebar(AppScreenTab.Home, {}, {}, {})
                        else if(mode.startsWith("episode-watched-")) EpisodeWatchedReference(mode)
                        else if(mode.startsWith("series-season-")) SeriesEpisodesReference(width,poster)
                        else if(mode.startsWith("topbar-")) DesktopNavigationReference(mode,width)
                        else if(mode.startsWith("cw-")) continueWatchingReference(mode,poster)
                        else if(mode=="home" || mode=="home-hover") Box {
                            HomeScreen(Modifier.padding(start=68.dp), onPosterClick={}, onCatalogClick={})
                            DesktopHoverSidebar(AppScreenTab.Home, {}, {}, {},backgroundAlpha=0f)
                        }
                        else if(mode.startsWith("hero-sources-")) Box {
                            if(showSelectedHome) {
                                HomeScreen(Modifier.padding(start=68.dp),onPosterClick={},onCatalogClick={})
                                DesktopHoverSidebar(AppScreenTab.Home,{}, {}, {},backgroundAlpha=0f)
                            } else {
                                SettingsScreen(Modifier.padding(start=68.dp),initialPageName="Homescreen",
                                    requestedPageName="Homescreen",rootActionsEnabled=false)
                                DesktopHoverSidebar(AppScreenTab.Settings,{}, {}, {})
                            }
                        }
                        else if(mode.startsWith("settings-")) Box {
                            SettingsScreen(Modifier.padding(start=68.dp),
                                onNavigatePage=if (mode == "settings-playback") null else ({ _, _ -> }),
                                onSwitchProfile=if (mode == "settings-narrow-local") null else ({}))
                            DesktopHoverSidebar(AppScreenTab.Settings, {}, {}, {})
                        }
                        else if(mode.startsWith("details")) MetaDetailsScreen(
                            type="movie",id="tt0000001",onBack={},
                            onPlay={ _,_,_,_,_,_,_,_,_,_,_,_,_,_ -> },
                            onPlayManually={ _,_,_,_,_,_,_,_,_,_,_,_,_,_ -> },
                            onOpenMeta={},
                        )
                        else if(mode=="streams") StreamsScreen(
                            type="movie",videoId="tt0000001",parentMetaId="tt0000001",parentMetaType="movie",
                            title="Fixture movie",poster=poster,manualSelection=true,onBack={},
                        )
                        else if(mode in listOf("addons","addons-delete")) Box {
                            SettingsScreen(Modifier.padding(start=68.dp),initialPageName="Addons",requestedPageName="Addons",rootActionsEnabled=false)
                            DesktopHoverSidebar(AppScreenTab.Settings, {}, {}, {})
                        }
                        else if(mode in listOf("search", "search-results", "search-no-results", "discover-menu")) Box {
                            SearchScreen(Modifier.padding(start=68.dp),onPosterClick={},onPosterLongClick={})
                            DesktopHoverSidebar(AppScreenTab.Search, {}, {}, {})
                        }
                        else if(mode.startsWith("downloads")) DownloadsScreen(onBack={},onOpenDownload={},onOpenDetails={})
                        else if(mode.startsWith("library")) Box {
                            LibraryScreen(Modifier.padding(start=68.dp),onPosterClick={},onPosterLongClick={ _,_-> },
                                onSectionViewAllClick={ _,_-> },onDownloadsClick={},onCalendarClick={})
                            DesktopHoverSidebar(AppScreenTab.Library, {}, {}, {})
                        }
                        else if(isAuthFixture(mode)) AuthReferenceView(mode,profile)
                        else if(mode.startsWith("collection-edit-")) CollectionEditorScreen(
                            collectionId="fixture-drama", onBack={}, initializeRepository=false)
                        else if(mode.startsWith("calendar-")) CalendarReference(mode,height < 600)
                        else if(mode=="notifications-policy") Box {
                            SettingsScreen(Modifier.padding(start=68.dp), initialPageName="Notifications",
                                requestedPageName="Notifications", rootActionsEnabled=false)
                            DesktopHoverSidebar(AppScreenTab.Settings, {}, {}, {})
                        }
                        else if(mode.startsWith("startup-wait")) LaunchScreen(
                            profile=null,backdropVisible=false,showProfiles=false,playIntro=false,
                            onIntroFinished={},onLoadingShown={},modifier=Modifier.fillMaxSize()) {}
                        else if(mode=="profiles-hover") {
                            var hoverColor by remember { mutableStateOf<Color?>(null) }
                            LaunchScreen(profile,backdropVisible=true,showProfiles=true,playIntro=false,
                                onIntroFinished={},onLoadingShown={},modifier=Modifier.fillMaxSize(),backdropColor=hoverColor) {
                                ProfileSelectionScreen({}, {}, {}, activeProfileIndex=profile.profileIndex,
                                    onHoverColorChange={hoverColor=it})
                            }
                        }
                        else LaunchScreen(profile,backdropVisible=true,showProfiles=true,playIntro=false,onIntroFinished={},onLoadingShown={},modifier=Modifier.fillMaxSize()) {
                            ProfileSelectionScreen({}, {}, {}, activeProfileIndex=profile.profileIndex)
                        }
                    }
                }
            }
        }
        if (mode == "notifications-policy")
            File(args[0],"notifications-policy.txt").writeText("notificationsEnabled="+AppFeaturePolicy.notificationsEnabled+"\n")
        val heroReadback = if(addonsForHero!=null) File(args[0],"$mode-readback.txt").apply{writeText("")} else null
        fun verifyHeroPhase(expected:List<String>, phase:String) {
            val current=HomeCatalogSettingsRepository.uiState.value
            val keys=current.items.filter{it.heroSourceEnabled}.map{it.key.substringAfterLast(':')}
            check(keys==expected) {"$phase: wanted $expected, found $keys"}
            check(current.items.first{it.key.endsWith(":first")}.enabled==false)
            val actualHome=HomeRepository.uiState.value
            check(actualHome.heroItems.map{it.id}.toSet()==expected.map{heroMovieIds[heroKeys.indexOf(it)]}.toSet())
            check(actualHome.sections.map{it.key}==listOf("fixture.hero:movie:second","fixture.hero:movie:third"))
            heroReadback?.appendText("$phase selected=$keys homeHero=${actualHome.heroItems.map{it.name}} visibleShelves=${actualHome.sections.map{it.title}}\n")
        }
        var hoverAt: Long? = null
        try {
            if (mode == "home-hover") scene.sendPointerEvent(PointerEventType.Move,Offset(1000f,551f))
            for (i in 0..if(addonsForHero!=null) 364 else 120) {
                if (i > 100 && addonsForHero==null && mode !in listOf("home-hover","profiles-hover","addons-delete")) break
                clock.advanceTimeBy(16)
                // Startup repositories can publish their initial empty state while loading.
                // Reassert the fixture at data-settled checkpoints; only Home does external
                // asynchronous image decode. The virtual time still drives Compose animations.
                if ((mode=="home" || mode=="home-hover") && i in listOf(45,70,95))
                    homeFixture(poster,mode=="home-hover")
                if (i in listOf(45,70,95)) routeFixture(mode,poster)
                clock.runCurrent()
                if (mode=="addons-delete" && i==65) {
                    clickFixture(scene,966f,559f)
                    scene.sendPointerEvent(PointerEventType.Move,Offset(width-6f,height-5f))
                }
                if (mode=="addons-delete" && i==96) {
                    clickFixture(scene,380f,466f)
                    scene.sendPointerEvent(PointerEventType.Move,Offset(width-6f,height-5f))
                }
                if (mode.startsWith("hero-sources-") && i == 45) {
                    val point=Offset(width-120f,height-60f)
                    scene.sendPointerEvent(PointerEventType.Move,point)
                    scene.sendPointerEvent(PointerEventType.Scroll,point,scrollDelta=Offset(0f,850f))
                    scene.sendPointerEvent(PointerEventType.Move,Offset(width-8f,30f))
                }
                if (mode.startsWith("hero-sources-") && i == 62) {
                    clickFixture(scene,width-125f,if(width==1100) 665f else 515f)
                    scene.sendPointerEvent(PointerEventType.Move,Offset(width-8f,30f))
                }
                if (mode.startsWith("hero-sources-") && i == 84) {
                    val point=Offset(width-120f,height-60f)
                    scene.sendPointerEvent(PointerEventType.Move,point)
                    scene.sendPointerEvent(PointerEventType.Scroll,point,scrollDelta=Offset(0f,850f))
                    scene.sendPointerEvent(PointerEventType.Move,Offset(width-8f,30f))
                }
                if (addonsForHero!=null && i in listOf(96,110,130,182,202,255,270)) {
                    val y=if(width==1100) listOf(620f,701f,782f) else listOf(368f,445f,522f)
                    val target=when(i) {110->0;182,255->1;else->2}
                    clickFixture(scene,width-85f,y[target])
                    scene.sendPointerEvent(PointerEventType.Move,Offset(width-8f,30f))
                }
                if (addonsForHero!=null && i == 314) {
                    verifyHeroPhase(listOf("second","third"),"before-reload")
                    HomeCatalogSettingsRepository.onProfileChanged()
                    runBlocking { HomeCatalogSettingsRepository.syncCatalogs(addonsForHero,buildHomeCatalogDefinitions(addonsForHero)) }
                    HomeRepository.applyCurrentSettings()
                    verifyHeroPhase(listOf("second","third"),"after-reload")
                    heroReadback?.appendText("localPayload=${HomeCatalogSettingsStorage.loadPayload()}\n")
                    showSelectedHome = true
                }
                if (mode == "profiles-hover" && i == 86)
                    scene.sendPointerEvent(PointerEventType.Move,Offset(950f,460f))
                if (i == 52) when (mode) {
                    "profiles-hover" -> scene.sendPointerEvent(PointerEventType.Move,Offset(598f,303f))
                    "auth-signup" -> {
                        clickFixture(scene,878f,338f)
                        scene.sendPointerEvent(PointerEventType.Move,Offset(547f,107f))
                    }
                    "settings-playback" -> clickFixture(scene,182f,341f)
                    "settings-watch" -> {
                        clickFixture(scene,182f,341f)
                        scene.sendPointerEvent(PointerEventType.Move,Offset(1060f,840f))
                    }
                    "search-results", "search-no-results" -> {
                        clickFixture(scene,200f,92f)
                        typeFixture(scene,if (mode == "search-no-results") "nothing" else "owl")
                        scene.sendPointerEvent(PointerEventType.Move,Offset(950f,460f))
                    }
                    "cw-actions-s2e1", "cw-actions-movie", "cw-actions-s2e1-zoom", "cw-actions-movie-zoom" -> {
                        val point = Offset(if (mode.startsWith("cw-actions-s2e1")) 135f else 325f, 105f)
                        scene.sendPointerEvent(PointerEventType.Move,point)
                        scene.sendPointerEvent(PointerEventType.Press,point,button=PointerButton.Secondary)
                        scene.sendPointerEvent(PointerEventType.Release,point,button=PointerButton.Secondary)
                        scene.sendPointerEvent(PointerEventType.Move,Offset(980f,32f))
                    }
                    "discover-menu" -> {
                        clickFixture(scene,369f,227f)
                        scene.sendPointerEvent(PointerEventType.Move,Offset(950f,460f))
                    }
                    "series-season-two" -> {
                        clickFixture(scene,173f,137f)
                        scene.sendPointerEvent(PointerEventType.Move,Offset(700f,500f))
                    }
                    "topbar-expanded" -> {
                        clickFixture(scene,306f,33f)
                        scene.sendPointerEvent(PointerEventType.Move,Offset(710f,90f))
                    }
                    "topbar-adaptive-hover" -> scene.sendPointerEvent(PointerEventType.Move,Offset(460f,32f))
                    "auth-password" -> clickFixture(scene,760f,128f)
                    "account-signout" -> clickFixture(scene,650f,296f)
                    "downloads-actions" -> clickFixture(scene,984f,176f)
                    "downloads-series-detail" -> clickFixture(scene,215f,173f)
                    "library-vertical", "library-watched", "library-facets" -> clickFixture(scene,884f,34f)
                    "library-sort-menu" -> clickFixture(scene,172f,128f)
                    "library-facets-genre" -> {}
                }
                if (mode == "settings-playback" && i == 76) {
                    clickFixture(scene,510f,348f)
                    scene.sendPointerEvent(PointerEventType.Move,Offset(1060f,840f))
                }
                if (mode == "auth-password") when (i) {
                    56 -> typeFixture(scene,"fixture")
                    63 -> clickFixture(scene,760f,201f)
                    68 -> typeFixture(scene,"secret")
                    89 -> clickFixture(scene,547f,107f)
                }
                if (mode == "library-watched" && i == 74) clickFixture(scene,980f,170f)
                if (mode == "library-facets-genre" && i == 74) clickFixture(scene,180f,170f)
                if (mode == "details-menu" && i == 75) {
                    val point = Offset(520f, 592f)
                    scene.sendPointerEvent(PointerEventType.Press, point, button=PointerButton.Primary)
                    scene.sendPointerEvent(PointerEventType.Release, point, button=PointerButton.Primary)
                    scene.sendPointerEvent(PointerEventType.Move, Offset(990f, 820f))
                }
                if (mode.startsWith("cw-") || mode.startsWith("series-season-") || mode in listOf("discover-menu","home","home-hover","details","details-tall","details-menu","streams","addons","search","search-results","search-no-results","library")) Thread.sleep(8)
                scene.render(clock.currentTime*1_000_000L).use { frame ->
                    if (mode == "home-hover" && hoverAt == null && i in 48..68) {
                        val bytes = frame.encodeToData(EncodedImageFormat.PNG)!!.use { it.bytes }
                        val art = findHoverFixtureArt(bytes)
                        if (art != null) {
                            File(args[0],"home-hover-before.png").writeBytes(bytes)
                            hoverAt = clock.currentTime
                            File(args[0],"home-hover-anchor.txt").writeText(art.toString()+" virtualStartMs="+hoverAt+"\n")
                            File(args[0],"home-hover-style.txt").writeText(PosterCardStyleRepository.uiState.value.toString()+"\n")
                            scene.sendPointerEvent(PointerEventType.Move, art.point)
                        }
                    }
                    if (mode == "profiles-hover") {
                        val phase = when(i) { 51 -> "idle"; 68 -> "256ms"; 85 -> "end"; else -> null }
                        if (phase != null)
                            File(args[0],"profiles-hover-$phase.png").writeBytes(frame.encodeToData(EncodedImageFormat.PNG)!!.use { it.bytes })
                    }
                    if (mode == "startup-wait" && i in listOf(7, 51)) {
                        val phase = if (i == 7) "128ms" else "832ms"
                        File(args[0],"startup-wait-$phase.png").writeBytes(frame.encodeToData(EncodedImageFormat.PNG)!!.use { it.bytes })
                    }
                    if (addonsForHero!=null) {
                        val phase=when(i) {
                            56->"collapsed"; 100->"capped"; 172->"replaced";245->"cleared";364->"selected-home";else->null
                        }
                        if (phase!=null) {
                            val expected=when(phase) {
                                "collapsed","capped"->listOf("first","second")
                                "cleared"->emptyList()
                                else->listOf("second","third")
                            }
                            verifyHeroPhase(expected,phase)
                            File(args[0],"$mode-$phase.png").writeBytes(frame.encodeToData(EncodedImageFormat.PNG)!!.use { it.bytes })
                        }
                    }
                    if (mode=="addons-delete") {
                        val phase=when(i) {60->"before"; 91->"open"; 120->"dismissed"; else->null}
                        if (phase!=null) {
                            check(AddonRepository.uiState.value.addons.size==1) { "capture altered the applied addon list" }
                            File(args[0],"$mode-$phase.png").writeBytes(frame.encodeToData(EncodedImageFormat.PNG)!!.use { it.bytes })
                        }
                    }
                    val final = if(addonsForHero!=null) false else if (mode in listOf("home-hover","profiles-hover","addons-delete")) i == 120 else i == 100
                    if(final) {
                        if (mode == "home-hover") checkNotNull(hoverAt) { "release did not paint the synthetic poster" }
                        File(args[0],"$mode.png").writeBytes(frame.encodeToData(EncodedImageFormat.PNG)!!.use { it.bytes })
                    }
                }
            }
        } finally { scene.close() }
    }
}

private data class HoverFixtureArt(val minX: Int,val minY: Int,val maxX: Int,val maxY: Int) {
    val point: Offset get() = Offset((minX + maxX) / 2f, (minY + maxY) / 2f)
}

private fun findHoverFixtureArt(bytes: ByteArray): HoverFixtureArt? {
    val image = javax.imageio.ImageIO.read(java.io.ByteArrayInputStream(bytes))
    var x0 = image.width
    var y0 = image.height
    var x1 = -1
    var y1 = -1
    for (y in 0 until image.height) for (x in 0 until image.width) {
        if ((image.getRGB(x,y) and 0xffffff) == 0x5297c4) {
            x0 = minOf(x0,x); x1 = maxOf(x1,x)
            y0 = minOf(y0,y); y1 = maxOf(y1,y)
        }
    }
    if (x1 - x0 < 20 || y1 - y0 < 40) return null
    val art = HoverFixtureArt(x0,y0,x1,y1)
    if ((image.getRGB(art.point.x.toInt(),art.point.y.toInt()) and 0xffffff) != 0x5297c4) return null
    return art
}
