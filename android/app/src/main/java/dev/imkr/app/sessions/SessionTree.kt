package dev.imkr.app.sessions

import androidx.annotation.StringRes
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
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.imkr.app.R
import dev.imkr.app.pane.PaneAddress
import dev.imkr.app.ui.Glyphs
import dev.imkr.app.ui.Honey
import dev.imkr.app.ui.appendWithSymbols
import dev.imkr.app.ui.problemText
import dev.imkr.app.ui.withSymbols
import dev.imkr.app.update.UpdateHint
import uniffi.imkr_mobile.AgentState
import uniffi.imkr_mobile.Pane
import uniffi.imkr_mobile.Session

/** The list's text: monospace, as in the terminal. */
internal val Mono = TextStyle(fontFamily = FontFamily.Monospace, fontSize = 14.sp, lineHeight = 20.sp)

/** How far a pane's title goes in under its pane: under its program, past its state. */
private const val INDENT = "   "

/** The size of a row's icon: a line of [Mono] high. */
private val ICON = 18.dp

/** The smallest touch target Material asks for. */
private val TOUCH = 48.dp

/** The vertical padding of a pane's row, above its first line. */
private val PANE_TOP = 2.dp

/** Half the touch target of a session's fold button: its arrow sits over the line to the session's children. */
private val HALF_BUTTON = 24.dp

/** How far from its arrow's middle the line of a session's fold button stops and starts. */
private val ARROW_REACH = 7.dp

@Composable
internal fun SessionList(
    shown: SessionsUiState.Shown,
    actions: SessionsActions,
) {
    val working =
        shown.state.machines.any { machine ->
            machine.sessions.any { session -> session.panes.any { it.agent == AgentState.WORKING } }
        }
    val frame = rememberSpinnerFrame(working)
    val look = rememberTreeLook()
    val rows = remember(shown.state.machines, shown.folds) { treeRows(shown.state.machines, shown.folds) }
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
        shown.update?.let { release ->
            item(key = "update") { UpdateHint(release) }
        }
        for (row in rows) {
            item(key = row.key, contentType = row::class) { TreeRow(row, look, actions, frame::value) }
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
            WindowRow(row, look) {
                actions.open(PaneAddress(row.session.host, row.session.name, first.id), label)
            }
        }

        is Row.PaneRow -> {
            val label = stringResource(R.string.pane_label, row.pane.program, row.session.name)
            PaneRow(row, look, frame) {
                actions.open(PaneAddress(row.session.host, row.session.name, row.pane.id), label)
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
        note = note,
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

/** A heading that opens and shuts what is under it. */
@Composable
private fun Fold(
    text: String,
    open: Boolean,
    look: FoldLook,
    note: String? = null,
    onToggle: () -> Unit,
) {
    val said = stringResource(if (open) R.string.sessions_open else R.string.sessions_shut)
    Surface(
        onClick = onToggle,
        color = Color.Transparent,
        modifier =
            Modifier
                .fillMaxWidth()
                .treeLines(look.lines, look.tree)
                .clearAndSetSemantics {
                    contentDescription = listOfNotNull(text, note).joinToString(", ")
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
        }
    }
}

/**
 * A session as the sidebar draws it — ⚑ for a keeper, `?N` for its
 * questions, its agents' dots on the right — behind an arrow that opens and
 * shuts its panes and bees. A tap on the row opens its first agent's pane.
 */
@Composable
private fun SessionRow(
    row: Row.SessionRow,
    look: TreeLook,
    actions: SessionsActions,
) {
    val session = row.session
    val first = session.panes.firstOrNull { it.agent != null } ?: session.panes.firstOrNull()
    val firstLabel = first?.let { stringResource(R.string.pane_label, it.program, session.name) }
    Column(Modifier.fillMaxWidth()) {
        Surface(
            onClick = {
                if (first != null && firstLabel != null) {
                    actions.open(PaneAddress(session.host, session.name, first.id), firstLabel)
                }
            },
            enabled = first != null,
            color = Color.Transparent,
            modifier = Modifier.fillMaxWidth().treeLines(row.lines, look, reach = ARROW_REACH, drop = ARROW_REACH),
        ) {
            Row(
                Modifier
                    .padding(start = (look.centre(row.lines.column + 1) - HALF_BUTTON).coerceAtLeast(0.dp), end = EDGE),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                FoldButton(session.name, row.open) {
                    val (key, _) = Folds.session(session)
                    actions.fold(key, !row.open)
                }
                if (session.questions > 0u) {
                    QuestionsMark(session) { actions.questions(session.host, session.name) }
                }
                SessionName(session, Modifier.weight(1f))
            }
        }
        val by = session.by
        if (by != null && row.byLines != null) {
            Text(
                by,
                style = Mono,
                color = Honey.muted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier =
                    Modifier
                        .fillMaxWidth()
                        .treeLines(row.byLines, look)
                        .padding(start = look.textStart(row.byLines), end = EDGE),
            )
        }
    }
}

/**
 * A terminal for a session, a bee for one another session started; ⚑ for a
 * keeper, the name in bold, then its agents' dots.
 */
@Composable
private fun SessionName(
    session: Session,
    modifier: Modifier,
) {
    val bee = session.depth > 0u
    Icon(
        painterResource(if (bee) R.drawable.ic_bee else R.drawable.ic_session),
        contentDescription = stringResource(if (bee) R.string.sessions_bee else R.string.sessions_kind),
        tint = if (bee) Honey.accent else Honey.text,
        modifier = Modifier.padding(end = 6.dp).size(ICON),
    )
    Text(
        buildAnnotatedString {
            withStyle(SpanStyle(color = Honey.accent)) {
                if (session.keeper) append(Glyphs.KEEPER + " ")
            }
            withStyle(SpanStyle(fontWeight = FontWeight.Bold)) { append(session.name) }
            session.elsewhere?.let { withStyle(SpanStyle(color = Honey.muted)) { append(" · $it") } }
        },
        style = Mono,
        maxLines = 1,
        overflow = TextOverflow.Ellipsis,
        modifier = modifier,
    )
    Text(
        buildAnnotatedString {
            for (dot in session.dots) {
                val look = Glyphs.dot(dot.state, dot.window.toInt())
                withStyle(look.style) { appendWithSymbols(look.glyph) }
                append(" ")
            }
        },
        style = Mono,
        maxLines = 1,
    )
}

/** The arrow that opens and shuts a session's panes and bees: a 48 dp target. */
@Composable
private fun FoldButton(
    name: String,
    open: Boolean,
    onClick: () -> Unit,
) {
    val said = stringResource(R.string.sessions_session, name)
    val state = stringResource(if (open) R.string.sessions_open else R.string.sessions_shut)
    IconButton(
        onClick = onClick,
        modifier =
            Modifier.semantics {
                contentDescription = said
                stateDescription = state
            },
    ) {
        Icon(
            painterResource(if (open) R.drawable.ic_fold_open else R.drawable.ic_fold_shut),
            contentDescription = null,
            tint = Honey.muted,
        )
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
                .heightIn(min = TOUCH)
                .treeLines(row.lines, look)
                .clearAndSetSemantics { contentDescription = said },
    ) {
        Row(
            Modifier.padding(start = look.textStart(row.lines), end = EDGE),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(
                painterResource(R.drawable.ic_window),
                contentDescription = null,
                tint = color,
                modifier = Modifier.padding(end = 6.dp).size(ICON),
            )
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
    // A row lower than the touch target is centred in it: its first line's middle moves down with it.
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
                .treeLines(row.lines, look, anchor = anchor)
                .clearAndSetSemantics { contentDescription = said },
    ) {
        Column(
            Modifier
                .padding(start = look.textStart(row.lines), end = EDGE, top = PANE_TOP, bottom = PANE_TOP),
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
                    Icon(painterResource(R.drawable.ic_shell), contentDescription = null, tint = Honey.muted)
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
            AgentState.BLOCKED -> R.string.agent_blocked
            AgentState.IDLE -> R.string.agent_idle
            AgentState.DONE -> R.string.agent_done
            AgentState.FAILED -> R.string.agent_failed
        }
