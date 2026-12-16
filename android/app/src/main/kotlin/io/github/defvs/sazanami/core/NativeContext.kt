package io.github.defvs.sazanami.core

import android.content.Context

/**
 * The native library (crates/szn-mobile). [load] loads it and hands it the app's context, through which the node
 * reads the system's DNS servers; call it once per process before anything else of the library (the Application
 * does).
 */
object NativeContext {
    @Volatile private var loaded = false

    /** Loads the library and gives it the application context; later calls do nothing. */
    @Synchronized
    fun load(context: Context) {
        if (loaded) return
        System.loadLibrary("szn_mobile")
        init(context.applicationContext)
        loaded = true
    }

    @JvmStatic private external fun init(context: Context)
}
