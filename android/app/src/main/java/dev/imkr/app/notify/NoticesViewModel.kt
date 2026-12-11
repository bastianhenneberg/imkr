package dev.imkr.app.notify

import android.app.Activity
import android.content.Context
import androidx.annotation.StringRes
import androidx.lifecycle.ViewModel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import org.unifiedpush.android.connector.UnifiedPush
import uniffi.imkr_mobile.NoticeKind

/** The push distributors on the phone, through the `UnifiedPush` connector. */
interface PushPlatform {
    /** Whether a distributor (ntfy, or another) is installed. */
    fun hasDistributor(context: Context): Boolean

    /**
     * Registers with the distributor in use, or the phone's default (asking
     * which, with several and none chosen); the endpoint comes to [PushReceiver].
     */
    fun register(activity: Activity)

    fun unregister(context: Context)
}

object UnifiedPushPlatform : PushPlatform {
    override fun hasDistributor(context: Context): Boolean = UnifiedPush.getDistributors(context).isNotEmpty()

    override fun register(activity: Activity) {
        UnifiedPush.tryUseCurrentOrDefaultDistributor(activity) { found ->
            if (found) UnifiedPush.register(activity)
        }
    }

    override fun unregister(context: Context) {
        UnifiedPush.unregister(context)
    }
}

/** What the notification settings show. */
data class NoticeSetup(
    val choice: NoticeChoice,
    /** Whether a push distributor is installed: then it delivers them too. */
    val distributor: Boolean,
    /** Whether Android lets the live connection run in the background without battery limits. */
    val unrestricted: Boolean = true,
    /** What the phone's maker wants besides, `null` for nothing we know of. */
    @param:StringRes val makerHint: Int? = null,
)

/**
 * The notification settings: on or off, which kinds; the live connection
 * and the distributor follow them.
 */
class NoticesViewModel(
    private val store: NoticeStore,
    private val platform: PushPlatform,
    private val pushes: Pushes,
    private val live: LiveControl,
    private val background: Background,
    context: Context,
) : ViewModel() {
    private val _state =
        MutableStateFlow(
            NoticeSetup(
                choice = store.load(),
                distributor = platform.hasDistributor(context),
                unrestricted = background.unrestricted(context),
                makerHint = background.makerHint(),
            ),
        )
    val state: StateFlow<NoticeSetup> = _state.asStateFlow()

    /** Looks again at the distributor and the battery setting: either may have changed meanwhile. */
    fun recheck(context: Context) {
        _state.value =
            _state.value.copy(
                distributor = platform.hasDistributor(context),
                unrestricted = background.unrestricted(context),
            )
    }

    /**
     * Turns notifications on (the permission was asked for before): the live
     * connection starts, and the distributor, if there is one, is registered with.
     */
    fun turnOn(activity: Activity) {
        save(_state.value.choice.copy(on = true))
        live.start()
        if (_state.value.distributor) platform.register(activity)
    }

    /** Turns them off: the live connection ends, the distributor forgets this app and the machine stops sending. */
    fun turnOff(context: Context) {
        save(_state.value.choice.copy(on = false))
        live.stop()
        platform.unregister(context)
        pushes.gone()
    }

    fun switch(
        kind: NoticeKind,
        on: Boolean,
    ) {
        val kinds = _state.value.choice.kinds
        save(_state.value.choice.copy(kinds = if (on) kinds + kind else kinds - kind))
        live.restart()
        pushes.kindsChanged()
    }

    private fun save(choice: NoticeChoice) {
        store.save(choice)
        _state.value = _state.value.copy(choice = choice)
    }
}
