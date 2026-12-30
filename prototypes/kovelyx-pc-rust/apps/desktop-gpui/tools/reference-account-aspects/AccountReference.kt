@file:Suppress("INVISIBLE_REFERENCE", "INVISIBLE_MEMBER")
@file:OptIn(androidx.compose.ui.ExperimentalComposeUiApi::class, androidx.compose.ui.InternalComposeUiApi::class, kotlinx.coroutines.ExperimentalCoroutinesApi::class)
import androidx.compose.ui.ImageComposeScene
import androidx.compose.ui.unit.Density
import androidx.compose.runtime.*
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.pointer.PointerEventType
import androidx.compose.ui.input.pointer.PointerButton
import androidx.lifecycle.LifecycleRegistry
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import com.nuvio.app.LaunchScreen
import com.nuvio.app.core.ui.NuvioTheme
import com.nuvio.app.features.auth.AuthScreen
import com.nuvio.app.features.profiles.*
import com.nuvio.app.core.auth.AuthRepository
import com.nuvio.app.core.auth.AuthState
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.TestCoroutineScheduler
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import org.jetbrains.skia.EncodedImageFormat
import java.io.File
import kotlin.time.TimeSource

fun main(args:Array<String>) {
    check(args.size>=3)
    val suite=args[1]; check(suite in listOf("matrix","compact","edit"))
    val dimensions=args.drop(2).map { value -> value.split("x").let { (w,h) -> w.toInt() to h.toInt() } }
    val out=File(args[0]); check(out.isDirectory)
    val avatarFresh=AvatarRepository::class.java.getDeclaredField("lastStandardRefresh").apply { isAccessible=true }
    avatarFresh.set(AvatarRepository,TimeSource.Monotonic.markNow())
    val profile=NuvioProfile(profileIndex=1,name="fixture",avatarColorHex="#A459D1")
    val second=NuvioProfile(profileIndex=2,name="Second guest",avatarColorHex="#41C79F")
    val extras=listOf(
        NuvioProfile(profileIndex=3,name="Third",avatarColorHex="#EA864A"),
        NuvioProfile(profileIndex=4,name="Fourth",avatarColorHex="#6D9DE8"),
        NuvioProfile(profileIndex=5,name="Fifth",avatarColorHex="#DE7298"),
    )
    val field=ProfileRepository::class.java.getDeclaredField("_state").apply {isAccessible=true}
    @Suppress("UNCHECKED_CAST")
    val state=field.get(ProfileRepository) as MutableStateFlow<ProfileState>
    val authField=AuthRepository::class.java.getDeclaredField("_state").apply {isAccessible=true}
    @Suppress("UNCHECKED_CAST")
    val auth=authField.get(AuthRepository) as MutableStateFlow<AuthState>
    val owner=object:LifecycleOwner {override val lifecycle=LifecycleRegistry.createUnsafe(this).apply {currentState=Lifecycle.State.RESUMED}}
    for ((w,h) in dimensions) {
      for (mode in if(suite=="matrix") listOf("auth","profiles","startup") else if(w==360) listOf("auth") else listOf("profiles")) {
        state.value=if(mode=="profiles") ProfileState(listOf(profile,second)+(if(suite=="matrix") emptyList() else extras),profile,true) else ProfileState(isLoaded=true)
        auth.value=if(mode=="profiles") AuthState.Authenticated("synthetic-profile-test",null,true) else AuthState.Unauthenticated
        val clock=TestCoroutineScheduler()
        val scene=ImageComposeScene(w,h,Density(1f,1f),coroutineContext=UnconfinedTestDispatcher(clock)) {
            CompositionLocalProvider(LocalLifecycleOwner provides owner) {
                NuvioTheme(darkTheme=true,desktopUiScale=1f) {
                    Surface(Modifier.fillMaxSize(),color=MaterialTheme.colorScheme.background) {
                        when(mode) {
                            "auth" -> AuthScreen(Modifier.fillMaxSize())
                            "profiles" -> {
                                var hoverColor by remember { mutableStateOf<Color?>(null) }
                                LaunchScreen(profile,backdropVisible=true,showProfiles=true,playIntro=false,
                                    onIntroFinished={},onLoadingShown={},modifier=Modifier.fillMaxSize(),backdropColor=hoverColor) {
                                    ProfileSelectionScreen({}, {}, {}, activeProfileIndex=profile.profileIndex,
                                        onHoverColorChange={hoverColor=it})
                                }
                            }
                            else -> LaunchScreen(profile=null,backdropVisible=false,showProfiles=false,playIntro=false,
                                onIntroFinished={},onLoadingShown={},modifier=Modifier.fillMaxSize()) {}
                        }
                    }
                }
            }
        }
        try {
            val finalFrame=when(suite) {"matrix"->79; "compact"->155; else->249}
            val frames=when(suite) {"matrix"->listOf(63,79); "compact"->listOf(79,115,155); else->listOf(79,115,155,200,249)}
            for(i in 0..finalFrame) {
                if(suite!="matrix" && mode=="profiles" && i==90)
                    scene.sendPointerEvent(PointerEventType.Scroll,Offset(350f,520f),scrollDelta=Offset(0f,600f))
                if(suite=="edit" && i==160) {
                    val point=Offset(350f,525f)
                    scene.sendPointerEvent(PointerEventType.Press,point,button=PointerButton.Primary)
                    scene.sendPointerEvent(PointerEventType.Release,point,button=PointerButton.Primary)
                }
                if(suite=="edit" && i==211)
                    scene.sendPointerEvent(PointerEventType.Scroll,Offset(350f,520f),scrollDelta=Offset(0f,600f))
                clock.advanceTimeBy(16);clock.runCurrent()
                scene.render(clock.currentTime*1000000L).use { frame ->
                    if(i in frames) {
                        val bytes=frame.encodeToData(EncodedImageFormat.PNG)!!.use { it.bytes }
                        File(out,"$mode-$w-$h-$i.png").writeBytes(bytes)
                    }
                }
                Thread.sleep(6)
            }
        } finally {scene.close()}
        println("Captured original $mode ${w}x${h}")
      }
    }
    kotlin.system.exitProcess(0)
}
