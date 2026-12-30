@file:OptIn(androidx.compose.ui.ExperimentalComposeUiApi::class, androidx.compose.ui.InternalComposeUiApi::class, androidx.compose.animation.ExperimentalSharedTransitionApi::class, kotlinx.coroutines.ExperimentalCoroutinesApi::class)
import androidx.compose.ui.ImageComposeScene
import androidx.compose.ui.unit.Density
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.ui.Modifier
import androidx.lifecycle.LifecycleRegistry
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import com.nuvio.app.core.ui.NuvioTheme
import com.nuvio.app.features.tmdb.TmdbSettingsRepository
import com.nuvio.app.features.tmdb.TmdbMetadataService
import com.nuvio.app.features.details.PersonDetail
import com.nuvio.app.features.details.PersonDetailScreen
import com.nuvio.app.features.home.MetaPreview
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.TestCoroutineScheduler
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import org.jetbrains.skia.EncodedImageFormat
import java.io.File

// This selects a single result in the released in-memory media repository.
// Draw the unchanged, public PersonDetailScreen, not a reconstruction.
fun main(args:Array<String>) {
    check(args.size==1)
    val out=File(args[0]); check(out.isDirectory)
    val id=539913
    fun credit(n:Int,type:String,title:String,date:String,pop:Double)=MetaPreview(
        id="tmdb:$n", type=type, name=title, rawReleaseDate=date, popularity=pop)
    val ada=PersonDetail(id,"Ada Example",
        "Ada Example is a fictional performer used in this local layout check.",
        "1985-04-14",null,"Delft",null,"Acting",
        listOf(credit(101,"movie","First Film","2001-02-03",10.0),credit(102,"movie","Second Film","2015-06-07",20.0)),
        listOf(credit(103,"series","Future Series","2099-12-01",30.0)))
    // The test process has a fresh HOME, anonymous state and no sockets.
    // No API key, production service, real metadata or images are used.
    TmdbSettingsRepository.snapshot()
    TmdbSettingsRepository.setEnabled(true)
    TmdbSettingsRepository.setLanguage("en")
    check(TmdbSettingsRepository.snapshot().enabled)
    val cacheField=TmdbMetadataService::class.java.getDeclaredField("personCache").apply { isAccessible=true }
    @Suppress("UNCHECKED_CAST")
    val cache=cacheField.get(TmdbMetadataService) as MutableMap<String,PersonDetail>
    cache["$id:false:en"]=ada
    check(runBlocking { TmdbMetadataService.fetchPersonDetail(id,false) } === ada) { "release fixture cache was not selected" }
    val owner=object:LifecycleOwner {override val lifecycle=LifecycleRegistry.createUnsafe(this).apply {currentState=Lifecycle.State.RESUMED}}
    for(width in listOf(1060,760)) {
        val clock=TestCoroutineScheduler()
        val scene=ImageComposeScene(width,760,Density(1f,1f),coroutineContext=UnconfinedTestDispatcher(clock)) {
            CompositionLocalProvider(LocalLifecycleOwner provides owner) {
                NuvioTheme(darkTheme=true,desktopUiScale=1f) {
                    Surface(Modifier.fillMaxSize(),color=MaterialTheme.colorScheme.background) {
                        PersonDetailScreen(personId=id,personName="Ada Example",onBack={},onOpenMeta={})
                    }
                }
            }
        }
        try {
            for(i in 0..79) {
                clock.advanceTimeBy(16);clock.runCurrent()
                scene.render(clock.currentTime*1000000L).use { frame ->
                    if(i==63||i==79) {
                        val bytes=frame.encodeToData(EncodedImageFormat.PNG)!!.use { it.bytes }
                        File(out,"person-$width-$i.png").writeBytes(bytes)
                    }
                }
                Thread.sleep(6)
            }
        } finally {scene.close()}
    }
    println("original PersonDetailScreen completed two viewports, real seeded cache, no art")
    kotlin.system.exitProcess(0)
}
