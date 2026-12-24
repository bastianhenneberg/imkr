package dev.imkr.app.navigation

import android.content.res.Resources
import dev.imkr.app.R
import dev.imkr.app.pane.PaneAddress
import uniffi.imkr_mobile.SessionStarts
import uniffi.imkr_mobile.StartedSession

/** The pane of a session just [started], titled by what it [starts]. */
fun paneOf(
    started: StartedSession,
    starts: SessionStarts,
    resources: Resources,
): Route.Pane {
    val program = resources.getString(if (starts == SessionStarts.AGENT) R.string.start_agent else R.string.start_shell)
    val label = resources.getString(R.string.pane_label, program, started.session)
    return Route.Pane(PaneAddress(started.host, started.session, started.pane), label)
}
