package dev.imkr.app.sessions

import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import dev.imkr.app.R
import dev.imkr.app.pane.PaneAddress
import dev.imkr.app.ui.Glyphs
import dev.imkr.app.ui.Honey
import dev.imkr.app.ui.SymbolsFont
import dev.imkr.app.ui.appendWithSymbols
import uniffi.imkr_mobile.Session

/**
 * How wide a session's fold button is drawn: its arrow and little room
 * around it, so the session's symbol is near.
 */
private val FOLD_WIDTH = 32.dp

/** The "later at the computer" mark after a session's name: smaller than its symbol, a mark on it. */
private val LATER_ICON = 14.dp

/** How far from its arrow's middle the line of a session's fold button stops and starts. */
private val ARROW_REACH = 7.dp

/**
 * A session as the sidebar draws it — `?N` for a keeper's questions, its
 * agents' dots on the right — behind an arrow that opens and shuts its panes
 * and bees. A tap on the row opens its first agent's pane; a long press offers
 * to mark it "later at the computer", or to take that mark off, and to close
 * it, asked first.
 */
@Composable
internal fun SessionRow(
    row: Row.SessionRow,
    look: TreeLook,
    actions: SessionsActions,
) {
    val session = row.session
    val first = session.panes.firstOrNull { it.agent != null } ?: session.panes.firstOrNull()
    val firstLabel = first?.let { stringResource(R.string.pane_label, it.program, session.name) }
    var menu by remember { mutableStateOf(false) }
    val laterLabel = stringResource(if (session.later == null) R.string.sessions_later else R.string.sessions_later_off)
    Column(Modifier.fillMaxWidth()) {
        Surface(
            color = Color.Transparent,
            modifier =
                Modifier
                    .fillMaxWidth()
                    .combinedClickable(
                        onClickLabel = firstLabel,
                        onLongClickLabel = laterLabel,
                        onLongClick = { menu = true },
                        onClick = {
                            if (first != null && firstLabel != null) {
                                actions.open(PaneAddress(session.host, session.name, first.id), firstLabel)
                            }
                        },
                    ).treeLines(row.lines, look, reach = ARROW_REACH, drop = ARROW_REACH),
        ) {
            SessionMenu(session, menu, laterLabel, onDismiss = { menu = false }, actions)
            Row(
                Modifier
                    .padding(
                        start = (look.centre(row.lines.column + 1) - FOLD_WIDTH / 2).coerceAtLeast(0.dp),
                        end = EDGE,
                    ),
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
                HiddenMarks(row.hidden, onOpen = { actions.fold(Folds.session(session).first, true) })
            }
        }
        ByLine(row, look)
    }
}

/** Who opened the session, under it, when the machine says. */
@Composable
private fun ByLine(
    row: Row.SessionRow,
    look: TreeLook,
) {
    val by = row.session.by
    val lines = row.byLines
    if (by == null || lines == null) return
    Text(
        by,
        style = Mono,
        color = Honey.muted,
        maxLines = 1,
        overflow = TextOverflow.Ellipsis,
        modifier =
            Modifier
                .fillMaxWidth()
                .treeLines(lines, look)
                .padding(start = look.textStart(lines), end = EDGE),
    )
}

/**
 * The long press's menu: [laterLabel], which marks or unmarks the session,
 * and closing it, asked first.
 */
@Composable
private fun SessionMenu(
    session: Session,
    open: Boolean,
    laterLabel: String,
    onDismiss: () -> Unit,
    actions: SessionsActions,
) {
    var closing by remember { mutableStateOf(false) }
    DropdownMenu(expanded = open, onDismissRequest = onDismiss) {
        DropdownMenuItem(
            text = { Text(laterLabel) },
            leadingIcon = { Icon(painterResource(R.drawable.ic_later), contentDescription = null) },
            onClick = {
                onDismiss()
                actions.later(session, session.later == null)
            },
        )
        DropdownMenuItem(
            text = { Text(stringResource(R.string.sessions_close)) },
            leadingIcon = { Icon(painterResource(R.drawable.ic_close), contentDescription = null) },
            onClick = {
                onDismiss()
                closing = true
            },
        )
    }
    if (closing) {
        CloseSessionDialog(session, onDismiss = { closing = false }) {
            closing = false
            actions.close(session)
        }
    }
}

/**
 * Asks before [session] is closed, by its name: every program in it ends,
 * and an agent that runs there is named.
 */
@Composable
internal fun CloseSessionDialog(
    session: Session,
    onDismiss: () -> Unit,
    onClose: () -> Unit,
) {
    val agents = session.panes.filter { it.agent != null }.map { it.program }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(R.string.sessions_close_title, session.name)) },
        text = {
            Text(
                if (agents.isEmpty()) {
                    stringResource(R.string.sessions_close_ends)
                } else {
                    pluralStringResource(R.plurals.sessions_close_agents, agents.size, agents.joinToString())
                },
            )
        },
        confirmButton = { TextButton(onClick = onClose) { Text(stringResource(R.string.sessions_close_confirm)) } },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.dialog_cancel)) } },
    )
}

/**
 * One symbol for what the session is — a hive for a keeper, a bee for a
 * session another one started, else a terminal — the name in bold (a
 * keeper's in its symbol's honey), then its agents' dots.
 */
@Composable
private fun SessionName(
    session: Session,
    modifier: Modifier,
) {
    val tint = if (session.keeper || session.depth > 0u) Honey.accent else Honey.text
    when (kindOf(session)) {
        // The sidebar's bee (`md-bee`), drawn from the same font: Material has none.
        Kind.Bee -> {
            val said = stringResource(R.string.sessions_bee)
            Text(
                Glyphs.BEE,
                color = tint,
                fontFamily = SymbolsFont,
                fontSize = with(LocalDensity.current) { ICON.toSp() },
                modifier = Modifier.padding(end = 6.dp).semantics { contentDescription = said },
            )
        }

        Kind.Keeper, Kind.Session -> {
            val keeper = session.keeper
            Icon(
                painterResource(if (keeper) R.drawable.ic_keeper else R.drawable.ic_session),
                contentDescription = stringResource(if (keeper) R.string.sessions_keeper else R.string.sessions_kind),
                tint = tint,
                modifier = Modifier.padding(end = 6.dp).size(ICON),
            )
        }
    }
    Text(
        buildAnnotatedString {
            val tone = if (session.keeper) Honey.accent else Color.Unspecified
            withStyle(SpanStyle(color = tone, fontWeight = FontWeight.Bold)) { append(session.name) }
            session.elsewhere?.let { withStyle(SpanStyle(color = Honey.muted)) { append(" · $it") } }
        },
        style = Mono,
        maxLines = 1,
        overflow = TextOverflow.Ellipsis,
        modifier = modifier,
    )
    session.later?.let { later ->
        Icon(
            painterResource(R.drawable.ic_later),
            contentDescription = stringResource(R.string.sessions_later_said, later.by),
            tint = Honey.cyan,
            modifier = Modifier.padding(horizontal = 6.dp).size(LATER_ICON),
        )
    }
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

/** The arrow that opens and shuts a session's panes and bees: [FOLD_WIDTH] wide, a 48 dp touch target. */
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
            Modifier.size(FOLD_WIDTH, ROW).semantics {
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
