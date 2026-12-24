package com.maliwhitetea.mwttools

import android.app.PendingIntent
import android.app.job.JobInfo
import android.app.job.JobParameters
import android.app.job.JobScheduler
import android.app.job.JobService
import android.content.BroadcastReceiver
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInstaller
import android.util.Log
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import java.io.File

/** A newer version. `file` is set once it has been downloaded and checked. */
data class Update(val version: String, val size: Long, val done: Long? = null, val file: String? = null)

/**
 * Keeps this app up to date from the user's own server. Rust downloads and
 * checks our signature; Android itself also refuses an app that was signed
 * with another key. Works without any screen, so that a version with a broken
 * screen can still be replaced by the next one.
 */
object Updates {
    private const val JOB = 1
    private const val HOURS = 60 * 60_000L
    const val DOWNLOAD = "com.maliwhitetea.mwttools.UPDATE_DOWNLOAD"
    const val INSTALLED = "com.maliwhitetea.mwttools.UPDATE_INSTALLED"

    private lateinit var app: Context
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val working = Mutex()

    val found = MutableStateFlow<Update?>(null)
    /** What the last action of the user led to. */
    val message = MutableStateFlow<String?>(null)
    /** Is a screen of this app open? */
    @Volatile var visible = false

    private val store get() = app.getSharedPreferences("updates", Context.MODE_PRIVATE)
    private val folder get() = File(app.cacheDir, "updates")
    val current: String get() = app.packageManager.getPackageInfo(app.packageName, 0).versionName!!

    fun init(context: Context) {
        app = context.applicationContext
        val jobs = app.getSystemService(JobScheduler::class.java)
        if (jobs.getPendingJob(JOB) == null) jobs.schedule(
            JobInfo.Builder(JOB, ComponentName(app, UpdateJob::class.java))
                .setRequiredNetworkType(JobInfo.NETWORK_TYPE_ANY)
                .setPeriodic(8 * HOURS)
                .setPersisted(true)
                .build()
        )
    }

    /** Runs `work` unless something is already going on, and shows what went wrong. */
    private fun start(work: suspend () -> Unit) = scope.launch {
        if (!working.tryLock()) return@launch
        message.value = null
        try {
            work()
        } catch (e: Exception) {
            message.value = e.message ?: "$e"
        } finally {
            working.unlock()
        }
    }

    fun check() = start {
        look()
        if (found.value == null) message.value = "En güncel sürümü kullanıyorsun."
    }

    fun download() = start { load(found.value ?: return@start) }

    fun install() = start {
        if (Link.busy) throw LinkError("Bir aktarım sürüyor. Bitince yeniden dene.")
        commit(found.value ?: return@start)
    }

    /** The notification about mobile data was answered with yes. */
    fun downloadAndInstall() = start {
        if (found.value == null) look()
        val update = found.value ?: return@start
        try {
            commit(load(update))
        } catch (e: Exception) {
            Notifications.update(app, "MWT Tools ${update.version} indirilemedi", e.message ?: "$e")
            throw e
        }
    }

    private suspend fun look() {
        val new = Link.checkUpdate(current, folder)
        if (new == null) folder.deleteRecursively()
        found.value = new
    }

    private suspend fun load(update: Update): Update {
        update.file?.let { return update }
        found.value = update.copy(done = 0)
        val progress = scope.launch {
            while (true) {
                delay(300)
                val done = Link.updateProgress()
                found.update { if (it?.done != null) it.copy(done = done) else it }
            }
        }
        try {
            return update.copy(file = Link.downloadUpdate(folder)).also { found.value = it }
        } catch (e: Exception) {
            found.value = update
            throw e
        } finally {
            progress.cancel()
            // A last number that is still on its way must not hide the result.
            found.update { it?.copy(done = null) }
        }
    }

    /** Every few hours, also when the app is not open. */
    suspend fun background() {
        if (!Settings.current.value.update || Link.computers.value?.isEmpty() == true || !working.tryLock()) return
        try {
            look()
            var update = found.value ?: return
            val asked = store.getString("told", null) == update.version
            if (update.file == null && Link.metered()) {
                if (!asked) Notifications.update(
                    app, "MWT Tools ${update.version} hazır",
                    "Mobil verideyken kendiliğinden indirilmez. Wi-Fi'de indirilir ya da dokunup şimdi indir (${update.size / 1_000_000 + 1} MB).",
                    receive(DOWNLOAD),
                )
                store.edit().putString("told", update.version).apply()
                return
            }
            update = load(update)
            // One attempt; after that the user decides in the settings.
            if (visible || Link.busy || store.getString("tried", null) == update.version) return
            store.edit().putString("tried", update.version).apply()
            commit(update)
        } catch (e: Exception) {
            Log.w("MWTTools", "update", e)
        } finally {
            working.unlock()
        }
    }

    private fun receive(action: String) = PendingIntent.getBroadcast(
        app, 0, Intent(app, UpdateReceiver::class.java).setAction(action),
        // Android adds the result of an installation.
        PendingIntent.FLAG_UPDATE_CURRENT or if (action == INSTALLED) PendingIntent.FLAG_MUTABLE else PendingIntent.FLAG_IMMUTABLE,
    )

    /** Android ends this process when it succeeds; [BootReceiver] then starts the connection again. */
    private fun commit(update: Update) {
        val file = File(update.file ?: return)
        val installer = app.packageManager.packageInstaller
        // Left over from attempts that were never confirmed.
        installer.mySessions.forEach { runCatching { installer.abandonSession(it.sessionId) } }
        val params = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL).apply {
            setAppPackageName(app.packageName)
            setSize(file.length())
            setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_NOT_REQUIRED)
        }
        installer.openSession(installer.createSession(params)).use { session ->
            session.openWrite("app", 0, file.length()).use { out ->
                file.inputStream().use { it.copyTo(out) }
                session.fsync(out)
            }
            session.commit(receive(INSTALLED).intentSender)
        }
    }

    fun result(context: Context, intent: Intent) {
        when (val status = intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)) {
            PackageInstaller.STATUS_SUCCESS -> {}
            PackageInstaller.STATUS_PENDING_USER_ACTION -> {
                @Suppress("DEPRECATION")
                val question = intent.getParcelableExtra<Intent>(Intent.EXTRA_INTENT)?.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK) ?: return
                if (visible) context.startActivity(question) else Notifications.update(
                    app, "MWT Tools güncellemesi hazır", "Kurmak için dokun.",
                    PendingIntent.getActivity(app, 1, question, PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE),
                )
            }
            PackageInstaller.STATUS_FAILURE_ABORTED -> message.value = "Güncelleme kurulmadı."
            else -> {
                Log.w("MWTTools", "install $status: ${intent.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE)}")
                message.value = "Güncelleme kurulamadı (${intent.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE) ?: status})."
            }
        }
    }

    /** Without this, Android asks before every installation. */
    fun mayInstall() = app.packageManager.canRequestPackageInstalls()
}

class UpdateReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        when (intent.action) {
            Updates.INSTALLED -> Updates.result(context, intent)
            Updates.DOWNLOAD -> Updates.downloadAndInstall()
        }
    }
}

class UpdateJob : JobService() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    override fun onStartJob(params: JobParameters): Boolean {
        scope.launch {
            Updates.background()
            jobFinished(params, false)
        }
        return true
    }

    /** A download goes on where it stopped the next time. */
    override fun onStopJob(params: JobParameters) = false
}
