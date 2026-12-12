package dev.imkr.app.pane

import uniffi.imkr_mobile.Pane
import uniffi.imkr_mobile.PaneFit
import uniffi.imkr_mobile.PaneKey

/** What the pane screen asks for. */
interface PaneActions : PaneScroll {
    /** Types the draft into the pane, followed by Enter if [enter]. */
    fun send(enter: Boolean)

    /** Types [key] into the pane. */
    fun key(key: PaneKey)

    /** Types [typed] straight into the pane, as the keyboard gave it. */
    fun direct(typed: List<Typed>)

    fun back()

    /** The pane's text area fits [fit] at the size the text is shown at. */
    fun fit(fit: PaneFit)

    /** "Phone size" switched [on] or off. */
    fun phoneSize(on: Boolean)

    /** The window's layout of panes shown ([on]) or folded away. */
    fun showLayout(on: Boolean)

    /** Another pane of the session, from the window tabs or the layout. */
    fun switchTo(pane: Pane)

    /** Opens the pane's notepad. */
    fun notes()

    /** The microphone's [step]: pressed, let go, taken away, or its permission refused. */
    fun dictate(step: DictateStep)
}

/** What a swipe over the pane's text asks of its program. */
interface PaneScroll {
    /** A drag past the text: the wheel turned [lines] notches over the pane, positive up. */
    fun wheel(lines: Int)

    /** Back to the end of what the pane's program scrolled back. */
    fun toEnd()
}
