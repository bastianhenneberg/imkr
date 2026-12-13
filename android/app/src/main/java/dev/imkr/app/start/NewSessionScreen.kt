package dev.imkr.app.start

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.imkr.app.R
import dev.imkr.app.ui.BAR_HEIGHT
import dev.imkr.app.ui.problemText
import uniffi.imkr_mobile.SessionStarts

/**
 * A new session: the machine, the folder (browsed from the home), the agent
 * or a shell, a name and a first message for the agent, both optional.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun NewSessionScreen(
    state: NewSessionUiState,
    name: TextFieldState,
    message: TextFieldState,
    actions: NewSessionActions,
    modifier: Modifier = Modifier,
) {
    Scaffold(
        modifier = modifier.imePadding(),
        topBar = {
            TopAppBar(
                title = { Text(stringResource(R.string.start_title)) },
                expandedHeight = BAR_HEIGHT,
                navigationIcon = {
                    IconButton(onClick = actions::back) {
                        val back = stringResource(R.string.pane_back)
                        Icon(painterResource(R.drawable.ic_back), contentDescription = back)
                    }
                },
            )
        },
        bottomBar = { StartBar(state, actions::start) },
    ) { padding ->
        LazyColumn(
            modifier = Modifier.fillMaxSize().padding(padding),
            contentPadding = PaddingValues(16.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            item(key = "machines") { Machines(state, actions::choose) }
            item(key = "starts") { Starts(state.starts, actions::starts) }
            item(key = "fields") { Fields(state, name, message) }
            item(key = "dir") { Folder(state, actions) }
            folders(state, actions::into)
        }
    }
}

/** The folders in the one shown, while they are read, or why they cannot be. */
private fun LazyListScope.folders(
    state: NewSessionUiState,
    onOpen: (String) -> Unit,
) {
    val folders = state.folders
    val problem = state.foldersProblem
    when {
        folders == null -> item(key = "reading") { CircularProgressIndicator(Modifier.padding(8.dp)) }
        problem != null -> item(key = "folders-problem") { Problem(problemText(problem)) }
        folders.isEmpty() -> item(key = "no-folders") { Text(stringResource(R.string.start_no_folders)) }
        else -> items(folders, key = { "folder:$it" }) { FolderRow(it) { onOpen(it) } }
    }
}

/** The name, the folder's to begin with, and the agent's first message (not for a shell). */
@Composable
private fun Fields(
    state: NewSessionUiState,
    name: TextFieldState,
    message: TextFieldState,
) {
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        OutlinedTextField(
            state = name,
            label = { Text(stringResource(R.string.start_name)) },
            placeholder = { Text(state.folderName) },
            lineLimits = TextFieldLineLimits.SingleLine,
            enabled = !state.starting,
            modifier = Modifier.fillMaxWidth(),
        )
        if (state.starts == SessionStarts.AGENT) {
            OutlinedTextField(
                state = message,
                label = { Text(stringResource(R.string.start_message)) },
                lineLimits = TextFieldLineLimits.MultiLine(minHeightInLines = 2, maxHeightInLines = MESSAGE_LINES),
                enabled = !state.starting,
                modifier = Modifier.fillMaxWidth(),
            )
        }
    }
}

/** The machines that answer, the chosen one selected. */
@Composable
private fun Machines(
    state: NewSessionUiState,
    onChoose: (String?) -> Unit,
) {
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text(stringResource(R.string.start_machine), style = MaterialTheme.typography.labelLarge)
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            for (place in state.machines) {
                FilterChip(
                    selected = place.host == state.host,
                    onClick = { onChoose(place.host) },
                    enabled = !state.starting,
                    label = { Text(place.name) },
                )
            }
        }
    }
}

/** The agent, as `imkr spawn` starts one, or a shell. */
@Composable
private fun Starts(
    starts: SessionStarts,
    onStarts: (SessionStarts) -> Unit,
) {
    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        FilterChip(
            selected = starts == SessionStarts.AGENT,
            onClick = { onStarts(SessionStarts.AGENT) },
            label = { Text(stringResource(R.string.start_agent)) },
        )
        FilterChip(
            selected = starts == SessionStarts.SHELL,
            onClick = { onStarts(SessionStarts.SHELL) },
            label = { Text(stringResource(R.string.start_shell)) },
        )
    }
}

/** The folder chosen, with the way up and home. */
@Composable
private fun Folder(
    state: NewSessionUiState,
    actions: NewSessionActions,
) {
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text(stringResource(R.string.start_folder), style = MaterialTheme.typography.labelLarge)
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(
                state.dir,
                style = MaterialTheme.typography.bodyLarge,
                maxLines = 1,
                overflow = TextOverflow.StartEllipsis,
                modifier = Modifier.weight(1f),
            )
            TextButton(onClick = actions::up, enabled = state.canGoUp && !state.starting) {
                Text(stringResource(R.string.start_up))
            }
            TextButton(onClick = actions::home, enabled = state.dir != HOME && !state.starting) {
                Text(stringResource(R.string.start_home))
            }
        }
    }
}

@Composable
private fun FolderRow(
    folder: String,
    onOpen: () -> Unit,
) {
    Row(
        Modifier.fillMaxWidth().clickable(onClick = onOpen).padding(vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Icon(painterResource(R.drawable.ic_folder), contentDescription = null)
        Text(folder, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

/** Start, in the folder shown; while the machine starts it, what it waits for; why it did not. */
@Composable
private fun StartBar(
    state: NewSessionUiState,
    onStart: () -> Unit,
) {
    Column(
        Modifier.fillMaxWidth().padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        state.problem?.let { Problem(problemText(it)) }
        if (state.starting) {
            Text(
                stringResource(
                    if (state.starts == SessionStarts.AGENT) R.string.start_waiting_agent else R.string.start_waiting,
                ),
                style = MaterialTheme.typography.bodySmall,
            )
        }
        Button(
            onClick = onStart,
            enabled = !state.starting && state.foldersProblem == null && state.machines.isNotEmpty(),
            modifier = Modifier.fillMaxWidth(),
        ) {
            Text(stringResource(R.string.start_start, state.dir))
        }
    }
}

@Composable
private fun Problem(text: String) {
    Text(text, color = MaterialTheme.colorScheme.error)
}

/** How high the first message's field grows before it scrolls. */
private const val MESSAGE_LINES = 6
