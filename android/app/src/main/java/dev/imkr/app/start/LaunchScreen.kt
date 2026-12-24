package dev.imkr.app.start

import android.os.SystemClock
import android.text.format.DateUtils
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import dev.imkr.app.R
import dev.imkr.app.core.Answer
import dev.imkr.app.ui.problemText
import kotlinx.coroutines.delay
import uniffi.imkr_mobile.SessionStarts

/**
 * While the machine starts a session: which one, where, for how long now,
 * and the way on without waiting ([onLeave]).
 */
@Composable
fun LaunchScreen(
    launch: Launch,
    onLeave: () -> Unit,
    modifier: Modifier = Modifier,
) {
    Scaffold(modifier) { padding ->
        Column(
            Modifier
                .fillMaxSize()
                .padding(padding)
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 24.dp, vertical = 72.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            CircularProgressIndicator(Modifier.padding(bottom = 16.dp).size(72.dp))
            Text(
                stringResource(R.string.launch_title, launch.name),
                style = MaterialTheme.typography.headlineSmall,
                textAlign = TextAlign.Center,
            )
            Text(
                stringResource(R.string.launch_where, launch.asked.dir, launch.machine),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                textAlign = TextAlign.Center,
            )
            Text(elapsed(launch.since), style = MaterialTheme.typography.headlineMedium)
            if (launch.asked.starts == SessionStarts.AGENT) {
                Text(stringResource(R.string.launch_agent), textAlign = TextAlign.Center)
            }
            OutlinedButton(onClick = onLeave, modifier = Modifier.padding(top = 16.dp)) {
                Text(stringResource(R.string.launch_leave))
            }
        }
    }
}

/**
 * A session started in the background, over the session list: how long it
 * has been starting, then that it is ready or asks something (a tap opens
 * it), or why it did not start. [onDrop] takes it off.
 */
@Composable
internal fun LaunchRow(
    launch: Launch,
    onOpen: () -> Unit,
    onDrop: () -> Unit,
) {
    val outcome = launch.outcome
    val open = if (outcome is Answer.Ok) Modifier.clickable(onClick = onOpen) else Modifier
    Row(
        Modifier.fillMaxWidth().then(open).padding(start = 16.dp, end = 4.dp, top = 8.dp, bottom = 8.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (outcome == null) CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
        Column(Modifier.weight(1f)) {
            val colors = MaterialTheme.colorScheme
            Text(said(launch), color = if (outcome is Answer.Err) colors.error else colors.onSurface)
            Text(
                if (outcome == null) {
                    stringResource(R.string.launch_since, launch.machine, elapsed(launch.since))
                } else {
                    stringResource(R.string.launch_on, launch.machine)
                },
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                style = MaterialTheme.typography.bodySmall,
            )
        }
        if (outcome != null) {
            IconButton(onClick = onDrop) {
                Icon(painterResource(R.drawable.ic_close), stringResource(R.string.launch_drop, launch.name))
            }
        }
    }
}

@Composable
private fun said(launch: Launch): String =
    when (val outcome = launch.outcome) {
        null -> {
            stringResource(R.string.launch_title, launch.name)
        }

        is Answer.Ok -> {
            stringResource(if (outcome.value.asking) R.string.launch_asks else R.string.launch_ready, launch.name)
        }

        is Answer.Err -> {
            stringResource(R.string.launch_failed, launch.name, problemText(outcome.problem))
        }
    }

/** The time since [since], counting on: `0:07`. */
@Composable
private fun elapsed(since: Long): String {
    var seconds by remember(since) { mutableLongStateOf(secondsSince(since)) }
    LaunchedEffect(since) {
        while (true) {
            delay(SECOND)
            seconds = secondsSince(since)
        }
    }
    return DateUtils.formatElapsedTime(seconds)
}

private fun secondsSince(since: Long): Long = (SystemClock.elapsedRealtime() - since).coerceAtLeast(0) / SECOND

private const val SECOND = 1_000L
