pluginManagement {
    repositories {
        google {
            content {
                includeGroupByRegex("com\\.android.*")
                includeGroupByRegex("com\\.google.*")
                includeGroupByRegex("androidx.*")
            }
        }
        if (System.getenv("GITHUB_ACTIONS") == "true") {
            maven("https://maven-central.storage-download.googleapis.com/maven2")
        }
        mavenCentral()
        gradlePluginPortal()
    }
}
plugins {
    id("org.gradle.toolchains.foojay-resolver-convention") version "0.10.0"
}
dependencyResolutionManagement {
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories {
        // Media3 (ExoPlayer) vient uniquement de la copie conservée dans ce dépôt,
        // jamais de Google. Pour changer de version : scripts/vendor-media3.py.
        exclusiveContent {
            forRepository { maven(rootDir.resolve("../../third_party/maven")) }
            filter { includeGroup("androidx.media3") }
        }
        google()
        if (System.getenv("GITHUB_ACTIONS") == "true") {
            maven("https://maven-central.storage-download.googleapis.com/maven2")
        }
        mavenCentral()
        maven("https://jitpack.io")
    }
}

rootProject.name = "Kovelyx-TV"
include(":app")
include(":baselineprofile")
include(":ffmpeg-decoder-downmix")
