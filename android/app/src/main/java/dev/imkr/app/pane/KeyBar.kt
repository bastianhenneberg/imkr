package dev.imkr.app.pane

import androidx.annotation.DrawableRes
import androidx.annotation.StringRes
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.LocalMinimumInteractiveComponentSize
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.graphicsLayer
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
 * the arrows), else as its name (Esc, Ctrl-C, Clear: no symbol says them
 * without doubt — a stop or cancel sign reads as closing the pane or the
 * draft, an eraser as deleting the draft).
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
        // Ctrl-L: a shell clears its screen, an agent draws its own anew; nothing typed is sent.
        KeyButton(PaneKey.CTRL_L, R.string.key_clear),
    )

/** How high a key is drawn; a tap still lands within 48 dp, by Compose's touch target. */
internal val KEY_HEIGHT = 34.dp

/** How wide a key is drawn at least. */
private val KEY_WIDTH = 40.dp

/** A key's symbol. */
private val KEY_ICON = 18.dp

/** A key's outline: thinner than a button's own. */
private val KEY_BORDER = 0.5.dp

/** How wide the bar fades out at its right edge while more keys lie beyond it. */
private val FADE = 24.dp

/**
 * The keys a phone's keyboard lacks, in a row that scrolls sideways: drawn
 * small, each a 48 dp target all the same, named on a long press. While keys
 * lie beyond the right edge, the row fades out there, so a cut key reads as
 * "more to the right" rather than as the end of the bar.
 */
@Composable
internal fun KeyBar(
    enabled: Boolean,
    onKey: (PaneKey) -> Unit,
) {
    CompositionLocalProvider(LocalMinimumInteractiveComponentSize provides KEY_HEIGHT) {
        val scroll = rememberScrollState()
        Row(
            Modifier
                .fadeWhileMore(scroll)
                .horizontalScroll(scroll),
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            for (button in KEYS) {
                Key(button, enabled, onKey)
            }
        }
    }
}

/**
 * Fades out the right edge while [scroll] can go further: an offscreen layer,
 * so the fade takes the keys' own pixels away and works over any background.
 * Read in the draw phase only, so scrolling redraws without recomposing.
 */
private fun Modifier.fadeWhileMore(scroll: ScrollState): Modifier =
    graphicsLayer(compositingStrategy = CompositingStrategy.Offscreen)
        .drawWithContent {
            drawContent()
            if (scroll.canScrollForward) {
                drawRect(
                    Brush.horizontalGradient(
                        listOf(Color.Transparent, Color.Black),
                        startX = size.width - FADE.toPx(),
                        endX = size.width,
                    ),
                    blendMode = BlendMode.DstOut,
                )
            }
        }

@Composable
private fun Key(
    button: KeyButton,
    enabled: Boolean,
    onKey: (PaneKey) -> Unit,
) {
    val label = stringResource(button.label)
    Tipped(label, above = true) {
        OutlinedButton(
            onClick = { onKey(button.key) },
            enabled = enabled,
            border = BorderStroke(KEY_BORDER, ButtonDefaults.outlinedButtonBorder(enabled).brush),
            contentPadding = PaddingValues(horizontal = 10.dp),
            modifier =
                Modifier
                    .height(KEY_HEIGHT)
                    .widthIn(min = KEY_WIDTH)
                    .semantics { contentDescription = label },
        ) {
            if (button.icon != null) {
                Icon(painterResource(button.icon), contentDescription = null, modifier = Modifier.size(KEY_ICON))
            } else {
                Text(label, style = MaterialTheme.typography.labelMedium)
            }
        }
    }
}
