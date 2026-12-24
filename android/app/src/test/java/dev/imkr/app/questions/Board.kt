package dev.imkr.app.questions

import uniffi.imkr_mobile.BoardQuestion
import uniffi.imkr_mobile.KeeperAnswer
import uniffi.imkr_mobile.SessionBoard

/** A question long enough that one row never holds it. */
const val LONG =
    "Should the bee delete the old branch kunden-x before the release, or keep it until Volker " +
        "has checked the invoices?\nIf it stays, the release notes have to say why."

/** An open question with a recommendation, as the machine lists it. */
val OPEN =
    BoardQuestion(
        id = 3u,
        text = LONG,
        from = "bee api-fix",
        recommend = "Keep it until Friday.",
        refs = listOf(1u),
        open = true,
        answer = null,
        answeredBy = null,
        askedAt = 1_765_432_100u,
        answeredAt = null,
    )

/** A question answered on a phone. */
val ANSWERED =
    OPEN.copy(
        id = 1u,
        text = "May the bee push?",
        recommend = null,
        refs = emptyList(),
        open = false,
        answer = "Yes, push.",
        answeredBy = "Pixel",
        answeredAt = 1_765_432_200u,
    )

val REPLY =
    KeeperAnswer(
        id = 2u,
        question = "Is the release out?",
        text = "Not yet: the tests run.",
        blocks = emptyList(),
        at = 1_765_432_300u,
    )

val BOARD = SessionBoard(open = listOf(OPEN), answered = listOf(ANSWERED), answers = listOf(REPLY))
