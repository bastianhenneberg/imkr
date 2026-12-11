package dev.imkr.app.sessions

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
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
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import dev.imkr.app.R
import dev.imkr.app.ui.BarButton
import dev.imkr.app.ui.problemText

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
