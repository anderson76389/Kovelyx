package com.kovelyx.tv.updater

import com.kovelyx.tv.data.remote.dto.GitHubAssetDto
import com.kovelyx.tv.data.remote.dto.GitHubReleaseDto
import org.junit.Assert.assertEquals
import org.junit.Test

class ReleaseSelectorTest {
    @Test
    fun `stable channel excludes GitHub and tag prereleases`() {
        val releases = listOf(
            release("1.1.0-beta.2", prerelease = true),
            release("1.1.0-beta.1"),
            release("1.0.1"),
            release("1.0.0")
        )

        val selected = ReleaseSelector.eligibleReleases(releases, UpdateChannel.STABLE)

        assertEquals(listOf("1.0.1", "1.0.0"), selected.map { it.tagName })
    }

    @Test
    fun `beta channel prefers final promotion over its betas`() {
        val releases = listOf(
            release("1.1.0-beta.10", prerelease = true),
            release("1.1.0"),
            release("1.1.0-beta.9", prerelease = true)
        )

        val selected = ReleaseSelector.eligibleReleases(releases, UpdateChannel.BETA)

        assertEquals(
            listOf("1.1.0", "1.1.0-beta.10", "1.1.0-beta.9"),
            selected.map { it.tagName }
        )
    }

    @Test
    fun `legacy release title marks beta without tag suffix`() {
        val releases = listOf(
            release(tag = "0.7.18", name = "Beta 0.7.18 Hotfix"),
            release(tag = "0.7.17")
        )

        val selected = ReleaseSelector.eligibleReleases(releases, UpdateChannel.STABLE)

        assertEquals(listOf("0.7.17"), selected.map { it.tagName })
    }

    @Test
    fun `drafts and invalid tags are excluded`() {
        val releases = listOf(
            release("1.2.0", draft = true),
            release("nightly"),
            release("1.1.0")
        )

        val selected = ReleaseSelector.eligibleReleases(releases, UpdateChannel.BETA)

        assertEquals(listOf("1.1.0"), selected.map { it.tagName })
    }

    @Test
    fun signedTvTagsAreVersionsButDebugPreviewHashesAreNot() {
        val releases = listOf(
            release("tv-v1.4.0-beta.3", prerelease = true),
            release("tv-preview-abcdef123456", prerelease = true),
            release("android-v9.9.9", prerelease = true),
            release("tv-v1.3.0")
        )
        assertEquals(
            listOf("tv-v1.4.0-beta.3", "tv-v1.3.0"),
            ReleaseSelector.eligibleReleases(releases, UpdateChannel.BETA).map { it.tagName }
        )
    }

    @Test
    fun optimizedDistributionFindsTvAssetAndOffersOnlyTheNewerRelease() {
        val tag = "v1.1.1378"
        val tv = "Kovelyx-TV-$tag-universal.apk"
        val versions = listOf(
            withAssets("tv-v8.0.0", "Kovelyx-TV-tv-v8.0.0-universal.apk"),
            withAssets("v3.0.0", "Kovelyx-Android-v3.0.0.apk"),
            withAssets("v2.0.0-beta.1", "Kovelyx-TV-v2.0.0-beta.1-universal.apk"),
            withAssets(tag, "Kovelyx-Android-$tag.apk", "$tv.sha256", tv),
            withAssets("v1.1.1377", "Kovelyx-TV-v1.1.1377-universal.apk")
        )
        val selected = checkNotNull(selectTvRelease(versions, UpdateChannel.STABLE, "com.kovelyx.tv.debug"))
        if (com.kovelyx.tv.BuildConfig.APPLICATION_ID == "com.kovelyx.tv.debug") {
            assertEquals(selected, selectTvRelease(versions, UpdateChannel.STABLE))
        }
        assertEquals(tv, selected.second.name)
        assertEquals(tag, selected.first.tagName)
        fun banner(local: String) = UpdateBannerPolicy.shouldShow(
            VersionUtils.isRemoteNewer(selected.first.tagName, local), false, true, "v1.1.1377", tag
        )
        assertEquals(true, banner("1.1.1377"))
        assertEquals(false, banner("1.1.1378"))
        assertEquals(false, banner("1.1.1379"))
        assertEquals("tv-v8.0.0", selectTvRelease(versions, UpdateChannel.STABLE, "com.kovelyx.tv")?.first?.tagName)
        assertEquals(null, selectTvRelease(versions, UpdateChannel.BETA, "com.kovelyx.tv.playstore"))
    }

    @Test
    fun packageFamiliesAndPlatformBundlesStayIsolated() {
        val combined = listOf(withAssets("v1.1.1168", "Kovelyx-TV-v1.1.1168.zip"))
        val signed = listOf(withAssets("tv-v2.0.0", "Kovelyx-TV-tv-v2.0.0-universal.apk"))
        assertEquals(null, selectTvRelease(combined, UpdateChannel.BETA, "com.kovelyx.tv"))
        assertEquals(null, selectTvRelease(signed, UpdateChannel.BETA, "com.kovelyx.tv.debug"))
        assertEquals("Kovelyx-TV-v1.1.1168.zip",
            selectTvRelease(combined, UpdateChannel.STABLE, "com.kovelyx.tv.debug")?.second?.name)
    }

    private fun withAssets(tag: String, vararg names: String) = release(tag).copy(
        assets = names.map { GitHubAssetDto(it, "https://example.invalid/$it") }
    )

    private fun release(
        tag: String,
        name: String = tag,
        draft: Boolean = false,
        prerelease: Boolean = false
    ) = GitHubReleaseDto(
        tagName = tag,
        name = name,
        draft = draft,
        prerelease = prerelease
    )
}
