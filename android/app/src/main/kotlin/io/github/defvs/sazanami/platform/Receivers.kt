package io.github.defvs.sazanami.platform

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.util.Log
import io.github.defvs.sazanami.api.ApiResult
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonObject

/** At boot and after an update: background sharing starts again when it is on (both may start a foreground service). */
class BootReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        when (intent.action) {
            Intent.ACTION_BOOT_COMPLETED, Intent.ACTION_MY_PACKAGE_REPLACED -> {
                val platform = Platform.of(context)
                if (platform.prefs.keepSharing.value) {
                    Log.i("szn-share", "${intent.action}: background sharing is on, starting it")
                    NodeService.start(context)
                }
            }
        }
    }
}

/** The notifications' actions: Quit (the node's), Pause and Resume (a download's). */
class ActionReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val platform = Platform.of(context)
        val job = intent.getStringExtra(EXTRA_JOB)
        val pending = goAsync()
        platform.scope.launch {
            try {
                when (intent.action) {
                    QUIT -> platform.quit()
                    PAUSE, RESUME -> if (job != null) {
                        val verb = if (intent.action == PAUSE) "pause" else "resume"
                        val r = platform.node.api.post<JsonObject>("/api/downloads/$job/$verb")
                        if (r is ApiResult.Failure) Log.w("szn-dl", "$verb $job: ${r.message}")
                        platform.transfers.pollSoon()
                    }
                }
            } finally {
                pending.finish()
            }
        }
    }

    companion object {
        const val QUIT = "io.github.defvs.sazanami.platform.QUIT"
        const val PAUSE = "io.github.defvs.sazanami.platform.PAUSE"
        const val RESUME = "io.github.defvs.sazanami.platform.RESUME"
        const val EXTRA_JOB = "io.github.defvs.sazanami.platform.JOB"
    }
}
