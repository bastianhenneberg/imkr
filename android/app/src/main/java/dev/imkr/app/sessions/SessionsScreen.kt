package dev.imkr.app.sessions

import androidx.annotation.StringRes
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.imkr.app.R
import dev.imkr.app.pane.PaneAddress
import dev.imkr.app.ui.BarButton
import dev.imkr.app.ui.Glyphs
import dev.imkr.app.ui.Honey
import dev.imkr.app.ui.appendWithSymbols
import dev.imkr.app.ui.problemText
import dev.imkr.app.ui.withSymbols
import dev.imkr.app.update.UpdateHint
import uniffi.imkr_mobile.AgentState
import uniffi.imkr_mobile.Machine
import uniffi.imkr_mobile.Pane
import uniffi.imkr_mobile.Session

/**
 * The sessions on the paired machine and on the machines it reaches, as
 * imkr's sidebar lists them, under [bar].
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SessionsScreen(
    bar: SessionsBar,
    state: SessionsUiState,
    actions: SessionsActions,
    modifier: Modifier = Modifier,
) {
    var asking by rememberSaveable { mutableStateOf(false) }
    if (asking) {
        // Renamed on the machine, the phone is listed under its new name: that is the one to forget.
        val named = (state as? SessionsUiState.Shown)?.state?.device ?: bar.device
        Unpair(bar.machine, named, onConfirm = actions::unpair, onDismiss = { asking = false })
    }
    Scaffold(
        modifier = modifier,
        topBar = {
            TopAppBar(
                title = { Text(bar.machine) },
                actions = {
                    BarButton(
                        icon = if (bar.notifying) R.drawable.ic_notice else R.drawable.ic_notices_off,
                        label =
                            stringResource(if (bar.notifying) R.string.notices_are_on else R.string.notices_are_off),
                        onClick = actions::notices,
                    )
                    BarButton(R.drawable.ic_unpair, stringResource(R.string.unpair)) { asking = true }
                },
            )
        },
    ) { padding ->
        val refreshing =
            (state as? SessionsUiState.Shown)?.refreshing == true ||
                (state as? SessionsUiState.Failed)?.retrying == true
        PullToRefreshBox(
            isRefreshing = refreshing,
            onRefresh = actions::refresh,
            modifier = Modifier.fillMaxSize().padding(padding),
        ) {
            when (state) {
                SessionsUiState.Loading, SessionsUiState.Unpaired -> {
                    Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) { CircularProgressIndicator() }
                }

                is SessionsUiState.Failed -> {
                    Failure(state, actions::refresh)
                }

                is SessionsUiState.Shown -> {
                    SessionList(state, actions)
                }
            }
        }
    }
}

/** Asks before forgetting, and says what stays on the machine. */
@Composable
private fun Unpair(
    machine: String,
    device: String,
    onConfirm: () -> Unit,
    onDismiss: () -> Unit,
) {
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(R.string.unpair_title, machine)) },
        text = { Text(stringResource(R.string.unpair_what, device, shellQuoted(device))) },
        confirmButton = { TextButton(onClick = onConfirm) { Text(stringResource(R.string.unpair)) } },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.unpair_cancel)) } },
    )
}

@Composable
private fun Failure(
    state: SessionsUiState.Failed,
    onRetry: () -> Unit,
) {
    // Scrollable, so pulling to refresh works here too.
    LazyColumn(
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(24.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        item { Text(problemText(state.problem), color = MaterialTheme.colorScheme.error) }
        item {
            Button(onClick = onRetry, enabled = !state.retrying) { Text(stringResource(R.string.sessions_retry)) }
        }
    }
}

/** The list's text: monospace, as in the terminal. */
private val Mono = TextStyle(fontFamily = FontFamily.Monospace, fontSize = 14.sp, lineHeight = 20.sp)

/** How far the sessions go in under their machine, and a pane's title under its window. */
private const val INDENT = "  "

/**
 * How far each level of the tree goes in: one character, not the sidebar's
 * two, so a bee's bee still has room on a phone.
 */
private const val LEVEL = " "

@Composable
private fun SessionList(
    shown: SessionsUiState.Shown,
    actions: SessionsActions,
) {
    val working =
        shown.state.machines.any { machine ->
            machine.sessions.any { session -> session.panes.any { it.agent == AgentState.WORKING } }
        }
    val frame = rememberSpinnerFrame(working)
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
        shown.state.machines.forEachIndexed { i, machine ->
            machine(machine, home = i == 0, shown.folds, actions, frame::value)
        }
    }
}

/** A machine's heading, and while it is open its sessions and its closed group. */
private fun LazyListScope.machine(
    machine: Machine,
    home: Boolean,
    folds: Map<String, Boolean>,
    actions: SessionsActions,
    frame: () -> Int,
) {
    val (key, starts) = Folds.machine(machine)
    val open = folds[key] ?: starts
    item(key = key, contentType = "machine") {
        MachineHeading(machine, home, open) { actions.fold(key, !open) }
    }
    if (!open) return
    for (session in machine.sessions) {
        item(key = "session:${session.host}:${session.name}", contentType = "session") {
            SessionRows(session, frame) { pane, label ->
                actions.open(PaneAddress(session.host, session.name, pane.id), label)
            }
        }
    }
    if (machine.closed.isNotEmpty()) closed(machine, folds, actions)
}

/** The machine's closed and stopped sessions, in a group of their own at its bottom. */
private fun LazyListScope.closed(
    machine: Machine,
    folds: Map<String, Boolean>,
    actions: SessionsActions,
) {
    val (closedKey, closedStarts) = Folds.closed(machine)
    val closedOpen = folds[closedKey] ?: closedStarts
    item(key = closedKey, contentType = "closed") {
        Fold(
            text = stringResource(R.string.sessions_closed, machine.closed.size),
            open = closedOpen,
            look = FoldLook(Honey.muted, indent = INDENT),
        ) { actions.fold(closedKey, !closedOpen) }
    }
    if (!closedOpen) return
    for (session in machine.closed) {
        item(key = "closed:${session.host}:${session.name}", contentType = "dormant") {
            DormantRow(session)
        }
    }
}

@Composable
private fun MachineHeading(
    machine: Machine,
    home: Boolean,
    open: Boolean,
    onToggle: () -> Unit,
) {
    val off = machine.problem != null
    val note =
        when {
            machine.problem == OFFLINE -> stringResource(R.string.sessions_off)
            machine.problem != null -> machine.problem
            machine.sessions.isEmpty() -> stringResource(R.string.sessions_none)
            else -> null
        }
    Fold(
        text = (if (home) Glyphs.HOME else Glyphs.AWAY) + " " + machine.name,
        open = open,
        look = FoldLook(if (off) Honey.muted else Honey.cyan, bold = !off),
        note = note,
        onToggle = onToggle,
    )
}

/** What `short_problem` calls a machine that does not answer. */
private const val OFFLINE = "offline"

/** How a [Fold] heading looks: its colour, its weight, how far it is indented. */
private data class FoldLook(
    val color: Color,
    val bold: Boolean = false,
    val indent: String = "",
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
        modifier =
            Modifier.fillMaxWidth().clearAndSetSemantics {
                contentDescription = listOfNotNull(text, note).joinToString(", ")
                stateDescription = said
            },
    ) {
        Row(Modifier.padding(horizontal = 12.dp, vertical = 6.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(
                look.indent + (if (open) Glyphs.OPEN else Glyphs.SHUT) + " " + text,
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
 * A session as the sidebar draws it — under its keeper with the arrow, ⚑ for
 * a keeper, `?N` for its questions, its agents' dots on the right — then a line
 * per pane as the sidebar's agents section draws them.
 */
@Composable
private fun SessionRows(
    session: Session,
    frame: () -> Int,
    onOpen: (Pane, String) -> Unit,
) {
    val depth = session.depth.toInt()
    val lead = INDENT + if (depth > 0) LEVEL.repeat(depth - 1) + Glyphs.UNDER + " " else ""
    val first = session.panes.firstOrNull { it.agent != null } ?: session.panes.firstOrNull()
    val firstLabel = first?.let { stringResource(R.string.pane_label, it.program, session.name) }
    Column(Modifier.fillMaxWidth()) {
        Surface(
            onClick = { if (first != null && firstLabel != null) onOpen(first, firstLabel) },
            enabled = first != null,
            modifier = Modifier.fillMaxWidth(),
        ) {
            Row(Modifier.padding(horizontal = 12.dp, vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(
                    buildAnnotatedString {
                        append(lead)
                        withStyle(SpanStyle(color = Honey.accent)) {
                            if (session.keeper) append(Glyphs.KEEPER + " ")
                            if (session.questions > 0u) append("?${session.questions} ")
                        }
                        withStyle(SpanStyle(fontWeight = FontWeight.Bold)) { append(session.name) }
                        session.elsewhere?.let { withStyle(SpanStyle(color = Honey.muted)) { append(" · $it") } }
                    },
                    style = Mono,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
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
        }
        session.by?.let {
            Text(
                lead.replace(Glyphs.UNDER, " ") + LEVEL + it,
                style = Mono,
                color = Honey.muted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.padding(horizontal = 12.dp),
            )
        }
        // A pane one character in from its session's name.
        val inset = lead.replace(Glyphs.UNDER, " ") + LEVEL
        for (pane in session.panes) {
            val label = stringResource(R.string.pane_label, pane.program, session.name)
            PaneRow(pane, inset, frame) { onOpen(pane, label) }
        }
    }
}

/**
 * A pane, as the sidebar's agents section draws an agent: its state, its
 * window's number in the window's colour, the window's name, the program,
 * and how long; what it says it does underneath.
 */
@Composable
private fun PaneRow(
    pane: Pane,
    inset: String,
    frame: () -> Int,
    onClick: () -> Unit,
) {
    val agent = pane.agent
    val look = agent?.let { Glyphs.look(it) }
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
    Surface(
        onClick = onClick,
        modifier = Modifier.fillMaxWidth().clearAndSetSemantics { contentDescription = said },
    ) {
        Column(Modifier.padding(horizontal = 12.dp, vertical = 2.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(inset, style = Mono)
                when {
                    look == null -> Text(" ", style = Mono)
                    agent == AgentState.WORKING -> Spinner(frame, Mono.merge(look.style))
                    else -> Text(look.glyph, style = Mono.merge(look.style))
                }
                Text(
                    buildAnnotatedString {
                        append(" ")
                        withStyle(SpanStyle(color = Honey.window(pane.window.toInt()))) {
                            append("${pane.window} ")
                            if (pane.dir.isNotEmpty()) append("${pane.dir} › ")
                        }
                        withStyle(look?.style ?: SpanStyle()) { append(pane.program) }
                    },
                    style = Mono,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                if (agent != null) Text(age(pane.since.toLong()), style = Mono, color = Honey.muted)
            }
            if (pane.title.isNotEmpty()) {
                Text(
                    withSymbols(inset + INDENT + pane.title),
                    style = Mono,
                    color = Honey.muted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}

/** A stopped or closed session: dim, with which, not to open from here. */
@Composable
private fun DormantRow(session: Session) {
    Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 4.dp)) {
        Text(
            INDENT + Glyphs.DORMANT + " " + session.name,
            style = Mono,
            color = Honey.muted,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        session.dormant?.let { Text(it, style = Mono, color = Honey.muted) }
    }
}

/** What a screen reader says for a state. */
@get:StringRes
private val AgentState.label: Int
    get() =
        when (this) {
            AgentState.WORKING -> R.string.agent_working
            AgentState.BLOCKED -> R.string.agent_blocked
            AgentState.IDLE -> R.string.agent_idle
            AgentState.DONE -> R.string.agent_done
            AgentState.FAILED -> R.string.agent_failed
        }
