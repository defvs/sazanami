package io.github.defvs.sazanami.api

import coil3.ImageLoader
import coil3.PlatformContext
import coil3.decode.DataSource
import coil3.decode.ImageSource
import coil3.fetch.FetchResult
import coil3.fetch.Fetcher
import coil3.fetch.SourceFetchResult
import coil3.key.Keyer
import coil3.request.Options
import okio.Buffer

/**
 * A picture the node holds (a cover, an avatar, a scan), for Coil: `AsyncImage(model = ApiImage(hash), ...)`.
 * Fetched through the signed client from `GET /api/image/{hash}` (SPEC §10: JPEG or PNG only; 415 for anything
 * else, which shows as no picture).
 */
data class ApiImage(val hash: String) {
    val path: String get() = "/api/image/$hash"
}

/** The largest picture fetched (SPEC §10: the app refuses pictures over 64 MB). */
const val MAX_PICTURE_BYTES: Long = 64L shl 20

/** Fetches an [ApiImage] through [api]. */
class ApiImageFetcher(private val data: ApiImage, private val options: Options, private val api: SznApi) : Fetcher {
    override suspend fun fetch(): FetchResult {
        val answer = api.bytes(data.path, MAX_PICTURE_BYTES).getOrThrow()
        val type = answer.contentType?.substringBefore(';')?.trim()
        if (type != "image/jpeg" && type != "image/png") {
            throw ApiException(ApiResult.BadAnswer("${data.path}: not a JPEG or PNG"))
        }
        return SourceFetchResult(
            source = ImageSource(Buffer().write(answer.body), options.fileSystem),
            mimeType = type,
            dataSource = DataSource.NETWORK,
        )
    }

    class Factory(private val api: () -> SznApi) : Fetcher.Factory<ApiImage> {
        override fun create(data: ApiImage, options: Options, imageLoader: ImageLoader): Fetcher =
            ApiImageFetcher(data, options, api())
    }
}

/** Pictures are immutable by hash: the hash is the memory cache's key. */
class ApiImageKeyer : Keyer<ApiImage> {
    override fun key(data: ApiImage, options: Options): String = "szn-image:${data.hash}"
}

/** The app's Coil loader, with [ApiImage] support (the Application installs it as Coil's singleton). */
fun newApiImageLoader(context: PlatformContext, api: () -> SznApi): ImageLoader =
    ImageLoader.Builder(context)
        .components {
            add(ApiImageKeyer())
            add(ApiImageFetcher.Factory(api))
        }
        .build()
