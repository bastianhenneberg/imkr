package dev.imkr.app.update

import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import dev.imkr.app.R

/**
 * Says the machine runs a newer imkr and opens that [release]'s APK in the
 * browser: the app itself asks nobody but the machine.
 */
@Composable
fun UpdateHint(release: Release) {
    val links = LocalUriHandler.current
    TextButton(
        onClick = { links.openUri(release.apk) },
        modifier = Modifier.padding(horizontal = 8.dp),
    ) {
        Text(stringResource(R.string.sessions_update, release.toString()))
    }
}
