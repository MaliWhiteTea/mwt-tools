package com.maliwhitetea.mwttools

import android.content.Context
import android.media.MediaScannerConnection
import android.net.ConnectivityManager
import android.net.Uri
import android.os.Environment
import android.os.PowerManager
import android.os.storage.StorageManager
import android.provider.OpenableColumns
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONArray
import org.json.JSONObject
import org.json.JSONTokener
import java.io.File

data class Computer(val id: String, val name: String)

data class Entry(val name: String, val path: String, val isDir: Boolean, val size: Long, val mtime: Long, val hidden: Boolean, val json: JSONObject)

data class Place(val name: String, val path: String)

sealed interface Transfer {
    data class Running(val job: Long, val toComputer: Boolean, val file: String = "", val done: Long = 0, val total: Long = 0) : Transfer
    /** Would use a lot of mobile data; `retry` goes on anyway. */
    data class Ask(val bytes: Long, val retry: () -> Unit, val drop: () -> Unit) : Transfer
    data class Done(val message: String, val errors: List<String>) : Transfer
    data class Failed(val message: String) : Transfer
}

class LinkError(message: String) : Exception(message)

/** The other device took too long. */
class Unanswered : Exception()

const val LOCKED = "locked"

/** The one connection service of this process. */
object Link : Native.Callbacks {
    private lateinit var app: Context
    private lateinit var wake: PowerManager.WakeLock
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val starting = Mutex()
    private var started = false
    @Volatile private var active = 0
    /** Is anything being copied, in either direction? */
    val busy get() = active > 0 || transfer.value is Transfer.Running

    val computers = MutableStateFlow<List<Computer>?>(null)
    val transfer = MutableStateFlow<Transfer?>(null)
    val error = MutableStateFlow<String?>(null)
    /** Counts how often a cable was plugged in or pulled out. */
    val cableChanges = MutableStateFlow(0)

    private val connectivity get() = app.getSystemService(ConnectivityManager::class.java)
    private val inbox get() = File(Settings.current.value.inbox)

    fun init(context: Context) {
        app = context.applicationContext
        Settings.load(app)
        wake = app.getSystemService(PowerManager::class.java)
            .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "MWTTools:transfer")
            .apply { setReferenceCounted(false) }
    }

    fun start() = scope.launch {
        try {
            ensure()
        } catch (e: Exception) {
            error.value = e.message
        }
    }

    private suspend fun ensure() = starting.withLock {
        if (started) return@withLock
        val config = JSONObject()
            .put("key", bytes(Keys.deviceSecret(app)))
            .put("store", File(app.filesDir, "peers.json").path)
            .put("settings", Settings.current.value.json())
        parse(Native.start(app, config.toString(), this))
        started = true
        refresh()
    }

    private fun parse(answer: String): Any? {
        val json = JSONObject(answer)
        if (json.has("error")) throw LinkError(json.getString("error"))
        return json.opt("ok")
    }

    private suspend fun call(op: String, vararg args: Pair<String, Any>): Any? = withContext(Dispatchers.IO) {
        ensure()
        request(op, *args)
    }

    private fun request(op: String, vararg args: Pair<String, Any>): Any? {
        val json = JSONObject().put("op", op)
        args.forEach { (k, v) -> json.put(k, v) }
        return parse(Native.call(json.toString()))
    }

    private fun bytes(b: ByteArray) = JSONArray(b.map { it.toInt() and 0xff })
    private fun JSONArray.toBytes() = ByteArray(length()) { getInt(it).toByte() }
    private fun <T> JSONArray.map(f: (JSONObject) -> T) = List(length()) { f(getJSONObject(it)) }

    private fun refresh() {
        val status = request("status") as JSONObject
        computers.value = status.getJSONArray("peers").map { Computer(it.getString("id"), it.getString("name")) }
        // The last computer may have ended the pairing while no screen is open.
        if (computers.value!!.isEmpty()) LinkService.update(app, false)
    }

    // ------------------------------------------------------- callbacks

    override fun onEvent(json: String) {
        val e = JSONObject(json)
        when (e.getString("type")) {
            "peers" -> scope.launch { runCatching { refresh() } }
            "route" -> cableChanges.update { it + 1 }
            // Without this, the processor falls asleep during a transfer.
            "busy" -> synchronized(wake) {
                active = e.getInt("active")
                if (e.getInt("active") > 0) wake.acquire(60 * 60_000L) else if (wake.isHeld) wake.release()
            }
            "received" -> {
                MediaScannerConnection.scanFile(app, arrayOf(e.getString("path")), null, null)
                if (Settings.current.value.notify) Notifications.received(app, e.getString("from"), e.getString("name"))
            }
            // Deleted files disappear from the gallery this way too.
            "touched" -> e.getJSONArray("paths").let { p ->
                MediaScannerConnection.scanFile(app, Array(p.length()) { p.getString(it) }, null, null)
            }
            "progress" -> transfer.value.let { t ->
                if (t is Transfer.Running && t.job == e.getLong("job")) {
                    transfer.compareAndSet(t, t.copy(file = e.getString("file"), done = e.getLong("doneBytes"), total = e.getLong("totalBytes")))
                }
            }
        }
    }

    override fun metered() = connectivity.isActiveNetworkMetered

    /** What paired computers may browse: shared storage, if the user allowed that. */
    override fun places(): String {
        val places = JSONArray()
        if (Environment.isExternalStorageManager()) {
            for (volume in app.getSystemService(StorageManager::class.java).storageVolumes) {
                val dir = volume.directory ?: continue
                val name = if (volume.isPrimary) "Dahili depolama" else volume.getDescription(app)
                places.put(JSONObject().put("name", name).put("path", dir.path))
            }
        }
        return places.toString()
    }

    // -------------------------------------------------------- requests

    fun settingsChanged() = scope.launch {
        if (!started) return@launch
        runCatching { request("settings", "settings" to Settings.current.value.json()) }
        // Tells connected computers about a new name.
        computers.value?.forEach { runCatching { request("ping", "id" to it.id) } }
    }

    suspend fun checkUpdate(current: String, folder: File) =
        (call("updateCheck", "current" to current, "dir" to folder.path) as? JSONObject)?.let {
            Update(it.getString("version"), it.getLong("size"), file = if (it.isNull("file")) null else it.getString("file"))
        }
    suspend fun downloadUpdate(folder: File) = call("updateDownload", "dir" to folder.path) as String
    suspend fun updateProgress() = (call("updateProgress") as Number).toLong()

    fun networkChanged() = scope.launch { if (started) runCatching { request("network") } }

    /**
     * Gives up on a request after a few seconds. The library cannot be
     * interrupted, so the request itself ends later, in the background.
     */
    suspend fun <T> soon(work: suspend () -> T): T {
        val answer = scope.async { runCatching { work() } }
        return (withTimeoutOrNull(6_000) { answer.await() } ?: throw Unanswered()).getOrThrow()
    }

    /** "cable", "local", "internet" or "relay" */
    suspend fun ping(id: String) = call("ping", "id" to id) as String
    suspend fun unpair(id: String) { call("unpair", "id" to id) }
    suspend fun pairMessage(text: String) = (call("pairMessage", "text" to text) as JSONArray).toBytes()
    suspend fun pair(text: String, key: ByteArray, signature: ByteArray) {
        call("pair", "text" to text, "fingerKey" to bytes(key), "signature" to bytes(signature))
    }
    suspend fun challenge(id: String) = (call("challenge", "id" to id) as JSONArray).toBytes()
    suspend fun unlock(id: String, signature: ByteArray) { call("unlock", "id" to id, "signature" to bytes(signature)) }
    suspend fun remotePlaces(id: String) =
        (call("places", "id" to id) as JSONArray).map { Place(it.getString("name"), it.getString("path")) }
    suspend fun list(id: String, path: String) = (call("list", "id" to id, "path" to path) as JSONArray).map(::entry)

    /** Also says whether everything was searched. */
    suspend fun search(id: String, path: String, text: String, hidden: Boolean): Pair<List<Entry>, Boolean> {
        val r = call("search", "id" to id, "path" to path, "text" to text, "hidden" to hidden) as JSONObject
        return r.getJSONArray("entries").map(::entry) to r.getBoolean("complete")
    }

    private fun entry(it: JSONObject) = Entry(
        it.getString("name"), it.getString("path"), it.getBoolean("isDir"), it.getLong("size"), it.getLong("mtime"), it.getBoolean("hidden"), it,
    )

    /** The file browser was closed: ask for the fingerprint next time. */
    fun lock() = scope.launch {
        // A running copy still needs access; it locks when it ends.
        if (started && transfer.value !is Transfer.Running) runCatching { request("lock") }
    }

    // ------------------------------------------------------- transfers

    private fun run(toComputer: Boolean, work: suspend (Long, Boolean) -> Any?, drop: () -> Unit = {}, after: () -> Unit = {}) {
        if (transfer.value is Transfer.Running) {
            drop()
            Notifications.busy(app)
            return
        }
        (transfer.value as? Transfer.Ask)?.drop?.invoke()
        fun go(allowMobile: Boolean) {
            val job = System.currentTimeMillis()
            transfer.value = Transfer.Running(job, toComputer)
            scope.launch {
                transfer.value = try {
                    ensure()
                    val r = work(job, allowMobile) as JSONObject
                    if (r.getString("status") == "mobileData") {
                        Transfer.Ask(r.getLong("bytes"), { go(true) }, { drop(); transfer.value = null })
                    } else {
                        val copied = r.getInt("copied")
                        val errors = r.getJSONArray("errors").let { e -> List(e.length()) { e.getString(it) } }
                        Transfer.Done(if (toComputer) "$copied dosya bilgisayara gönderildi." else "$copied dosya telefona indirildi.", errors)
                    }
                } catch (e: Exception) {
                    Transfer.Failed(if (e.message == LOCKED) "Kilit yeniden devreye girdi. Parmak izini gösterip yeniden dene." else e.message ?: "$e")
                }
                if (transfer.value !is Transfer.Ask) after()
            }
        }
        go(false)
    }

    fun cancel() {
        val t = transfer.value as? Transfer.Running ?: return
        scope.launch { runCatching { request("cancel", "job" to t.job) } }
    }

    /**
     * Opens the files at once, because the right to read files that another
     * app shared ends when our screen closes.
     */
    fun send(id: String, uris: List<Uri>) {
        fun open(uri: Uri) = runCatching {
            // Never send our own private files, even if an app asks for it.
            require(uri.scheme == "content")
            var name = "dosya"
            var size = -1L
            app.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null)?.use {
                if (it.moveToFirst()) {
                    name = it.getString(0) ?: name
                    if (!it.isNull(1)) size = it.getLong(1)
                }
            }
            val file = app.contentResolver.openFileDescriptor(uri, "r")!!
            // Some apps report a wrong size; a pipe has none.
            size = if (file.statSize >= 0) file.statSize else size.takeIf { file.statSize >= 0 } ?: -1
            Triple(name, size, file)
        }.getOrNull()

        val files = uris.map(::open)
        val opened = files.filterNotNull()
        val unread = files.size - opened.size
        if (opened.isEmpty()) {
            transfer.value = Transfer.Failed("Dosyalar okunamadı.")
            return
        }
        run(
            toComputer = true,
            work = { job, allowMobile ->
                // Duplicates, so that the originals survive a question about mobile data.
                val fds = opened.map { it.third.dup().detachFd() }.toIntArray()
                val r = parse(
                    Native.send(id, job, opened.map { it.first }.toTypedArray(), opened.map { it.second }.toLongArray(), fds, allowMobile)
                ) as JSONObject
                if (unread > 0) r.optJSONArray("errors")?.put("$unread dosya okunamadı.")
                r
            },
            drop = { opened.forEach { it.third.close() } },
            after = { opened.forEach { it.third.close() } },
        )
    }

    fun fetch(id: String, items: List<Entry>) = run(
        toComputer = false,
        work = { job, allowMobile ->
            inbox.mkdirs()
            request(
                "fetch", "id" to id, "job" to job, "items" to JSONArray(items.map { it.json }), "dest" to inbox.path, "allowMobile" to allowMobile,
            )
        },
        after = {
            MediaScannerConnection.scanFile(app, arrayOf(inbox.path), null, null)
            if (!browsing) lock()
        },
    )

    /** Is the file browser on screen? */
    @Volatile var browsing = false
}
