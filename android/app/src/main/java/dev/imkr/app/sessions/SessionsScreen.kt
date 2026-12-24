package dev.imkr.app.sessions

import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material3.Badge
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilterChipDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.VerticalDivider
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import dev.imkr.app.R
import dev.imkr.app.ui.BAR_HEIGHT
import dev.imkr.app.ui.BarButton
import dev.imkr.app.ui.Honey
import dev.imkr.app.ui.problemText

/**
 * The sessions on the paired machine and on the machines it reaches, as
 * imkr's sidebar lists them, under [bar]; over them the filter that leaves
 * only those that wait for the person, and one machine's ([FilterChips]).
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
                    BarButton(R.drawable.ic_add, stringResource(R.string.start_title), onClick = actions::newSession)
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
                    Column(Modifier.fillMaxSize()) {
                        FilterChips(state, actions::filter)
                        SessionList(state, actions)
                    }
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

/**
 * The list's filters, in one row that scrolls sideways: "Needs me", which
 * shows only the sessions that wait for the person, with how many there are
 * in red as a blocked agent; and with more than one machine, All and each
 * machine by name, one chosen. Each works on its own and both together.
 */
@Composable
private fun FilterChips(
    state: SessionsUiState.Shown,
    onChange: (ListFilter) -> Unit,
) {
    val filter = state.filter
    val machines = state.state.machines
    val chosen = chosenMachine(state.state, filter)
    val count = remember(state.state, chosen) { waitingIn(onMachine(state.state, filter)).size }
    Row(
        Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(horizontal = 12.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        val said = pluralStringResource(R.plurals.sessions_needs_me_said, count, count)
        FilterChip(
            selected = filter.needsMe,
            onClick = { onChange(filter.copy(needsMe = !filter.needsMe)) },
            label = { Text(stringResource(R.string.sessions_needs_me)) },
            leadingIcon =
                if (count > 0) {
                    { Badge(containerColor = Honey.danger, contentColor = Honey.onAccent) { Text("$count") } }
                } else {
                    null
                },
            colors = chipColors(),
            modifier = Modifier.semantics { contentDescription = said },
        )
        if (machines.size > 1) {
            VerticalDivider(Modifier.height(DIVIDER))
            MachineChip(stringResource(R.string.sessions_all_machines), chosen == null) {
                onChange(filter.copy(machine = null))
            }
            for (machine in machines) {
                MachineChip(machine.name, chosen == machine.name) { onChange(filter.copy(machine = machine.name)) }
            }
        }
    }
}

/** A machine to show alone, or All: one of them is [selected]. */
@Composable
private fun MachineChip(
    name: String,
    selected: Boolean,
    onClick: () -> Unit,
) {
    FilterChip(selected = selected, onClick = onClick, label = { Text(name) }, colors = chipColors())
}

@Composable
private fun chipColors() = FilterChipDefaults.filterChipColors(selectedContainerColor = Honey.subtle)

/** The line between "Needs me" and the machines: as high as a chip's text. */
private val DIVIDER = 20.dp
