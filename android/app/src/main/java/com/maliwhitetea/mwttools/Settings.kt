package com.maliwhitetea.mwttools

import android.content.Context
import android.net.Uri
import android.os.Environment
import android.provider.DocumentsContract
import kotlinx.coroutines.flow.MutableStateFlow
import org.json.JSONObject
import java.io.File
import android.provider.Settings as System

enum class Theme(val title: String) { SYSTEM("Telefonla aynı"), LIGHT("Açık"), DARK("Koyu") }

data class Settings(
    val name: String,
    val inbox: String,
    /** Bytes of mobile data that are fine without asking. */
    val askAbove: Long,
    val theme: Theme,
    val notify: Boolean,
    /** Install new versions of this app without being asked. */
    val update: Boolean,
) {
    fun json(): JSONObject = JSONObject().put("name", name).put("inbox", inbox).put("askAbove", askAbove)

    companion object {
        val current = MutableStateFlow(Settings("", "", 0, Theme.SYSTEM, true, true))
        const val MB = 1024L * 1024
        val LIMITS = listOf(0L to "Her zaman", 10 * MB to "10 MB", 50 * MB to "50 MB", 200 * MB to "200 MB", Long.MAX_VALUE to "Hiçbir zaman")

        private fun store(context: Context) = context.getSharedPreferences("settings", Context.MODE_PRIVATE)

        val defaultInbox: String
            get() = File(Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS), "MWT Tools").path

        fun load(context: Context) {
            val s = store(context)
            val name = System.Global.getString(context.contentResolver, System.Global.DEVICE_NAME) ?: android.os.Build.MODEL
            current.value = Settings(
                name = s.getString("name", null) ?: name,
                inbox = s.getString("inbox", null) ?: defaultInbox,
                askAbove = s.getLong("askAbove", 50 * MB),
                theme = Theme.entries.find { it.name == s.getString("theme", null) } ?: Theme.SYSTEM,
                notify = s.getBoolean("notify", true),
                update = s.getBoolean("update", true),
            )
        }

        fun save(context: Context, new: Settings) {
            store(context).edit().putString("name", new.name).putString("inbox", new.inbox).putLong("askAbove", new.askAbove)
                .putString("theme", new.theme.name).putBoolean("notify", new.notify)
                .putBoolean("update", new.update).apply()
            current.value = new
            Link.settingsChanged()
        }

        /** The path of a folder from Android's folder picker, or null if it is not in shared storage. */
        fun pathOf(tree: Uri): String? {
            if (tree.authority != "com.android.externalstorage.documents") return null
            val (volume, path) = DocumentsContract.getTreeDocumentId(tree).split(':', limit = 2).takeIf { it.size == 2 } ?: return null
            val root = if (volume == "primary") Environment.getExternalStorageDirectory().path else "/storage/$volume"
            return File(root, path).path.trimEnd('/')
        }

        /** "/storage/emulated/0/Download/x" is easier to read as "Dahili depolama/Download/x". */
        fun shown(path: String) = path.replaceFirst(Environment.getExternalStorageDirectory().path, "Dahili depolama")
    }
}
