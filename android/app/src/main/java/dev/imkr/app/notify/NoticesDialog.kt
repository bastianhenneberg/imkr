package dev.imkr.app.notify

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import dev.imkr.app.R

/** On or off, a switch per kind, and what the phone needs to keep the connection in the background. */
@Composable
fun NoticesDialog(
    setup: NoticeSetup,
    actions: NoticeActions,
) {
    AlertDialog(
        onDismissRequest = actions::close,
        title = { Text(stringResource(R.string.notices)) },
        text = {
            Column(
                modifier = Modifier.verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Toggle(stringResource(R.string.notices_on), setup.choice.on, enabled = true) { actions.turn(it) }
                SWITCHED.forEach { kind ->
                    val title = stringResource(NoticeChannel.of(kind).title)
                    Toggle(title, kind in setup.choice.kinds, enabled = setup.choice.on) { actions.switch(kind, it) }
                }
                Text(stringResource(R.string.notices_live), style = MaterialTheme.typography.bodySmall)
                if (setup.choice.on && !setup.unrestricted) {
                    Text(stringResource(R.string.notices_battery), style = MaterialTheme.typography.bodySmall)
                    TextButton(onClick = actions::allowBackground) {
                        Text(stringResource(R.string.notices_battery_allow))
                    }
                }
                if (setup.choice.on && setup.makerHint != null) {
                    Text(stringResource(setup.makerHint), style = MaterialTheme.typography.bodySmall)
                }
            }
        },
        confirmButton = { TextButton(onClick = actions::close) { Text(stringResource(R.string.notices_close)) } },
    )
}

@Composable
private fun Toggle(
    label: String,
    checked: Boolean,
    enabled: Boolean,
    onChange: (Boolean) -> Unit,
) {
    Row(
        modifier =
            Modifier
                .fillMaxWidth()
                .toggleable(value = checked, enabled = enabled, role = Role.Switch, onValueChange = onChange),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.SpaceBetween,
    ) {
        Text(label, modifier = Modifier.weight(1f))
        // The row is the control: the switch only shows its state.
        Switch(checked = checked, onCheckedChange = null, enabled = enabled)
    }
}
