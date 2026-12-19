package dev.imkr.app.pane

/**
 * What one press on the microphone means, as voice messages in chat apps
 * take it: held, it records until let go; slid up [lockAt] pixels while
 * held, it locks and records on without the finger; slid left [cancelAt]
 * pixels, the recording is thrown away (the only way a press drops it);
 * a tap shorter than [tapMillis] locks too, so a press alone needs no
 * holding. Pure: the screen feeds it the finger, a test feeds it numbers.
 */
internal class HoldGesture(
    private val lockAt: Float,
    private val cancelAt: Float,
    private val tapMillis: Long,
) {
    /** Locked or cancelled: the rest of this press says nothing more. */
    private var decided = false

    /** The finger went down: recording starts at once. */
    fun down(): DictateStep = DictateStep.Start

    /** The finger is [dx], [dy] pixels from where it went down (up and left are negative). */
    fun move(
        dx: Float,
        dy: Float,
    ): DictateStep? =
        when {
            decided -> {
                null
            }

            -dy >= lockAt -> {
                decided = true
                DictateStep.Lock
            }

            -dx >= cancelAt -> {
                decided = true
                DictateStep.Cancel
            }

            else -> {
                null
            }
        }

    /** The finger was lifted after [heldMillis]: a tap locks, a hold stops. */
    fun up(heldMillis: Long): DictateStep? =
        when {
            decided -> null
            heldMillis < tapMillis -> DictateStep.Lock
            else -> DictateStep.Stop
        }.also { decided = true }

    /**
     * The press was taken away without the finger lifted: the system cancelled it (the power
     * key, the home button, a call), another gesture took it, or the button left the screen.
     * A held recording ends and what was said goes into the draft, as when the app leaves the
     * front ([DictateStep.Leave]): only sliding left throws a recording away. Which comes first,
     * this or the app leaving, is not fixed (#1917). A locked recording goes on.
     */
    fun takenAway(): DictateStep? = if (decided) null else DictateStep.Leave.also { decided = true }
}
