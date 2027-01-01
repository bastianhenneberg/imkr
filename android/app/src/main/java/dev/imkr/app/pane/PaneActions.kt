package dev.imkr.app.pane

import uniffi.imkr_mobile.CloseTarget
import uniffi.imkr_mobile.Pane
import uniffi.imkr_mobile.PaneFit
import uniffi.imkr_mobile.PaneKey
import uniffi.imkr_mobile.PaneSplit

/** What the pane screen asks for. */
interface PaneActions :
    PaneScroll,
    PaneMoves {
    /** Types the draft into the pane, followed by Enter if [enter]. */
    fun send(enter: Boolean)

    /** Types [key] into the pane. */
    fun key(key: PaneKey)

    /** Types [typed] straight into the pane, as the keyboard gave it. */
    fun direct(typed: List<Typed>)

    /** The pane's text area fits [fit] at the size the text is shown at. */
    fun fit(fit: PaneFit)

    /** "Phone size" switched [on] or off. */
    fun phoneSize(on: Boolean)

    /** The conversation ([on]) or the terminal. */
    fun talk(on: Boolean)

    /** The window's layout of panes shown ([on]) or folded away. */
    fun showLayout(on: Boolean)

    /** A split or a close from the pane's menu; a close was asked first. */
    fun change(change: PaneChange)

    /** Opens the pane's notepad. */
    fun notes()

    /** The microphone's [step]: pressed, let go, taken away, or its permission refused. */
    fun dictate(step: DictateStep)
}

/** Where the pane screen goes from here. */
interface PaneMoves {
    /** Opens what the keeper in this session answered the person. */
    fun answers()

    /** Back to where the pane was opened from. */
    fun back()

    /** Another pane of the session, from the window tabs or the layout. */
    fun switchTo(pane: Pane)

    /** Opens the next session that waits for the person, in the list's order ([PaneHeading.waiting]). */
    fun nextWaiting()
}

/** What a swipe over the pane's text asks of its program. */
interface PaneScroll {
    /** A drag past the text: the wheel turned [lines] notches over the pane, positive up. */
    fun wheel(lines: Int)

    /** Back to the end of what the pane's program scrolled back. */
    fun toEnd()
}

/** What the pane's menu changes in its session. */
sealed interface PaneChange {
    /** A shell in a new pane beside or below this one, or in a new window. */
    data class Split(
        val how: PaneSplit,
    ) : PaneChange

    /** Closes this pane, its window or its session, as [what] says. */
    data class Shut(
        val what: CloseTarget,
    ) : PaneChange
}
