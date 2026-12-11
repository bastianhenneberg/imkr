package dev.imkr.app.notify

import dev.imkr.app.ImkrApplication
import org.unifiedpush.android.connector.FailedReason
import org.unifiedpush.android.connector.PushService
import org.unifiedpush.android.connector.data.PushEndpoint
import org.unifiedpush.android.connector.data.PushMessage

/**
 * Where the `UnifiedPush` distributor (ntfy, or another) hands over what it
 * has for this app, also while the app is closed. Not exported: the
 * connector library starts it from its own receiver.
 */
class PushReceiver : PushService() {
    private val pushes get() = (application as ImkrApplication).graph.pushes

    override fun onNewEndpoint(
        endpoint: PushEndpoint,
        instance: String,
    ) {
        pushes.endpoint(endpoint.url)
    }

    // Unencrypted messages arrive as they were sent (decrypted = false): the
    // machine sends no content to hide, see src/push.rs `Event::for_device`.
    override fun onMessage(
        message: PushMessage,
        instance: String,
    ) {
        pushes.message(message.content)
    }

    override fun onRegistrationFailed(
        reason: FailedReason,
        instance: String,
    ) {
        pushes.gone()
    }

    override fun onUnregistered(instance: String) {
        pushes.gone()
    }
}
