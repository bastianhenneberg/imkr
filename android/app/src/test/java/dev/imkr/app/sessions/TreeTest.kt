package dev.imkr.app.sessions

import dev.imkr.app.STATE
import dev.imkr.app.doing
import dev.imkr.app.pane
import dev.imkr.app.session
import dev.imkr.app.ui.Honey
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.imkr_mobile.AgentState.BLOCKED
import uniffi.imkr_mobile.AgentState.DONE
import uniffi.imkr_mobile.AgentState.IDLE
import uniffi.imkr_mobile.AgentState.WORKING
import uniffi.imkr_mobile.Machine

class TreeTest {
    /**
     * A keeper with two panes, its bee, that bee's bee and its bee (depth 0 to 3),
     * another session, two closed ones. The keeper's agent works, its bee is
     * done, the bee's bee waits for the person, the deepest is idle.
     */
    private val machine =
        Machine(
            host = null,
            name = "box",
            problem = null,
            sessions =
                listOf(
                    session("keeper", pane(0, "claude", 1, "k").doing(WORKING, 5), pane(1, "zsh", 2, "k"))
                        .copy(keeper = true),
                    session("bee", pane(2, "claude", 1, "b").doing(DONE, 5)).copy(depth = 1u),
                    session("bee2", pane(3, "codex", 1, "c").doing(BLOCKED, 5)).copy(depth = 2u, by = "by laptop:x/0"),
                    session("bee3", pane(4, "claude", 1, "d").doing(IDLE, 5)).copy(depth = 3u),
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
                    is Row.WindowRow -> "window ${row.window.number} ${row.window.name}"
                    is Row.PaneRow -> row.pane.program
                    is Row.ClosedRow -> "closed"
                    is Row.DormantRow -> row.session.name
                }
            val text = draw(row.lines) + label
            if (row is Row.SessionRow && row.byLines != null) text + "\n" + draw(row.byLines) + "by" else text
        }

    private fun draw(lines: Lines): String =
        lines.rails.joinToString("") { if (it != null) "│ " else "  " } +
            when {
                lines.joint == null -> ""
                lines.joint.next != null -> "├─"
                else -> "└─"
            } + if (lines.down != null) "┬ " else "  "

    /**
     * The same rows' lines by colour, a letter for what each comes from:
     * Machine, Keeper (and bee), Session of its own, a window's number,
     * Closed; `.` for no line. Per row the rails, then the joint in to the
     * row and on to its next sibling, then the line down.
     */
    private fun tinted(folds: Map<String, Boolean> = emptyMap()): List<String> =
        treeRows(listOf(machine), folds).map { row ->
            val lines = row.lines
            lines.rails.joinToString("") { letter(it) } + " " +
                lines.joint?.let { letter(it.to) + letter(it.next) }.orEmpty() + " " + letter(lines.down)
        }

    private fun letter(tint: Tint?): String =
        when (tint) {
            null -> "."
            is Tint.Machine -> if (tint.off) "m" else "M"
            Tint.Keeper -> "K"
            Tint.Session -> "S"
            is Tint.Window -> "${tint.number}"
            Tint.Closed -> "C"
        }

    @Test
    fun `sessions, their windows, panes and bees down to depth 3 hang from their parents`() {
        assertEquals(
            """
            ┬ box
            ├─┬ keeper
            │ ├─┬ window 1 k
            │ │ └─  claude
            │ ├─┬ window 2 k
            │ │ └─  zsh
            │ └─┬ bee
            │   ├─┬ window 1 b
            │   │ └─  claude
            │   └─┬ bee2
            │     │   by
            │     ├─┬ window 1 c
            │     │ └─  codex
            │     └─┬ bee3
            │       └─┬ window 1 d
            │         └─  claude
            ├─┬ other
            │ └─┬ window 1 o
            │   └─  zsh
            └─  closed
            """.trimIndent(),
            drawn(),
        )
    }

    /**
     * Bastian's rule A (14.12.2026), as in the sidebar (src/sidebar.rs `origin`): a line has the colour of
     * what it comes from — the machine's cyan, a keeper's and a bee's honey, a window's colour, a session of
     * its own the text's. No state colours a line: bee2 waits, and no line is red for it.
     */
    @Test
    fun `each line has the colour of what it comes from`() {
        assertEquals(
            listOf(
                // box: its line down to the keeper.
                "  M",
                // keeper: in from the box, the box's line on to the other session; down to its windows.
                " MM K",
                // Its windows, the keeper's line on past them to the bee; each window's line to its pane.
                "M KK 1",
                "MK 1. .",
                "M KK 2",
                "MK 2. .",
                // The bee, the keeper's last; its window, its bee2 on its honey line.
                "M K. K",
                "M. KK 1",
                "M.K 1. .",
                // bee2 waits, its lines honey all the same; bee3, idle, the same.
                "M. K. K",
                "M.. KK 1",
                "M..K 1. .",
                "M.. K. K",
                "M... K. 1",
                "M.... 1. .",
                // The other session, its line in the text's colour; the closed group, the box's last.
                " MM S",
                "M S. 1",
                "M. 1. .",
                " M. .",
            ),
            tinted(),
        )
        // The closed group open: its line to its sessions in its grey.
        val closed = tinted(mapOf(Folds.closed(machine).first to true))
        assertEquals(listOf(" M. C", ". CC .", ". C. ."), closed.takeLast(3))
        // A machine that does not answer, opened: its line in its heading's grey.
        val off = machine.copy(problem = "offline")
        val rows = treeRows(listOf(off), mapOf(Folds.machine(off).first to true))
        assertEquals(Tint.Machine(off = true), rows.first().lines.down)
    }

    /**
     * As the sidebar's empty row (src/sidebar.rs `draw_node`): a machine's session after an open one stands a
     * gap below it, the machine's line passing through, so the open one's windows and bees end before it.
     * After a shut one it stands close, as before; the first session and the bees have none.
     */
    @Test
    fun `a machine's session after an open one is set apart, after a shut one and among bees not`() {
        val three = machine.copy(sessions = machine.sessions + session("third", pane(6, "zsh", 1, "t")))
        val keeper = Folds.session(three.sessions[0]).first
        val other = Folds.session(three.sessions[4]).first

        fun gaps(folds: Map<String, Boolean>) =
            treeRows(listOf(three), folds)
                .filterIsInstance<Row.SessionRow>()
                .filter { it.session.depth.toInt() == 0 }
                .map { it.gapLines }
        val machineLine = Lines(listOf(Tint.Machine(false)))
        // All open: a gap before other and third; the bees none.
        assertEquals(listOf(null, machineLine, machineLine), gaps(emptyMap()))
        val bees =
            treeRows(listOf(three), emptyMap())
                .filterIsInstance<Row.SessionRow>()
                .filter { it.session.depth.toInt() > 0 }
        assertEquals(listOf(null, null, null), bees.map { it.gapLines })
        // The keeper shut, other open: other close under it, third apart.
        assertEquals(listOf(null, null, machineLine), gaps(mapOf(keeper to false)))
        // The keeper open, other shut: other apart, third close under it.
        assertEquals(listOf(null, machineLine, null), gaps(mapOf(other to false)))
        // All shut: close, as before the gap.
        assertEquals(listOf(null, null, null), gaps(mapOf(keeper to false, other to false)))
    }

    /** In a window of two panes the lines to its panes have the window's colour, whatever its agents do. */
    @Test
    fun `a window's panes hang on lines in its colour`() {
        val split =
            session("split", pane(0, "claude", 1, "web").doing(BLOCKED, 5), pane(1, "zsh", 1, "web"))
        val rows = treeRows(listOf(machine.copy(sessions = listOf(split), closed = emptyList())), emptyMap())
        val lines = rows.map { row -> row.lines.joint?.let { letter(it.to) + letter(it.next) } }
        // box, the session, its window (down to its first pane), the waiting agent, the shell.
        assertEquals(listOf(null, "M.", "S.", "11", "1."), lines)
        assertEquals("1", letter(rows[2].lines.down))
    }

    @Test
    fun `a session's kind gives its symbol`() {
        val session = machine.sessions[4]
        assertEquals(Kind.Session, kindOf(session))
        assertEquals(Kind.Keeper, kindOf(session.copy(keeper = true, depth = 1u)))
        assertEquals(Kind.Bee, kindOf(session.copy(depth = 1u)))
    }

    @Test
    fun `a shut session hides its panes and its bees, the next one closes the branch`() {
        assertEquals(
            """
            ┬ box
            ├─┬ keeper
            │ ├─┬ window 1 k
            │ │ └─  claude
            │ ├─┬ window 2 k
            │ │ └─  zsh
            │ └─  bee
            ├─┬ other
            │ └─┬ window 1 o
            │   └─  zsh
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
            │ └─┬ window 1 o
            │   └─  zsh
            └─  closed
            """.trimIndent(),
            drawn(mapOf(Folds.session(machine.sessions[0]).first to false)),
        )
    }

    /**
     * The core sends a keeper that another keeper started at depth 0 with a `by`
     * (`mobile/core/src/sessions.rs`): drawn as a root of the machine, who started it
     * under its name, its own bee under it — not on the other keeper's branch.
     */
    @Test
    fun `a keeper started by a keeper is drawn at the root with its bees`() {
        val keepers =
            Machine(
                host = null,
                name = "codingmachine",
                problem = null,
                sessions =
                    listOf(
                        session("laravel-rust", pane(0, "claude", 1, "lr")).copy(keeper = true),
                        session("site", pane(1, "claude", 1, "s")).copy(depth = 1u),
                        session("laravel-rust-starter", pane(2, "claude", 1, "st"))
                            .copy(keeper = true, by = "by laravel-rust/0"),
                        session("starter-docs", pane(3, "claude", 1, "sd")).copy(depth = 1u),
                    ),
                closed = emptyList(),
            )
        val rows = treeRows(listOf(keepers), emptyMap())
        val lines =
            rows.joinToString("\n") { row ->
                val label =
                    when (row) {
                        is Row.SessionRow -> row.session.name
                        is Row.WindowRow -> "window"
                        is Row.PaneRow -> row.pane.program
                        else -> row::class.simpleName.orEmpty()
                    }
                val text = draw(row.lines) + label
                if (row is Row.SessionRow && row.byLines != null) text + "\n" + draw(row.byLines) + "by" else text
            }
        assertEquals(
            """
            ┬ MachineRow
            ├─┬ laravel-rust
            │ ├─┬ window
            │ │ └─  claude
            │ └─┬ site
            │   └─┬ window
            │     └─  claude
            └─┬ laravel-rust-starter
              │   by
              ├─┬ window
              │ └─  claude
              └─┬ starter-docs
                └─┬ window
                  └─  claude
            """.trimIndent(),
            lines,
        )
        val starter = rows.filterIsInstance<Row.SessionRow>().single { it.session.name == "laravel-rust-starter" }
        assertEquals(Kind.Keeper, kindOf(starter.session))
    }

    @Test
    fun `panes of one window hang together under it, windows in their numbers' order`() {
        val split =
            session(
                "split",
                pane(7, "zsh", 2, "docs"),
                pane(3, "claude", 1, "web"),
                pane(4, "cargo", 1, "web"),
                pane(9, "claude", 2, "docs"),
            )
        val windows = windowsOf(split)
        assertEquals(listOf(1, 2), windows.map { it.number })
        assertEquals(listOf("web", "docs"), windows.map { it.name })
        assertEquals(listOf(listOf(3uL, 4uL), listOf(7uL, 9uL)), windows.map { w -> w.panes.map { it.id } })
    }

    @Test
    fun `a session's fold is kept by its machine and name`() {
        assertEquals("session::bee" to true, Folds.session(machine.sessions[1]))
        assertEquals("session:laptop:site" to true, Folds.session(session("site").copy(host = "laptop")))
    }

    @Test
    fun `the machine paired with is home by its address, also when the list shows another alone`() {
        val rows = treeRows(STATE.machines, emptyMap()).filterIsInstance<Row.MachineRow>()
        assertEquals(listOf(true, false, false, false), rows.map { it.home })
        val laptop = treeRows(STATE.machines.filter { it.name == "laptop" }, emptyMap())
        assertEquals(false, (laptop.first() as Row.MachineRow).home)
    }

    /** A keeper's hive and a bee's bee in the keeper's honey, a session's own symbol in the text's colour. */
    @Test
    fun `a keeper and a bee's bee in the keeper's honey`() {
        assertEquals(Honey.accent, Honey.keeper)
        assertEquals(Honey.keeper, kindTone(Kind.Keeper))
        assertEquals(Honey.keeper, kindTone(Kind.Bee))
        assertEquals(Honey.text, kindTone(Kind.Session))
    }

    /**
     * Rule A piece by piece: every piece of every line — a rail through a row, a joint in and on, a line
     * down — has the colour of the row it comes from, the nearest row above whose content starts in its
     * column. That row's colour is told from what the row is, not from its lines.
     */
    @Test
    fun `every piece of a line has the colour of what it comes from`() {
        val rows =
            treeRows(listOf(machine), mapOf(Folds.closed(machine).first to true)) +
                machine.copy(host = "laptop", name = "laptop", problem = "offline").let {
                    treeRows(listOf(it), mapOf(Folds.machine(it).first to true))
                }
        val content: (Lines) -> Int = { if (it.joint != null) it.column + 1 else it.column }
        var pieces = 0
        val colours = mutableSetOf<Tint>()
        rows.forEachIndexed { y, row ->
            val lines = row.lines

            fun check(
                x: Int,
                tint: Tint,
                from: Int,
            ) {
                val origin = (from downTo 0).first { content(rows[it].lines) == x }
                assertEquals("row $y, column $x, from row $origin", ownTint(rows[origin]), tint)
                colours += tint
                pieces++
            }
            lines.rails.forEachIndexed { x, rail -> rail?.let { check(x, it, y - 1) } }
            lines.joint?.let { joint ->
                check(lines.column, joint.to, y - 1)
                joint.next?.let { check(lines.column, it, y - 1) }
            }
            lines.down?.let { check(content(lines), it, y) }
        }
        assertTrue("$pieces", pieces > 40)
        assertEquals(
            setOf(
                Tint.Machine(false),
                Tint.Machine(true),
                Tint.Keeper,
                Tint.Session,
                Tint.Window(1),
                Tint.Window(2),
                Tint.Closed,
            ),
            colours,
        )
    }

    /** The colour of the lines from [row], told from what the row is: `null` for one nothing hangs from. */
    private fun ownTint(row: Row): Tint? =
        when (row) {
            is Row.MachineRow -> Tint.Machine(off = row.machine.problem != null)
            is Row.SessionRow -> if (row.session.keeper || row.session.depth > 0u) Tint.Keeper else Tint.Session
            is Row.WindowRow -> Tint.Window(row.window.number)
            is Row.ClosedRow -> Tint.Closed
            is Row.PaneRow, is Row.DormantRow -> null
        }
}
