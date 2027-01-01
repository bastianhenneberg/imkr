package dev.imkr.app.talk

import uniffi.imkr_mobile.AgentState
import uniffi.imkr_mobile.AskKind
import uniffi.imkr_mobile.StepState
import uniffi.imkr_mobile.Talk
import uniffi.imkr_mobile.TalkAsk
import uniffi.imkr_mobile.TalkBy
import uniffi.imkr_mobile.TalkRow
import uniffi.imkr_mobile.TalkStep
import uniffi.imkr_mobile.TalkWhat
import uniffi.imkr_mobile.TextBlock
import uniffi.imkr_mobile.TextSpan

/** A conversation of [rows], as the core gives it. */
fun talk(
    vararg rows: TalkRow,
    number: Int = 1,
    state: AgentState = AgentState.IDLE,
    asks: TalkAsk? = null,
    older: Boolean = false,
) = Talk(number.toULong(), "claude", state, offScreen = false, asks = asks, rows = rows.toList(), older = older)

private fun row(
    order: Int,
    what: TalkWhat,
    cut: Boolean = false,
) = TalkRow("e$order", order.toULong(), 0uL, cut, what)

fun prompt(
    order: Int,
    text: String,
    by: TalkBy = TalkBy.USER,
    address: String? = null,
) = row(order, TalkWhat.Prompt(by, address, text, 0u, queued = false))

fun paragraph(text: String): TextBlock =
    TextBlock.Paragraph(
        depth = 0u,
        spans = listOf(TextSpan(text, bold = false, italic = false, code = false, strike = false, link = null)),
    )

fun said(
    order: Int,
    text: String,
    cut: Boolean = false,
) = row(order, TalkWhat.Said(listOf(paragraph(text)), last = true), cut)

fun step(
    order: Int,
    title: String,
    state: StepState = StepState.DONE,
    tool: String = "Bash",
    seconds: Int? = null,
) = TalkStep("s$order", order.toULong(), tool, title, state, seconds?.toULong())

fun steps(
    order: Int,
    vararg steps: TalkStep,
    files: Int = 0,
    added: Int = 0,
    removed: Int = 0,
) = row(
    order,
    TalkWhat.Steps(
        steps.toList(),
        files.toUInt(),
        added.toUInt(),
        removed.toUInt(),
        steps.count { it.state == StepState.FAILED }.toUInt(),
    ),
)

/** The agent wants to run [command]. */
fun permission(
    command: String,
    title: String = command,
    cut: Int = 0,
) = TalkAsk("q1", AskKind.PERMISSION, "Bash", title, command, emptyList(), emptyList(), cut.toULong())
