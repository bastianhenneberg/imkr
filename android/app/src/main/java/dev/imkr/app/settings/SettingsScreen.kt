package dev.imkr.app.settings

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import dev.imkr.app.R
import dev.imkr.app.sessions.SymbolsLegend
import dev.imkr.app.ui.BAR_HEIGHT
import dev.imkr.app.ui.Glyphs
import dev.imkr.app.ui.Honey
import dev.imkr.app.ui.MENU_SYMBOL
import dev.imkr.app.ui.Symbol

/**
 * What the settings show: the paired [machine], the name it lists this
 * phone under ([device]), whether notifications are on ([notifying]), whether
 * keepers in the list have the button for their answers ([answers]) and the
 * app's [version]. All known already: nothing is asked of the machine.
 */
data class SettingsFacts(
    val machine: String,
    val device: String,
    val notifying: Boolean,
    val answers: Boolean,
    val version: String,
)

/** What the settings screen asks for. */
interface SettingsActions {
    fun back()

    /** Opens the notification settings. */
    fun notices()

    /** Shows or hides the button for a keeper's answers in the list. */
    fun answers(on: Boolean)

    /** Forgets the pairing on this phone, once asked. */
    fun unpair()
}

/**
 * The app's settings, one row each: notifications, the list's answers button,
 * its symbols; unpairing set apart at
 * the bottom, as what cannot be undone here; under it the app's version and
 * the pairing.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SettingsScreen(
    facts: SettingsFacts,
    actions: SettingsActions,
    modifier: Modifier = Modifier,
) {
    var asking by rememberSaveable { mutableStateOf(false) }
    if (asking) Unpair(facts.machine, facts.device, onConfirm = actions::unpair, onDismiss = { asking = false })
    var legend by rememberSaveable { mutableStateOf(false) }
    if (legend) Legend(onDismiss = { legend = false })
    Scaffold(
        modifier = modifier,
        topBar = {
            TopAppBar(
                title = { Text(stringResource(R.string.settings)) },
                expandedHeight = BAR_HEIGHT,
                navigationIcon = {
                    IconButton(onClick = actions::back) {
                        Icon(
                            painterResource(R.drawable.ic_back),
                            contentDescription = stringResource(R.string.pane_back),
                        )
                    }
                },
            )
        },
    ) { padding ->
        Column(Modifier.fillMaxSize().padding(padding).verticalScroll(rememberScrollState())) {
            ListItem(
                headlineContent = { Text(stringResource(R.string.notices)) },
                supportingContent = {
                    Text(stringResource(if (facts.notifying) R.string.settings_on else R.string.settings_off))
                },
                leadingContent = {
                    Icon(
                        painterResource(if (facts.notifying) R.drawable.ic_notice else R.drawable.ic_notices_off),
                        contentDescription = null,
                    )
                },
                modifier = Modifier.clickable(role = Role.Button, onClick = actions::notices),
            )
            AnswersRow(facts.answers, actions::answers)
            ListItem(
                headlineContent = { Text(stringResource(R.string.legend)) },
                supportingContent = { Text(stringResource(R.string.legend_what)) },
                leadingContent = { Symbol(Glyphs.QUESTIONS, LocalContentColor.current, size = MENU_SYMBOL) },
                modifier = Modifier.clickable(role = Role.Button) { legend = true },
            )
            HorizontalDivider()
            val danger = MaterialTheme.colorScheme.error
            ListItem(
                headlineContent = { Text(stringResource(R.string.settings_unpair, facts.machine)) },
                supportingContent = { Text(stringResource(R.string.settings_unpair_what)) },
                leadingContent = { Icon(painterResource(R.drawable.ic_unpair), contentDescription = null) },
                colors = ListItemDefaults.colors(headlineColor = danger, leadingIconColor = danger),
                modifier = Modifier.clickable(role = Role.Button) { asking = true },
            )
            HorizontalDivider()
            About(facts)
        }
    }
}

/** Whether keepers in the list have the button for their answers. */
@Composable
private fun AnswersRow(
    on: Boolean,
    onChange: (Boolean) -> Unit,
) {
    ListItem(
        headlineContent = { Text(stringResource(R.string.settings_answers)) },
        supportingContent = { Text(stringResource(R.string.settings_answers_what)) },
        leadingContent = { Icon(painterResource(R.drawable.ic_answers), contentDescription = null) },
        // The row is the control: the switch only shows its state.
        trailingContent = { Switch(checked = on, onCheckedChange = null) },
        modifier =
            Modifier.toggleable(
                value = on,
                role = Role.Switch,
                onValueChange = onChange,
            ),
    )
}

/** The app's version and the pairing, small and quiet. */
@Composable
private fun About(facts: SettingsFacts) {
    Column(Modifier.padding(horizontal = 16.dp, vertical = 12.dp)) {
        for (line in listOf(
            stringResource(R.string.settings_version, facts.version),
            stringResource(R.string.settings_paired, facts.machine, facts.device),
        )) {
            Text(line, style = MaterialTheme.typography.bodySmall, color = Honey.muted)
        }
    }
}

/** What the session list's symbols mean ([SymbolsLegend]), over the settings. */
@Composable
private fun Legend(onDismiss: () -> Unit) {
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(R.string.legend)) },
        text = { SymbolsLegend(Modifier.verticalScroll(rememberScrollState())) },
        confirmButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.legend_close)) } },
    )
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
