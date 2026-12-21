package com.kovelyx.tv.updater

import com.kovelyx.tv.BuildConfig
import com.kovelyx.tv.data.remote.api.GitHubReleaseApi
import com.kovelyx.tv.data.remote.dto.GitHubAssetDto
import com.kovelyx.tv.data.remote.dto.GitHubReleaseDto
import com.kovelyx.tv.updater.model.AppUpdate
import javax.inject.Inject
import javax.inject.Singleton

internal class NoEligibleUpdateException(channel: UpdateChannel) :
    IllegalStateException("Aucune version APK compatible pour le canal ${channel.storedValue}")

// The optimized distribution keeps the .debug application ID for in-place
// upgrades even though debugging is disabled. Never mix package families.
internal fun selectTvRelease(
    releases: List<GitHubReleaseDto>,
    channel: UpdateChannel,
    applicationId: String = BuildConfig.APPLICATION_ID
): Pair<GitHubReleaseDto, GitHubAssetDto>? {
    val prefix = when (applicationId) {
        "com.kovelyx.tv.debug" -> "v"
        "com.kovelyx.tv" -> "tv-v"
        else -> return null
    }
    val unified = prefix == "v"
    return ReleaseSelector
        .eligibleReleases(releases, channel)
        .filter { it.tagName?.startsWith(prefix, ignoreCase = true) == true }
        .firstNotNullOfOrNull { release ->
            // Une Release Kovelyx peut contenir l'APK mobile ET TV.
            // N'installer JAMAIS par erreur le fichier Android mobile sur une TV.
            val tvAssets = release.assets.filter { asset ->
                asset.name.startsWith("Kovelyx-TV-", ignoreCase = true) &&
                    asset.name.endsWith(".apk", ignoreCase = true)
            }
            (AbiSelector.chooseBestApkAsset(tvAssets)
                ?: if (unified) {
                    release.assets.firstOrNull {
                        it.name == "Kovelyx-TV-${release.tagName}.zip"
                    }
                } else null)?.let { asset ->
                release to asset
            }
        }
}

@Singleton
class UpdateRepository @Inject constructor(
    private val gitHubReleaseApi: GitHubReleaseApi
) {

    suspend fun getLatestUpdate(channel: UpdateChannel): Result<AppUpdate> {
        return runCatching {
            val owner = BuildConfig.GITHUB_OWNER
            val repo = BuildConfig.GITHUB_REPO

            val response = gitHubReleaseApi.getReleases(owner = owner, repo = repo)
            if (!response.isSuccessful) error("Erreur de l’API GitHub : ${response.code()}")
            val releases = response.body() ?: error("Réponse des versions GitHub vide")
            val releaseWithAsset = selectTvRelease(releases, channel)
                ?: throw NoEligibleUpdateException(channel)
            val (dto, asset) = releaseWithAsset

            val tag = dto.tagName?.takeIf { it.isNotBlank() }
                ?: dto.name?.takeIf { it.isNotBlank() }
                ?: error("Cette version ne possède ni identifiant ni nom")

            AppUpdate(
                tag = tag,
                title = dto.name?.takeIf { it.isNotBlank() } ?: tag,
                notes = dto.body.orEmpty(),
                releaseUrl = dto.htmlUrl,
                assetName = asset.name,
                assetUrl = asset.browserDownloadUrl,
                assetSizeBytes = asset.size
            )
        }
    }
}
