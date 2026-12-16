package io.github.defvs.sazanami.core

import android.app.Activity
import android.content.Context
import android.content.ContextWrapper

/** The activity behind a Compose context. */
fun Context.findActivity(): Activity {
    var c: Context = this
    while (c is ContextWrapper) {
        if (c is Activity) return c
        c = c.baseContext
    }
    error("no activity behind this context")
}
