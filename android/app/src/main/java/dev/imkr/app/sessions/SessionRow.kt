package dev.imkr.app.sessions

import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LocalContentColor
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
import androidx.compose.ui.input.pointer.pointerInput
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
import dev.imkr.app.ui.BarButton
import dev.imkr.app.ui.Glyphs
import dev.imkr.app.ui.Honey
import dev.imkr.app.ui.MENU_SYMBOL
import dev.imkr.app.ui.Symbol
import dev.imkr.app.ui.appendWithSymbols
import uniffi.imkr_mobile.Session

/**
 * How wide a session's fold button is drawn: its arrow and little room
 * around it, so the session's symbol is near.
 */
private val FOLD_WIDTH = 32.dp

/**
 * The space above a machine's session after an open one: about the
 * sidebar's empty row, so an open keeper with its bees stands apart from
 * the next session.
 */
internal val GAP = 16.dp

/** The size of the answers button's bubble: a letter of the name high. */
private val ANSWERS = 16.dp

/** How far from its arrow's middle the line of a session's fold button stops and starts. */
private val ARROW_REACH = 7.dp

/**
 * A session as the sidebar draws it — `?N` for a keeper's questions, its
 * agents' dots on the right, a button for its answers behind its name — behind an arrow that opens and shuts its panes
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
        row.gapLines?.let { Gap(it, look) }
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
                SessionName(session, Modifier.weight(1f)) {
                    if (session.keeper && look.answers) {
                        val said = stringResource(R.string.answers_title, session.name)
                        BarButton(R.drawable.ic_answers, said, ANSWERS, Honey.keeper) {
                            actions.answers(session.host, session.name)
                        }
                    }
                }
                HiddenMarks(row.hidden, onOpen = { actions.fold(Folds.session(session).first, true) })
            }
        }
        ByLine(row, look)
    }
}

/**
 * The empty space above a machine's session after an open one, as the
 * sidebar's empty row: [GAP] high, the lines above passing through it. A tap
 * in it does nothing, as a click on the sidebar's: it takes the tap itself,
 * else the row above or the session below would, as the nearest small
 * target (see [NESTED_ROW]), and open what the finger was not on.
 */
@Composable
private fun Gap(
    lines: Lines,
    look: TreeLook,
) {
    Box(
        Modifier
            .fillMaxWidth()
            .height(GAP)
            .treeLines(lines, look)
            .pointerInput(Unit) { detectTapGestures() },
    )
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
            leadingIcon = { Symbol(Glyphs.LATER, LocalContentColor.current, size = MENU_SYMBOL) },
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

/** The colour of a session's symbol: the keeper's honey for a keeper's hive and a bee's bee, else the text's. */
internal fun kindTone(kind: Kind): Color =
    when (kind) {
        Kind.Keeper, Kind.Bee -> Honey.keeper
        Kind.Session -> Honey.text
    }

/**
 * One symbol for what the session is — a hive for a keeper, a bee for a
 * session another one started, else a terminal — then the name in bold. A
 * keeper's hive and name and a bee's bee are in honey, a bee's name is in the
 * text's colour, as the app always drew them. [behind] comes right after
 * the name; a long name is cut, not that. Then its agents' dots.
 */
@Composable
private fun SessionName(
    session: Session,
    modifier: Modifier,
    behind: @Composable () -> Unit,
) {
    when (kindOf(session)) {
        // The sidebar's bee (`md-bee`), drawn from the same font: Material has none.
        Kind.Bee -> {
            val said = stringResource(R.string.sessions_bee)
            Symbol(
                Glyphs.BEE,
                kindTone(Kind.Bee),
                Modifier.padding(end = 6.dp).width(ICON).semantics { contentDescription = said },
            )
        }

        Kind.Keeper, Kind.Session -> {
            val keeper = session.keeper
            val said = stringResource(if (keeper) R.string.sessions_keeper else R.string.sessions_kind)
            Symbol(
                if (keeper) Glyphs.KEEPER else Glyphs.SESSION,
                kindTone(kindOf(session)),
                Modifier.padding(end = 6.dp).width(ICON).semantics { contentDescription = said },
            )
        }
    }
    Row(modifier, verticalAlignment = Alignment.CenterVertically) {
        Text(
            buildAnnotatedString {
                val tone = if (session.keeper) Honey.keeper else Color.Unspecified
                withStyle(SpanStyle(color = tone, fontWeight = FontWeight.Bold)) { append(session.name) }
                session.elsewhere?.let { withStyle(SpanStyle(color = Honey.muted)) { append(" · $it") } }
            },
            style = Mono,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f, fill = false),
        )
        behind()
    }
    session.later?.let { later ->
        val said = stringResource(R.string.sessions_later_said, later.by)
        Symbol(Glyphs.LATER, Honey.cyan, Modifier.padding(horizontal = 6.dp).semantics { contentDescription = said })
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
