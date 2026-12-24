package dev.imkr.app.answers

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.imkr.app.R
import dev.imkr.app.ui.BAR_HEIGHT
import dev.imkr.app.ui.Honey
import dev.imkr.app.ui.problemText
import uniffi.imkr_mobile.KeeperAnswer
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.time.format.FormatStyle

/**
 * What the keeper of [session] answered the person: the answers, the newest
 * first, each with the question it answers; a tapped one whole, with a field
 * to reply to exactly that one.
 */
@Composable
fun AnswersScreen(
    session: String,
    state: AnswersUiState,
    draft: TextFieldState,
    actions: AnswersActions,
    modifier: Modifier = Modifier,
) {
    // Kept here, so the list is where it was after an answer was read.
    val place = rememberLazyListState()
    val answer = state.answer
    if (answer != null) {
        BackHandler(onBack = actions::close)
        Whole(answer, state, draft, actions, modifier)
        return
    }
    Scaffold(
        modifier = modifier,
        topBar = { Bar(stringResource(R.string.answers_title, session), actions::back) },
    ) { padding ->
        PullToRefreshBox(
            isRefreshing = state.reading,
            onRefresh = actions::refresh,
            modifier = Modifier.fillMaxSize().padding(padding),
        ) {
            LazyColumn(Modifier.fillMaxSize(), place, contentPadding = PaddingValues(vertical = 8.dp)) {
                state.readProblem?.let { problem ->
                    item(key = "problem") {
                        Text(problemText(problem), Modifier.padding(EDGE), color = MaterialTheme.colorScheme.error)
                    }
                }
                val answers = state.answers.orEmpty()
                if (state.answers?.isEmpty() == true) {
                    item(key = "none") { Text(stringResource(R.string.answers_none), Modifier.padding(EDGE)) }
                }
                items(answers, key = { it.id.toInt() }) { AnswerRow(it) { actions.open(it.id) } }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun Bar(
    title: String,
    onBack: () -> Unit,
) {
    TopAppBar(
        title = { Text(title, maxLines = 1, overflow = TextOverflow.Ellipsis) },
        expandedHeight = BAR_HEIGHT,
        navigationIcon = {
            IconButton(onClick = onBack) {
                Icon(painterResource(R.drawable.ic_back), stringResource(R.string.pane_back))
            }
        },
    )
}

/** An answer in the list: when, what was asked, how the answer begins. */
@Composable
private fun AnswerRow(
    answer: KeeperAnswer,
    onOpen: () -> Unit,
) {
    Surface(onClick = onOpen, color = Color.Transparent, modifier = Modifier.fillMaxWidth()) {
        Column {
            Column(Modifier.padding(EDGE, 12.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(
                    stringResource(R.string.questions_reply, answer.id.toInt(), time(answer.at)),
                    color = Honey.muted,
                    style = MaterialTheme.typography.labelMedium,
                )
                answer.question?.let { question ->
                    Text(
                        question.replace('\n', ' '),
                        fontWeight = FontWeight.Bold,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                Text(beginning(answer.blocks), color = Honey.muted, maxLines = 2, overflow = TextOverflow.Ellipsis)
            }
            HorizontalDivider()
        }
    }
}

/** One answer whole, under the question it answers, the reply's field below. */
@Composable
private fun Whole(
    answer: KeeperAnswer,
    state: AnswersUiState,
    draft: TextFieldState,
    actions: AnswersActions,
    modifier: Modifier,
) {
    Scaffold(
        modifier = modifier.imePadding(),
        topBar = {
            Bar(stringResource(R.string.questions_reply, answer.id.toInt(), time(answer.at)), actions::close)
        },
        bottomBar = { Reply(answer, state, draft, actions::reply) },
    ) { padding ->
        SelectionContainer(Modifier.fillMaxSize().padding(padding)) {
            Column(
                Modifier.verticalScroll(rememberScrollState()).padding(EDGE, 12.dp),
                verticalArrangement = Arrangement.spacedBy(16.dp),
            ) {
                answer.question?.let { question ->
                    Column(
                        Modifier.fillMaxWidth().background(Honey.subtle, RoundedCornerShape(12.dp)).padding(12.dp),
                    ) {
                        Text(
                            stringResource(R.string.questions_your_question),
                            style = MaterialTheme.typography.labelMedium,
                            color = Honey.accent,
                        )
                        Text(question)
                    }
                }
                TextBlocks(answer.blocks)
            }
        }
    }
}

/** Where the person replies to [answer], and whether it reached the keeper. */
@Composable
private fun Reply(
    answer: KeeperAnswer,
    state: AnswersUiState,
    draft: TextFieldState,
    onSend: () -> Unit,
) {
    Surface(color = Honey.surface) {
        Column(Modifier.navigationBarsPadding().padding(12.dp, 8.dp)) {
            state.sendProblem?.let { Text(problemText(it), color = MaterialTheme.colorScheme.error) }
            if (state.sent) Text(stringResource(R.string.answers_sent), color = Honey.success)
            Row(verticalAlignment = Alignment.Bottom) {
                OutlinedTextField(
                    state = draft,
                    label = { Text(stringResource(R.string.answers_field, answer.id.toInt())) },
                    lineLimits = TextFieldLineLimits.MultiLine(maxHeightInLines = FIELD_LINES),
                    enabled = !state.sending,
                    modifier = Modifier.weight(1f),
                )
                IconButton(onClick = onSend, enabled = !state.sending && draft.text.isNotBlank()) {
                    Icon(painterResource(R.drawable.ic_send), stringResource(R.string.questions_send))
                }
            }
        }
    }
}

/** [seconds] since 1970 as the phone shows a date and time, short. */
private fun time(seconds: ULong): String =
    DateTimeFormatter
        .ofLocalizedDateTime(FormatStyle.SHORT)
        .withZone(ZoneId.systemDefault())
        .format(Instant.ofEpochSecond(seconds.toLong()))

private val EDGE = 16.dp
private const val FIELD_LINES = 6
