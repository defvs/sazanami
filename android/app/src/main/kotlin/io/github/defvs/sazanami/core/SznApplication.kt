package io.github.defvs.sazanami.core

import android.app.Application
import androidx.lifecycle.DefaultLifecycleObserver
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.ProcessLifecycleOwner
import androidx.lifecycle.lifecycleScope
import coil3.ImageLoader
import coil3.PlatformContext
import coil3.SingletonImageLoader
import io.github.defvs.sazanami.api.newApiImageLoader
import io.github.defvs.sazanami.storage.Rescans
import io.github.defvs.sazanami.storage.SafBridge

/**
 * The app's process: loads the native library, makes the [AppServices], and starts the node whenever the app comes
 * to the foreground (it is not stopped when the app leaves it: the platform's service decides how long it runs).
 */
class SznApplication : Application(), SingletonImageLoader.Factory {
    lateinit var services: AppServices
        private set

    override fun onCreate() {
        super.onCreate()
        NativeContext.load(this)
        SafBridge.install(this)
        services = AppServices(this)
        // The user's folders are in place before anything starts the node (docs/android/storage.md).
        services.folders.installAll()
        services.platform.install(this)
        ProcessLifecycleOwner.get().lifecycle.addObserver(object : DefaultLifecycleObserver {
            private var first = true

            override fun onStart(owner: LifecycleOwner) {
                services.node.start()
                Rescans.foreground(owner.lifecycleScope, services.folders, services.node, reinstall = !first)
                first = false
            }
        })
    }

    /** Coil's loader: covers and avatars come from the node's API (`api.ApiImage`). */
    override fun newImageLoader(context: PlatformContext): ImageLoader = newApiImageLoader(context) { services.api }
}
