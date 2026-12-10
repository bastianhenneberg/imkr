package dev.imkr.app.ui

import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable

private val colors =
    darkColorScheme(
        primary = Honey.accent,
        onPrimary = Honey.onAccent,
        primaryContainer = Honey.subtle,
        onPrimaryContainer = Honey.accent,
        secondary = Honey.cyan,
        onSecondary = Honey.onAccent,
        tertiary = Honey.magenta,
        onTertiary = Honey.onAccent,
        error = Honey.danger,
        onError = Honey.onAccent,
        background = Honey.background,
        onBackground = Honey.text,
        surface = Honey.background,
        onSurface = Honey.text,
        surfaceVariant = Honey.surface,
        onSurfaceVariant = Honey.muted,
        surfaceContainer = Honey.surface,
        surfaceContainerHigh = Honey.surface,
        surfaceContainerHighest = Honey.subtle,
        outline = Honey.muted,
        outlineVariant = Honey.subtle,
    )

/** Material 3 in imkr's colours, dark like the terminal it comes from. */
@Composable
fun ImkrTheme(content: @Composable () -> Unit) {
    MaterialTheme(colorScheme = colors, content = content)
}
