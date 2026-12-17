package io.github.defvs.sazanami.groups

import android.content.Context
import android.content.Intent
import android.os.Handler
import android.os.Looper
import android.widget.Toast
import io.github.defvs.sazanami.R
import io.github.defvs.sazanami.nav.Route

/**
 * The app's links: `sazanami://join/<invite>` (Join a group) and `sazanami://follow/<key>` (Follow), opened from
 * another app (VIEW) or shared to the app as text (SEND).
 */
object AppLinks {
    private val LINK = Regex("""sazanami://(join|follow)/[A-Za-z0-9_\-]+""", RegexOption.IGNORE_CASE)

    /** The route of the first link in [text], or null. */
    fun route(text: String?): Route? {
        val m = LINK.find(text ?: return null) ?: return null
        val link = m.value
        return when (m.groupValues[1].lowercase()) {
            "join" -> Route.GroupJoin(link)
            else -> Route.FollowLink(link)
        }
    }

    /** The route of a link [intent] carries; a shared text without a link says so. */
    fun of(context: Context, intent: Intent?): Route? = when (intent?.action) {
        Intent.ACTION_VIEW -> route(intent.dataString)
        Intent.ACTION_SEND -> route(intent.getStringExtra(Intent.EXTRA_TEXT)).also {
            // Posted, with the app's context: the activity is paused while a new intent is handed over, and a toast
            // made then is dropped.
            if (it == null) {
                val app = context.applicationContext
                Handler(Looper.getMainLooper()).post { Toast.makeText(app, R.string.grp_no_link, Toast.LENGTH_LONG).show() }
            }
        }
        else -> null
    }
}
