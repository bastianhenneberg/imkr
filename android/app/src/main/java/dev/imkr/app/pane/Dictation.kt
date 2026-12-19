package dev.imkr.app.pane

import androidx.compose.foundation.text.input.TextFieldState
import dev.imkr.app.core.Answer
import dev.imkr.app.core.Client
import dev.imkr.app.core.Problem
import dev.imkr.app.core.asking
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlin.time.Duration.Companion.seconds

/** What the microphone in the input shows. */
data class DictationUi(
    /** The machine has a speech-to-text service: the microphone shows. */
    val offered: Boolean = false,
    val phase: DictationPhase = DictationPhase.Idle,
    /** The latest dictation failed at the machine or in the core. */
    val problem: Problem? = null,
    /** Something about the latest press to say, from the phone. */
    val note: DictationNote? = null,
    /** The longest recording, as the core limits it. */
    val limitSeconds: Int = 0,
    /** Seconds recorded so far, while recording. */
    val seconds: Int = 0,
    /** Recording without the finger on it: it ends with stop or cancel, not on letting go. */
    val locked: Boolean = false,
)

enum class DictationPhase {
    Idle,

    /** The microphone records: held, or [DictationUi.locked]. */
    Recording,

    /** Let go: the recording is on its way, its text not back yet. */
    Turning,
}

/** What happened to the microphone, for [Dictation] to act on. */
sealed interface DictateStep {
    /** Pressed, the permission given: record. */
    data object Start : DictateStep

    /** Slid up while held, or tapped: it records on without the finger, until [Stop] or [Cancel]. */
    data object Lock : DictateStep

    /** Let go, or stopped when locked: the recording goes to the machine. */
    data object Stop : DictateStep

    /** Slid left, the cancel button, or the screen left: nothing is sent. */
    data object Cancel : DictateStep

    /**
     * The app left the front (power key, a call, another app), or the system took the press
     * away: the recording ends as with [Stop] and what was said goes into the draft, even when
     * a cancel follows right after.
     */
    data object Leave : DictateStep

    /** The permission was refused, [forGood] when Android will not ask again. */
    data class Refused(
        val forGood: Boolean,
    ) : DictateStep
}

/** What the phone says about a press, beside the machine's problems. */
enum class DictationNote {
    /** Stopped before a word could be said. */
    TooShort,

    /** The permission was refused; Android asks again next time. */
    Refused,

    /** The permission was refused for good: only Android's settings give it now. */
    RefusedForGood,

    /** Recording stopped at the core's limit; what was said so far went. */
    LimitReached,

    /** The service heard no words. */
    NothingHeard,
}

/**
 * Dictation into [draft]: asks [client] once whether the machine turns speech into
 * text, records from [microphone] while the button is held or locked, and puts the text the
 * machine sends back into the draft at the cursor, to check before sending. It never
 * sends anything to the pane itself.
 */
class Dictation(
    private val scope: CoroutineScope,
    private val io: CoroutineDispatcher,
    private val client: Client,
    private val microphone: Microphone,
    private val draft: TextFieldState,
    private val limitBytes: Int,
) {
    private val shown = MutableStateFlow(DictationUi(limitSeconds = limitBytes / Microphone.BYTES_PER_SECOND))
    val state: StateFlow<DictationUi> = shown.asStateFlow()

    /** The button is still held, or locked: the microphone records. */
    @Volatile private var holding = false

    /** The recording under way is to be thrown away, not sent. */
    @Volatile private var dropped = false

    /** The app left the front during the recording under way: it is sent, a cancel after that aside. */
    @Volatile private var left = false

    init {
        scope.launch {
            val offered = withContext(io) { asking { client.dictation() } }
            if (offered is Answer.Ok && offered.value) shown.update { it.copy(offered = true) }
        }
    }

    /** The button went down: record until [stop], [cancel] or the limit. */
    fun start() {
        val now = shown.value
        if (!now.offered || now.phase != DictationPhase.Idle) return
        holding = true
        dropped = false
        left = false
        shown.value =
            now.copy(phase = DictationPhase.Recording, problem = null, note = null, seconds = 0, locked = false)
        val counting =
            scope.launch {
                while (true) {
                    delay(1.seconds)
                    shown.update { it.copy(seconds = it.seconds + 1) }
                }
            }
        scope.launch {
            val heard =
                try {
                    microphone.record(limitBytes) { holding }
                } catch (failed: MicrophoneException) {
                    val why = Problem.Recording(failed.message.orEmpty())
                    shown.update { now -> now.copy(phase = DictationPhase.Idle, problem = why) }
                    null
                } finally {
                    counting.cancel()
                }
            holding = false
            shown.update { it.copy(locked = false) }
            if (heard == null) return@launch
            when {
                dropped -> {
                    shown.update { it.copy(phase = DictationPhase.Idle) }
                }

                heard.size < SHORTEST -> {
                    shown.update { it.copy(phase = DictationPhase.Idle, note = DictationNote.TooShort) }
                }

                else -> {
                    turn(heard)
                }
            }
        }
    }

    /** Acts on what happened to the microphone. */
    fun take(step: DictateStep) =
        when (step) {
            DictateStep.Start -> start()
            DictateStep.Lock -> lock()
            DictateStep.Stop -> stop()
            DictateStep.Cancel -> cancel()
            DictateStep.Leave -> leave()
            is DictateStep.Refused -> refused(step.forGood)
        }

    /** Records on without the finger: letting go no longer stops it. */
    fun lock() {
        if (shown.value.phase == DictationPhase.Recording && holding) shown.update { it.copy(locked = true) }
    }

    /** Let go, or stopped when locked: what was recorded goes to the machine. */
    fun stop() {
        holding = false
    }

    /** Cancelled, or the screen went away mid-recording: nothing is sent, no microphone kept. */
    fun cancel() {
        if (!left) dropped = true
        holding = false
    }

    /**
     * The app left the front mid-recording: the microphone stops (nothing records in the
     * background) and what was said so far goes to the machine, its text into the draft.
     * A cancel that follows, the press taken away as the screen goes off, drops nothing.
     */
    fun leave() {
        if (shown.value.phase != DictationPhase.Recording) return
        left = true
        holding = false
    }

    /** The permission was refused, [forGood] when Android will not ask again. */
    fun refused(forGood: Boolean) {
        shown.update { it.copy(note = if (forGood) DictationNote.RefusedForGood else DictationNote.Refused) }
    }

    private suspend fun turn(heard: ByteArray) {
        shown.update { it.copy(phase = DictationPhase.Turning) }
        val answer = withContext(io) { asking { client.dictate(heard, Microphone.SAMPLE_RATE.toUInt()) } }
        val limited = heard.size >= limitBytes
        shown.value =
            when (answer) {
                is Answer.Ok if answer.value.isBlank() -> {
                    shown.value.copy(phase = DictationPhase.Idle, note = DictationNote.NothingHeard)
                }

                is Answer.Ok -> {
                    insert(answer.value)
                    shown.value.copy(
                        phase = DictationPhase.Idle,
                        note = if (limited) DictationNote.LimitReached else null,
                    )
                }

                // Nothing goes into the draft: no half text.
                is Answer.Err -> {
                    shown.value.copy(phase = DictationPhase.Idle, problem = answer.problem)
                }
            }
    }

    /** Puts [text] where the cursor is, a space apart from words before and after it. */
    private fun insert(text: String) {
        draft.edit {
            val at = selection
            val before = toString().substring(0, at.min)
            val after = toString().substring(at.max)
            val lead = if (before.isEmpty() || before.last().isWhitespace()) "" else " "
            val tail = if (after.isEmpty() || after.first().isWhitespace()) "" else " "
            val put = lead + text.trim() + tail
            replace(at.min, at.max, put)
            placeCursorBeforeCharAt(at.min + lead.length + text.trim().length)
        }
    }

    private companion object {
        /** Less than a third of a second: let go before a word. */
        const val SHORTEST = Microphone.BYTES_PER_SECOND / 3
    }
}
