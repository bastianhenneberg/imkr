import ImkrCore

// Conversations as the core gives them (Android: app/src/test/.../talk/Talks.kt, the same values).

func talk(
    _ rows: TalkRow..., number: UInt64 = 1, state: AgentState = .idle, asks: TalkAsk? = nil, older: Bool = false
) -> Talk {
    Talk(number: number, agent: "claude", state: state, offScreen: false, asks: asks, rows: rows, older: older)
}

func talkRow(_ order: UInt64, _ what: TalkWhat) -> TalkRow {
    TalkRow(id: "e\(order)", order: order, at: 0, cut: false, what: what)
}

func prompt(_ order: UInt64, _ text: String, by: TalkBy = .user, address: String? = nil) -> TalkRow {
    talkRow(order, .prompt(by: by, address: address, text: text, images: 0, queued: false))
}

func said(_ order: UInt64, _ text: String) -> TalkRow {
    talkRow(order, .said(blocks: [.paragraph(depth: 0, spans: [span(text)])], last: true))
}

func step(
    _ order: UInt64, _ title: String, _ state: StepState = .done, tool: String = "Bash", seconds: UInt64? = nil
) -> TalkStep {
    TalkStep(id: "s\(order)", order: order, tool: tool, title: title, state: state, seconds: seconds)
}

/// An agent at work: a question, a thought, words, steps, an answer, another agent's message.
let workedRows = [
    prompt(1, "Can the parser read the new form without breaking old files?"),
    talkRow(
        2,
        .thought(
            text: """
                The version is in the first line, so the old reader can stay as it is and the new one \
                goes beside it.
                """)),
    said(3, "I will look at how it tells the forms apart first."),
    workedSteps,
    talkRow(
        8,
        .said(
            blocks: [
                .paragraph(
                    depth: 0, spans: [span("The parser reads both forms now. Two things you should know:")]),
                .item(depth: 1, marker: "•", spans: [span("Old files stay readable.")]),
                .item(depth: 1, marker: "•", spans: [span("The new form is "), span("v2", code: true), span(".")]),
                .code(text: "cargo test parser\n42 passed"),
            ], last: true)),
    prompt(9, "Tests on the Mac are green.", by: .agent, address: "macmachine:bee-mac/0"),
]

let workedSteps = talkRow(
    4,
    .steps(
        steps: [
            step(4, "Read the parser", tool: "Read"),
            step(5, "Edit src/parser.rs", tool: "Edit"),
            step(6, "Run the tests", .failed, seconds: 48),
            step(7, "Run the tests again", seconds: 51),
        ], files: 3, added: 84, removed: 12, failed: 1))

/// The agent wants to run a command too long to show.
let releaseAsk = TalkAsk(
    id: "q1", kind: .permission, tool: "Bash", title: "Build the release from scratch",
    input: "rm -r target\ncargo build --release", plan: [], questions: [], cut: 21)

/// A question with options, more than one to choose.
let colourAsk = TalkAsk(
    id: "q2", kind: .question, tool: "AskUserQuestion", title: "", input: "", plan: [],
    questions: [
        TalkQuestion(
            text: "Which colours do you want?", many: true,
            options: [
                TalkOption(label: "Yellow", text: "As in the terminal"), TalkOption(label: "Blue", text: ""),
            ])
    ], cut: 0)

/// All of a step that changed a file.
let wholeStep = TalkWhole.step(
    step: step(5, "Edit src/parser.rs", tool: "Edit", seconds: 2), input: "", result: "The file was changed.",
    files: [
        TalkFile(
            path: "src/parser.rs", added: 1, removed: 1,
            lines: [
                TalkLine(kind: .place, text: "@@ -3,3 +3,3 @@"),
                TalkLine(kind: .same, text: "fn read(text: &str) {"),
                TalkLine(kind: .removed, text: "    old(text)"),
                TalkLine(kind: .added, text: "    if v2(text) { new(text) } else { old(text) }"),
            ])
    ], cut: false)
