package dev.imkr.app.sessions

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.material3.Text
import androidx.compose.material3.minimumInteractiveComponentSize
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import dev.imkr.app.R
import dev.imkr.app.ui.Honey
import uniffi.imkr_mobile.Session

/** `?N` for a keeper's open questions: a 48 dp target that opens its board. */
@Composable
internal fun QuestionsMark(
    session: Session,
    onClick: () -> Unit,
) {
    val count = session.questions.toInt()
    val said = pluralStringResource(R.plurals.sessions_questions, count, count, session.name)
    Box(
        contentAlignment = Alignment.Center,
        modifier =
            Modifier
                .minimumInteractiveComponentSize()
                .semantics { contentDescription = said }
                .clickable(role = Role.Button, onClick = onClick),
    ) {
        Text(
            "?${session.questions}",
            style = Mono,
            color = Honey.accent,
            fontWeight = FontWeight.Bold,
            modifier = Modifier.clearAndSetSemantics {},
        )
    }
}
