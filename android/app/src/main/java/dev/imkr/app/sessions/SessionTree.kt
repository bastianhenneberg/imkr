package dev.imkr.app.sessions

import androidx.annotation.StringRes
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.material3.LocalMinimumInteractiveComponentSize
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.key
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.imkr.app.R
import dev.imkr.app.pane.PaneAddress
import dev.imkr.app.start.LaunchRow
import dev.imkr.app.ui.Glyphs
import dev.imkr.app.ui.Honey
import dev.imkr.app.ui.Symbol
import dev.imkr.app.ui.problemText
import dev.imkr.app.ui.withSymbols
import dev.imkr.app.update.UpdateHint
import uniffi.imkr_mobile.AgentState
import uniffi.imkr_mobile.Pane

/** The list's text: monospace, as in the terminal. */
internal val Mono = TextStyle(fontFamily = FontFamily.Monospace, fontSize = 14.sp, lineHeight = 20.sp)

/** How far a pane's title goes in under its pane: under its program, past its state. */
private const val INDENT = "   "

/** The size of a row's icon: a line of [Mono] high. */
internal val ICON = 18.dp

/**
 * A row's height, Material's dense list step: 8 dp under the 48 dp touch
 * target, so more of the tree fits. Compose still takes a tap up to 24 dp from
 * a small target's middle where no other target is nearer (its minimum touch
 * target), so the fold arrow and `?N` keep 48 dp wide targets.
 */
internal val ROW = 40.dp

/**
 * The height of a window's row and a one-line pane's row: lower than a
 * session's [ROW], so a session's windows and panes read as one block under
 * it and more of the tree fits. A row's tap takes all of its height, not only
 * its text's, and the rows lie edge to edge, so a tap anywhere on one is on
 * that row: within a target its own bounds win, only in a gap would Compose
 * hand the tap to the nearest target around.
 */
internal val NESTED_ROW = 32.dp

/** The vertical padding of a pane's row, above its first line. */
private val PANE_TOP = 2.dp

@Composable
internal fun SessionList(
    shown: SessionsUiState.Shown,
    actions: SessionsActions,
) {
    val state = remember(shown.state, shown.filter) { filtered(shown.state, shown.filter) }
    val needsMe = shown.filter.needsMe
    val working =
        state.machines.any { machine ->
            machine.sessions.any { session -> session.panes.any { it.agent == AgentState.WORKING } }
        }
    val frame = rememberSpinnerFrame(working)
    val look = rememberTreeLook(shown.answers)
    val rows =
        remember(state.machines, shown.folds, needsMe) {
            treeRows(state.machines, shown.folds, if (needsMe) ::waitingWindows else ::windowsOf)
        }
    // Rows, arrows and marks as low as a row: see [ROW].
    CompositionLocalProvider(LocalMinimumInteractiveComponentSize provides ROW) {
        Column(Modifier.fillMaxSize()) {
            // Over the list, not in it: one added at its top would be out of sight, scrolled past.
            for (launch in shown.launches) {
                key(launch.id) { LaunchRow(launch, { actions.openLaunch(launch) }, { actions.dropLaunch(launch) }) }
            }
            TreeList(shown, rows, look, actions, frame::value)
        }
    }
}

@Composable
private fun TreeList(
    shown: SessionsUiState.Shown,
    rows: List<Row>,
    look: TreeLook,
    actions: SessionsActions,
    frame: () -> Int,
) {
    LazyColumn(
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(vertical = 8.dp),
    ) {
        shown.problem?.let { problem ->
            item(key = "problem") {
                Text(
                    stringResource(R.string.sessions_stale, problemText(problem)),
                    color = MaterialTheme.colorScheme.error,
                    modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
                )
            }
        }
        shown.markProblem?.let { problem ->
            item(key = "mark-problem") {
                Text(
                    stringResource(R.string.sessions_not_marked, problemText(problem)),
                    color = MaterialTheme.colorScheme.error,
                    modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
                )
            }
        }
        shown.closeProblem?.let { problem ->
            item(key = "close-problem") {
                Text(
                    stringResource(R.string.sessions_not_closed, problemText(problem)),
                    color = MaterialTheme.colorScheme.error,
                    modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
                )
            }
        }
        shown.update?.let { release ->
            item(key = "update") { UpdateHint(release, shown.updating, actions::update, actions::cancelUpdate) }
        }
        if (shown.filter.needsMe && rows.isEmpty()) {
            item(key = "nothing-waits") { NothingWaits { actions.filter(shown.filter.copy(needsMe = false)) } }
        }
        for (row in rows) {
            item(key = row.key, contentType = row::class) { TreeRow(row, look, actions, frame) }
        }
    }
}

/** A row's key in the list: unique, and the same while it stays. */
private val Row.key: String
    get() =
        when (this) {
            is Row.MachineRow -> Folds.machine(machine).first
            is Row.SessionRow -> Folds.session(session).first
            is Row.WindowRow -> "window:${session.host.orEmpty()}:${session.name}:${window.number}"
            is Row.PaneRow -> "pane:${session.host.orEmpty()}:${session.name}:${pane.id}"
            is Row.ClosedRow -> Folds.closed(machine).first
            is Row.DormantRow -> "dormant:${session.host.orEmpty()}:${session.name}"
        }

@Composable
private fun TreeRow(
    row: Row,
    look: TreeLook,
    actions: SessionsActions,
    frame: () -> Int,
) {
    when (row) {
        is Row.MachineRow -> {
            val key = Folds.machine(row.machine).first
            MachineHeading(row, look) { actions.fold(key, !row.open) }
        }

        is Row.SessionRow -> {
            SessionRow(row, look, actions)
        }

        is Row.WindowRow -> {
            val first = row.window.panes.firstOrNull { it.agent != null } ?: row.window.panes.first()
            val label = stringResource(R.string.pane_label, first.program, row.session.name)
            // Lower than a session's row: see [NESTED_ROW].
            CompositionLocalProvider(LocalMinimumInteractiveComponentSize provides NESTED_ROW) {
                WindowRow(row, look) {
                    actions.open(PaneAddress(row.session.host, row.session.name, first.id), label)
                }
            }
        }

        is Row.PaneRow -> {
            val label = stringResource(R.string.pane_label, row.pane.program, row.session.name)
            CompositionLocalProvider(LocalMinimumInteractiveComponentSize provides NESTED_ROW) {
                PaneRow(row, look, frame) {
                    actions.open(PaneAddress(row.session.host, row.session.name, row.pane.id), label)
                }
            }
        }

        is Row.ClosedRow -> {
            val key = Folds.closed(row.machine).first
            Fold(
                text = stringResource(R.string.sessions_closed, row.machine.closed.size),
                open = row.open,
                look = FoldLook(Honey.muted, look, row.lines),
            ) { actions.fold(key, !row.open) }
        }

        is Row.DormantRow -> {
            DormantRow(row, look)
        }
    }
}

@Composable
private fun MachineHeading(
    row: Row.MachineRow,
    look: TreeLook,
    onToggle: () -> Unit,
) {
    val machine = row.machine
    val off = machine.problem != null
    val note =
        when {
            machine.problem == OFFLINE -> stringResource(R.string.sessions_off)
            machine.problem != null -> machine.problem
            machine.sessions.isEmpty() -> stringResource(R.string.sessions_none)
            else -> null
        }
    Fold(
        text = (if (row.home) Glyphs.HOME else Glyphs.AWAY) + " " + machine.name,
        open = row.open,
        look = FoldLook(if (off) Honey.muted else Honey.cyan, look, row.lines, bold = !off),
        aside = Aside(note, row.hidden),
        onToggle = onToggle,
    )
}

/** What `short_problem` calls a machine that does not answer. */
private const val OFFLINE = "offline"

/** How a [Fold] heading looks: its colour, its weight, its tree lines in [tree]. */
private data class FoldLook(
    val color: Color,
    val tree: TreeLook,
    val lines: Lines,
    val bold: Boolean = false,
)

/**
 * What a [Fold] heading says at its right: a [note] on the machine, and
 * while it is shut what goes on under it ([hidden]).
 */
private data class Aside(
    val note: String? = null,
    val hidden: Summary = Summary.NONE,
)

/** A heading that opens and shuts what is under it, its [aside] at the right. */
@Composable
private fun Fold(
    text: String,
    open: Boolean,
    look: FoldLook,
    aside: Aside = Aside(),
    onToggle: () -> Unit,
) {
    val said = stringResource(if (open) R.string.sessions_open else R.string.sessions_shut)
    val note = aside.note
    val under = hiddenSaid(aside.hidden)
    Surface(
        onClick = onToggle,
        color = Color.Transparent,
        modifier =
            Modifier
                .fillMaxWidth()
                .treeLines(look.lines, look.tree)
                .clearAndSetSemantics {
                    contentDescription = listOfNotNull(text, note, under).joinToString(", ")
                    stateDescription = said
                },
    ) {
        Row(
            Modifier
                .padding(start = look.tree.textStart(look.lines), end = EDGE, top = 6.dp, bottom = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                (if (open) Glyphs.OPEN else Glyphs.SHUT) + " " + text,
                style = Mono,
                color = look.color,
                fontWeight = if (look.bold) FontWeight.Bold else null,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            note?.let { Text(it, style = Mono, color = Honey.muted, maxLines = 1) }
            HiddenMarks(aside.hidden, onOpen = onToggle, modifier = Modifier.padding(start = 8.dp))
        }
    }
}

/**
 * A window of a session: its number and name in the window's colour, as the
 * TUI's status bar shows its windows, and how many panes it has. A tap opens
 * its first agent's pane, else its first pane.
 */
@Composable
private fun WindowRow(
    row: Row.WindowRow,
    look: TreeLook,
    onClick: () -> Unit,
) {
    val window = row.window
    val count = window.panes.size
    val panes = pluralStringResource(R.plurals.sessions_panes, count, count)
    val said = stringResource(R.string.sessions_window_said, window.number, window.name, panes)
    val color = Honey.window(window.number)
    Surface(
        onClick = onClick,
        color = Color.Transparent,
        modifier =
            Modifier
                .fillMaxWidth()
                .heightIn(min = NESTED_ROW)
                .treeLines(row.lines, look)
                .clearAndSetSemantics { contentDescription = said },
    ) {
        Row(
            Modifier.padding(start = look.textStart(row.lines), end = EDGE),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            // In a box of a line's height, as a pane's symbol: the symbols' font is taller than its size.
            Box(Modifier.padding(end = 6.dp).size(ICON), contentAlignment = Alignment.Center) {
                Symbol(Glyphs.WINDOW, color)
            }
            Text(
                buildAnnotatedString {
                    withStyle(SpanStyle(color = color, fontWeight = FontWeight.Bold)) { append("${window.number}") }
                    if (window.name.isNotEmpty()) withStyle(SpanStyle(color = color)) { append(" ${window.name}") }
                },
                style = Mono,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            Text(panes, style = Mono, color = Honey.muted, maxLines = 1)
        }
    }
}

/**
 * A pane, as the sidebar's agents section draws an agent: its state (a
 * shell's prompt without an agent), the program, and how long; what it says
 * it does underneath. Its window is the row above.
 */
@Composable
private fun PaneRow(
    row: Row.PaneRow,
    look: TreeLook,
    frame: () -> Int,
    onClick: () -> Unit,
) {
    val pane = row.pane
    val agent = pane.agent
    val said =
        agent?.let {
            stringResource(
                R.string.sessions_pane_said,
                pane.program,
                pane.dir,
                stringResource(it.label),
                since(pane.since.toLong()),
            )
        } ?: stringResource(R.string.pane_label, pane.program, pane.dir)
    // A pane lower than its row is centred in it: its first line's middle moves down with it.
    val lines = if (pane.title.isEmpty()) 1 else 2
    val anchor: Density.(Float) -> Float = { height ->
        val line = Mono.lineHeight.toPx()
        (height - (PANE_TOP.toPx() * 2 + line * lines)) / 2 + PANE_TOP.toPx() + line / 2
    }
    Surface(
        onClick = onClick,
        color = Color.Transparent,
        modifier =
            Modifier
                .fillMaxWidth()
                .heightIn(min = NESTED_ROW)
                .treeLines(row.lines, look, anchor = anchor)
                .clearAndSetSemantics { contentDescription = said },
    ) {
        Column(
            Modifier
                .padding(start = look.textStart(row.lines), end = EDGE, top = PANE_TOP, bottom = PANE_TOP),
            verticalArrangement = Arrangement.Center,
        ) {
            PaneLine(pane, frame)
            if (pane.title.isNotEmpty()) {
                Text(
                    withSymbols(INDENT + pane.title),
                    style = Mono,
                    color = Honey.muted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}

/** A pane's first line: its state, what runs in it, and how long. */
@Composable
private fun PaneLine(
    pane: Pane,
    frame: () -> Int,
) {
    val agent = pane.agent
    val state = agent?.let { Glyphs.look(it) }
    Row(verticalAlignment = Alignment.CenterVertically) {
        // One column for what runs: an agent's state, else a shell's prompt.
        Box(Modifier.padding(end = 6.dp).size(ICON), contentAlignment = Alignment.Center) {
            when {
                state == null -> {
                    Symbol(Glyphs.SHELL, Honey.muted)
                }

                agent == AgentState.WORKING -> {
                    Spinner(frame, Mono.merge(state.style))
                }

                else -> {
                    Text(state.glyph, style = Mono.merge(state.style))
                }
            }
        }
        Text(
            buildAnnotatedString { withStyle(state?.style ?: SpanStyle()) { append(pane.program) } },
            style = Mono,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        if (agent != null) Text(age(pane.since.toLong()), style = Mono, color = Honey.muted)
    }
}

/** A stopped or closed session: dim, with which, not to open from here. */
@Composable
private fun DormantRow(
    row: Row.DormantRow,
    look: TreeLook,
) {
    Row(
        Modifier
            .fillMaxWidth()
            .treeLines(row.lines, look)
            .padding(start = look.textStart(row.lines), end = EDGE, top = 4.dp, bottom = 4.dp),
    ) {
        Text(
            Glyphs.DORMANT + " " + row.session.name,
            style = Mono,
            color = Honey.muted,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        row.session.dormant?.let { Text(it, style = Mono, color = Honey.muted) }
    }
}

/** What a screen reader says for a state. */
@get:StringRes
internal val AgentState.label: Int
    get() =
        when (this) {
            AgentState.WORKING -> R.string.agent_working
            AgentState.BACKGROUND -> R.string.agent_background
            AgentState.BLOCKED -> R.string.agent_blocked
            AgentState.IDLE -> R.string.agent_idle
            AgentState.DONE -> R.string.agent_done
            AgentState.FAILED -> R.string.agent_failed
        }

/** "Needs me" with nothing that waits: said so, and a way back to every session. */
@Composable
private fun NothingWaits(onShowAll: () -> Unit) {
    Column(
        Modifier.fillMaxWidth().padding(horizontal = 24.dp, vertical = 32.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Text(Glyphs.look(AgentState.IDLE).glyph, style = MaterialTheme.typography.headlineMedium, color = Honey.success)
        Text(
            stringResource(R.string.sessions_nothing_waits),
            style = MaterialTheme.typography.titleMedium,
            modifier = Modifier.padding(top = 8.dp),
        )
        Text(
            stringResource(R.string.sessions_nothing_waits_more),
            color = Honey.muted,
            textAlign = TextAlign.Center,
            modifier = Modifier.padding(top = 4.dp),
        )
        TextButton(onClick = onShowAll, modifier = Modifier.padding(top = 8.dp)) {
            Text(stringResource(R.string.sessions_show_all))
        }
    }
}
