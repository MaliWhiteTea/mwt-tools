package com.maliwhitetea.mwttools

import android.app.Application
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.os.IBinder
import android.util.Log
import java.io.File

class App : Application() {
    override fun onCreate() {
        super.onCreate()
        Notifications.createChannels(this)
        Link.init(this)
        Updates.init(this)
    }
}

/** Keeps the phone reachable. It does nothing by itself; Rust waits for the network. */
class LinkService : Service() {
    private val network = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) { Link.networkChanged() }
        override fun onLost(network: Network) { Link.networkChanged() }
        override fun onLinkPropertiesChanged(network: Network, properties: LinkProperties) { Link.networkChanged() }
    }

    override fun onCreate() {
        super.onCreate()
        startForeground(1, Notifications.running(this), ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE)
        getSystemService(ConnectivityManager::class.java).registerDefaultNetworkCallback(network)
        Link.start()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int) = START_STICKY

    override fun onDestroy() {
        getSystemService(ConnectivityManager::class.java).unregisterNetworkCallback(network)
        super.onDestroy()
    }

    override fun onBind(intent: Intent?): IBinder? = null

    companion object {
        /** Only runs while there is a paired computer. */
        fun update(context: Context, paired: Boolean) {
            val intent = Intent(context, LinkService::class.java)
            try {
                if (paired) context.startForegroundService(intent) else context.stopService(intent)
            } catch (e: IllegalStateException) {
                Log.w("MWTTools", "service not started", e)
            }
        }
    }
}

class BootReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != Intent.ACTION_BOOT_COMPLETED && intent.action != Intent.ACTION_MY_PACKAGE_REPLACED) return
        val peers = File(context.filesDir, "peers.json")
        LinkService.update(context, peers.exists() && peers.readText().contains("\"id\""))
    }
}

object Notifications {
    private const val RUNNING = "running"
    private const val FILES = "files"
    private const val UPDATES = "updates"
    private var names = mutableListOf<String>()

    private fun manager(context: Context) = context.getSystemService(NotificationManager::class.java)

    fun createChannels(context: Context) = manager(context).createNotificationChannels(
        listOf(
            NotificationChannel(RUNNING, "Bağlantı açık", NotificationManager.IMPORTANCE_MIN).apply { setShowBadge(false) },
            NotificationChannel(FILES, "Gelen dosyalar", NotificationManager.IMPORTANCE_DEFAULT),
            NotificationChannel(UPDATES, "Güncellemeler", NotificationManager.IMPORTANCE_LOW),
        )
    )

    private fun open(context: Context) = PendingIntent.getActivity(
        context, 0, Intent(context, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE,
    )

    fun running(context: Context): Notification = Notification.Builder(context, RUNNING)
        .setSmallIcon(R.drawable.ic_notification)
        .setContentTitle("Bilgisayarına bağlanmaya hazır")
        .setContentIntent(open(context))
        .setOngoing(true)
        .setShowWhen(false)
        .setVisibility(Notification.VISIBILITY_SECRET)
        .build()

    /** Files that arrive together share one notification. */
    @Synchronized
    fun received(context: Context, from: String, name: String) {
        if (manager(context).activeNotifications.none { it.id == 2 }) names = mutableListOf()
        names += name
        val text = if (names.size == 1) name else "$name ve ${names.size - 1} dosya daha"
        show(context, 2, "$from dosya gönderdi", text)
    }

    fun busy(context: Context) = show(context, 3, "Başka bir aktarım sürüyor", "Bitince yeniden dene.")

    fun update(context: Context, title: String, text: String, tap: PendingIntent = open(context)) = manager(context).notify(
        4,
        Notification.Builder(context, UPDATES)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(title)
            .setContentText(text)
            .setStyle(Notification.BigTextStyle().bigText(text))
            .setContentIntent(tap)
            .setAutoCancel(true)
            .build(),
    )

    private fun show(context: Context, id: Int, title: String, text: String) = manager(context).notify(
        id,
        Notification.Builder(context, FILES)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(title)
            .setContentText(text)
            .setContentIntent(
                if (id == 2) PendingIntent.getActivity(
                    context, 2, Intent(android.app.DownloadManager.ACTION_VIEW_DOWNLOADS), PendingIntent.FLAG_IMMUTABLE,
                ) else open(context)
            )
            .setAutoCancel(true)
            .setOnlyAlertOnce(true)
            .build(),
    )
}
