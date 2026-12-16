package io.github.defvs.sazanami.player

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.net.Uri
import androidx.annotation.OptIn
import androidx.media3.common.util.BitmapLoader
import androidx.media3.common.util.UnstableApi
import com.google.common.util.concurrent.ListenableFuture
import io.github.defvs.sazanami.api.ApiImage
import io.github.defvs.sazanami.api.MAX_PICTURE_BYTES
import io.github.defvs.sazanami.api.SznApi
import io.github.defvs.sazanami.api.getOrThrow
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.guava.future
import java.io.IOException

/**
 * Covers for the media session (the notification, the lock screen, Bluetooth and Wear): `szn://image/<blob>`
 * URIs ([MediaItems.artworkUri]) loaded through the node's API, as the app's screens load them. Decoded at most
 * [MAX_SIDE] pixels on a side: the system passes them between processes.
 */
@OptIn(UnstableApi::class)
class ArtworkLoader(private val api: () -> SznApi, private val scope: CoroutineScope) : BitmapLoader {
    override fun supportsMimeType(mimeType: String): Boolean = mimeType == "image/jpeg" || mimeType == "image/png"

    override fun decodeBitmap(data: ByteArray): ListenableFuture<Bitmap> =
        scope.future(Dispatchers.Default) { decode(data) }

    override fun loadBitmap(uri: Uri): ListenableFuture<Bitmap> = scope.future(Dispatchers.IO) {
        val hash = MediaItems.artworkHash(uri) ?: throw IOException("not a cover: $uri")
        decode(api().bytes(ApiImage(hash).path, MAX_PICTURE_BYTES).getOrThrow().body)
    }

    private fun decode(data: ByteArray): Bitmap {
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeByteArray(data, 0, data.size, bounds)
        var sample = 1
        while (bounds.outWidth / (sample * 2) >= MAX_SIDE || bounds.outHeight / (sample * 2) >= MAX_SIDE) sample *= 2
        val opts = BitmapFactory.Options().apply { inSampleSize = sample }
        return BitmapFactory.decodeByteArray(data, 0, data.size, opts) ?: throw IOException("not a picture")
    }

    private companion object {
        const val MAX_SIDE = 1024
    }
}
