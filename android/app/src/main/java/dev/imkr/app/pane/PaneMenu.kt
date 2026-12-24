package dev.imkr.app.pane

import androidx.compose.foundation.layout.Box
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import dev.imkr.app.R
import dev.imkr.app.ui.Glyphs
import dev.imkr.app.ui.MENU_SYMBOL
import dev.imkr.app.ui.Symbol
import dev.imkr.app.ui.Tipped
import uniffi.imkr_mobile.CloseTarget
import uniffi.imkr_mobile.PaneSplit
import uniffi.imkr_mobile.Session

/**
 * The pane's ⋮ menu: a keeper's answers, a shell beside or below it or in a new window, and
 * closing the pane or its window, which [onAsk] asks about first. Only once
 * its session is known, and not while a change is on its way ([enabled]).
 */
@Composable
internal fun PaneMenu(
    heading: PaneHeading,
    onAnswers: () -> Unit,
    onSplit: (PaneSplit) -> Unit,
    onAsk: (CloseTarget) -> Unit,
) {
    val session = heading.session ?: return
    val window = session.panes.firstOrNull { it.id == heading.pane }?.window ?: return
    var open by remember { mutableStateOf(false) }
    val label = stringResource(R.string.pane_more)
    Box {
        Tipped(label) {
            IconButton(onClick = { open = true }, enabled = !heading.change.changing) {
                Icon(painterResource(R.drawable.ic_more), contentDescription = label)
            }
        }
        DropdownMenu(expanded = open, onDismissRequest = { open = false }) {
            val item = @Composable { text: Int, icon: @Composable () -> Unit, onClick: () -> Unit ->
                DropdownMenuItem(
                    text = { Text(stringResource(text)) },
                    leadingIcon = icon,
                    onClick = {
                        open = false
                        onClick()
                    },
                )
            }
            val drawn = { icon: Int -> @Composable { Icon(painterResource(icon), contentDescription = null) } }
            if (session.keeper) {
                item(R.string.answers, drawn(R.drawable.ic_answers), onAnswers)
                HorizontalDivider()
            }
            item(R.string.pane_split_beside, drawn(R.drawable.ic_pane_next)) { onSplit(PaneSplit.BESIDE) }
            item(R.string.pane_split_below, drawn(R.drawable.ic_key_down)) { onSplit(PaneSplit.BELOW) }
            // The sidebar's window symbol, as on a window's row.
            val windowSymbol = @Composable { Symbol(Glyphs.WINDOW, LocalContentColor.current, size = MENU_SYMBOL) }
            item(R.string.pane_new_window, windowSymbol) { onSplit(PaneSplit.WINDOW) }
            HorizontalDivider()
            item(R.string.pane_close, drawn(R.drawable.ic_close)) { onAsk(CloseTarget.Pane(heading.pane)) }
            item(R.string.pane_close_window, drawn(R.drawable.ic_close)) { onAsk(CloseTarget.Window(window)) }
        }
    }
}

/**
 * What closing [asked] in [session] closes: the session itself when it is
 * its last pane or last window, which the machine would refuse to close alone.
 */
fun closing(
    session: Session,
    asked: CloseTarget,
): CloseTarget {
    val last =
        when (asked) {
            is CloseTarget.Pane -> session.panes.size <= 1
            is CloseTarget.Window -> session.panes.distinctBy { it.window }.size <= 1
            CloseTarget.Session -> true
        }
    return if (last) CloseTarget.Session else asked
}

/**
 * Asks before [target] of [session] closes, naming it and what runs there: a
 * pane's program, the agents in a window or the session. The last pane or
 * window is offered as closing the session, by its name.
 */
@Composable
internal fun CloseDialog(
    session: Session,
    target: CloseTarget,
    onDismiss: () -> Unit,
    onClose: (CloseTarget) -> Unit,
) {
    val panes =
        when (target) {
            is CloseTarget.Pane -> session.panes.filter { it.id == target.pane }
            is CloseTarget.Window -> session.panes.filter { it.window == target.window }
            CloseTarget.Session -> session.panes
        }
    val agents = panes.filter { it.agent != null }.joinToString { it.program }
    val title =
        when (target) {
            is CloseTarget.Pane -> stringResource(R.string.pane_close_title, panes.firstOrNull()?.program.orEmpty())
            is CloseTarget.Window -> stringResource(R.string.pane_close_window_title, target.window.toInt())
            CloseTarget.Session -> stringResource(R.string.sessions_close_title, session.name)
        }
    val ends =
        when {
            agents.isNotEmpty() -> stringResource(R.string.pane_close_agents, agents)
            target == CloseTarget.Session -> stringResource(R.string.sessions_close_ends)
            else -> stringResource(R.string.pane_close_ends)
        }
    val last = target == CloseTarget.Session
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(title) },
        text = { Text(if (last) stringResource(R.string.pane_close_last, ends) else ends) },
        confirmButton = {
            TextButton(onClick = { onClose(target) }) {
                Text(stringResource(if (last) R.string.sessions_close_confirm else R.string.pane_close_confirm))
            }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.dialog_cancel)) } },
    )
}
