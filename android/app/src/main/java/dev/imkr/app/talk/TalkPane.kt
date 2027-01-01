package dev.imkr.app.talk

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import dev.imkr.app.R
import dev.imkr.app.pane.ToEnd
import dev.imkr.app.ui.Glyphs
import dev.imkr.app.ui.Honey
import dev.imkr.app.ui.problemText
import kotlinx.coroutines.launch
import uniffi.imkr_mobile.AgentState
import uniffi.imkr_mobile.Talk

/**
 * What the agent in a pane and its user said, in one column, the latest at the
 * bottom; with it what the agent waits for, and a sheet for all of a step.
 */
@Composable
fun TalkPane(
    state: TalkUiState,
    actions: TalkActions,
    modifier: Modifier = Modifier,
) {
    val talk = state.talk
    Column(modifier) {
        state.problem?.let {
            Text(
                stringResource(R.string.pane_stale, problemText(it)),
                color = MaterialTheme.colorScheme.error,
                style = MaterialTheme.typography.bodySmall,
                modifier = Modifier.padding(horizontal = 12.dp, vertical = 4.dp),
            )
        }
        when {
            state.tooOld -> {
                Instead(stringResource(R.string.talk_too_old), actions::terminal)
            }

            talk != null -> {
                TalkList(talk, state, actions)
            }

            // Why nothing came is said above.
            state.problem == null -> {
                Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) { CircularProgressIndicator() }
            }
        }
    }
    state.opened?.let { TalkSheet(it, actions::shut) }
}

/** [text] where the conversation would be, and the way to the terminal. */
@Composable
private fun Instead(
    text: String,
    onTerminal: () -> Unit,
) {
    Column(
        Modifier.fillMaxSize().padding(24.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterVertically),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Text(text, color = Honey.muted)
        TextButton(onClick = onTerminal) { Text(stringResource(R.string.talk_to_terminal)) }
    }
}

/**
 * The rows, drawn from the bottom up: older ones come in at the far end and
 * move nothing. At the end it stays there as new ones come, as the first item
 * is what stands below them; read further up it keeps its place.
 */
@Composable
private fun TalkList(
    talk: Talk,
    state: TalkUiState,
    actions: TalkActions,
) {
    val list = rememberLazyListState()
    val atEnd by remember(list) { derivedStateOf { list.isAtEnd() } }
    Box(Modifier.fillMaxSize()) {
        LazyColumn(
            state = list,
            reverseLayout = true,
            contentPadding = PaddingValues(horizontal = 12.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp, Alignment.Bottom),
            modifier = Modifier.fillMaxSize(),
        ) {
            item(key = END) { Now(talk, actions::terminal) }
            items(talk.rows.asReversed(), key = { it.id }, contentType = { it.what::class }) { row ->
                TalkRowView(row, actions::open)
            }
            item(key = BEGINNING) { Before(talk, state, actions::older) }
        }
        if (!atEnd) {
            val scope = rememberCoroutineScope()
            ToEnd(
                onClick = { scope.launch { list.scrollToItem(0) } },
                modifier = Modifier.align(Alignment.BottomEnd).padding(12.dp),
            )
        }
    }
}

private fun LazyListState.isAtEnd(): Boolean = firstVisibleItemIndex == 0 && firstVisibleItemScrollOffset == 0

/** Below the last row: what the agent waits for, or that it works. */
@Composable
private fun Now(
    talk: Talk,
    onTerminal: () -> Unit,
) {
    val asks = talk.asks
    val state = talk.state
    when {
        asks != null -> AskCard(asks, onTerminal)
        state == AgentState.BLOCKED -> AsksInTerminal(onTerminal)
        state == AgentState.WORKING -> Doing(state, stringResource(R.string.agent_working))
        state == AgentState.BACKGROUND -> Doing(state, stringResource(R.string.agent_background))
        state == AgentState.FAILED -> Doing(state, stringResource(R.string.agent_failed))
        talk.rows.isEmpty() -> Text(stringResource(R.string.talk_empty), color = Honey.muted)
    }
}

@Composable
private fun Doing(
    state: AgentState,
    word: String,
) {
    val look = Glyphs.look(state)
    Text("${look.glyph} $word", color = look.color, style = MaterialTheme.typography.bodyMedium)
}

/** Above the first row: what was said before comes as soon as this is in sight. */
@Composable
private fun Before(
    talk: Talk,
    state: TalkUiState,
    onOlder: () -> Unit,
) {
    val problem = state.olderProblem
    when {
        talk.offScreen -> {
            Text(
                stringResource(R.string.talk_off_screen),
                color = Honey.muted,
                style = MaterialTheme.typography.bodySmall,
            )
        }

        problem != null -> {
            Column {
                Text(
                    stringResource(R.string.talk_older_failed, problemText(problem)),
                    color = MaterialTheme.colorScheme.error,
                    style = MaterialTheme.typography.bodySmall,
                )
                TextButton(onClick = onOlder) { Text(stringResource(R.string.talk_again)) }
            }
        }

        talk.older -> {
            // Once more for each part that came while this is still in sight.
            LaunchedEffect(talk.rows.firstOrNull()?.id) { onOlder() }
            Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) { CircularProgressIndicator() }
        }
    }
}

private const val END = "end"
private const val BEGINNING = "beginning"
