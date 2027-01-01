package dev.imkr.app.talk

import dev.imkr.app.pane.PaneAddress
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

/** Whether the pane [at] shows its conversation or its terminal, kept in [talks]. */
class PaneTalk(
    private val talks: TalkChoice,
    private val at: PaneAddress,
) {
    private val on = MutableStateFlow(talks.of(at))

    /** The conversation shows. */
    val talking: StateFlow<Boolean> = on.asStateFlow()

    /** The conversation ([show]) or the terminal, from now on. */
    fun talk(show: Boolean) {
        on.value = show
        talks.choose(at, show)
    }
}
