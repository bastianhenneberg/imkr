package dev.imkr.app.sessions

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.minimumInteractiveComponentSize
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import dev.imkr.app.R
import dev.imkr.app.ui.Honey
import uniffi.imkr_mobile.Session

/** How tall the questions button is drawn; its target is 48 dp all the same. */
private val CHIP_HEIGHT = 32.dp

/** The questions button's rounded ends. */
private val CHIP_SHAPE = RoundedCornerShape(CHIP_HEIGHT / 2)

/** How strongly the accent fills the button behind its outline. */
private const val CHIP_FILL = 0.16f

/**
 * A keeper's open questions as a button: the speech bubble with a question
 * mark and how many, outlined and filled in the accent, a 48 dp target that
 * opens its board. The tally of the bees under a shut row (`?N`) is text,
 * not this.
 */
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
                .padding(end = 4.dp)
                .minimumInteractiveComponentSize()
                .semantics { contentDescription = said }
                .clickable(role = Role.Button, onClick = onClick),
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
            modifier =
                Modifier
                    .clearAndSetSemantics {}
                    .height(CHIP_HEIGHT)
                    .border(1.dp, Honey.accent, CHIP_SHAPE)
                    .background(Honey.accent.copy(alpha = CHIP_FILL), CHIP_SHAPE)
                    .padding(start = 8.dp, end = 10.dp),
        ) {
            Icon(
                painterResource(R.drawable.ic_questions),
                contentDescription = null,
                tint = Honey.accent,
                modifier = Modifier.size(18.dp),
            )
            Text("$count", style = Mono, color = Honey.accent, fontWeight = FontWeight.Bold)
        }
    }
}
