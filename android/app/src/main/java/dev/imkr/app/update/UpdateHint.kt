package dev.imkr.app.update

import android.content.ActivityNotFoundException
import android.content.Intent
import android.content.pm.PackageInstaller
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.imkr.app.R

/**
 * Says the machine runs a newer imkr ([release]) and updates the app to it
 * from here: download, check, Android's installer. [updating] is how far
 * that is; [onUpdate] starts it, [onCancel] stops a download.
 */
@Composable
fun UpdateHint(
    release: Release,
    updating: UpdateState,
    onUpdate: (Release) -> Unit,
    onCancel: () -> Unit,
) {
    val padding = Modifier.padding(horizontal = 16.dp, vertical = 8.dp)
    when (updating) {
        is UpdateState.Downloading -> {
            Column(padding, verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(stringResource(R.string.update_downloading, updating.release.toString(), updating.percent))
                LinearProgressIndicator(progress = { updating.percent / PERCENT }, modifier = Modifier.fillMaxWidth())
                TextButton(onClick = onCancel) { Text(stringResource(R.string.dialog_cancel)) }
            }
        }

        is UpdateState.Asking, is UpdateState.Installing -> {
            Text(stringResource(R.string.update_installing), modifier = padding)
        }

        is UpdateState.Failed -> {
            Column(padding) {
                Text(updateProblemText(updating.problem), color = MaterialTheme.colorScheme.error)
                TextButton(onClick = { onUpdate(release) }) { Text(stringResource(R.string.sessions_retry)) }
            }
        }

        UpdateState.Idle -> {
            TextButton(onClick = { onUpdate(release) }, modifier = Modifier.padding(horizontal = 8.dp)) {
                Text(stringResource(R.string.sessions_update, release.toString()))
            }
        }
    }
}

private const val PERCENT = 100f

/**
 * Shows Android's installer question while the app is in front — from the
 * background Android would not open it — whatever screen is open.
 */
@Composable
fun UpdateQuestion(updater: Updater) {
    val state by updater.state.collectAsStateWithLifecycle()
    val context = LocalContext.current
    val asking = state as? UpdateState.Asking ?: return
    LaunchedEffect(asking) {
        try {
            context.startActivity(asking.question.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
            updater.asked()
        } catch (_: ActivityNotFoundException) {
            updater.noInstaller()
        }
    }
}

/** What the screen says about [problem]. */
@Composable
fun updateProblemText(problem: UpdateProblem): String =
    when (problem) {
        is UpdateProblem.Refused -> stringResource(refusalText(problem.refusal))
        is UpdateProblem.Server -> stringResource(R.string.update_server, problem.code)
        UpdateProblem.Elsewhere -> stringResource(R.string.update_elsewhere)
        UpdateProblem.Network -> stringResource(R.string.update_network)
        UpdateProblem.Space -> stringResource(R.string.update_space)
        UpdateProblem.NoInstaller -> stringResource(R.string.update_no_installer)
        is UpdateProblem.Installer -> stringResource(installerText(problem.status))
    }

private fun refusalText(refusal: Refusal): Int =
    when (refusal) {
        Refusal.NoChecksum -> R.string.update_no_checksum
        Refusal.ChecksumMismatch -> R.string.update_checksum_mismatch
        Refusal.Unreadable -> R.string.update_unreadable
        Refusal.OtherApp -> R.string.update_other_app
        Refusal.OtherSigner -> R.string.update_other_signer
        Refusal.OtherVersion -> R.string.update_other_version
        Refusal.NotNewer -> R.string.update_not_newer
    }

private fun installerText(status: Int): Int =
    when (status) {
        PackageInstaller.STATUS_FAILURE_STORAGE -> R.string.update_space
        PackageInstaller.STATUS_FAILURE_BLOCKED -> R.string.update_blocked
        else -> R.string.update_rejected
    }
