package dev.imkr.app.sessions

import androidx.compose.foundation.clickable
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
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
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
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.imkr.app.R
import dev.imkr.app.pane.PaneAddress
import dev.imkr.app.ui.problemText
import uniffi.imkr_mobile.Pane
import uniffi.imkr_mobile.Session

/**
 * The sessions on the paired [machine] and on the machines it reaches;
 * [device] is the name the machine knows this phone by.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SessionsScreen(
    machine: String,
    device: String,
    state: SessionsUiState,
    actions: SessionsActions,
    modifier: Modifier = Modifier,
) {
    var asking by rememberSaveable { mutableStateOf(false) }
    if (asking) {
        Unpair(machine, device, onConfirm = actions::unpair, onDismiss = { asking = false })
    }
    Scaffold(
        modifier = modifier,
        topBar = {
            TopAppBar(
                title = { Text(machine) },
                actions = { TextButton(onClick = { asking = true }) { Text(stringResource(R.string.unpair)) } },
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
                    SessionList(state, actions::open)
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

@Composable
private fun SessionList(
    shown: SessionsUiState.Shown,
    onOpen: (PaneAddress, String) -> Unit,
) {
    LazyColumn(
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        shown.problem?.let { problem ->
            item(key = "problem") {
                Text(
                    stringResource(R.string.sessions_stale, problemText(problem)),
                    color = MaterialTheme.colorScheme.error,
                )
            }
        }
        machine(null, shown.state.machine, shown.state.sessions, onOpen)
        for (host in shown.state.hosts) {
            machine(host.host, host.host, host.sessions, onOpen)
        }
    }
}

/** A machine's heading and its sessions; [host] is `null` for the paired machine itself. */
private fun LazyListScope.machine(
    host: String?,
    name: String,
    sessions: List<Session>,
    onOpen: (PaneAddress, String) -> Unit,
) {
    item(key = "machine:$host") {
        Text(name, style = MaterialTheme.typography.titleMedium, modifier = Modifier.padding(top = 8.dp))
    }
    if (sessions.isEmpty()) {
        item(key = "empty:$host") { Text(stringResource(R.string.sessions_none)) }
    }
    items(sessions, key = { "session:$host:${it.name}" }) { session ->
        SessionCard(session) { pane, label -> onOpen(PaneAddress(host, session.name, pane.id), label) }
    }
}

@Composable
private fun SessionCard(
    session: Session,
    onOpen: (Pane, String) -> Unit,
) {
    Card(modifier = Modifier.fillMaxWidth()) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(session.name, style = MaterialTheme.typography.titleSmall)
                session.dormant?.let {
                    Text(
                        stringResource(R.string.sessions_dormant, it),
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.outline,
                    )
                }
            }
            for (pane in session.panes) {
                val label = stringResource(R.string.pane_label, pane.program, session.name)
                PaneRow(pane, onClick = { onOpen(pane, label) })
            }
        }
    }
}

@Composable
private fun PaneRow(
    pane: Pane,
    onClick: () -> Unit,
) {
    Row(
        modifier = Modifier.fillMaxWidth().clickable(onClick = onClick).padding(vertical = 4.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f)) {
            Text(
                stringResource(R.string.sessions_pane, pane.program, pane.dir),
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            if (pane.title.isNotEmpty()) {
                Text(
                    pane.title,
                    style = MaterialTheme.typography.bodySmall,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        AgentState.of(pane.state)?.let { agent ->
            Column(horizontalAlignment = Alignment.End) {
                AgentMark(agent)
                Text(since(pane.since.toLong()), style = MaterialTheme.typography.bodySmall)
            }
        }
    }
}

/** How long a state has lasted, in its largest whole unit. */
@Composable
private fun since(seconds: Long): String =
    when {
        seconds < SECONDS_PER_MINUTE -> {
            pluralStringResource(R.plurals.since_seconds, seconds.toInt(), seconds)
        }

        seconds < SECONDS_PER_HOUR -> {
            val minutes = seconds / SECONDS_PER_MINUTE
            pluralStringResource(R.plurals.since_minutes, minutes.toInt(), minutes)
        }

        else -> {
            val hours = seconds / SECONDS_PER_HOUR
            pluralStringResource(R.plurals.since_hours, hours.toInt(), hours)
        }
    }

private const val SECONDS_PER_MINUTE = 60L
private const val SECONDS_PER_HOUR = 3600L
