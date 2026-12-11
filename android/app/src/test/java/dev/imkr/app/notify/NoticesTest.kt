package dev.imkr.app.notify

import android.app.Application
import android.app.NotificationManager
import android.content.Intent
import dev.imkr.app.FakeCore
import dev.imkr.app.FakeLive
import dev.imkr.app.FakeNoticeStore
import dev.imkr.app.FakeStore
import dev.imkr.app.MainActivity
import dev.imkr.app.NOTICE
import dev.imkr.app.navigation.Route
import dev.imkr.app.pane.PaneAddress
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import uniffi.imkr_mobile.LiveEvent
import uniffi.imkr_mobile.NoticeKind

@RunWith(RobolectricTestRunner::class)
class NoticesTest {
    private val context: Application = RuntimeEnvironment.getApplication()

    @Test
    fun `a waiting agent says who, where, and opens its pane`() {
        val shown = shown(context, NOTICE)
        assertEquals(NoticeChannel.WAITS, shown.channel)
        assertEquals("claude needs you", shown.title)
        assertEquals("php on workstation, window 2", shown.text)
        assertEquals(Route.Pane(PaneAddress(null, "php", 7u), "claude in php"), shown.open)
    }

    @Test
    fun `each kind has its channel, a test goes where waiting agents do`() {
        val channels = NoticeKind.entries.associateWith { shown(context, NOTICE.copy(kind = it)).channel }
        assertEquals(
            mapOf(
                NoticeKind.WAITING to NoticeChannel.WAITS,
                NoticeKind.FAILED to NoticeChannel.FAILED,
                NoticeKind.ACCOUNT to NoticeChannel.ACCOUNT,
                NoticeKind.DONE to NoticeChannel.DONE,
                NoticeKind.TEST to NoticeChannel.WAITS,
                NoticeKind.QUESTION to NoticeChannel.WAITS,
            ),
            channels,
        )
        val test = shown(context, NOTICE.copy(kind = NoticeKind.TEST))
        assertEquals("workstation can reach this phone", test.title)
        assertNull(test.open)
    }

    @Test
    fun `one notification per pane, a newer one replaces it`() {
        val failed = shown(context, NOTICE.copy(kind = NoticeKind.FAILED, text = "stopped"))
        assertEquals(shown(context, NOTICE).id, failed.id)
        val other = shown(context, NOTICE.copy(pane = 8u))
        assert(other.id != failed.id)
    }

    @Test
    fun `a tap opens the pane it names, and nothing else does`() {
        val shown = shown(context, NOTICE.copy(host = "laptop"))
        val tap = tapIntent(context, shown)
        assertEquals(MainActivity::class.java.name, tap.component?.className)
        assertEquals(shown.open, openedPane(tap))
        assertEquals(Route.Pane(PaneAddress("laptop", "php", 7u), "claude in php"), openedPane(tap))
        assertNull(openedPane(tapIntent(context, shown(context, NOTICE.copy(kind = NoticeKind.TEST)))))
        // The same extras under another action (a pairing link) open no pane.
        assertNull(openedPane(Intent(tap).setAction(Intent.ACTION_VIEW)))
        assertNull(openedPane(Intent(ACTION_OPEN_PANE)))
    }

    private val manager get() = context.getSystemService(NotificationManager::class.java)

    @Test
    fun `shown as chosen, on its channel, tapping into the pane`() {
        val store = FakeNoticeStore()
        val notifier = SystemNotifier(context, store)
        notifier.createChannels()
        assertEquals(
            setOf("waits", "failed", "account", "done", "live"),
            manager.notificationChannels.map { it.id }.toSet(),
        )
        notifier.show(NOTICE)
        val posted = shadowOf(manager).allNotifications.single()
        assertEquals("waits", posted.channelId)
        assertEquals("claude needs you", shadowOf(posted).contentTitle)
        val tap = shadowOf(posted.contentIntent).savedIntent
        assertEquals(Route.Pane(PaneAddress(null, "php", 7u), "claude in php"), openedPane(tap))
    }

    @Test
    fun `nothing is shown while off, or of a kind switched off`() {
        val store = FakeNoticeStore(NoticeChoice(on = false))
        val notifier = SystemNotifier(context, store)
        notifier.createChannels()
        notifier.show(NOTICE)
        // Done is off unless chosen.
        store.choice = NoticeChoice(on = true)
        notifier.show(NOTICE.copy(kind = NoticeKind.DONE))
        assertEquals(0, shadowOf(manager).allNotifications.size)
        store.choice = NoticeChoice(on = true, kinds = DEFAULT_KINDS + NoticeKind.DONE)
        notifier.show(NOTICE.copy(kind = NoticeKind.DONE))
        assertEquals(1, shadowOf(manager).allNotifications.size)
    }

    @Test
    fun `an event that comes pushed and live is shown once`() {
        val store = FakeNoticeStore()
        val notifier = SystemNotifier(context, store)
        notifier.createChannels()
        val event = NOTICE.copy(id = 1_765_432_100_000u)
        // Live first; the person swipes it away; then the same event pushed.
        LiveLoop(store, notifier) {}.run("workstation", FakeLive(LiveEvent.Notified(event)))
        assertEquals(1, shadowOf(manager).allNotifications.size)
        manager.cancelAll()
        val dispatcher = StandardTestDispatcher()
        Pushes(FakeCore().apply { pushed = event }, FakeStore(), store, notifier, TestScope(dispatcher), dispatcher)
            .message("blocked".encodeToByteArray(), decrypted = true)
        assertEquals(0, shadowOf(manager).allNotifications.size)
        // Another event of the same pane, and one from an imkr before ids, are shown.
        notifier.show(event.copy(id = 1_765_432_100_001u))
        manager.cancelAll()
        notifier.show(NOTICE)
        notifier.show(NOTICE)
        assertEquals(1, shadowOf(manager).allNotifications.size)
    }

    @Test
    fun `the phone keeps which events it showed, the newest`() {
        val store = PreferencesNoticeStore(context)
        assertTrue(store.firstTime("workstation", 1u))
        assertFalse(store.firstTime("workstation", 1u))
        assertTrue("another machine's event 1", store.firstTime("laptop", 1u))
        (2..REMEMBERED + 1).forEach { store.firstTime("workstation", it.toULong()) }
        assertTrue("forgotten after $REMEMBERED newer", store.firstTime("workstation", 1u))
        assertFalse(store.firstTime("workstation", REMEMBERED.toULong() + 1u))
        assertNull(store.after("workstation"))
        store.keepAfter("workstation", 42u)
        assertEquals(42uL, PreferencesNoticeStore(context).after("workstation"))
    }
}
