package dev.imkr.app.ui

import androidx.annotation.DrawableRes
import androidx.compose.foundation.layout.size
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.IconButtonDefaults
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.OutlinedIconToggleButton
import androidx.compose.material3.PlainTooltip
import androidx.compose.material3.Text
import androidx.compose.material3.TooltipAnchorPosition
import androidx.compose.material3.TooltipBox
import androidx.compose.material3.TooltipDefaults
import androidx.compose.material3.rememberTooltipState
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp

/** A top bar's height: its buttons' 48 dp, not Material's 64. */
val BAR_HEIGHT = 48.dp

/**
 * A button of a top bar: an [icon] named [label] for screen readers, the
 * label shown on a long press, and a 48 dp touch target. In a list's row it is
 * drawn smaller ([size]) in the row's [tint], its target as high as the row.
 */
@Composable
fun BarButton(
    @DrawableRes icon: Int,
    label: String,
    size: Dp = 24.dp,
    tint: Color = LocalContentColor.current,
    onClick: () -> Unit,
) {
    Tipped(label) {
        IconButton(onClick = onClick) {
            Icon(painterResource(icon), contentDescription = label, modifier = Modifier.size(size), tint = tint)
        }
    }
}

/** A switch of a top bar, as [BarButton]: outlined while off, in the accent's colour while [checked]. */
@Composable
fun BarToggle(
    @DrawableRes icon: Int,
    label: String,
    checked: Boolean,
    modifier: Modifier = Modifier,
    onChange: (Boolean) -> Unit,
) {
    Tipped(label) {
        OutlinedIconToggleButton(
            checked = checked,
            onCheckedChange = onChange,
            modifier = modifier,
            // Said here: Material's own depend on which kind of switch the app drew first.
            colors =
                IconButtonDefaults.outlinedIconToggleButtonColors(
                    checkedContainerColor = Color.Transparent,
                    checkedContentColor = Honey.accent,
                ),
        ) {
            Icon(painterResource(icon), contentDescription = label)
        }
    }
}

/**
 * [content] with [label] as a tooltip on a long press: below it in a top bar,
 * where the status bar is above, or [above] it near the bottom of the screen.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun Tipped(
    label: String,
    above: Boolean = false,
    content: @Composable () -> Unit,
) {
    TooltipBox(
        positionProvider =
            TooltipDefaults.rememberTooltipPositionProvider(
                if (above) TooltipAnchorPosition.Above else TooltipAnchorPosition.Below,
            ),
        tooltip = { PlainTooltip { Text(label) } },
        state = rememberTooltipState(),
        content = content,
    )
}
