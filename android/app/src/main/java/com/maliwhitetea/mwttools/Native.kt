package com.maliwhitetea.mwttools

import android.content.Context

/** The Rust library. Every function blocks, so never call it on the main thread. */
object Native {
    init {
        System.loadLibrary("mwt")
    }

    /** Called from Rust threads. */
    interface Callbacks {
        fun onEvent(json: String)
        fun metered(): Boolean
        fun places(): String
    }

    @JvmStatic external fun start(context: Context, config: String, callbacks: Callbacks): String

    @JvmStatic external fun call(request: String): String

    /** Takes over the file descriptors, also when it fails. */
    @JvmStatic external fun send(
        id: String, job: Long, names: Array<String>, sizes: LongArray, fds: IntArray, allowMobile: Boolean,
    ): String
}
