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

    @Test func theSettingsUnpairingSetApart() async throws {
        try await shoot("settings") {
            NavigationStack {
                SettingsView(
                    facts: SettingsFacts(machine: "codingmachine", device: "Pixel 9", version: "0.21.165"),
                    onUnpair: {})
            }
        }
    }

    @Test func theLegendDrawsEverySymbolAsTheListDoes() async throws {
        try await shoot("symbols_legend") {
            ScrollView { SymbolsLegend().padding(16) }.background(Honey.surface.color)
        }
    }

    @Test func aNewSessionItsMachineAgentAndFolderChosen() async throws {
        let core = FakeCore()
        core.client.folderList.set(.success(["api", "imkr", "site"]))
        let model = NewSessionModel(core: core, paired: paired)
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

    private func pane(_ title: String, _ screen: PaneScreen, zoom: PaneZoom = PaneZoom()) -> some View {
        NavigationStack {
            PaneScreenView(
                screen: screen, problem: nil, draft: .constant(""), sending: false, zoom: .constant(zoom),
                onFit: { _ in }, onKey: { _ in }, onSend: {}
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
                screen: screen, problem: nil, draft: .constant(""), sending: false, zoom: $zoom,
                onFit: { fit in
                    fitted.set(fit)
                    screen = screenAt(fit)
                },
                onKey: { _ in }, onSend: {}
            )
            .navigationTitle(title)
            .navigationBarTitleDisplayMode(.inline)
            .imkrBar()
        }
    }
}
