package dev.imkr.app.pane

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.material3.Badge
import androidx.compose.material3.BadgedBox
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LocalMinimumInteractiveComponentSize
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SmallFloatingActionButton
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.minimumInteractiveComponentSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.imkr.app.R
import dev.imkr.app.ui.BAR_HEIGHT
import dev.imkr.app.ui.BarToggle
import dev.imkr.app.ui.Honey
import dev.imkr.app.ui.Tipped
import dev.imkr.app.ui.problemText
import uniffi.imkr_mobile.CloseTarget
import uniffi.imkr_mobile.Session

/**
 * A pane's text, and what to type into it; over it, once its session is known,
 * the session's windows and the layout of its window ([Switcher]) to go to
 * another pane, and where an agent runs the switch between the terminal and
 * the conversation ([TalkSwitch]). [PaneUiState.talk] shows the [conversation] in the text's place.
 */
@Composable
fun PaneScreen(
    heading: PaneHeading,
    state: PaneUiState,
    draft: TextFieldState,
    actions: PaneActions,
    conversation: @Composable (Modifier) -> Unit = {},
) {
    val view = rememberPaneView()
    val kept = rememberSaveableStateHolder()
    var asked by remember { mutableStateOf<CloseTarget?>(null) }
    val session = heading.session
    asked?.let { target ->
        if (session != null) {
            CloseDialog(session, closing(session, target), onDismiss = { asked = null }) {
                asked = null
                actions.change(PaneChange.Shut(it))
            }
        }
    }
    Scaffold(
        topBar = { PaneBar(heading, state, view, actions) { asked = it } },
    ) { padding ->
        Column(
            Modifier
                .fillMaxSize()
                .padding(padding)
                .consumeWindowInsets(padding)
                .imePadding(),
        ) {
            heading.session?.let { session ->
                Row {
                    Switcher(session, heading.pane, heading.layout, actions::switchTo, Modifier.weight(1f))
                    // Once chosen it stays, or there would be no way back when the agent ends.
                    if (state.talk || session.hasAgent(heading.pane)) TalkSwitch(state.talk, actions::talk)
                }
            }
            val place = Modifier.weight(1f).fillMaxWidth()
            // Its place and what is unfolded in it stay while the terminal shows.
            if (state.talk) {
                kept.SaveableStateProvider(TALK) { conversation(place) }
            } else {
                Terminal(state, view, actions, place)
            }
            Column(
                Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                // Of the terminal, which is not read while the conversation shows.
                state.readProblem?.takeIf { !state.talk }?.let {
                    Problem(stringResource(R.string.pane_stale, problemText(it)))
                }
                state.sendProblem?.let { Problem(problemText(it)) }
                state.scrollProblem?.let { Problem(stringResource(R.string.pane_not_scrolled, problemText(it))) }
                heading.change.problem?.let { Problem(stringResource(R.string.pane_not_changed, problemText(it))) }
                DictationLine(state.dictation, actions::dictate)
                KeyBar(enabled = state.typing && !state.sending, onKey = actions::key)
                Input(draft, state, actions)
            }
        }
    }
}

/** The pane's text, or that it is on its way; read above its end, one tap leads back there. */
@Composable
private fun Terminal(
    state: PaneUiState,
    view: PaneView,
    actions: PaneActions,
    modifier: Modifier,
) {
    val text = state.text
    if (text == null) {
        Box(modifier, contentAlignment = Alignment.Center) { CircularProgressIndicator() }
        return
    }
    // Read in the draw phase while the text moves: only coming to or leaving the end recomposes.
    val readingBack by remember(view) { derivedStateOf { view.up > 0f } }
    val shown = state.rememberShown(text)
    Box(modifier) {
        PaneText(shown, view, actions::fit, actions::wheel, Modifier.fillMaxSize())
        // Above the end here or in the program.
        if (readingBack || state.scrolledBack > 0) {
            ToEnd(
                onClick = {
                    view.toEnd()
                    actions.toEnd()
                },
                modifier = Modifier.align(Alignment.BottomEnd).padding(12.dp),
            )
        }
    }
}

/**
 * The pane's title and how many other sessions wait for the person
 * ([WaitingCount]), back, the switch that shows the window's layout (when
 * the window has more than one pane), the notepad with its number of notes,
 * the terminal's phone size switch and the menu that splits and closes ([PaneMenu]), in
 * a low bar; closing asks first ([onAsk]).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun PaneBar(
    heading: PaneHeading,
    state: PaneUiState,
    view: PaneView,
    actions: PaneActions,
    onAsk: (CloseTarget) -> Unit,
) {
    TopAppBar(
        // One line, a low bar: the pane below keeps its rows.
        title = {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(
                    heading.label,
                    style = MaterialTheme.typography.titleMedium,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f, fill = false),
                )
                heading.waiting.firstOrNull()?.let { next ->
                    WaitingCount(heading.waiting.size, next.name, actions::nextWaiting)
                }
            }
        },
        expandedHeight = BAR_HEIGHT,
        navigationIcon = {
            IconButton(onClick = actions::back) {
                Icon(
                    painterResource(R.drawable.ic_back),
                    contentDescription = stringResource(R.string.pane_back),
                )
            }
        },
        actions = {
            val session = heading.session
            val split = remember(session, heading.pane) { session != null && splitAt(session, heading.pane) }
            if (split) {
                val layout = stringResource(R.string.pane_layout)
                BarToggle(R.drawable.ic_layout, layout, heading.layout, onChange = actions::showLayout)
            }
            NotesButton(heading.notes, actions::notes)
            if (!state.talk) {
                val phoneSize = stringResource(R.string.pane_phone_size)
                BarToggle(R.drawable.ic_phone_size, phoneSize, state.phoneSize) { on ->
                    // The place in the text means something else at the other size: start over.
                    view.reset()
                    actions.phoneSize(on)
                }
            }
            PaneMenu(heading, actions::answers, { actions.change(PaneChange.Split(it)) }, onAsk)
        },
    )
}

/** Whether an agent runs in [pane]. */
private fun Session.hasAgent(pane: ULong): Boolean = panes.any { it.id == pane && it.agent != null }

/** Between the terminal and the conversation, beside the windows: the bar above keeps its room for the title. */
@Composable
private fun TalkSwitch(
    on: Boolean,
    onChange: (Boolean) -> Unit,
) {
    CompositionLocalProvider(LocalMinimumInteractiveComponentSize provides SWITCHER_ROW) {
        Box(Modifier.height(SWITCHER_ROW).padding(horizontal = 8.dp), contentAlignment = Alignment.Center) {
            BarToggle(R.drawable.ic_talk, stringResource(R.string.pane_talk), on, Modifier.size(TALK_SWITCH), onChange)
        }
    }
}

/** What of the conversation is kept, by this name. */
private const val TALK = "talk"

/** A ring inside the windows' row. */
private val TALK_SWITCH = 34.dp

/** Back to the end of what the pane shows, under the thumb. */
@Composable
internal fun ToEnd(
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val label = stringResource(R.string.pane_to_end)
    SmallFloatingActionButton(onClick = onClick, modifier = modifier) {
        Icon(painterResource(R.drawable.ic_key_down), contentDescription = label)
    }
}

/** The notepad's button: its notes waiting for the agent as a small number on it. */
@Composable
private fun NotesButton(
    count: Int,
    onClick: () -> Unit,
) {
    val label = pluralStringResource(R.plurals.pane_notes, count, count)
    Tipped(label) {
        IconButton(onClick = onClick) {
            BadgedBox(badge = { if (count > 0) Badge { Text("$count") } }) {
                Icon(painterResource(R.drawable.ic_notes), contentDescription = label)
            }
        }
    }
}

@Composable
private fun Problem(text: String) {
    Text(text, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall)
}

/**
 * How many other sessions wait for the person, red as a blocked agent, in
 * the bar's title: a tap goes to the next one, [next].
 */
@Composable
private fun WaitingCount(
    count: Int,
    next: String,
    onClick: () -> Unit,
) {
    val said = pluralStringResource(R.plurals.pane_waiting, count, count, next)
    Box(
        contentAlignment = Alignment.Center,
        modifier =
            Modifier
                .minimumInteractiveComponentSize()
                .semantics { contentDescription = said }
                .clickable(role = Role.Button, onClick = onClick),
    ) {
        Row(
            Modifier
                .clip(CircleShape)
                .background(Honey.danger)
                .padding(start = 8.dp, end = 2.dp, top = 1.dp, bottom = 1.dp)
                .clearAndSetSemantics {},
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                "$count",
                color = Honey.onAccent,
                fontWeight = FontWeight.Bold,
                style = MaterialTheme.typography.labelLarge,
            )
            Icon(
                painterResource(R.drawable.ic_pane_next),
                contentDescription = null,
                tint = Honey.onAccent,
                modifier = Modifier.size(WAITING_ICON),
            )
        }
    }
}

/** The arrow in [WaitingCount]: as high as its number. */
private val WAITING_ICON = 18.dp
