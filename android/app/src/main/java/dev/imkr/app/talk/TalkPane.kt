package dev.imkr.app.talk

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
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
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import dev.imkr.app.R
import dev.imkr.app.pane.ToEnd
import dev.imkr.app.ui.Glyphs
import dev.imkr.app.ui.Honey
import dev.imkr.app.ui.problemText
import kotlinx.coroutines.launch
import uniffi.imkr_mobile.AgentState
import uniffi.imkr_mobile.Talk
import uniffi.imkr_mobile.TalkRow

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
                TalkList(talk, state, actions, Modifier.fillMaxSize())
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
    modifier: Modifier = Modifier,
) {
    val list = rememberPlace(talk)
    val atEnd by remember(list) { derivedStateOf { list.isAtEnd() } }
    val scope = rememberCoroutineScope()
    val toEnd: () -> Unit = { scope.launch { list.scrollToItem(0) } }
    Column(modifier) {
        Box(Modifier.weight(1f)) {
            LazyColumn(
                state = list,
                reverseLayout = true,
                contentPadding = PaddingValues(horizontal = 12.dp, vertical = 8.dp),
                verticalArrangement = Arrangement.spacedBy(14.dp, Alignment.Bottom),
                modifier = Modifier.fillMaxSize(),
            ) {
                item(key = END) { Now(talk, actions::terminal) }
                items(talk.rows.asReversed(), key = ::keyOf, contentType = { it.what::class }) { row ->
                    TalkRowView(row, actions::open)
                }
                item(key = BEGINNING) { Before(talk, state, actions::older) }
            }
            if (!atEnd) {
                ToEnd(toEnd, Modifier.align(Alignment.BottomEnd).padding(12.dp))
            }
        }
        // The card itself is out of sight.
        if (talk.waits && !atEnd) WaitsBelow(title(talk.asks), toEnd)
    }
}

/** That the agent waits for the person ([title]), while the card that says for what is further down. */
@Composable
private fun WaitsBelow(
    title: String,
    onClick: () -> Unit,
) {
    Row(
        Modifier
            .fillMaxWidth()
            .clickable(onClickLabel = stringResource(R.string.talk_show), role = Role.Button, onClick = onClick)
            .semantics { liveRegion = LiveRegionMode.Polite }
            .background(Honey.surface)
            .heightIn(min = 48.dp)
            .padding(horizontal = 12.dp, vertical = 8.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(title, color = Honey.danger, fontWeight = FontWeight.Bold, modifier = Modifier.weight(1f))
        Text(stringResource(R.string.talk_show), color = Honey.accent)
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
            // Turned away while others are on their way: then again after them.
            LaunchedEffect(talk.rows.firstOrNull()?.id, state.loadingOlder) {
                if (!state.loadingOlder) onOlder()
            }
            Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) { CircularProgressIndicator() }
        }
    }
}

/** Where in [talk] the person reads, kept while the terminal shows: the row, also when others came below it. */
@Composable
private fun rememberPlace(talk: Talk): LazyListState {
    val saver =
        listSaver<LazyListState, Any>(
            save = { list ->
                val at = list.firstVisibleItemIndex
                val key =
                    list.layoutInfo.visibleItemsInfo
                        .firstOrNull { it.index == at }
                        ?.key
                listOf(key as? String ?: END, at, list.firstVisibleItemScrollOffset)
            },
            restore = { (key, at, offset) ->
                // The rows stand from the end up, above what is below them.
                val row = talk.rows.asReversed().indexOfFirst { keyOf(it) == key }
                LazyListState(if (row < 0) at as Int else row + 1, offset as Int)
            },
        )
    return rememberSaveable(saver = saver) { LazyListState() }
}

/** The list's own keys: no row has one like them, whatever its id. */
private const val END = "end"
private const val BEGINNING = "beginning"

private fun keyOf(row: TalkRow) = "row:${row.id}"
