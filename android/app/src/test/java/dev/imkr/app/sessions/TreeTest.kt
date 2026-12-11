package dev.imkr.app.sessions

import dev.imkr.app.pane
import dev.imkr.app.session
import org.junit.Assert.assertEquals
import org.junit.Test
import uniffi.imkr_mobile.Machine

class TreeTest {
    /**
     * A keeper with two panes, its bee, that bee's bee and its bee (depth 0 to 3),
     * another session, two closed ones.
     */
    private val machine =
        Machine(
            host = null,
            name = "box",
            problem = null,
            sessions =
                listOf(
                    session("keeper", pane(0, "claude", 1, "k"), pane(1, "zsh", 2, "k")),
                    session("bee", pane(2, "claude", 1, "b")).copy(depth = 1u),
                    session("bee2", pane(3, "codex", 1, "c")).copy(depth = 2u, by = "by laptop:x/0"),
                    session("bee3", pane(4, "claude", 1, "d")).copy(depth = 3u),
                    session("other", pane(5, "zsh", 1, "o")),
                ),
            closed = listOf(session("old").copy(dormant = "closed"), session("older").copy(dormant = "stopped")),
        )

    /** The rows as a file tree in text: what the lines draw, and a `┬` where a line starts down. */
    private fun drawn(folds: Map<String, Boolean> = emptyMap()): String =
        treeRows(listOf(machine), folds).joinToString("\n") { row ->
            val label =
                when (row) {
                    is Row.MachineRow -> row.machine.name
                    is Row.SessionRow -> row.session.name
                    is Row.PaneRow -> row.pane.program
                    is Row.ClosedRow -> "closed"
                    is Row.DormantRow -> row.session.name
                }
            val text = draw(row.lines) + label
            if (row is Row.SessionRow && row.byLines != null) text + "\n" + draw(row.byLines) + "by" else text
        }

    private fun draw(lines: Lines): String =
        lines.rails.joinToString("") { if (it) "│ " else "  " } +
            when (lines.joint) {
                Joint.TEE -> "├─"
                Joint.CORNER -> "└─"
                null -> ""
            } + if (lines.down) "┬ " else "  "

    @Test
    fun `sessions, panes and bees down to depth 3 hang from their parents`() {
        assertEquals(
            """
            ┬ box
            ├─┬ keeper
            │ ├─  claude
            │ ├─  zsh
            │ └─┬ bee
            │   ├─  claude
            │   └─┬ bee2
            │     │   by
            │     ├─  codex
            │     └─┬ bee3
            │       └─  claude
            ├─┬ other
            │ └─  zsh
            └─  closed
            """.trimIndent(),
            drawn(),
        )
    }

    @Test
    fun `a shut session hides its panes and its bees, the next one closes the branch`() {
        assertEquals(
            """
            ┬ box
            ├─┬ keeper
            │ ├─  claude
            │ ├─  zsh
            │ └─  bee
            ├─┬ other
            │ └─  zsh
            └─┬ closed
              ├─  old
              └─  older
            """.trimIndent(),
            drawn(mapOf(Folds.session(machine.sessions[1]).first to false, Folds.closed(machine).first to true)),
        )
    }

    @Test
    fun `a shut machine shows only itself, a shut keeper only the other sessions`() {
        assertEquals("  box", drawn(mapOf(Folds.machine(machine).first to false)))
        assertEquals(
            """
            ┬ box
            ├─  keeper
            ├─┬ other
            │ └─  zsh
            └─  closed
            """.trimIndent(),
            drawn(mapOf(Folds.session(machine.sessions[0]).first to false)),
        )
    }

    @Test
    fun `a session's fold is kept by its machine and name`() {
        assertEquals("session::bee" to true, Folds.session(machine.sessions[1]))
        assertEquals("session:laptop:site" to true, Folds.session(session("site").copy(host = "laptop")))
    }
}
