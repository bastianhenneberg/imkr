package dev.imkr.app

import androidx.compose.ui.graphics.Color
import dev.imkr.app.sessions.Hive
import dev.imkr.app.ui.Look
import uniffi.imkr_mobile.AgentState
import uniffi.imkr_mobile.Machine
import uniffi.imkr_mobile.Pane
import uniffi.imkr_mobile.PaneCells
import uniffi.imkr_mobile.Session
import java.io.File

/**
 * mobile/look/look.txt, the values the iPhone app's tests check too
 * (apple/Tests/LookFixture.swift reads the same file): glyphs, colours,
 * the spinner, the bee's count, ages, and drawings of a session tree.
 */
object LookFixture {
    /** A drawing case: the folds it is drawn with and its lines. */
    class Case(
        val folds: Map<String, Boolean>,
        val lines: List<String>,
    )

    val colours = mutableMapOf<String, Color>()
    val windows = mutableMapOf<Int, Color>()
    val states = mutableMapOf<AgentState, Look>()
    val tones = mutableMapOf<AgentState, Color>()
    val dots = mutableListOf<Pair<Pair<AgentState, Int>, Look>>()
    val symbols = mutableMapOf<String, String>()

    /** Room left and right of what, in dp. */
    val margins = mutableMapOf<String, Float>()
    val sizes = mutableMapOf<String, Float>()
    var spinnerMs = 0L
    var spinner = emptyList<String>()
    val hives = mutableListOf<Pair<List<List<AgentState>>, Hive>>()
    val ages = mutableListOf<Pair<Long, String>>()
    val tree: Machine
    val drawn = mutableListOf<Case>()
    val tinted = mutableListOf<Case>()

    /** Panes' screens by name, and what in each is two columns. */
    val screens = mutableMapOf<String, String>()
    val wide = mutableMapOf<String, List<String>>()

    private var treeName = ""
    private val sessions = mutableListOf<Session>()
    private val closed = mutableListOf<Session>()
    private var ids = 0

    init {
        // The tests run in android/app; the file is in the repository's mobile/.
        val file =
            generateSequence(File("").absoluteFile) { it.parentFile }
                .map { File(it, "mobile/look/look.txt") }
                .first { it.isFile }
        val lines = file.readLines().iterator()
        while (lines.hasNext()) {
            val line = lines.next()
            if (line.isNotBlank() && !line.startsWith("#")) read(line.split(" "), lines)
        }
        tree = Machine(host = null, name = treeName, problem = null, sessions = sessions, closed = closed)
    }

    /** One record [f]; a drawing case takes its lines from [lines]. */
    private fun read(
        f: List<String>,
        lines: Iterator<String>,
    ) {
        when (f[0]) {
            "colour", "window", "state", "tone", "dot", "symbol" -> look(f)
            "spinner", "hive", "age" -> counted(f)
            "tree", "session", "closed" -> machine(f)
            "drawn", "tinted" -> drawing(f, lines)
            "screen" -> screens[f[1]] = generateSequence { lines.next().takeIf { it != "end" } }.joinToString("\n")
            "wide" -> wide[f[1]] = f.drop(2)
            "margin" -> margins[f[1]] = f[2].toFloat()
            "size" -> sizes[f[1]] = f[2].toFloat()
            else -> error("look.txt: what is ${f[0]}?")
        }
    }

    private fun look(f: List<String>) {
        when (f[0]) {
            "colour" -> colours[f[1]] = colour(f[2])
            "window" -> windows[f[1].toInt()] = colour(f[2])
            "state" -> states[state(f[1])] = Look(glyph(f[2]), colour(f[3]), f[4] == "bold")
            "tone" -> tones[state(f[1])] = colour(f[2])
            "dot" -> dots += (state(f[1]) to f[2].toInt()) to Look(glyph(f[3]), colour(f[4]), f[5] == "bold")
            else -> symbols[f[1]] = glyph(f[2])
        }
    }

    private fun counted(f: List<String>) {
        when (f[0]) {
            "spinner" -> {
                spinnerMs = f[1].toLong()
                spinner = f.drop(2)
            }

            "hive" -> {
                val at = f.indexOf("=")
                val bees = f.subList(1, at).map { if (it == "-") emptyList() else it.split(",").map(::state) }
                hives += bees to Hive(state(f[at + 1]), f[at + 2].toInt())
            }

            else -> {
                ages += f[1].toLong() to f[2]
            }
        }
    }

    private fun machine(f: List<String>) {
        when (f[0]) {
            "tree" -> {
                treeName = f[1]
            }

            "session" -> {
                val panes = f.drop(SESSION_FIELDS).map(::pane)
                sessions +=
                    session(f[1], *panes.toTypedArray()).copy(
                        depth = f[2].toUByte(),
                        keeper = f[3] == "keeper",
                        by = if (f[4] == "-") null else "by " + f[4],
                    )
            }

            else -> {
                closed += session(f[1]).copy(dormant = f[2])
            }
        }
    }

    /** program:window:dir[:state] */
    private fun pane(spec: String): Pane {
        val p = spec.split(":")
        val pane = pane(ids++, p[0], p[1].toInt(), p[2])
        return if (p.size > PANE_FIELDS) pane.doing(state(p[PANE_FIELDS]), AGENT_SECONDS) else pane
    }

    private fun drawing(
        f: List<String>,
        lines: Iterator<String>,
    ) {
        val folds =
            f
                .drop(1)
                .filter { it != "-" }
                .associate { it.substringBefore("=") to (it.substringAfter("=") == "open") }
        val body = generateSequence { lines.next().takeIf { it != "end" } }.toList()
        (if (f[0] == "drawn") drawn else tinted) += Case(folds, body)
    }

    /** Screen [name]'s two-column chars as the core sends them: cells, counted in UTF-16. */
    fun cells(name: String): List<PaneCells> {
        val text = screens.getValue(name)
        return wide
            .getValue(name)
            .flatMap { two ->
                generateSequence(text.indexOf(two)) { text.indexOf(two, it + two.length).takeIf { at -> at >= 0 } }
                    .takeWhile { it >= 0 }
                    .map { PaneCells(it.toUInt(), (it + two.length).toUInt(), 2u) }
                    .toList()
            }.sortedBy { it.start }
    }

    private fun state(name: String) = AgentState.valueOf(name.uppercase())

    /** The char itself, or the one at U+XXXX. */
    private fun glyph(text: String): String {
        if (!text.startsWith("U+")) return text
        return String(Character.toChars(text.drop(2).toInt(HEX)))
    }

    private fun colour(text: String): Color =
        colours[text] ?: run {
            val hex = text.substringBefore("/").toLong(HEX)
            val color = Color(OPAQUE or hex)
            if ("/" in text) color.copy(alpha = text.substringAfter("/").toFloat()) else color
        }

    private const val HEX = 16
    private const val OPAQUE = 0xFF000000
    private const val AGENT_SECONDS = 5
    private const val SESSION_FIELDS = 5
    private const val PANE_FIELDS = 3
}
