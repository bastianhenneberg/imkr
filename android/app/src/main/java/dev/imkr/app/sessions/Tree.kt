package dev.imkr.app.sessions

import uniffi.imkr_mobile.Machine
import uniffi.imkr_mobile.Pane
import uniffi.imkr_mobile.Session

/** How a row joins the line of its parent: a branch, or the last one (a corner). */
enum class Joint { TEE, CORNER }

/**
 * The tree lines a row draws, column by column as a file tree does. Columns
 * `0 until rails.size` carry a line through the whole row where `true`: an
 * ancestor with more children further down. The next column holds the row's
 * [joint] to its parent, if it has one. [down] starts a line under the row
 * to its own children: in the column after the joint, or in that of the joint
 * for a row without one.
 */
data class Lines(
    val rails: List<Boolean>,
    val joint: Joint? = null,
    val down: Boolean = false,
) {
    /** The column of the joint: the row's own content starts one further in. */
    val column: Int get() = rails.size
}

/** A row of the session list, and its tree lines. */
sealed interface Row {
    val lines: Lines

    data class MachineRow(
        val machine: Machine,
        val home: Boolean,
        val open: Boolean,
        override val lines: Lines,
    ) : Row

    /** A session; [byLines] for the line under it that says who started it. */
    data class SessionRow(
        val session: Session,
        val open: Boolean,
        override val lines: Lines,
        val byLines: Lines?,
    ) : Row

    /** A window of a session, the group its panes hang from. */
    data class WindowRow(
        val session: Session,
        val window: Window,
        override val lines: Lines,
    ) : Row

    data class PaneRow(
        val session: Session,
        val pane: Pane,
        override val lines: Lines,
    ) : Row

    /** A machine's group of stopped and closed sessions. */
    data class ClosedRow(
        val machine: Machine,
        val open: Boolean,
        override val lines: Lines,
    ) : Row

    data class DormantRow(
        val session: Session,
        override val lines: Lines,
    ) : Row
}

/**
 * A window of a session, as imkr numbers it: its [name] (the window's own, else
 * its first pane's directory) and its [panes] in the machine's order.
 */
data class Window(
    val number: Int,
    val name: String,
    val panes: List<Pane>,
)

/** [session]'s windows, by number, each with its panes. */
fun windowsOf(session: Session): List<Window> =
    session.panes
        .groupBy { it.window.toInt() }
        .toSortedMap()
        .map { (number, panes) -> Window(number, panes.first().dir, panes) }

/**
 * The session list as a tree, as far as [folds] open it: a machine, under it
 * its sessions, under each its windows with their panes and then the sessions
 * it started (its bees), and the machine's closed group last.
 */
fun treeRows(
    machines: List<Machine>,
    folds: Map<String, Boolean>,
): List<Row> =
    buildList {
        machines.forEachIndexed { i, machine ->
            val (key, starts) = Folds.machine(machine)
            val open = folds[key] ?: starts
            val roots = if (open) forest(machine.sessions) else emptyList()
            val closed = open && machine.closed.isNotEmpty()
            val lines = Lines(emptyList(), down = roots.isNotEmpty() || closed)
            add(Row.MachineRow(machine, home = i == 0, open, lines))
            roots.forEachIndexed { j, node ->
                addSession(node, emptyList(), last = !closed && j == roots.lastIndex, folds)
            }
            if (closed) addClosed(machine, folds)
        }
    }

/** A session and the sessions it started. */
private class Node(
    val session: Session,
) {
    val kids = mutableListOf<Node>()
}

/** The sessions under their starters: each under the nearest session above it that is less deep. */
private fun forest(sessions: List<Session>): List<Node> {
    val roots = mutableListOf<Node>()
    val above = ArrayDeque<Node>()
    for (session in sessions) {
        val node = Node(session)
        while (above.isNotEmpty() && above.last().session.depth >= session.depth) above.removeLast()
        (above.lastOrNull()?.kids ?: roots).add(node)
        above.addLast(node)
    }
    return roots
}

private fun joint(last: Boolean) = if (last) Joint.CORNER else Joint.TEE

private fun MutableList<Row>.addSession(
    node: Node,
    rails: List<Boolean>,
    last: Boolean,
    folds: Map<String, Boolean>,
) {
    val session = node.session
    val (key, starts) = Folds.session(session)
    val open = folds[key] ?: starts
    val windows = if (open) windowsOf(session) else emptyList()
    val kids = if (open) node.kids else emptyList()
    val down = windows.isNotEmpty() || kids.isNotEmpty()
    val under = rails + !last
    add(
        Row.SessionRow(
            session,
            open,
            Lines(rails, joint(last), down),
            byLines = session.by?.let { Lines(under + down) },
        ),
    )
    windows.forEachIndexed { i, window ->
        val lastWindow = kids.isEmpty() && i == windows.lastIndex
        add(Row.WindowRow(session, window, Lines(under, joint(lastWindow), down = true)))
        val inWindow = under + !lastWindow
        window.panes.forEachIndexed { j, pane ->
            add(Row.PaneRow(session, pane, Lines(inWindow, joint(j == window.panes.lastIndex))))
        }
    }
    kids.forEachIndexed { i, kid -> addSession(kid, under, last = i == kids.lastIndex, folds) }
}

/** The closed group: always the machine's last row, its sessions under it. */
private fun MutableList<Row>.addClosed(
    machine: Machine,
    folds: Map<String, Boolean>,
) {
    val (key, starts) = Folds.closed(machine)
    val open = folds[key] ?: starts
    add(Row.ClosedRow(machine, open, Lines(emptyList(), Joint.CORNER, down = open)))
    if (!open) return
    machine.closed.forEachIndexed { i, session ->
        add(Row.DormantRow(session, Lines(listOf(false), joint(i == machine.closed.lastIndex))))
    }
}
