package io.github.defvs.sazanami.settings

import android.content.Context
import android.graphics.Bitmap
import android.graphics.ImageDecoder
import android.net.Uri
import android.os.Build
import android.provider.MediaStore
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.core.graphics.scale
import coil3.compose.AsyncImage
import io.github.defvs.sazanami.R
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.api.SznApi
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.JsonObject
import java.io.ByteArrayOutputStream
import java.io.File

/**
 * A profile being edited (the setup's name step, Settings' Profile page): name, about and picture of [asKey] (null:
 * the main identity). [load] reads it, [save] publishes what changed.
 */
@Stable
class ProfileEditor(private val api: SznApi, private val asKey: String?) {
    var name by mutableStateOf("")
    var about by mutableStateOf("")

    /** The picture on the node (an image hash). */
    var avatar by mutableStateOf<String?>(null)
        private set

    /** A picture chosen and not saved yet: a JPEG in the app's cache, or "" to remove the picture. */
    var chosen by mutableStateOf<String?>(null)
        private set

    /** Whether the last picture picked could not be read (said under the picture). */
    var unreadable by mutableStateOf(false)
        private set

    private var saved = Profile()
    var loaded by mutableStateOf(false)
        private set

    val changed: Boolean
        get() = name != (saved.name ?: "") || about != (saved.about ?: "") || chosen != null

    suspend fun load() {
        val r = api.get<Profile?>("/api/profile" + asQuery(asKey))
        if (r is ApiResult.Ok) {
            saved = r.value ?: Profile()
            revert()
        }
        loaded = true
    }

    fun revert() {
        name = saved.name ?: ""
        about = saved.about ?: ""
        avatar = saved.avatar
        chosen = null
        unreadable = false
    }

    fun choose(path: String) {
        chosen = path
        unreadable = false
    }

    /** Takes the picture picked ([uri]): a small JPEG of it is chosen. */
    suspend fun takePicture(context: Context, uri: Uri) {
        pictureFile(context, uri).onSuccess { choose(it.path) }.onFailure { unreadable = true }
    }

    fun removePicture() {
        chosen = ""
        unreadable = false
    }

    /** Publishes what changed (nothing when nothing did); answers the node's refusal, or null. */
    suspend fun save(): String? {
        if (!changed) return null
        val body = ProfileBody(
            name = name.trim().takeIf { it != (saved.name ?: "") && it.isNotEmpty() },
            about = about.takeIf { it != (saved.about ?: "") },
            avatar = chosen,
            asKey = asKey,
        )
        return when (val r = api.post<JsonObject, ProfileBody>("/api/profile", body)) {
            is ApiResult.Ok -> {
                chosen?.takeIf { it.isNotEmpty() }?.let { File(it).delete() }
                load()
                null
            }
            is ApiResult.Failure -> r.message
        }
    }

    /** The name field, the about field ([withAbout]) and the picture with Choose… and Remove. */
    @Composable
    fun Fields(withAbout: Boolean = true) {
        val context = LocalContext.current
        val scope = rememberCoroutineScope()
        val pick = rememberLauncherForActivityResult(ActivityResultContracts.PickVisualMedia()) { uri ->
            if (uri != null) scope.launch { takePicture(context, uri) }
        }
        Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(16.dp)) {
                val c = chosen
                when {
                    !c.isNullOrEmpty() -> AsyncImage(
                        model = File(c),
                        contentDescription = null,
                        contentScale = ContentScale.Crop,
                        modifier = Modifier
                            .size(72.dp)
                            .clip(CircleShape),
                    )
                    c == "" -> Avatar(null, name, size = 72.dp)
                    else -> Avatar(avatar, name, size = 72.dp)
                }
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    OutlinedButton(onClick = {
                        pick.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly))
                    }) { Text(stringResource(R.string.set_choose)) }
                    if ((c == null && avatar != null) || !c.isNullOrEmpty()) {
                        TextButton(onClick = { removePicture() }) { Text(stringResource(R.string.set_remove)) }
                    }
                }
            }
            if (unreadable) ErrorLine(stringResource(R.string.set_picture_unreadable))
            OutlinedTextField(
                value = name,
                onValueChange = { name = it },
                label = { Text(stringResource(R.string.set_name)) },
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )
            if (withAbout) {
                OutlinedTextField(
                    value = about,
                    onValueChange = { about = it },
                    label = { Text(stringResource(R.string.set_about)) },
                    minLines = 3,
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        }
    }
}

/** The largest picture the node takes (a profile's avatar, SPEC §5). */
private const val AVATAR_MAX_BYTES = 256 * 1024

/**
 * A picked picture as a JPEG of at most 256 KiB in the app's cache (the node reads it from there): scaled down to at
 * most 512 px, and its quality lowered until it fits.
 */
suspend fun pictureFile(context: Context, uri: Uri): Result<File> = withContext(Dispatchers.IO) {
    runCatching {
        val bitmap = decode(context, uri)
        val scale = minOf(1f, 512f / maxOf(bitmap.width, bitmap.height))
        val small = if (scale < 1f) {
            bitmap.scale((bitmap.width * scale).toInt(), (bitmap.height * scale).toInt())
        } else {
            bitmap
        }
        var quality = 90
        var bytes: ByteArray
        do {
            val out = ByteArrayOutputStream()
            small.compress(Bitmap.CompressFormat.JPEG, quality, out)
            bytes = out.toByteArray()
            quality -= 10
        } while (bytes.size > AVATAR_MAX_BYTES && quality > 20)
        val f = File(context.cacheDir, "avatar-${System.currentTimeMillis()}.jpg")
        f.writeBytes(bytes)
        f
    }
}

private fun decode(context: Context, uri: Uri): Bitmap = if (Build.VERSION.SDK_INT >= 28) {
    ImageDecoder.decodeBitmap(ImageDecoder.createSource(context.contentResolver, uri)) { d, _, _ ->
        d.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
        d.setTargetSampleSize(1)
    }
} else {
    @Suppress("DEPRECATION")
    MediaStore.Images.Media.getBitmap(context.contentResolver, uri)
}
