package dev.imkr.app.sessions

import androidx.annotation.StringRes
import dev.imkr.app.R

/** An agent's state as imkr reports it (`working`, `blocked`, …), for the eye. */
enum class AgentState(
    @param:StringRes val label: Int,
) {
    Working(R.string.agent_working),

    /** imkr's `blocked`: the agent waits for an answer. */
    Waiting(R.string.agent_waiting),
    Done(R.string.agent_done),
    Failed(R.string.agent_failed),
    Idle(R.string.agent_idle),
    ;

    companion object {
        /** The state named [name], `null` for a pane without an agent or a state this app does not know. */
        fun of(name: String): AgentState? =
            when (name) {
                "working" -> Working
                "blocked" -> Waiting
                "done" -> Done
                "failed" -> Failed
                "idle" -> Idle
                else -> null
            }
    }
}
