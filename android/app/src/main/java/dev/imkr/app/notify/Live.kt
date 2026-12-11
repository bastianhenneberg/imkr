package dev.imkr.app.notify

import android.app.Activity
import android.content.Context
import android.content.Intent
import android.os.Build
import android.os.PowerManager
import android.provider.Settings
import androidx.annotation.StringRes
import dev.imkr.app.R
import dev.imkr.app.core.Live
import uniffi.imkr_mobile.LiveEvent
import uniffi.imkr_mobile.LiveException

/**
 * The live connection to the paired machine ([LiveService]): on while
 * notifications are, so they arrive without a push distributor.
 */
interface LiveControl {
    fun start()

    /** Again with what changed: the kinds asked for. */
    fun restart()

    fun stop()
}

/** [LiveControl] through the foreground service. */
class ServiceLiveControl(
    private val context: Context,
) : LiveControl {
    override fun start() {
        context.startForegroundService(Intent(context, LiveService::class.java))
    }

    override fun restart() {
        context.startForegroundService(Intent(context, LiveService::class.java).setAction(ACTION_RESTART))
    }

    override fun stop() {
        context.stopService(Intent(context, LiveService::class.java))
    }
}

/** What [LiveService] is asked to do besides starting: listen again from the start. */
const val ACTION_RESTART = "dev.imkr.app.LIVE_RESTART"

/** How the live connection is, for its notification. */
sealed interface LiveStatus {
    data object Connected : LiveStatus

    /** Lost; the core tries again by itself. */
    data class Waiting(
        val reason: String,
    ) : LiveStatus
}

/**
 * Reads a live connection until it ends: each notice to [notifier], and
 * where it got to into [store], to come back there after a restart.
 */
class LiveLoop(
    private val store: NoticeStore,
    private val notifier: Notifier,
    private val status: (LiveStatus) -> Unit,
) {
    /**
     * Runs [live] to [machine] (its blocking calls: not on the main thread)
     * until it ends, and gives why: `Stopped` when it was stopped.
     */
    fun run(
        machine: String,
        live: Live,
    ): LiveException {
        while (true) {
            val event =
                try {
                    live.next()
                } catch (e: LiveException) {
                    return e
                }
            when (event) {
                is LiveEvent.Connected -> {
                    store.keepAfter(machine, event.at)
                    status(LiveStatus.Connected)
                }

                is LiveEvent.Notified -> {
                    notifier.show(event.notice)
                    event.notice.id?.let { store.keepAfter(machine, it) }
                }

                is LiveEvent.Lost -> {
                    status(LiveStatus.Waiting(event.reason))
                }
            }
        }
    }
}

/** Why the live connection ended, for the person: `null` when it was stopped on purpose. */
fun endedBecause(
    context: Context,
    why: LiveException,
): String? =
    when (why) {
        is LiveException.Stopped -> null
        is LiveException.NotPaired -> context.getString(R.string.problem_not_paired)
        is LiveException.WrongCertificate -> context.getString(R.string.problem_wrong_certificate, why.host)
        is LiveException.NotInVpn -> context.getString(R.string.problem_not_in_vpn, why.host)
    }

/** Whether Android lets the app keep its connection in the background, and where to allow it. */
interface Background {
    fun unrestricted(context: Context): Boolean

    /** The system's list of apps whose battery use is not limited. */
    fun allow(activity: Activity)

    /** What the phone's maker wants besides ([makerHint]). */
    @StringRes
    fun makerHint(): Int?
}

object SystemBackground : Background {
    override fun makerHint(): Int? = makerHint(Build.MANUFACTURER)

    override fun unrestricted(context: Context): Boolean =
        context.getSystemService(PowerManager::class.java).isIgnoringBatteryOptimizations(context.packageName)

    override fun allow(activity: Activity) {
        activity.startActivity(Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS))
    }
}

/**
 * What the phone's [maker] wants besides Android's battery setting before an
 * app may run in the background: `null` for a maker without such a setting
 * we know of.
 */
@StringRes
fun makerHint(maker: String): Int? =
    when (maker.lowercase()) {
        "xiaomi", "redmi", "poco" -> R.string.hint_xiaomi
        "samsung" -> R.string.hint_samsung
        else -> null
    }
