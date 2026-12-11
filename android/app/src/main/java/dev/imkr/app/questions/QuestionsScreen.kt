package dev.imkr.app.questions

import androidx.annotation.StringRes
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.systemBarsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.DialogProperties
import dev.imkr.app.R
import dev.imkr.app.core.Problem
import dev.imkr.app.ui.problemText
import uniffi.imkr_mobile.BoardQuestion
import uniffi.imkr_mobile.KeeperAnswer
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.time.format.FormatStyle

/**
 * A keeper's question board: its open questions, your last answers and its
 * last answers, one row each; a tapped row opens whole in a dialog, where an
 * open question is answered.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun QuestionsScreen(
    session: String,
    state: QuestionsUiState,
    draft: TextFieldState,
    actions: QuestionsActions,
    modifier: Modifier = Modifier,
) {
    state.question?.let { QuestionDialog(it, state, draft, actions) }
    state.reply?.let { ReplyDialog(it, actions::close) }
    Scaffold(
        modifier = modifier,
        topBar = {
            TopAppBar(
                title = { Text(stringResource(R.string.questions_title, session), maxLines = 1) },
                navigationIcon = {
                    IconButton(onClick = actions::back) {
                        Icon(
                            painterResource(R.drawable.ic_back),
                            contentDescription = stringResource(R.string.pane_back),
                        )
                    }
                },
            )
        },
    ) { padding ->
        PullToRefreshBox(
            isRefreshing = state.reading,
            onRefresh = actions::refresh,
            modifier = Modifier.fillMaxSize().padding(padding),
        ) {
            LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(vertical = 8.dp)) {
                state.readProblem?.let { problem ->
                    item { Said(said(problem), MaterialTheme.colorScheme.error) }
                }
                val board = state.board ?: return@LazyColumn
                heading(R.string.questions_open)
                if (board.open.isEmpty()) item { Said(stringResource(R.string.questions_none)) }
                items(board.open, key = { "F${it.id}" }) { question ->
                    Line("F${question.id}", listOfNotNull(question.from, question.text)) {
                        actions.open(Entry.Question(question.id))
                    }
                }
                if (board.answered.isNotEmpty()) heading(R.string.questions_answered)
                items(board.answered, key = { "answered F${it.id}" }) { question ->
                    Line("F${question.id}", listOfNotNull(question.text, question.answer?.let { "→ $it" })) {
                        actions.open(Entry.Question(question.id))
                    }
                }
                if (board.answers.isNotEmpty()) heading(R.string.questions_replies)
                items(board.answers, key = { "A${it.id}" }) { reply ->
                    Line("A${reply.id}", listOfNotNull(reply.question, "→ ${reply.text}")) {
                        actions.open(Entry.Reply(reply.id))
                    }
                }
            }
        }
    }
}

private fun LazyListScope.heading(
    @StringRes title: Int,
) {
    item {
        Text(
            stringResource(title),
            style = MaterialTheme.typography.titleSmall,
            modifier = Modifier.padding(start = EDGE, end = EDGE, top = 16.dp, bottom = 4.dp),
        )
    }
}

@Composable
private fun Said(
    text: String,
    color: Color = Color.Unspecified,
) {
    Text(text, color = color, modifier = Modifier.padding(horizontal = EDGE, vertical = 8.dp))
}

/** One entry on exactly one row: its number, then the rest cut to the width. */
@Composable
private fun Line(
    number: String,
    rest: List<String>,
    onClick: () -> Unit,
) {
    Surface(onClick = onClick, color = Color.Transparent, modifier = Modifier.fillMaxWidth()) {
        Text(
            number + "  " + rest.joinToString(" · ") { it.replace('\n', ' ') },
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.padding(horizontal = EDGE, vertical = 14.dp),
        )
    }
}

/** A question whole; an open one with the answer field under it. */
@Composable
private fun QuestionDialog(
    question: BoardQuestion,
    state: QuestionsUiState,
    draft: TextFieldState,
    actions: QuestionsActions,
) {
    val status =
        stringResource(
            when {
                question.open -> R.string.questions_is_open
                question.answer != null -> R.string.questions_is_answered
                else -> R.string.questions_is_closed
            },
        )
    AlertDialog(
        onDismissRequest = actions::close,
        // Above the keyboard: the dialog takes the insets itself, so Send stays in reach while typing.
        properties = DialogProperties(decorFitsSystemWindows = false),
        modifier = Modifier.imePadding().systemBarsPadding(),
        title = { Text(stringResource(R.string.questions_question, question.id.toInt(), status)) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Asked(question)
                if (question.open) AnswerField(question, state.sending, draft, actions::recommend)
                state.sendProblem?.let { Text(said(it), color = MaterialTheme.colorScheme.error) }
            }
        },
        confirmButton = {
            if (question.open) {
                TextButton(onClick = actions::answer, enabled = !state.sending && draft.text.isNotBlank()) {
                    Text(stringResource(R.string.questions_send))
                }
            }
        },
        dismissButton = {
            TextButton(onClick = actions::close) { Text(stringResource(R.string.questions_close)) }
        },
    )
}

/** The question whole: where from, when, what it is about, the recommendation and the answer given. */
@Composable
private fun Asked(question: BoardQuestion) {
    val asked = time(question.askedAt)
    Text(
        question.from?.let { stringResource(R.string.questions_from, it, asked) }
            ?: stringResource(R.string.questions_asked, asked),
        style = MaterialTheme.typography.bodySmall,
    )
    Text(question.text)
    if (question.refs.isNotEmpty()) {
        Text(stringResource(R.string.questions_about, question.refs.joinToString { "F$it" }))
    }
    question.recommend?.let { Text(stringResource(R.string.questions_recommend, it)) }
    question.answer?.let { answer ->
        val at = question.answeredAt?.let(::time).orEmpty()
        Text(
            question.answeredBy?.let { stringResource(R.string.questions_your_answer_by, at, it) }
                ?: stringResource(R.string.questions_your_answer, at),
            fontWeight = FontWeight.Bold,
        )
        Text(answer)
    }
}

/** Where an open question is answered, word for word; the recommendation is a tap away. */
@Composable
private fun AnswerField(
    question: BoardQuestion,
    sending: Boolean,
    draft: TextFieldState,
    onRecommend: () -> Unit,
) {
    OutlinedTextField(
        state = draft,
        label = { Text(stringResource(R.string.questions_field)) },
        lineLimits = TextFieldLineLimits.MultiLine(minHeightInLines = 2, maxHeightInLines = FIELD_LINES),
        enabled = !sending,
        modifier = Modifier.fillMaxWidth(),
    )
    if (question.recommend != null) {
        TextButton(onClick = onRecommend, enabled = !sending) { Text(stringResource(R.string.questions_take)) }
    }
}

/** One of the keeper's answers whole: read only. */
@Composable
private fun ReplyDialog(
    reply: KeeperAnswer,
    onClose: () -> Unit,
) {
    AlertDialog(
        onDismissRequest = onClose,
        title = { Text(stringResource(R.string.questions_reply, reply.id.toInt(), time(reply.at))) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                reply.question?.let { question ->
                    Text(stringResource(R.string.questions_your_question), fontWeight = FontWeight.Bold)
                    Text(question)
                }
                Text(stringResource(R.string.questions_keeper_answer), fontWeight = FontWeight.Bold)
                Text(reply.text)
            }
        },
        confirmButton = { TextButton(onClick = onClose) { Text(stringResource(R.string.questions_close)) } },
    )
}

/** A machine without the question board says 404: its imkr is older. */
@Composable
private fun said(problem: Problem): String =
    if (problem is Problem.Server && problem.status == NOT_FOUND) {
        stringResource(R.string.questions_too_old)
    } else {
        problemText(problem)
    }

/** [seconds] since 1970 as the phone shows a date and time, short. */
private fun time(seconds: ULong): String =
    DateTimeFormatter
        .ofLocalizedDateTime(FormatStyle.SHORT)
        .withZone(ZoneId.systemDefault())
        .format(Instant.ofEpochSecond(seconds.toLong()))

private val EDGE = 16.dp
private const val FIELD_LINES = 8
private const val NOT_FOUND = 404
