package dev.imkr.app.pane

import androidx.annotation.DrawableRes
import androidx.annotation.StringRes
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material3.Icon
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import dev.imkr.app.R
import dev.imkr.app.ui.Tipped
import uniffi.imkr_mobile.PaneKey

/**
 * A key of the key bar, named [label] for screen readers and its tooltip:
 * drawn as [icon] where a keyboard's own symbol is unmistakable (Tab, Enter,
 * the arrows), else as its name (Esc, Ctrl-C: no symbol says them without
 * doubt — a stop or cancel sign reads as closing the pane or the draft).
 */
private data class KeyButton(
    val key: PaneKey,
    @param:StringRes val label: Int,
    @param:DrawableRes val icon: Int? = null,
)

private val KEYS =
    listOf(
        KeyButton(PaneKey.ESC, R.string.key_esc),
        KeyButton(PaneKey.TAB, R.string.key_tab, R.drawable.ic_key_tab),
        KeyButton(PaneKey.UP, R.string.key_up, R.drawable.ic_key_up),
        KeyButton(PaneKey.DOWN, R.string.key_down, R.drawable.ic_key_down),
        KeyButton(PaneKey.LEFT, R.string.key_left, R.drawable.ic_key_left),
        KeyButton(PaneKey.RIGHT, R.string.key_right, R.drawable.ic_key_right),
        KeyButton(PaneKey.ENTER, R.string.key_enter, R.drawable.ic_key_enter),
        KeyButton(PaneKey.CTRL_C, R.string.key_ctrl_c),
    )

/** The keys a phone's keyboard lacks, in a row that scrolls sideways; each 48 dp, named on a long press. */
@Composable
internal fun KeyBar(
    enabled: Boolean,
    onKey: (PaneKey) -> Unit,
) {
    Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        for (button in KEYS) {
            val label = stringResource(button.label)
            Tipped(label, above = true) {
                OutlinedButton(
                    onClick = { onKey(button.key) },
                    enabled = enabled,
                    modifier =
                        Modifier
                            .heightIn(min = TOUCH)
                            .widthIn(min = TOUCH)
                            .semantics { contentDescription = label },
                ) {
                    if (button.icon != null) {
                        Icon(painterResource(button.icon), contentDescription = null)
                    } else {
                        Text(label)
                    }
                }
            }
        }
    }
}
