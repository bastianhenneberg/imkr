package dev.imkr.app.sessions

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp

/**
 * The state in words, after a mark that differs in shape as well as colour:
 * a filled dot (working), a ring (waiting), a square (done, failed), a dim
 * dot (idle).
 */
@Composable
fun AgentMark(
    state: AgentState,
    modifier: Modifier = Modifier,
) {
    val colors = MaterialTheme.colorScheme
    val (color, shape, filled) =
        when (state) {
            AgentState.Working -> Triple(colors.primary, CircleShape, true)
            AgentState.Waiting -> Triple(colors.tertiary, CircleShape, false)
            AgentState.Done -> Triple(colors.secondary, RoundedCornerShape(2.dp), true)
            AgentState.Failed -> Triple(colors.error, RoundedCornerShape(2.dp), true)
            AgentState.Idle -> Triple(colors.outline, CircleShape, true)
        }
    Row(
        modifier = modifier,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Dot(color, shape, filled)
        Text(stringResource(state.label), color = color, style = MaterialTheme.typography.labelLarge)
    }
}

@Composable
private fun Dot(
    color: Color,
    shape: Shape,
    filled: Boolean,
) {
    val dot = Modifier.size(10.dp)
    Box(if (filled) dot.background(color, shape) else dot.border(2.dp, color, shape))
}
