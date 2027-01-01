package dev.imkr.app.ui

import androidx.compose.foundation.layout.padding
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp

/**
 * A thin edge of [color] before the content, as tall as it. Drawn, not laid
 * out beside it: for that the height is measured ahead, and Compose crashes on
 * one over 262143 px.
 */
fun Modifier.edge(color: Color): Modifier =
    drawBehind { drawRect(color, size = size.copy(width = WIDTH.toPx())) }
        .padding(start = WIDTH + 12.dp)

private val WIDTH = 3.dp
