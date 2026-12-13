package dev.imkr.app.sessions

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import dev.imkr.app.R
import dev.imkr.app.ui.BAR_HEIGHT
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
    // Renamed on the machine, the phone is listed under its new name: the one the settings name.
    val device = (state as? SessionsUiState.Shown)?.state?.device ?: bar.device
    Scaffold(
        modifier = modifier,
        topBar = {
            TopAppBar(
                title = { Text(bar.machine) },
                expandedHeight = BAR_HEIGHT,
                actions = {
                    BarButton(R.drawable.ic_add, stringResource(R.string.start_title), actions::newSession)
                    BarButton(R.drawable.ic_settings, stringResource(R.string.settings)) { actions.settings(device) }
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
