package io.github.defvs.sazanami.platform

import android.app.ForegroundServiceStartNotAllowedException
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import android.util.Log
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat

/**
 * Background sharing: a foreground service (type specialUse: peer-to-peer sharing has no other type) that keeps the
 * process, and so the node, running while the app is out of sight. Its notification is the node's ([Notifications.node]):
 * peers and rates, Quit. Started when the user turns background sharing on, each time the app comes to the
 * foreground with it on, and at boot ([BootReceiver]); stopped when it is turned off and by Quit.
 */
class NodeService : Service() {
    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        val platform = Platform.of(this)
        try {
            val type = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
                ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE
            } else {
                0
            }
            ServiceCompat.startForeground(this, Notifications.ID_NODE, platform.nodeNotification(), type)
        } catch (e: Exception) {
            // Refused from the background (Android 12 and later): the next time the app opens starts it.
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S && e is ForegroundServiceStartNotAllowedException) {
                Log.w(TAG, "background sharing refused: ${e.message}")
                stopSelf()
                return
            }
            throw e
        }
        running = true
        platform.keeper.hold(Hold.SHARING)
        platform.sharing.value = true
        Log.i(TAG, "background sharing on")
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        // Restarted by the system after it killed the process for memory: only while background sharing is on.
        if (!Platform.of(this).prefs.keepSharing.value) stopSelf()
        return START_STICKY
    }

    override fun onTimeout(startId: Int, fgsType: Int) {
        // specialUse has no time limit; the method is called for types that have one. Stop cleanly if it comes.
        Log.w(TAG, "background sharing timed out (type $fgsType)")
        stopSelf()
    }

    override fun onDestroy() {
        if (running) {
            running = false
            val platform = Platform.of(this)
            platform.sharing.value = false
            platform.keeper.release(Hold.SHARING)
            Log.i(TAG, "background sharing off")
        }
        super.onDestroy()
    }

    companion object {
        private const val TAG = "szn-share"

        @Volatile
        var running = false
            private set

        /** Starts background sharing; false when the system refuses (from the background on Android 12 and later). */
        fun start(context: Context): Boolean = try {
            ContextCompat.startForegroundService(context, Intent(context, NodeService::class.java))
            true
        } catch (e: IllegalStateException) {
            Log.w(TAG, "background sharing refused: ${e.message}")
            false
        }

        fun stop(context: Context) {
            context.stopService(Intent(context, NodeService::class.java))
        }
    }
}
