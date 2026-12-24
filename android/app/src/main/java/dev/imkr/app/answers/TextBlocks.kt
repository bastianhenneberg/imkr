package dev.imkr.app.answers

import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.VerticalDivider
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.withLink
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import dev.imkr.app.ui.Honey
import uniffi.imkr_mobile.TextBlock
import uniffi.imkr_mobile.TextRow
import uniffi.imkr_mobile.TextSpan

/** An agent's text on the phone: its headings, lists, code, quotes and tables, wrapped to the width. */
@Composable
fun TextBlocks(
    blocks: List<TextBlock>,
    modifier: Modifier = Modifier,
) {
    Column(modifier, verticalArrangement = Arrangement.spacedBy(12.dp)) {
        blocks.forEach { Block(it) }
    }
}

@Composable
private fun Block(block: TextBlock) {
    val body = MaterialTheme.typography.bodyLarge
    when (block) {
        is TextBlock.Heading -> {
            val style = MaterialTheme.typography.run { if (block.level <= LARGE) titleLarge else titleMedium }
            Text(
                styled(block.spans),
                style = style,
                fontWeight = FontWeight.Bold,
                modifier = Modifier.padding(top = 8.dp).semantics { heading() },
            )
        }

        is TextBlock.Paragraph -> {
            Text(styled(block.spans), style = body, modifier = Modifier.padding(start = INDENT * block.depth.toInt()))
        }

        is TextBlock.Item -> {
            Row(Modifier.padding(start = INDENT * (block.depth.toInt() - 1).coerceAtLeast(0))) {
                Text(block.marker, style = body, color = Honey.accent, modifier = Modifier.widthIn(min = INDENT))
                Text(styled(block.spans), style = body)
            }
        }

        is TextBlock.Quote -> {
            Row(Modifier.height(IntrinsicSize.Min)) {
                VerticalDivider(Modifier.fillMaxHeight().width(3.dp), thickness = 3.dp, color = Honey.subtle)
                Text(styled(block.spans), style = body, color = Honey.muted, modifier = Modifier.padding(start = 12.dp))
            }
        }

        is TextBlock.Code -> {
            // As it is, in its columns: scrolled sideways, not wrapped.
            Text(
                block.text,
                fontFamily = FontFamily.Monospace,
                style = MaterialTheme.typography.bodyMedium,
                softWrap = false,
                modifier =
                    Modifier
                        .fillMaxWidth()
                        .background(Honey.surface, BOX)
                        .horizontalScroll(rememberScrollState())
                        .padding(12.dp),
            )
        }

        is TextBlock.Table -> {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                block.rows.forEach { TableRow(block.head.map { cell -> plain(cell.spans) }, it) }
            }
        }

        TextBlock.Rule -> {
            HorizontalDivider()
        }
    }
}

/**
 * A table's row as a card: its first cell as the title, the others under it
 * with their column's name. Columns side by side are too narrow to read on a
 * phone.
 */
@Composable
private fun TableRow(
    head: List<String>,
    row: TextRow,
) {
    Column(
        Modifier.fillMaxWidth().background(Honey.surface, BOX).padding(12.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        row.cells.forEachIndexed { at, cell ->
            if (cell.spans.isEmpty()) return@forEachIndexed
            if (at == 0) {
                Text(styled(cell.spans), style = MaterialTheme.typography.bodyLarge, fontWeight = FontWeight.Bold)
            } else {
                val name = head.getOrNull(at).orEmpty()
                Text(
                    buildAnnotatedString {
                        if (name.isNotEmpty()) withStyle(SpanStyle(color = Honey.muted)) { append("$name: ") }
                        append(styled(cell.spans))
                    },
                    style = MaterialTheme.typography.bodyLarge,
                )
            }
        }
    }
}

/** [spans] in their looks; a link opens in the phone's browser. */
internal fun styled(spans: List<TextSpan>): AnnotatedString =
    buildAnnotatedString {
        for (span in spans) {
            val link = span.link
            withStyle(look(span)) {
                if (link == null) append(span.text) else withLink(LinkAnnotation.Url(link, LINK)) { append(span.text) }
            }
        }
    }

private fun look(span: TextSpan) =
    SpanStyle(
        fontWeight = if (span.bold) FontWeight.Bold else null,
        fontStyle = if (span.italic) FontStyle.Italic else null,
        textDecoration = if (span.strike) TextDecoration.LineThrough else null,
        fontFamily = if (span.code) FontFamily.Monospace else null,
        color = if (span.code) Honey.orange else Color.Unspecified,
    )

private fun plain(spans: List<TextSpan>): String = spans.joinToString("") { it.text }

/** The beginning of [blocks] without its looks, for a row of the list. */
internal fun beginning(blocks: List<TextBlock>): String =
    blocks
        .asSequence()
        .map { block ->
            when (block) {
                is TextBlock.Heading -> plain(block.spans)
                is TextBlock.Paragraph -> plain(block.spans)
                is TextBlock.Item -> "${block.marker} ${plain(block.spans)}"
                is TextBlock.Quote -> plain(block.spans)
                is TextBlock.Code -> block.text
                is TextBlock.Table -> block.rows.flatMap { it.cells }.joinToString(" ") { plain(it.spans) }
                TextBlock.Rule -> ""
            }
        }.filter { it.isNotBlank() }
        .take(FIRST_BLOCKS)
        .joinToString(" ")
        .replace('\n', ' ')

private val LINK = TextLinkStyles(SpanStyle(color = Honey.blue, textDecoration = TextDecoration.Underline))
private val INDENT = 24.dp
private val BOX = RoundedCornerShape(8.dp)

/** Headings up to this level are drawn large. */
private val LARGE = 2.toUByte()

/** How many blocks a row's two lines can need. */
private const val FIRST_BLOCKS = 4
