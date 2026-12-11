package dev.imkr.app.pairing

import android.content.ClipData
import android.view.View
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Modifier
import androidx.compose.ui.autofill.ContentType
import androidx.compose.ui.platform.ClipEntry
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentType
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import dev.imkr.app.R
import dev.imkr.app.navigation.PairAgain
import dev.imkr.app.ui.problemText
import kotlinx.coroutines.launch
import uniffi.imkr_mobile.PairLink

/**
 * Pairing: paste the link `imkr remote pair` shows (or open it on the phone),
 * then confirm the machine and this device's name.
 */
@Composable
fun PairScreen(
    state: PairUiState,
    reason: PairAgain?,
    actions: PairActions,
    modifier: Modifier = Modifier,
) {
    Scaffold(modifier = modifier) { padding ->
        Column(
            modifier =
                Modifier
                    .fillMaxSize()
                    .padding(padding)
                    .imePadding()
                    .verticalScroll(rememberScrollState())
                    .padding(24.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            Text(stringResource(R.string.pair_title), style = MaterialTheme.typography.headlineMedium)
            reason?.let {
                val text =
                    when (it) {
                        PairAgain.Lost -> R.string.pair_lost
                        PairAgain.Revoked -> R.string.pair_revoked
                    }
                Text(stringResource(text), color = MaterialTheme.colorScheme.error)
                if (it == PairAgain.Lost) Details(state.details, actions)
            }
            val link = state.link
            if (link == null) {
                LinkEntry(state, actions)
            } else {
                Confirmation(link, state, actions)
            }
        }
    }
}

/** Why the stored pairing could not be read, to copy into a bug report: behind a button, it is for asking. */
@Composable
private fun Details(
    details: String?,
    actions: PairActions,
) {
    if (details == null) {
        TextButton(onClick = actions::onDetails) { Text(stringResource(R.string.pair_details)) }
        return
    }
    val shown = details.ifEmpty { stringResource(R.string.pair_details_none) }
    SelectionContainer {
        Text(shown, style = MaterialTheme.typography.bodySmall, fontFamily = FontFamily.Monospace)
    }
    val clipboard = LocalClipboard.current
    val scope = rememberCoroutineScope()
    OutlinedButton(
        onClick = { scope.launch { clipboard.setClipEntry(ClipEntry(ClipData.newPlainText("imkr pairing", shown))) } },
    ) {
        Text(stringResource(R.string.pair_details_copy))
    }
}

@Composable
private fun LinkEntry(
    state: PairUiState,
    actions: PairActions,
) {
    Text(stringResource(R.string.pair_how))
    OutlinedTextField(
        value = state.linkText,
        onValueChange = actions::onLinkChange,
        label = { Text(stringResource(R.string.pair_link)) },
        isError = state.linkProblem != null,
        supportingText =
            state.linkProblem?.let { problem ->
                {
                    Text(
                        stringResource(
                            when (problem) {
                                LinkProblem.NotAPairLink -> R.string.pair_not_a_link
                                LinkProblem.MissingCode -> R.string.pair_missing_code
                                LinkProblem.BadCertificate -> R.string.pair_bad_certificate
                            },
                        ),
                    )
                }
            },
        // The code is a secret: no suggestions, nothing the keyboard learns.
        keyboardOptions =
            KeyboardOptions(
                keyboardType = KeyboardType.Password,
                autoCorrectEnabled = false,
                imeAction = ImeAction.Next,
            ),
        keyboardActions = KeyboardActions(onNext = { actions.onReadLink() }),
        singleLine = true,
        modifier = Modifier.fillMaxWidth(),
    )
    Button(
        onClick = actions::onReadLink,
        enabled = state.linkText.isNotBlank(),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Text(stringResource(R.string.pair_continue))
    }
}

@Composable
private fun Confirmation(
    link: PairLink,
    state: PairUiState,
    actions: PairActions,
) {
    NoAutofill()
    Text(stringResource(R.string.pair_confirm_machine, link.host, link.port.toInt()))
    OutlinedTextField(
        value = state.deviceName,
        onValueChange = actions::onDeviceNameChange,
        label = { Text(stringResource(R.string.pair_device_name)) },
        supportingText = { Text(stringResource(R.string.pair_device_name_hint)) },
        enabled = !state.pairing,
        singleLine = true,
        // Autofill offers usernames, here the machine's: a hint of its own says this is no username.
        modifier = Modifier.fillMaxWidth().semantics { contentType = DEVICE_NAME },
    )
    state.problem?.let { Text(problemText(it), color = MaterialTheme.colorScheme.error) }
    Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        OutlinedButton(onClick = actions::onEditLink, enabled = !state.pairing) {
            Text(stringResource(R.string.pair_other_link))
        }
        Button(
            onClick = actions::onConfirm,
            enabled = !state.pairing && state.deviceName.isNotBlank(),
        ) {
            if (state.pairing) {
                CircularProgressIndicator(modifier = Modifier.size(18.dp), strokeWidth = 2.dp)
            } else {
                Text(stringResource(R.string.pair_confirm))
            }
        }
    }
}

/**
 * No autofill while the phone's name is asked: services offered usernames
 * there, the machine's name among them. Compose has no switch per field and
 * its own view always says it is important for autofill, so the window's
 * root leaves autofill with everything under it, for as long as this shows.
 */
@Composable
private fun NoAutofill() {
    val root = LocalView.current.rootView
    DisposableEffect(root) {
        val before = root.importantForAutofill
        root.importantForAutofill = View.IMPORTANT_FOR_AUTOFILL_NO_EXCLUDE_DESCENDANTS
        onDispose { root.importantForAutofill = before }
    }
}

/** The autofill hint of the device's name: none of Android's own, so no service fills in a username. */
internal val DEVICE_NAME = ContentType("imkrDeviceName")
