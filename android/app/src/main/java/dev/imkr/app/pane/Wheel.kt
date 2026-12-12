package dev.imkr.app.pane

import dev.imkr.app.core.Answer
import dev.imkr.app.core.Problem
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch

/** What the pane's program scrolled for this phone, and the latest turn's failure. */
data class Wheeled(
    /** Notches the program scrolled back from its end. */
    val back: Int = 0,
    /** The latest turn failed: the machine is too old, or out of reach. */
    val problem: Problem? = null,
)

/**
 * The mouse wheel over a pane, for a program that scrolls its own text (a
 * full screen agent's transcript, which the pane's text does not hold).
 * [ask] asks the machine to turn it some notches, positive up, and answers
 * whether the program took them; turns asked for while one is under way go
 * as one.
 */
class Wheel(
    scope: CoroutineScope,
    private val ask: suspend (Int) -> Answer<Boolean>,
) {
    private val turns = Channel<Int>(Channel.UNLIMITED)
    private val wheeled = MutableStateFlow(Wheeled())
    val state: StateFlow<Wheeled> = wheeled.asStateFlow()

    init {
        scope.launch {
            for (first in turns) {
                var lines = first
                while (true) lines += turns.tryReceive().getOrNull() ?: break
                if (lines != 0) take(lines, ask(lines))
            }
        }
    }

    /** A drag past the text the phone holds: [lines] notches, positive up. */
    fun turn(lines: Int) {
        turns.trySend(lines)
    }

    /**
     * Back to the program's end: the notches it scrolled back turned down
     * again, twice and a few more. A program may go further one way than the
     * other (Claude Code speeds up on a burst of notches); past its end a
     * notch down does nothing.
     */
    fun toEnd() {
        val back = wheeled.value.back
        if (back > 0) turn(-(back * 2 + END_MARGIN))
    }

    private fun take(
        lines: Int,
        answer: Answer<Boolean>,
    ) {
        val now = wheeled.value
        wheeled.value =
            when (answer) {
                is Answer.Ok if answer.value -> Wheeled(back = maxOf(0, now.back + lines))
                is Answer.Ok -> Wheeled(back = now.back)
                is Answer.Err -> now.copy(problem = answer.problem)
            }
    }

    private companion object {
        /** Notches more than twice the way back that [toEnd] turns down. */
        const val END_MARGIN = 5
    }
}
