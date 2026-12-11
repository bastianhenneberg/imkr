package dev.imkr.app.notify

import android.app.Notification
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.ConnectivityManager
import android.net.Network
import android.os.Build
import android.os.Handler
import android.os.IBinder
import dev.imkr.app.ImkrApplication
import dev.imkr.app.MainActivity
import dev.imkr.app.R
import dev.imkr.app.core.Live
import dev.imkr.app.pairing.Stored

/**
 * Keeps the live connection to the paired machine while notifications are
 * on, also with the app closed: a foreground service, shown by a quiet
 * notification. Its type is `specialUse` (Android 14+): none of the others
 * fits a connection to one's own machine for its notifications, and
 * `dataSync` may neither run longer than six hours a day nor start at boot
 * (Android 15).
 */
class LiveService : Service() {
    private val graph get() = (application as ImkrApplication).graph
    private val manager get() = getSystemService(NotificationManager::class.java)
    private var listening: Listening? = null

    /** A network came (Wi-Fi, mobile, the VPN back): try now rather than after the wait. */
    private val network =
        object : ConnectivityManager.NetworkCallback() {
            override fun onAvailable(network: Network) {
                listening?.retryNow()
            }
        }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        getSystemService(ConnectivityManager::class.java).registerDefaultNetworkCallback(network)
    }

    override fun onStartCommand(
        intent: Intent?,
        flags: Int,
        startId: Int,
    ): Int {
        // First, even when it stops at once: Android ends an app that was
        // started as a foreground service and did not become one.
        val shown = status(getString(R.string.live_connecting))
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            startForeground(ONGOING, shown, ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE)
        } else {
            startForeground(ONGOING, shown)
        }
        if (intent?.action == ACTION_RESTART) {
            listening?.end()
            listening = null
        }
        if (listening == null) listening = Listening().also(Thread::start)
        return START_STICKY
    }

    override fun onDestroy() {
        listening?.end()
        listening = null
        getSystemService(ConnectivityManager::class.java).unregisterNetworkCallback(network)
        super.onDestroy()
    }

    /** The quiet notification the service shows while it runs, saying [text]. */
    private fun status(text: String): Notification {
        val open =
            PendingIntent.getActivity(
                this,
                0,
                Intent(this, MainActivity::class.java),
                PendingIntent.FLAG_IMMUTABLE,
            )
        return Notification
            .Builder(this, LIVE_CHANNEL)
            .setSmallIcon(R.drawable.ic_notice)
            .setContentTitle(text)
            .setContentIntent(open)
            .setOngoing(true)
            .setShowWhen(false)
            .setCategory(Notification.CATEGORY_SERVICE)
            .build()
    }

    /** The blocking calls of the connection, on a thread of its own until [end]. */
    private inner class Listening : Thread("imkr-live") {
        @Volatile private var live: Live? = null

        @Volatile private var ended = false

        override fun run() {
            val paired = (graph.store.load() as? Stored.Found)?.paired
            val choice = graph.notices.load()
            if (paired == null || !choice.on) {
                stopFromHere()
                return
            }
            val machine = paired.machine
            val opened = graph.core.listen(paired, choice.kinds.toList(), graph.notices.after(machine))
            live = opened
            if (ended) opened.stop()
            val ended =
                opened.use {
                    LiveLoop(graph.notices, graph.notifier) { now ->
                        val text =
                            when (now) {
                                LiveStatus.Connected -> getString(R.string.live_connected, machine)
                                is LiveStatus.Waiting -> getString(R.string.live_waiting, machine, now.reason)
                            }
                        if (!ended) manager.notify(ONGOING, status(text))
                    }.run(machine, it)
                }
            val why = endedBecause(this@LiveService, ended)
            if (why != null) {
                // Nothing trying again mends (unpaired, another certificate): said once, and stopped.
                val stopped =
                    Notification
                        .Builder(this@LiveService, LIVE_CHANNEL)
                        .setSmallIcon(R.drawable.ic_notice)
                        .setContentTitle(getString(R.string.live_stopped, machine))
                        .setContentText(why)
                        .build()
                manager.notify(STOPPED, stopped)
                stopFromHere()
            }
        }

        fun retryNow() = live?.retryNow()

        /** Ends the connection: a waiting `next()` returns. */
        fun end() {
            ended = true
            live?.stop()
        }

        private fun stopFromHere() {
            Handler(mainLooper).post { if (listening === this) stopSelf() }
        }
    }

    private companion object {
        const val ONGOING = 1
        const val STOPPED = 2
    }
}

/**
 * Starts the live connection after the phone started, or after an update
 * of the app, when notifications are on. Android sends both only to the
 * app's receiver from the system: not exported.
 */
class StartReceiver : BroadcastReceiver() {
    override fun onReceive(
        context: Context,
        intent: Intent,
    ) {
        if (intent.action !in STARTS) return
        val graph = (context.applicationContext as ImkrApplication).graph
        if (graph.notices.load().on) graph.live.start()
    }

    private companion object {
        val STARTS = setOf(Intent.ACTION_BOOT_COMPLETED, Intent.ACTION_MY_PACKAGE_REPLACED)
    }
}
