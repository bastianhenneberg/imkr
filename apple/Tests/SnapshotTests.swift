import Foundation
import ImkrCore
import SwiftUI
import Testing
import UIKit

@testable import Imkr

/// The app's screens drawn from the Android app's fake data, as PNGs beside
/// Android's screenshots (android/app/src/test/screenshots, same names): each
/// screen in a window of its own over the test host, drawn with
/// `drawHierarchy`, no library. Written to the directory `IMKR_SNAPSHOTS`
/// names (apple/build.sh passes it), else only drawn. Nothing compares the
/// pixels: Xcode versions draw text differently; what is drawn is checked by
/// the tests of the tree, the glyphs and the layout.
@MainActor
@Suite(.serialized)
struct SnapshotTests {
    @Test func sessionsAllOpen() async throws {
        try await shoot("sessions_open") {
            sessions(fixtureState, folds: ["closed:codingmachine": true, "off:desktop": true])
        }
    }

    @Test func sessionsAsTheyStartTheClosedGroupShut() async throws {
        try await shoot("sessions_start") { sessions(fixtureState, folds: [:]) }
    }

    @Test func sessionsAllShut() async throws {
        try await shoot("sessions_shut") {
            sessions(
                fixtureState,
                folds: ["machine:codingmachine": false, "machine:laptop": false, "machine:kiserver": false])
        }
    }

    @Test func aKeepersBeeTakesTheColourOfItsMostUrgentBee() async throws {
        try await shoot("symbols_cases", height: 1500) { sessions(symbolsCases.state, folds: symbolsCases.folds) }
    }

    @Test func sessionsInLandscape() async throws {
        try await shoot("sessions_landscape", landscape: true) {
            sessions(fixtureState, folds: ["closed:codingmachine": true])
        }
    }

    @Test func aPaneInItsColours() async throws {
        try await shoot("pane_colours") { pane("claude in work", colouredPane) }
    }

    @Test func aWidePaneIsReadAtItsSizeItsLeftPartInView() async throws {
        try await shoot("pane_wide") { pane("claude in android4-design", paneScreen(widePane)) }
    }

    /// mobile/look/look.txt's wide chars, beside Android's pane_wide_chars.png; and how wide each
    /// glyph would be drawn as it is, in cells, written beside it (pane_wide_chars.txt).
    @Test func wideCharsInTheirColumns() async throws {
        let screen = LookFixture.shared.screen("wide-chars")
        try await shoot("pane_wide_chars") { pane("claude in work", screen) }
        let font =
            UIFont(name: Fonts.terminal, size: PaneFont.readable) ?? .monospacedSystemFont(ofSize: 12, weight: .regular)
        let cell = PaneFont.cell(PaneFont.readable).width
        var widths = ["char columns natural-cells drawn-cells"]
        for line in PaneLayout(screen).lines {
            for piece in line where !piece.text.allSatisfy(\.isASCII) && piece.text.count == 1 {
                let natural = NSAttributedString(string: piece.text, attributes: [.font: font]).size().width
                let room = CGFloat(piece.columns) * cell
                let drawn = natural * PaneFont.fit(natural, into: room)
                widths.append(
                    "\(piece.text) \(piece.columns) \(String(format: "%.2f", natural / cell)) "
                        + String(format: "%.2f", drawn / cell))
                #expect(drawn <= room + 0.01, "\(piece.text)")
            }
        }
        if let directory = ProcessInfo.processInfo.environment["IMKR_SNAPSHOTS"] {
            try widths.joined(separator: "\n").write(
                toFile: directory + "/pane_wide_chars.txt", atomically: true, encoding: .utf8)
        }
    }

    @Test func aDoubleTapShowsTheWholeWidth() async throws {
        var zoom = PaneZoom()
        let cell = PaneFont.cell(PaneFont.readable)
        let content = CGSize(width: 220 * cell.width, height: 40 * cell.height)
        zoom.toggle(content: content, viewport: CGSize(width: screen.width, height: screen.height - 200))
        #expect(zoom.zoom < 0.5, "the overview of 220 columns on a phone")
        try await shoot("pane_overview") { pane("claude in android4-design", paneScreen(widePane), zoom: zoom) }
    }

    /// Moved sideways, as by a drag (Android: pane_moved): the text keeps its margins to the screen's edges.
    @Test func aDragMovesThePaneSideways() async throws {
        var zoom = PaneZoom()
        let cell = PaneFont.cell(PaneFont.readable)
        zoom.transform(
            centroid: .zero, pan: CGSize(width: -300, height: 0), zoomBy: 1,
            content: CGSize(width: 220 * cell.width, height: 40 * cell.height),
            viewport: CGSize(width: screen.width - 16, height: screen.height - 200))
        #expect(zoom.x == 300)
        try await shoot("pane_moved") { pane("claude in android4-design", paneScreen(widePane), zoom: zoom) }
    }

    @Test func aPinchZoomsIn() async throws {
        var zoom = PaneZoom()
        zoom.transform(
            centroid: CGPoint(x: 0, y: 400), pan: .zero, zoomBy: 2,
            content: CGSize(width: 2000, height: 600), viewport: CGSize(width: screen.width, height: 600))
        try await shoot("pane_zoomed") { pane("claude in work", colouredPane, zoom: zoom) }
    }

    @Test func aPaneInLandscape() async throws {
        try await shoot("pane_landscape", landscape: true) {
            pane("claude in android4-design", paneScreen(widePane))
        }
    }

    @Test func withPhoneSizeThePaneIsAsWideAsThePhone() async throws {
        let fitted = Locked<PaneFit?>(nil)
        try await shoot("pane_phone_size") {
            Fitted(title: "claude in android-handygroesse", fitted: fitted) { paneScreen(claudeAt($0)) }
        }
        let fit = try #require(fitted.get)
        // About 402 points at 12 points of Adwaita Mono: about 55 columns, as Android's 50 to 64.
        #expect((50...64).contains(Int(fit.cols)), "\(fit)")
    }

    @Test func aShellAtThePhonesSizeItsCursorAfterWhatIsTyped() async throws {
        try await shoot("pane_shell_phone") {
            Fitted(title: "zsh in imkr", fitted: Locked(nil)) { shellAt(Int($0.cols)) }
        }
    }

    // MARK: - The pane's functions (Android: ScreenshotTest's pane_windows*, pane_waiting, pane_two_lines)

    /// The zsh pane of `split`'s window 1, with its session's windows and, if `layout`, its window's layout.
    private func windows(layout: Bool) -> some View {
        pane(
            "zsh in android-fenster", paneScreen("$ cargo test\ntest result: ok. 753 passed\n$ "),
            heading: PaneHeading(label: "zsh in android-fenster", session: split, pane: 1, layout: layout),
            state: PaneState(phoneSize: true))
    }

    @Test func aPaneWithItsWindowsAsTabsAndItsWindowsLayout() async throws {
        try await shoot("pane_windows") { windows(layout: true) }
    }

    @Test func theWindowsLayoutFoldedAwayItsSwitchInTheBar() async throws {
        try await shoot("pane_windows_folded") { windows(layout: false) }
    }

    @Test func inLandscapeTheTabsAndTheLayoutShareARow() async throws {
        try await shoot("pane_windows_landscape", landscape: true) { windows(layout: true) }
    }

    @Test func aPaneCountsTheSessionsThatWaitElsewhere() async throws {
        let review = try #require(waitingState.machines[0].sessions.first { $0.name == "android4-review" })
        try await shoot("pane_waiting") {
            pane(
                "codex in android4-review", paneScreen(widePane),
                heading: PaneHeading(
                    label: "codex in android4-review", session: review,
                    waiting: waitingAfter(waitingState, host: nil, name: "android4-review")))
        }
    }

    @Test func readBackInTheProgramAButtonGoesToTheEnd() async throws {
        try await shoot("pane_to_end") {
            pane("claude in work", colouredPane, state: PaneState(phoneSize: true, scrolledBack: 3))
        }
    }

    @Test func problemsAreSaidTheTextStays() async throws {
        try await shoot("pane_problems") {
            pane(
                "claude in work", colouredPane,
                heading: PaneHeading(label: "claude in work", changeProblem: ClientError.TooOld.shown),
                state: PaneState(
                    readProblem: ClientError.Unreachable(host: "laptop", port: 4658, reason: "timed out").shown,
                    scrollProblem: ClientError.TooOld.shown, phoneSize: true))
        }
    }

    // MARK: - The notepad and dictation (Android: ScreenshotTest's notepad_*, dictate_*)

    /// The pane of Android's notepad pictures, its notepad open over it with `notes`.
    private func notepad(_ notes: [PaneNote]) -> some View {
        let open = notes.count { !$0.sent }
        return pane(
            "claude in android4-design", paneScreen(widePane),
            heading: PaneHeading(label: "claude in android4-design", notes: open)
        )
        .sheet(isPresented: .constant(true)) {
            NotepadView(state: NotesState(notes: notes), draft: .constant(""))
                .preferredColorScheme(.dark)
        }
    }

    private let notes = [
        PaneNote(text: "Run the screenshot tests again once the icons are in", sent: false),
        PaneNote(text: "Check the landscape layout of the notepad", sent: false),
        PaneNote(text: "Look at the old idea about folds", sent: true),
    ]

    @Test func theNotepadEmpty() async throws {
        try await shoot("notepad_empty", wait: 1.5) { notepad([]) }
    }

    @Test func theNotepadWithNotesOneHandedOverBefore() async throws {
        try await shoot("notepad_notes", wait: 1.5) { notepad(notes) }
    }

    @Test func aNoteHandedToTheAgentFromTheNotepad() async throws {
        var handed = notes
        handed[0] = PaneNote(text: handed[0].text, sent: true)
        try await shoot("notepad_handed", wait: 1.5) { notepad(handed) }
    }

    /// A shell in `work`, the microphone as `dictation` says, `draft` in the field.
    private func dictating(_ dictation: DictationState, draft: String = "") -> some View {
        pane(
            "zsh in work", paneScreen("$ git status\nOn branch diktieren\nnothing to commit\n$ "),
            state: PaneState(phoneSize: true, dictation: dictation), draft: draft)
    }

    private let offered = DictationState(offered: true, limitSeconds: 120)

    @Test func theMicrophoneSitsBeforeTheSendArrowWhenTheMachineDictates() async throws {
        try await shoot("dictate_offered") { dictating(offered) }
    }

    @Test func heldTheMicrophoneRecordsAndTheLineSaysSo() async throws {
        var recording = offered
        recording.phase = .recording
        try await shoot("dictate_recording") { dictating(recording) }
    }

    @Test func lockedAShutLockShowsTheMicrophoneIsAStopButtonWithACancelBesideIt() async throws {
        var locked = offered
        locked.phase = .recording
        locked.locked = true
        locked.seconds = 12
        try await shoot("dictate_locked") { dictating(locked) }
        try await shoot("dictate_locked_two_lines") { dictating(locked, draft: "Der Keeper soll die Pane rebasen.") }
    }

    @Test func letGoTheTextWaitsInTheField() async throws {
        try await shoot("dictate_text") {
            dictating(offered, draft: "Der Keeper soll die Pane rebasen und den Commit pushen.")
        }
    }

    @Test func aFailingServiceIsSaidOverTheInput() async throws {
        var failed = offered
        failed.problem =
            ClientError.Server(
                status: 502,
                detail: "the speech-to-text service at 127.0.0.1:8092 failed (502): CUDA out of memory"
            ).shown
        try await shoot("dictate_failed") { dictating(failed) }
    }

    @Test func withoutAServiceThereIsNoMicrophone() async throws {
        try await shoot("dictate_none") { dictating(DictationState()) }
    }

    @Test func refusedTheMicrophoneTheLineSaysWhereToAllowIt() async throws {
        var refused = offered
        refused.note = .refused
        try await shoot("dictate_refused") { dictating(refused) }
    }

    // MARK: - The list's functions (Android: ScreenshotTest's needs_me_*, settings, start_form, questions_*)

    @Test func needsMeOffTheChipCountsWhatWaits() async throws {
        try await shoot("needs_me_off") { sessions(waitingState, folds: [:]) }
    }

    @Test func needsMeOnOnlyWhatWaitsWithItsMachineAndWindows() async throws {
        try await shoot("needs_me_on") { sessions(waitingState, folds: [:], filter: ListFilter(needsMe: true)) }
    }

    @Test func needsMeOnAndNothingWaits() async throws {
        try await shoot("needs_me_empty") { sessions(nothingWaits, folds: [:], filter: ListFilter(needsMe: true)) }
    }

    @Test func needsMeOnLaptopOnly() async throws {
        try await shoot("needs_me_laptop") {
            sessions(waitingState, folds: [:], filter: ListFilter(needsMe: true, machine: "laptop"))
        }
    }

    @Test func laptopOnlyNeedsMeOff() async throws {
        try await shoot("machine_laptop") {
            sessions(waitingState, folds: [:], filter: ListFilter(machine: "laptop"))
        }
    }

    @Test func aNewerImkrOffersItsRelease() async throws {
        try await shoot("sessions_update") {
            sessions(fixtureState, folds: [:], update: Release(major: 0, minor: 21, patch: 156))
        }
    }

    @Test func keepersWithoutTheAnswersButton() async throws {
        try await shoot("sessions_no_answers") {
            NavigationStack {
                SessionsContent(state: fixtureState, problem: nil, folds: [:], answersButton: false)
            }
        }
    }

    @Test func theSettingsUnpairingSetApart() async throws {
        let notices = notices(NoticeChoice(on: true))
        try await shoot("settings") {
            NavigationStack {
                SettingsView(
                    facts: SettingsFacts(machine: "codingmachine", device: "Pixel 9", version: "0.21.165"),
                    notices: notices, onUnpair: {})
            }
        }
    }

    @Test func theNotificationsOnASwitchPerKindAndWhatTheIPhoneAllows() async throws {
        let notices = notices(NoticeChoice(on: true))
        try await shoot("notices") { NoticesView(model: notices) }
    }

    /// The notification settings as chosen, kept in a suite of their own.
    private func notices(_ choice: NoticeChoice) -> NoticesModel {
        let store = DefaultsNoticeStore(suite: "imkr.tests.snapshots.notices")
        store.save(choice)
        return NoticesModel(core: FakeCore(), store: store, notifications: FakeNotifications())
    }

    @Test func theLegendDrawsEverySymbolAsTheListDoes() async throws {
        try await shoot("symbols_legend") {
            ScrollView { SymbolsLegend().padding(16) }.background(Honey.surface.color)
        }
    }

    @Test func aNewSessionItsMachineAgentAndFolderChosen() async throws {
        let core = FakeCore()
        core.client.folderList.set(.success(["api", "imkr", "site"]))
        let model = NewSessionModel(core: core, paired: paired, launches: Launches())
        await model.load(seen: fixtureState)
        await model.choose("laptop")
        await model.into("Development")
        model.message = "Look at the failing test"
        try await shoot("start_form") { NavigationStack { NewSessionView(model: model) } }
    }

    @Test func aKeepersBoardOneRowEach() async throws {
        let model = await questions()
        try await shoot("questions_list") { NavigationStack { QuestionsContent(model: model) } }
    }

    @Test func anOpenQuestionWholeAnAnswerTyped() async throws {
        let model = await questions()
        model.open(.question(3))
        model.draft = "Keep it until Friday,\nthen delete it."
        try await shoot("questions_dialog", wait: 1.2) { NavigationStack { QuestionsContent(model: model) } }
    }

    @Test func anAnsweredQuestionFromThePhone() async throws {
        let model = await questions()
        model.open(.question(1))
        try await shoot("questions_answered", wait: 1.2) { NavigationStack { QuestionsContent(model: model) } }
    }

    private func questions() async -> QuestionsModel {
        let core = FakeCore()
        core.client.boardRead.set(.success(board))
        let model = QuestionsModel(core: core, paired: paired, host: nil, session: "keeper")
        await model.refresh()
        return model
    }

    @Test func aKeepersAnswers() async throws {
        let model = await answers()
        try await shoot("answers_list") { NavigationStack { AnswersContent(model: model) } }
    }

    @Test func anAnswerWholeEverythingAnAgentWrites() async throws {
        let model = await answers()
        model.open(releaseAnswer)
        model.draft = "Release it."
        try await shoot("answers_whole", height: 1100) {
            NavigationStack { WholeAnswer(model: model, answer: releaseAnswer) {} }
        }
    }

    private func answers() async -> AnswersModel {
        let core = FakeCore()
        core.client.answersRead.set(.success([releaseAnswer, shortAnswer]))
        let model = AnswersModel(core: core, paired: paired, host: nil, session: "keeper")
        await model.refresh()
        return model
    }

    @Test func aSessionStarting() async throws {
        let asked = NewSession(host: "laptop", dir: "~/site", name: nil, starts: .agent, message: nil)
        let launch = Launch(id: 1, asked: asked, machine: "laptop", since: .now.addingTimeInterval(-7))
        try await shoot("start_launch") { LaunchView(launch: launch) {} }
    }

    @Test func sessionsStartedInTheBackgroundOverTheList() async throws {
        func launch(_ id: Int, _ dir: String, _ outcome: Result<StartedSession, any Error>?) -> Launch {
            let asked = NewSession(host: nil, dir: dir, name: nil, starts: .agent, message: nil)
            return Launch(
                id: id, asked: asked, machine: "codingmachine", since: .now.addingTimeInterval(-42), left: true,
                outcome: outcome)
        }
        let launches = [
            launch(1, "~/api", nil),
            launch(
                2, "~/site", .success(StartedSession(host: nil, session: "site", pane: 0, asking: false, sent: true))),
            launch(3, "~/shop", .failure(ClientError.Server(status: 409, detail: "there is a session shop already"))),
        ]
        try await shoot("sessions_launches") {
            NavigationStack {
                SessionsContent(state: fixtureState, problem: nil, folds: [:], launches: launches)
            }
        }
    }

    @Test func pairingTheLink() async throws {
        let model = PairModel(core: FakeCore(), store: FakeStore(), deviceName: "iPhone")
        try await shoot("pair_link") { PairView(model: model) }
    }

    @Test func pairingAWrongLink() async throws {
        let core = FakeCore()
        core.parsed.set(.failure(.NotAPairLink))
        let model = PairModel(core: core, store: FakeStore(), deviceName: "iPhone")
        model.linkText = "https://example.com/"
        model.readLink()
        try await shoot("pair_not_a_link") { PairView(model: model) }
    }

    @Test func pairingConfirmsTheMachine() async throws {
        let model = PairModel(core: FakeCore(), store: FakeStore(), deviceName: "iPhone")
        model.linkText = "https://127.0.0.1:4658/pair?code=ABCD-EFGH"
        model.readLink()
        #expect(model.link != nil)
        try await shoot("pair_confirm") { PairView(model: model) }
    }

    // MARK: - Screens

    private func sessions(
        _ state: MachineState, folds: [String: Bool], filter: ListFilter = ListFilter(), update: Release? = nil
    ) -> some View {
        NavigationStack {
            SessionsContent(state: state, problem: nil, folds: folds, filter: filter, update: update)
        }
    }

    // MARK: - The conversation (Android: TalkScreenshotTest)

    private func conversation(_ talk: Talk) -> some View {
        pane(
            "claude in fenster", paneScreen(""),
            heading: PaneHeading(label: "claude in fenster", session: split, pane: 0),
            state: PaneState(talk: TalkState(talk: talk, live: true)))
    }

    private func talked(_ rows: [TalkRow], state: AgentState = .idle, asks: TalkAsk? = nil) -> Talk {
        Talk(number: 1, agent: "claude", state: state, offScreen: false, asks: asks, rows: rows, older: false)
    }

    @Test func aConversation() async throws {
        try await shoot("talk") { conversation(talked(workedRows, state: .working)) }
    }

    @Test func aCommandThatWaitsForAYes() async throws {
        try await shoot("talk_asks") { conversation(talked(workedRows, state: .blocked, asks: releaseAsk)) }
    }

    @Test func whatOnlyTheTerminalShows() async throws {
        try await shoot("talk_waits") { conversation(talked(workedRows, state: .blocked)) }
    }

    @Test func aQuestionWithOptions() async throws {
        try await shoot("talk_question") { conversation(talked(workedRows, state: .blocked, asks: colourAsk)) }
    }

    @Test func itsStepsOneByOne() async throws {
        let refused = talkRow(
            9, .steps(steps: [step(9, "git push", .refused)], files: 0, added: 0, removed: 0, failed: 0))
        try await shoot("talk_steps") {
            VStack(spacing: 14) {
                ForEach([talkRow(0, .note(kind: .interrupted, text: "")), workedSteps, refused], id: \.id) { row in
                    TalkRowView(row: row, unfolded: .constant(true), onOpen: { _ in })
                }
            }
            .padding(12)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
            .background(Honey.background.color)
        }
    }

    @Test func allOfAStep() async throws {
        try await shoot("talk_step") {
            TalkSheet(opened: Opened(order: 5, whole: wholeStep)).background(Honey.surface.color)
        }
    }

    /// The largest text: nothing is cut off, the switch stays beside the windows.
    @Test func aConversationInLargeText() async throws {
        try await shoot("talk_large") {
            conversation(talked(workedRows, state: .blocked, asks: releaseAsk))
                .environment(\.dynamicTypeSize, .accessibility2)
        }
    }

    private func pane(
        _ title: String, _ screen: PaneScreen, zoom: PaneZoom = PaneZoom(), heading: PaneHeading? = nil,
        state: PaneState = PaneState(phoneSize: false), draft: String = ""
    ) -> some View {
        var state = state
        state.shown = PaneShown(screen)
        return NavigationStack {
            PaneScreenView(
                heading: heading ?? PaneHeading(label: title), state: state, draft: .constant(draft),
                zoom: .constant(zoom)
            )
            .navigationTitle(title)
            .navigationBarTitleDisplayMode(.inline)
            .imkrBar()
        }
    }

    // MARK: - Drawing

    private var screen: CGSize {
        scene?.screen.bounds.size ?? CGSize(width: 402, height: 874)
    }

    private var scene: UIWindowScene? {
        UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
    }

    /// Draws `content` in a window of the phone's size (`landscape`: turned; `height`: taller) and writes it.
    private func shoot(
        _ name: String, landscape: Bool = false, height: CGFloat? = nil, wait: Double = 0.6,
        @ViewBuilder _ content: () -> some View
    ) async throws {
        let scene = try #require(scene, "the test host's scene")
        var size = screen
        if landscape { size = CGSize(width: size.height, height: size.width) }
        if let height { size.height = height }
        let window = UIWindow(windowScene: scene)
        window.frame = CGRect(origin: .zero, size: size)
        window.windowLevel = .alert + 1
        window.overrideUserInterfaceStyle = .dark
        // The app's tint, as RootView sets it: links and buttons in imkr's yellow, not iOS's blue.
        window.rootViewController = UIHostingController(
            rootView: content().tint(Honey.accent.color).preferredColorScheme(.dark))
        window.isHidden = false
        defer { window.isHidden = true }
        // Laid out, fonts loaded, a frame or two drawn.
        try await Task.sleep(for: .seconds(wait))
        let image = UIGraphicsImageRenderer(bounds: window.bounds).image { _ in
            _ = window.drawHierarchy(in: window.bounds, afterScreenUpdates: true)
        }
        let png = try #require(image.pngData())
        #expect(image.size == size)
        if let directory = ProcessInfo.processInfo.environment["IMKR_SNAPSHOTS"] {
            let url = URL(fileURLWithPath: directory).appendingPathComponent("\(name).png")
            try FileManager.default.createDirectory(
                at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            try png.write(to: url)
        }
    }
}

/// A pane at the size the screen fits, as the machine sends it once it has that size.
private struct Fitted: View {
    let title: String
    let fitted: Locked<PaneFit?>
    let screenAt: (PaneFit) -> PaneScreen
    @State private var screen: PaneScreen?
    @State private var zoom = PaneZoom()

    var body: some View {
        NavigationStack {
            PaneScreenView(
                heading: PaneHeading(label: title), state: PaneState(shown: screen.map(PaneShown.init)),
                draft: .constant(""), zoom: $zoom,
                actions: PaneActions(fit: { fit in
                    fitted.set(fit)
                    screen = screenAt(fit)
                })
            )
            .navigationTitle(title)
            .navigationBarTitleDisplayMode(.inline)
            .imkrBar()
        }
    }
}
