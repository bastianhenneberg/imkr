package dev.imkr.app.talk

import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.lifecycle.compose.collectAsStateWithLifecycle

/** What the agent in a pane and its user said, followed while it shows; [onTerminal] goes back to the terminal. */
@Composable
fun Conversation(
    talk: TalkViewModel,
    modifier: Modifier,
    onUnpaired: () -> Unit,
    onTerminal: () -> Unit,
) {
    val state by talk.state.collectAsStateWithLifecycle()
    if (state.unpaired) {
        LaunchedEffect(Unit) { onUnpaired() }
    }
    val actions =
        remember(talk) {
            object : TalkActions {
                override fun older() = talk.older()

                override fun open(order: ULong) = talk.open(order)

                override fun shut() = talk.shut()

                override fun terminal() = onTerminal()
            }
        }
    TalkPane(state, actions, modifier)
}
