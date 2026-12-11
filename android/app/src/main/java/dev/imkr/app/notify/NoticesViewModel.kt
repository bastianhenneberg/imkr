package dev.imkr.app.notify

import android.app.Activity
import android.content.Context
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
    /** Whether a push distributor is installed: without one, only the open app notifies. */
    val distributor: Boolean,
)

/** The notification settings: on or off, which kinds, and the distributor. */
class NoticesViewModel(
    private val store: NoticeStore,
    private val platform: PushPlatform,
    private val pushes: Pushes,
    context: Context,
) : ViewModel() {
    private val _state = MutableStateFlow(NoticeSetup(store.load(), platform.hasDistributor(context)))
    val state: StateFlow<NoticeSetup> = _state.asStateFlow()

    /** Looks again whether a distributor is there: one may have been installed meanwhile. */
    fun recheck(context: Context) {
        _state.value = _state.value.copy(distributor = platform.hasDistributor(context))
    }

    /** Turns notifications on (the permission was asked for before) and registers with the distributor. */
    fun turnOn(activity: Activity) {
        save(_state.value.choice.copy(on = true))
        if (_state.value.distributor) platform.register(activity)
    }

    /** Turns them off: the distributor forgets this app and the machine stops sending. */
    fun turnOff(context: Context) {
        save(_state.value.choice.copy(on = false))
        platform.unregister(context)
        pushes.gone()
    }

    fun switch(
        kind: NoticeKind,
        on: Boolean,
    ) {
        val kinds = _state.value.choice.kinds
        save(_state.value.choice.copy(kinds = if (on) kinds + kind else kinds - kind))
        pushes.kindsChanged()
    }

    private fun save(choice: NoticeChoice) {
        store.save(choice)
        _state.value = _state.value.copy(choice = choice)
    }
}
