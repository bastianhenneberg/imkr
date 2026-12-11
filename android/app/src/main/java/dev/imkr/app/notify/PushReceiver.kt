package dev.imkr.app.notify

import dev.imkr.app.ImkrApplication
import org.unifiedpush.android.connector.FailedReason
import org.unifiedpush.android.connector.PushService
import org.unifiedpush.android.connector.data.PushEndpoint
import org.unifiedpush.android.connector.data.PushMessage
import uniffi.imkr_mobile.PushTarget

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
        // Without keys the machine could not encrypt for this phone, and
        // sends nothing unencrypted: as good as no endpoint.
        val keys = endpoint.pubKeySet
        if (keys == null) {
            pushes.gone()
        } else {
            pushes.endpoint(PushTarget(endpoint.url, keys.pubKey, keys.auth))
        }
    }

    // The connector opens what the machine encrypted with this phone's keys
    // (RFC 8291); anything else arrives with decrypted = false.
    override fun onMessage(
        message: PushMessage,
        instance: String,
    ) {
        pushes.message(message.content, message.decrypted)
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
