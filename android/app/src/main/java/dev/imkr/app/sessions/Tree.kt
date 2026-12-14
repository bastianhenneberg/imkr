package dev.imkr.app.sessions

import uniffi.imkr_mobile.AgentState
import uniffi.imkr_mobile.Machine
import uniffi.imkr_mobile.Pane
import uniffi.imkr_mobile.Session

/**
 * What a tree line leads to, which gives it its colour: the state of what is
 * there, so a red line leads to what waits for the person (src/sidebar.rs
 * `tint`).
 */
sealed interface Tint {
    /**
     * An agent's pane, a window's most urgent agent, a session's most urgent
     * agent with its bees' down to the deepest; idle where nothing runs.
     */
    data class State(
        val state: AgentState,
    ) : Tint

    /** The closed group and the sessions in it. */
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
 * How a row joins the line of its parent: in from above to the row, [to]
 * (the row's own), and on down to its next sibling, [next]; a row without
 * one is the last, a corner.
 */
data class Joint(
    val to: Tint,
    val next: Tint?,
)

/**
 * The tree lines a row draws, column by column as a file tree does. Columns
 * `0 until rails.size` carry a line through the whole row where not `null`:
 * an ancestor's line on to its next child further down, in that child's
 * tint. The next column holds the row's [joint] to its parent, if it has
 * one. [down] starts a line under the row to its own first child, in that
 * child's tint: in the column after the joint, or in that of the joint for a
 * row without one. Each line has the colour of what it leads to.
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
     * agents keep their dots).
     */
    data class SessionRow(
        val session: Session,
        val open: Boolean,
        override val lines: Lines,
        val byLines: Lines?,
        val hidden: Summary = Summary.NONE,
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

/** What a line to a window shows: its most urgent agent's state. */
val Window.tint: Tint get() = Tint.State(urgent(panes.mapNotNull { it.agent }))

/** What a line to a pane shows: its agent's state, idle for a shell. */
val Pane.tint: Tint get() = Tint.State(agent ?: AgentState.IDLE)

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
            // What the machine's line leads to, from the top: its sessions, then the closed group.
            val tints = roots.map { it.tint } + listOfNotNull(Tint.Closed.takeIf { closed })
            // Home by its address, not its place: the list may show another machine alone.
            val home = machine.host == null
            val hidden = if (open) Summary.NONE else shutSummary(machine.sessions)
            add(Row.MachineRow(machine, home, open, Lines(emptyList(), down = tints.firstOrNull()), hidden))
            roots.forEachIndexed { j, node ->
                addSession(node, emptyList(), next = tints.getOrNull(j + 1), Shape(folds, windows))
            }
            if (closed) addClosed(machine, folds)
        }
    }

/** A session and the sessions it started. */
private class Node(
    val session: Session,
) {
    val kids = mutableListOf<Node>()

    /** Every session under it, down to the deepest. */
    val below: List<Session> get() = kids.flatMap { listOf(it.session) + it.below }

    /** What a line to it shows: the most urgent state of it and every session under it. */
    val tint: Tint get() = Tint.State(urgent((listOf(session) + below).map(::stateOf)))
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

/** A session with [rails] before it and [next], its next sibling's tint (`null`: it is the last). */
private fun MutableList<Row>.addSession(
    node: Node,
    rails: List<Tint?>,
    next: Tint?,
    shape: Shape,
) {
    val session = node.session
    val (key, starts) = Folds.session(session)
    val open = shape.folds[key] ?: starts
    val windows = if (open) shape.windows(session) else emptyList()
    val kids = if (open) node.kids else emptyList()
    // What the session's line leads to, from the top: its windows, then its bees.
    val tints = windows.map { it.tint } + kids.map { it.tint }
    val down = tints.firstOrNull()
    val under = rails + next
    add(
        Row.SessionRow(
            session,
            open,
            Lines(rails, Joint(node.tint, next), down),
            byLines = session.by?.let { Lines(under + down) },
            hidden = if (open) openSummary(node.below) else shutSummary(node.below),
        ),
    )
    windows.forEachIndexed { i, window ->
        val after = tints.getOrNull(i + 1)
        val panes = window.panes.map { it.tint }
        add(Row.WindowRow(session, window, Lines(under, Joint(window.tint, after), down = panes.firstOrNull())))
        val inWindow = under + after
        window.panes.forEachIndexed { j, pane ->
            add(Row.PaneRow(session, pane, Lines(inWindow, Joint(panes[j], panes.getOrNull(j + 1)))))
        }
    }
    kids.forEachIndexed { i, kid -> addSession(kid, under, next = tints.getOrNull(windows.size + i + 1), shape) }
}

/** The closed group: always the machine's last row, its sessions under it. */
private fun MutableList<Row>.addClosed(
    machine: Machine,
    folds: Map<String, Boolean>,
) {
    val (key, starts) = Folds.closed(machine)
    val open = folds[key] ?: starts
    add(Row.ClosedRow(machine, open, Lines(emptyList(), Joint(Tint.Closed, null), down = Tint.Closed.takeIf { open })))
    if (!open) return
    machine.closed.forEachIndexed { i, session ->
        val more = Tint.Closed.takeIf { i < machine.closed.lastIndex }
        add(Row.DormantRow(session, Lines(listOf(null), Joint(Tint.Closed, more))))
    }
}
