@file:Suppress("INVISIBLE_REFERENCE", "INVISIBLE_MEMBER")
@file:OptIn(androidx.compose.ui.ExperimentalComposeUiApi::class, androidx.compose.ui.InternalComposeUiApi::class, kotlinx.coroutines.ExperimentalCoroutinesApi::class)
import androidx.compose.ui.ImageComposeScene
import androidx.compose.ui.unit.Density
import androidx.compose.runtime.*
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.pointer.PointerEventType
import androidx.lifecycle.LifecycleRegistry
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import com.nuvio.app.*
import com.nuvio.app.features.addons.*
import com.nuvio.app.features.profiles.*
import com.nuvio.app.features.settings.DesktopNavigationLayout
import com.nuvio.app.features.settings.AddonsSettingsScreen
import javax.swing.SwingUtilities
import com.nuvio.app.core.ui.NuvioTheme
import com.nuvio.app.core.auth.AuthRepository
import com.nuvio.app.core.auth.AuthState
import kotlinx.coroutines.flow.*
import kotlinx.coroutines.test.TestCoroutineScheduler
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import org.jetbrains.skia.EncodedImageFormat
import java.io.File
import kotlin.time.TimeSource

@Suppress("UNCHECKED_CAST")
fun <T> stateFlow(obj:Any, fieldName:String):MutableStateFlow<T> =
    obj.javaClass.getDeclaredField(fieldName).apply {isAccessible=true}.get(obj) as MutableStateFlow<T>

fun exampleAddon(movie:Boolean):ManagedAddon {
    val type=if(movie) "movie" else "series"
    val url="https://fixture-${type}.invalid/manifest.json"
    return ManagedAddon(url, AddonManifest(
        id="fixture.${type}",
        name=if(movie) "Fixture Movies" else "Fixture Series",
        description=if(movie) "Synthetic movie catalog." else "Synthetic series catalog.",
        version=if(movie) "1.2.3" else "2.0.0",
        resources=if(movie) listOf(AddonResource("catalog",listOf(type)),AddonResource("meta",listOf(type))) else listOf(AddonResource("catalog",listOf(type))),
        types=listOf(type),
        catalogs=listOf(AddonCatalog(type,"fixture-${type}",if(movie) "Fixture catalog" else "Fixture series")),
        behaviorHints=AddonBehaviorHints(configurable=!movie),
        transportUrl=url,
    ),enabled=movie)
}

fun main(args:Array<String>) {
    SwingUtilities.invokeAndWait { capture(args) }
    kotlin.system.exitProcess(0)
}

fun capture(args:Array<String>) {
    check(args.size>=3)
    val out=File(args[0]); check(out.isDirectory)
    val dimensions=args.drop(2).map { value -> value.split("x").let { (w,h) -> w.toInt() to h.toInt() } }
    val fixture=NuvioProfile(profileIndex=1,name="fixture",avatarColorHex="#A459D1")
    stateFlow<ProfileState>(ProfileRepository,"_state").value=ProfileState(listOf(fixture),fixture,true)
    stateFlow<AuthState>(AuthRepository,"_state").value=AuthState.Authenticated("synthetic-profile-test",null,true)
    AvatarRepository::class.java.getDeclaredField("lastStandardRefresh").apply {isAccessible=true}.set(AvatarRepository,TimeSource.Monotonic.markNow())
    AddonRepository::class.java.getDeclaredField("initialized").apply {isAccessible=true}.setBoolean(AddonRepository,true)
    val addons=stateFlow<AddonsUiState>(AddonRepository,"_uiState")
    val owner=object:LifecycleOwner {override val lifecycle=LifecycleRegistry.createUnsafe(this).apply {currentState=Lifecycle.State.RESUMED}}
    for ((w,h) in dimensions) {
      for (installed in listOf(false,true)) {
        addons.value=AddonsUiState(if(installed) listOf(exampleAddon(true),exampleAddon(false)) else emptyList())
        val clock=TestCoroutineScheduler()
        val scene=ImageComposeScene(w,h,Density(1f,1f),coroutineContext=UnconfinedTestDispatcher(clock)) {
            CompositionLocalProvider(LocalLifecycleOwner provides owner) {
                NuvioTheme(darkTheme=true,desktopUiScale=1f) {
                    Surface(Modifier.fillMaxSize(),color=MaterialTheme.colorScheme.background) {
                        if(w<1028) AddonsSettingsScreen(onBack={}) else {
                        val requests=remember { AppTabRequests(emptyFlow(),emptyFlow(),emptyFlow(),emptyFlow()) }
                        val active=remember { mutableStateOf(true) }
                        val requested=remember { mutableStateOf<String?>("Addons") }
                        MainTabsDestination(
                            selectedTab=AppScreenTab.Settings, initialHomeReady=true, rootRouteActive=true,
                            useTabletFloatingTabBar=false,useNativeNavigation=false,useNativeTabBar=false,
                            liquidGlassNativeTabBarSupported=false,liquidGlassNativeTabBarEnabled=false,
                            desktopNavigationLayout=DesktopNavigationLayout.Sidebar,requests=requests,
                            state=AppTabState(
                                searchListState=rememberLazyListState(),profileId=1,tabsRouteActiveState=active,
                                requestedSettingsPageName=requested.value),
                            actions={ AppTabActions(onRequestedSettingsPageConsumed={ requested.value=null }) },
                            onBack={},onTabSelected={},onProfileSelected={},onAddProfileRequested={}
                        )
                        }
                    }
                }
            }
        }
        try {
            for(i in 0..if(installed) 200 else 79) {
                if(installed && i in listOf(90,135,180)) {
                    scene.sendPointerEvent(PointerEventType.Scroll,Offset((w-85).toFloat(),(h-50).toFloat()),scrollDelta=Offset(0f,if(i==90) 5f else if(i==135) 10f else 600f))
                    scene.sendPointerEvent(PointerEventType.Move,Offset((w-3).toFloat(),(h-3).toFloat()))
                }
                clock.advanceTimeBy(16);clock.runCurrent()
                scene.render(clock.currentTime*1000000L).use { frame ->
                    if(i in listOf(63,79,120,165,200)) {
                        val bytes=frame.encodeToData(EncodedImageFormat.PNG)!!.use { it.bytes }
                        File(out,"addons-${if(installed) "installed" else "empty"}-$w-$h-$i.png").writeBytes(bytes)
                    }
                }
                Thread.sleep(6)
            }
        } finally {scene.close()}
        check(addons.value.addons.size == if(installed) 2 else 0)
        println("Captured released Addons settings route ${w}x${h}, installed=$installed")
      }
    }

}
