@file:Suppress("INVISIBLE_REFERENCE", "INVISIBLE_MEMBER")
@file:OptIn(androidx.compose.ui.ExperimentalComposeUiApi::class, androidx.compose.ui.InternalComposeUiApi::class, kotlinx.coroutines.ExperimentalCoroutinesApi::class)

import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.ImageComposeScene
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.Density
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.LifecycleRegistry
import androidx.lifecycle.compose.LocalLifecycleOwner
import com.nuvio.app.core.ui.NuvioTheme
import com.nuvio.app.features.catalog.CatalogRepository
import com.nuvio.app.features.catalog.CatalogScreen
import com.nuvio.app.features.catalog.CatalogTarget
import com.nuvio.app.features.catalog.CatalogUiState
import com.nuvio.app.features.home.MetaPreview
import java.io.File
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.TestCoroutineScheduler
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import org.jetbrains.skia.EncodedImageFormat

// Feed a deterministic catalog at the published repository/scene boundary; every pixel is drawn
// by the packaged Compose release. Underlying startup sees only an unreachable local fixture URL.
fun main(args: Array<String>) {
    val target = CatalogTarget.Addon("http://127.0.0.1:1/manifest.json", "movie", "featured")
    val items = (1..40).map { n ->
        MetaPreview(id="tt"+n.toString().padStart(7,'0'), type="movie", name="Fixture Title "+n.toString().padStart(2,'0'))
    }
    val fixed = CatalogUiState(items=items, nextSkip=null)
    @Suppress("UNCHECKED_CAST")
    val state=CatalogRepository.javaClass.getDeclaredField("_uiState").apply { isAccessible=true }
        .get(CatalogRepository) as MutableStateFlow<CatalogUiState>
    val lifecycle = object : LifecycleOwner {
        override val lifecycle = LifecycleRegistry.createUnsafe(this).apply { currentState = Lifecycle.State.RESUMED }
    }
    for ((width,height) in listOf(1024 to 576,1440 to 900)) {
        CatalogRepository.clear()
        state.value=fixed
        val clock=TestCoroutineScheduler()
        val scene=ImageComposeScene(width,height,Density(1f,1f),coroutineContext=UnconfinedTestDispatcher(clock)) {
            CompositionLocalProvider(LocalLifecycleOwner provides lifecycle) {
                NuvioTheme(darkTheme=true,desktopUiScale=1f) {
                    Surface(Modifier.fillMaxSize(),color=MaterialTheme.colorScheme.background) {
                        CatalogScreen("Featured","Fixture catalog",target,{}, {}, {})
                    }
                }
            }
        }
        try {
            for (i in 0..75) {
                clock.advanceTimeBy(16)
                if (i in listOf(20,35,55,72)) state.value=fixed
                clock.runCurrent()
                scene.render(clock.currentTime*1_000_000L).use { frame ->
                    if(i==75) File(args[0],"catalog-${width}x${height}.png")
                        .writeBytes(frame.encodeToData(EncodedImageFormat.PNG)!!.use { it.bytes })
                }
            }
        } finally { scene.close() }
    }
}
