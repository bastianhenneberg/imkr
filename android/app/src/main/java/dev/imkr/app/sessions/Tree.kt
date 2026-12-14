package dev.imkr.app.sessions

import uniffi.imkr_mobile.AgentState
import uniffi.imkr_mobile.Machine
import uniffi.imkr_mobile.Pane
import uniffi.imkr_mobile.Session

/**
 * What a tree line comes from, which gives it its colour: a line has the
 * colour of what it comes from, all along (Bastian, 14.12.2026; src/sidebar.rs
 * `origin`). A state colours no line: the dots and the bee show it.
 */
sealed interface Tint {
    /** A machine, in its heading's colour: cyan, grey when it does not answer. */
    data class Machine(
        val off: Boolean,
    ) : Tint

    /** A keeper or a bee, in the keeper's honey of its symbol. */
    data object Keeper : Tint

    /** A session of its own, in its name's colour, the text's. */
    data object Session : Tint

    /** A window, in the window's colour. */
    data class Window(
        val number: Int,
    ) : Tint

    /** The closed group, in its heading's grey. */
    data object Closed : Tint
}

/** What a session is, which gives it its symbol: a keeper, a bee (a session another one started), else a session. */
enum class Kind { Session, Keeper, Bee }

fun kindOf(session: Session): Kind =
    when {
        session.keeper -> Kind.Keeper
        session.depth > 0u -> Kind.Bee
        else -> Kind.Session
    }

/** The order states count in, most urgent first (src/protocol.rs `SESSION_ORDER`). */
internal val STATE_ORDER =
    listOf(
        AgentState.BLOCKED,
        AgentState.FAILED,
        AgentState.WORKING,
        AgentState.BACKGROUND,
        AgentState.DONE,
        AgentState.IDLE,
    )

/** The most urgent of [states], idle without one. */
fun urgent(states: List<AgentState>): AgentState = states.minByOrNull { STATE_ORDER.indexOf(it) } ?: AgentState.IDLE

/** A session's state as its keeper counts it: the most urgent of its agents' (src/sidebar.rs `session_state`). */
fun stateOf(session: Session): AgentState {
    val states = session.dots.map { it.state } + session.panes.mapNotNull { it.agent }
    return urgent(states)
}

/**
 * How a row joins the line of its parent: in from above to the row, [to],
 * and on down to its next sibling, [next], both in the colour of the parent
 * the line comes from; a row without [next] is the last, a corner.
 */
data class Joint(
    val to: Tint,
    val next: Tint?,
)

/**
 * The tree lines a row draws, column by column as a file tree does. Columns
 * `0 until rails.size` carry a line through the whole row where not `null`:
 * an ancestor's line on to its next child further down, in that ancestor's
 * tint. The next column holds the row's [joint] to its parent, if it has
 * one. [down] starts the row's own line under it to its first child, in the
 * row's tint: in the column after the joint, or in that of the joint for a
 * row without one. Each line has the colour of what it comes from.
 */
data class Lines(
    val rails: List<Tint?>,
    val joint: Joint? = null,
    val down: Tint? = null,
) {
    /** The column of the joint: the row's own content starts one further in. */
    val column: Int get() = rails.size
}

/** A row of the session list, and its tree lines. */
sealed interface Row {
    val lines: Lines

    /** A machine; shut, [hidden] says what goes on in all of its sessions. */
    data class MachineRow(
        val machine: Machine,
        val home: Boolean,
        val open: Boolean,
        override val lines: Lines,
        val hidden: Summary = Summary.NONE,
    ) : Row

    /**
     * A session; [byLines] for the line under it that says who started it.
     * Shut, [hidden] says what goes on in the sessions under it (its own
     * agents keep their dots). [gapLines] for the empty space above a
     * machine's session whose machine's session above it is open, so its
     * windows and bees end before this one: the lines that pass through it.
     */
    data class SessionRow(
        val session: Session,
        val open: Boolean,
        override val lines: Lines,
        val byLines: Lines?,
        val hidden: Summary = Summary.NONE,
        val gapLines: Lines? = null,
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
 * its sessions, under each its [windows] with their panes and then the sessions
 * it started (its bees), and the machine's closed group last.
 */
fun treeRows(
    machines: List<Machine>,
    folds: Map<String, Boolean>,
    windows: (Session) -> List<Window> = ::windowsOf,
): List<Row> =
    buildList {
        for (machine in machines) {
            val (key, starts) = Folds.machine(machine)
            val open = folds[key] ?: starts
            val roots = if (open) forest(machine.sessions) else emptyList()
            val closed = open && machine.closed.isNotEmpty()
            // The machine's line, in its heading's colour, to its sessions, then the closed group.
            val own = Tint.Machine(off = machine.problem != null)
            val count = roots.size + if (closed) 1 else 0
            // Home by its address, not its place: the list may show another machine alone.
            val home = machine.host == null
            val hidden = if (open) Summary.NONE else shutSummary(machine.sessions)
            add(Row.MachineRow(machine, home, open, Lines(emptyList(), down = own.takeIf { count > 0 }), hidden))
            // A gap ends a session above that is open and shows what is under it; shut ones stay close.
            var openAbove = false
            roots.forEachIndexed { j, node ->
                val start = size
                addSession(node, emptyList(), joint(own, j, count), Shape(folds, windows), gap = openAbove)
                openAbove = size - start > 1
            }
            if (closed) addClosed(machine, own, folds)
        }
    }

/** A session and the sessions it started. */
private class Node(
    val session: Session,
) {
    val kids = mutableListOf<Node>()

    /** Every session under it, down to the deepest. */
    val below: List<Session> get() = kids.flatMap { listOf(it.session) + it.below }

    /** What its lines show: the keeper's honey for a keeper and a bee, else the text's colour. */
    val tint: Tint get() = if (kindOf(session) == Kind.Session) Tint.Session else Tint.Keeper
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

/** What the tree shows of a session: as far as [folds] open it, its [windows]. */
private class Shape(
    val folds: Map<String, Boolean>,
    val windows: (Session) -> List<Window>,
)

/** The joint of child [i] of [count] to a parent whose lines are [from]: the last one's a corner. */
private fun joint(
    from: Tint,
    i: Int,
    count: Int,
) = Joint(from, from.takeIf { i < count - 1 })

/**
 * A session with [rails] before it and its [joint] to its parent; with [gap]
 * set apart from what is above it, its parent's line passing through.
 */
private fun MutableList<Row>.addSession(
    node: Node,
    rails: List<Tint?>,
    joint: Joint,
    shape: Shape,
    gap: Boolean = false,
) {
    val session = node.session
    val (key, starts) = Folds.session(session)
    val open = shape.folds[key] ?: starts
    val windows = if (open) shape.windows(session) else emptyList()
    val kids = if (open) node.kids else emptyList()
    // The session's line, in its own colour, to its windows, then its bees.
    val own = node.tint
    val count = windows.size + kids.size
    val down = own.takeIf { count > 0 }
    val under = rails + joint.next
    add(
        Row.SessionRow(
            session,
            open,
            Lines(rails, joint, down),
            byLines = session.by?.let { Lines(under + down) },
            hidden = if (open) openSummary(node.below) else shutSummary(node.below),
            gapLines = Lines(rails + joint.to).takeIf { gap },
        ),
    )
    windows.forEachIndexed { i, window ->
        val toWindow = joint(own, i, count)
        val tint = Tint.Window(window.number)
        add(Row.WindowRow(session, window, Lines(under, toWindow, down = tint)))
        val inWindow = under + toWindow.next
        window.panes.indices.forEach { j ->
            add(Row.PaneRow(session, window.panes[j], Lines(inWindow, joint(tint, j, window.panes.size))))
        }
    }
    kids.forEachIndexed { i, kid -> addSession(kid, under, joint(own, windows.size + i, count), shape) }
}

/** The closed group: always the machine's last row, from the machine's line [from], its sessions under it. */
private fun MutableList<Row>.addClosed(
    machine: Machine,
    from: Tint,
    folds: Map<String, Boolean>,
) {
    val (key, starts) = Folds.closed(machine)
    val open = folds[key] ?: starts
    add(Row.ClosedRow(machine, open, Lines(emptyList(), Joint(from, null), down = Tint.Closed.takeIf { open })))
    if (!open) return
    machine.closed.indices.forEach { i ->
        add(Row.DormantRow(machine.closed[i], Lines(listOf(null), joint(Tint.Closed, i, machine.closed.size))))
    }
}
