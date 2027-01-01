package dev.imkr.app.pane

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import uniffi.imkr_mobile.PaneKey

/** What typing straight into a pane sends: text as it is, or keys. */
sealed interface Typed {
    data class Text(
        val text: String,
    ) : Typed

    data class Keys(
        val keys: List<PaneKey>,
    ) : Typed
}

/**
 * What a keyboard typed when the field went from [before] to [after]: each
 * character taken away is a Backspace, then what came in is text, a line
 * break in it an Enter. The two share their start; the keyboard edits at
 * the end, where the cursor of a direct field always stands.
 */
internal fun typedBetween(
    before: CharSequence,
    after: CharSequence,
): List<Typed> {
    val kept = before.commonPrefixWith(after).length
    val typed = mutableListOf<Typed>()
    if (before.length > kept) typed += Typed.Keys(List(before.length - kept) { PaneKey.BACKSPACE })
    after.substring(kept).split('\n').forEachIndexed { line, text ->
        if (line > 0) typed += Typed.Keys(listOf(PaneKey.ENTER))
        if (text.isNotEmpty()) typed += Typed.Text(text)
    }
    return typed
}

/** [typed] in as few calls as keep its order: neighbouring texts in one, neighbouring keys in one. */
internal fun inRuns(typed: List<Typed>): List<Typed> =
    typed.fold(mutableListOf()) { runs, next ->
        val joined =
            when (val last = runs.lastOrNull()) {
                is Typed.Text if next is Typed.Text -> Typed.Text(last.text + next.text)
                is Typed.Keys if next is Typed.Keys -> Typed.Keys(last.keys + next.keys)
                else -> null
            }
        if (joined != null) runs[runs.lastIndex] = joined else runs += next
        runs
    }

/** How long typing straight into a pane gathers keys before it sends them. */
internal const val BATCH_MS = 30L

/**
 * Types what came straight from the keyboard into a pane through [type], one
 * call after the other. Nothing is dropped, also while something else is typed:
 * it waits its turn, and what comes within [BATCH_MS] goes along in as few
 * calls as keep its order. When a call fails ([type] says false) the rest of
 * that batch is dropped, as it would land out of place. [typed] follows each batch.
 * [noDialog] says, as something is typed, whether a dialog is not seen there;
 * a batch with anything of that kind goes as that.
 */
class Typist(
    private val scope: CoroutineScope,
    private val typed: () -> Unit,
    private val noDialog: () -> Boolean,
    private val type: suspend (Typed, noDialog: Boolean) -> Boolean,
) {
    private val waiting = Channel<Waiting>(Channel.UNLIMITED)
    private var typing: Job? = null

    private class Waiting(
        val typed: Typed,
        val noDialog: Boolean,
    )

    fun type(typed: List<Typed>) {
        for (each in typed) waiting.trySend(Waiting(each, noDialog()))
        if (typing == null) typing = scope.launch { typeAll() }
    }

    private suspend fun typeAll() {
        for (first in waiting) {
            delay(BATCH_MS)
            val batch = mutableListOf(first)
            while (true) batch += waiting.tryReceive().getOrNull() ?: break
            val noDialog = batch.any { it.noDialog }
            for (run in inRuns(batch.map { it.typed })) {
                if (!type(run, noDialog)) break
            }
            typed()
        }
    }
}
