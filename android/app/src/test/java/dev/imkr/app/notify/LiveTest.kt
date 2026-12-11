package dev.imkr.app.notify

import android.app.Activity
import android.app.Application
import android.content.Context
import android.content.Intent
import android.os.Looper
import dev.imkr.app.FakeCore
import dev.imkr.app.FakeLive
import dev.imkr.app.FakeNoticeStore
import dev.imkr.app.FakeStore
import dev.imkr.app.NOTICE
import dev.imkr.app.R
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import uniffi.imkr_mobile.LiveEvent
import uniffi.imkr_mobile.LiveException
import uniffi.imkr_mobile.Notice
import uniffi.imkr_mobile.NoticeKind

@RunWith(RobolectricTestRunner::class)
class LiveTest {
    private val context: Application = RuntimeEnvironment.getApplication()
    private val store = FakeNoticeStore()
    private val shown = mutableListOf<Notice>()
    private val statuses = mutableListOf<LiveStatus>()

    private fun loop() = LiveLoop(store, { shown += it }) { statuses += it }

    @Test
    fun `a notice from the live connection is shown, and where it got to is kept`() {
        val notice = NOTICE.copy(id = 9u)
        val live =
            FakeLive(
                LiveEvent.Connected(8u),
                LiveEvent.Notified(notice),
                LiveEvent.Lost("the machine closed the connection", 1_000u),
                LiveEvent.Connected(9u),
            )
        val ended = loop().run("workstation", live)
        assertNull("stopped, not failed", endedBecause(context, ended))
        assertEquals(listOf(notice), shown)
        assertEquals(9uL, store.after("workstation"))
        assertEquals(
            listOf(
                LiveStatus.Connected,
                LiveStatus.Waiting("the machine closed the connection"),
                LiveStatus.Connected,
            ),
            statuses,
        )
    }

    @Test
    fun `what trying again does not mend ends it, said in words`() {
        val why = endedBecause(context, loop().run("workstation", FakeLive(end = LiveException.NotPaired())))
        assertEquals("This device is not paired with the machine (any more): pair it again.", why)
        val elsewhere = loop().run("workstation", FakeLive(end = LiveException.WrongCertificate("100.64.1.2")))
        assertTrue(endedBecause(context, elsewhere).orEmpty().startsWith("100.64.1.2 is not the machine"))
    }

    @Test
    fun `the service starts, restarts and stops as asked`() {
        val control = ServiceLiveControl(context)
        val app = shadowOf(context)
        control.start()
        val started = app.nextStartedService
        assertEquals(LiveService::class.java.name, started.component?.className)
        assertNull(started.action)
        control.restart()
        assertEquals(ACTION_RESTART, app.nextStartedService.action)
        control.stop()
        assertEquals(LiveService::class.java.name, app.nextStoppedService.component?.className)
    }

    @Test
    fun `the switch starts and stops the live connection, a kind switched restarts it`() {
        val live = RecordingLive()
        val background = FakeBackground()
        val dispatcher = StandardTestDispatcher()
        val notices =
            NoticesViewModel(
                store,
                NoDistributor,
                Pushes(FakeCore(), FakeStore(), store, { shown += it }, TestScope(dispatcher), dispatcher),
                live,
                background,
                context,
            )
        assertEquals(R.string.hint_xiaomi, notices.state.value.makerHint)
        assertEquals(false, notices.state.value.unrestricted)
        notices.turnOn(Robolectric.buildActivity(Activity::class.java).get())
        notices.switch(NoticeKind.DONE, true)
        notices.turnOff(context)
        assertEquals(listOf("start", "restart", "stop"), live.asked)
        background.free = true
        notices.recheck(context)
        assertTrue(notices.state.value.unrestricted)
    }

    @Test
    fun `makers with their own background setting are named`() {
        assertEquals(R.string.hint_xiaomi, makerHint("Xiaomi"))
        assertEquals(R.string.hint_xiaomi, makerHint("POCO"))
        assertEquals(R.string.hint_samsung, makerHint("samsung"))
        assertNull(makerHint("Google"))
    }

    @Test
    fun `after a reboot or an update it starts again, only when on`() {
        val prefs = context.getSharedPreferences("notices", Context.MODE_PRIVATE)
        val app = shadowOf(context)
        val receiver = StartReceiver()
        receiver.onReceive(context, Intent(Intent.ACTION_BOOT_COMPLETED))
        assertNull("off", app.nextStartedService)
        prefs.edit().putBoolean("on", true).commit()
        receiver.onReceive(context, Intent(Intent.ACTION_TIME_CHANGED))
        assertNull("another broadcast", app.nextStartedService)
        receiver.onReceive(context, Intent(Intent.ACTION_BOOT_COMPLETED))
        assertEquals(LiveService::class.java.name, app.nextStartedService.component?.className)
        receiver.onReceive(context, Intent(Intent.ACTION_MY_PACKAGE_REPLACED))
        assertEquals(LiveService::class.java.name, app.nextStartedService.component?.className)
    }

    @Test
    fun `the service shows its quiet notification at once and stops when not paired`() {
        val controller = Robolectric.buildService(LiveService::class.java).create().startCommand(0, 1)
        val service = shadowOf(controller.get())
        assertEquals(LIVE_CHANNEL, service.lastForegroundNotification.channelId)
        // Not paired: the thread finds nothing to listen to and stops the service.
        val until = System.currentTimeMillis() + 5_000
        while (!service.isStoppedBySelf && System.currentTimeMillis() < until) {
            shadowOf(Looper.getMainLooper()).idle()
            Thread.sleep(10)
        }
        assertTrue(service.isStoppedBySelf)
        controller.destroy()
    }

    private class RecordingLive : LiveControl {
        val asked = mutableListOf<String>()

        override fun start() {
            asked += "start"
        }

        override fun restart() {
            asked += "restart"
        }

        override fun stop() {
            asked += "stop"
        }
    }

    private class FakeBackground : Background {
        var free = false

        override fun unrestricted(context: Context): Boolean = free

        override fun allow(activity: Activity) = Unit

        override fun makerHint(): Int = R.string.hint_xiaomi
    }

    private object NoDistributor : PushPlatform {
        override fun hasDistributor(context: Context): Boolean = false

        override fun register(activity: Activity) = Unit

        override fun unregister(context: Context) = Unit
    }
}
