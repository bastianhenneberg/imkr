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
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SmallFloatingActionButton
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.minimumInteractiveComponentSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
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

/**
 * A pane's text, and what to type into it; over it, once its session is known,
 * the session's windows and the layout of its window ([Switcher]) to go to
 * another pane.
 */
@Composable
fun PaneScreen(
    heading: PaneHeading,
    state: PaneUiState,
    draft: TextFieldState,
    actions: PaneActions,
    modifier: Modifier = Modifier,
) {
    val view = rememberPaneView()
    var asked by remember { mutableStateOf<CloseTarget?>(null) }
    // Read in the draw phase while the text moves: only coming to or leaving the end recomposes.
    val readingBack by remember(view) { derivedStateOf { view.up > 0f } }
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
        modifier = modifier,
        topBar = { PaneBar(heading, state.phoneSize, view, actions) { asked = it } },
    ) { padding ->
        Column(
            Modifier
                .fillMaxSize()
                .padding(padding)
                .consumeWindowInsets(padding)
                .imePadding(),
        ) {
            heading.session?.let { Switcher(it, heading.pane, heading.layout, actions::switchTo) }
            val text = state.text
            if (text == null) {
                Box(Modifier.weight(1f).fillMaxWidth(), contentAlignment = Alignment.Center) {
                    CircularProgressIndicator()
                }
            } else {
                val shown = remember(text, state.spans, state.cursor) { paneShown(text, state.spans, state.cursor) }
                Box(Modifier.weight(1f).fillMaxWidth()) {
                    PaneText(shown, view, actions::fit, actions::wheel, Modifier.fillMaxSize())
                    // Read above the end, here or in the program: one tap back.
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
            Column(
                Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                state.readProblem?.let { Problem(stringResource(R.string.pane_stale, problemText(it))) }
                state.sendProblem?.let { Problem(problemText(it)) }
                state.scrollProblem?.let { Problem(stringResource(R.string.pane_not_scrolled, problemText(it))) }
                heading.change.problem?.let { Problem(stringResource(R.string.pane_not_changed, problemText(it))) }
                DictationLine(state.dictation)
                KeyBar(enabled = !state.sending, onKey = actions::key)
                Input(draft, state.sending, state.dictation, actions)
            }
        }
    }
}

/**
 * The pane's title and how many other sessions wait for the person
 * ([WaitingCount]), back, the switch that shows the window's layout (when
 * the window has more than one pane), the notepad with its number of notes,
 * the phone size switch and the menu that splits and closes ([PaneMenu]), in
 * a low bar; closing asks first ([onAsk]).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun PaneBar(
    heading: PaneHeading,
    phoneSizeOn: Boolean,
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
                BarToggle(R.drawable.ic_layout, layout, heading.layout, actions::showLayout)
            }
            NotesButton(heading.notes, actions::notes)
            val phoneSize = stringResource(R.string.pane_phone_size)
            BarToggle(R.drawable.ic_phone_size, phoneSize, phoneSizeOn) { on ->
                // The place in the text means something else at the other size: start over.
                view.reset()
                actions.phoneSize(on)
            }
            PaneMenu(heading, { actions.change(PaneChange.Split(it)) }, onAsk)
        },
    )
}

/** Back to the end of the pane's text, under the thumb. */
@Composable
private fun ToEnd(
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
