package dev.imkr.app.answers

import uniffi.imkr_mobile.KeeperAnswer
import uniffi.imkr_mobile.TextBlock
import uniffi.imkr_mobile.TextCell
import uniffi.imkr_mobile.TextRow
import uniffi.imkr_mobile.TextSpan

internal fun span(
    text: String,
    bold: Boolean = false,
    code: Boolean = false,
    link: String? = null,
) = TextSpan(text, bold, italic = false, strike = false, code = code, link = link)

private fun cells(vararg texts: String) = texts.map { TextCell(listOf(span(it))) }

/** An answer with everything an agent writes: a heading, a list, code, a table, a link. */
val RELEASE =
    KeeperAnswer(
        id = 12u,
        question = "How far is the release, and what is\nstill missing?",
        text = "## Release …",
        blocks =
            listOf(
                TextBlock.Heading(2u, listOf(span("Release 0.22"))),
                TextBlock.Paragraph(
                    0u,
                    listOf(
                        span("Two of three bees are done. "),
                        span("The iPhone app", bold = true),
                        span(" waits for "),
                        span("apple/build.sh", code = true),
                        span(", see "),
                        span("the run", link = "https://example.org/run"),
                        span("."),
                    ),
                ),
                TextBlock.Item(1u, "•", listOf(span("Server and command line are merged and tested on both machines"))),
                TextBlock.Item(2u, "◦", listOf(span("The docs too"))),
                TextBlock.Item(1u, "☐", listOf(span("Your go for the release"))),
                TextBlock.Quote(listOf(span("Release it once the iPhone is through."))),
                TextBlock.Code("cargo test --workspace --locked   # 983 passed; 0 failed; finished in 41 s"),
                TextBlock.Table(
                    cells("Part", "State", "Missing"),
                    listOf(
                        TextRow(cells("Android", "done", "nothing")),
                        TextRow(cells("iPhone", "building", "tests on the Mac")),
                    ),
                ),
            ),
        at = 1_765_432_300u,
    )

/** A short answer without a question of its own. */
val SHORT =
    KeeperAnswer(
        id = 11u,
        question = null,
        text = "Leaflet.",
        blocks = listOf(TextBlock.Paragraph(0u, listOf(span("Leaflet.")))),
        at = 1_765_432_100u,
    )
