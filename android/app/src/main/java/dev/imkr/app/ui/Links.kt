package dev.imkr.app.ui

import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.Context
import android.content.Intent
import android.widget.Toast
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.ClipEntry
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.platform.UriHandler
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.style.TextDirection
import androidx.core.net.toUri
import dev.imkr.app.R
import kotlinx.coroutines.launch

/**
 * [content] whose links ask before they open: an agent wrote them, and a
 * link's text can say anything. The whole address shows first.
 */
@Composable
fun AskingLinks(content: @Composable () -> Unit) {
    var asked by remember { mutableStateOf<String?>(null) }
    // Here, not in the dialog: it goes before a copy is done.
    val copy = rememberCopyLink()
    val asking =
        remember {
            object : UriHandler {
                override fun openUri(uri: String) {
                    asked = uri
                }
            }
        }
    CompositionLocalProvider(LocalUriHandler provides asking, content = content)
    asked?.let { LinkDialog(it, copy) { asked = null } }
}

@Composable
private fun LinkDialog(
    url: String,
    onCopy: (String) -> Unit,
    onDismiss: () -> Unit,
) {
    val context = LocalContext.current
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(R.string.link_asks)) },
        text = {
            val style = TextStyle(textDirection = TextDirection.Ltr)
            Text(url, Modifier.verticalScroll(rememberScrollState()), style = style)
        },
        confirmButton = {
            TextButton(
                onClick = {
                    onDismiss()
                    openLink(context, url)
                },
            ) { Text(stringResource(R.string.link_open)) }
        },
        dismissButton = {
            TextButton(
                onClick = {
                    onDismiss()
                    onCopy(url)
                },
            ) { Text(stringResource(R.string.link_copy)) }
        },
    )
}

/** Puts a link on the clipboard, also when what offered it is gone meanwhile. */
@Composable
fun rememberCopyLink(): (String) -> Unit {
    val clipboard = LocalClipboard.current
    val scope = rememberCoroutineScope()
    return remember(clipboard, scope) {
        { url -> scope.launch { clipboard.setClipEntry(ClipEntry(ClipData.newPlainText(CLIP_LABEL, url))) } }
    }
}

/**
 * Opens [url] in the app the phone opens such links with: a plain view of it, only among apps that open
 * links from a browser. The core gives only web and mail links.
 */
fun openLink(
    context: Context,
    url: String,
) {
    val view = Intent(Intent.ACTION_VIEW, url.toUri()).addCategory(Intent.CATEGORY_BROWSABLE)
    try {
        context.startActivity(view)
    } catch (_: ActivityNotFoundException) {
        Toast.makeText(context, R.string.link_no_app, Toast.LENGTH_SHORT).show()
    }
}

/** The clipboard's label for a link. */
private const val CLIP_LABEL = "imkr link"
