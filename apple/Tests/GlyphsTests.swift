import Foundation
import ImkrCore
import Testing

@testable import Imkr

/// Each state as imkr's TUI draws it, against the values in
/// mobile/look/look.txt that the Android app's GlyphsTest
/// (android/app/src/test/.../ui/GlyphsTest.kt) checks as well: the glyph from
/// src/agent.rs (`AgentState::symbol`), the style from src/sidebar.rs
/// (`state_style`), the colours from src/theme.rs (`HONEY`: `warning` and
/// `accent` 250,190,0; `danger` LightRed; `success` LightGreen; `magenta`
/// 198,120,221), as android/.../ui/Honey.kt has them.
struct GlyphsTests {
    let look = LookFixture.shared

    @Test func workingIsTheSpinnersFirstFrameInTheWarningColour() {
        #expect(Glyphs.look(.working) == look.states[.working])
        #expect(Glyphs.look(.working).glyph == Glyphs.spinner[0])
    }

    @Test func waitingInTheBackgroundIsAPartCircleInTheWarningColourDim() {
        #expect(Glyphs.look(.background) == look.states[.background])
    }

    @Test func blockedIsABoldDiamondInTheDangerColour() {
        #expect(Glyphs.look(.blocked) == look.states[.blocked])
    }

    @Test func idleIsAPlainTickInTheSuccessColour() {
        #expect(Glyphs.look(.idle) == look.states[.idle])
    }

    @Test func doneIsABoldStarInTheSuccessColour() {
        #expect(Glyphs.look(.done) == look.states[.done])
    }

    @Test func failedIsABoldCrossInMagenta() {
        #expect(Glyphs.look(.failed) == look.states[.failed])
    }

    /// src/sidebar.rs `dots_in` with a Nerd Font: `md-numeric_N_circle`, idle dim (`muted`).
    @Test func dotsAreNumberedCirclesOfTheWindowIdleOnesDim() {
        #expect(look.dots.count == 4)
        for dot in look.dots {
            #expect(Glyphs.dot(dot.state, window: dot.window) == dot.look, "\(dot.state) in \(dot.window)")
        }
    }

    @Test func aCountOfAgentsIsInItsStatesColourIdleOnesGrey() {
        #expect(look.tones.count == 3)
        for (state, colour) in look.tones {
            #expect(Glyphs.stateColor(state) == colour, "\(state)")
        }
    }

    @Test func marksAreTheSidebars() {
        let marks = [
            "dormant": Glyphs.dormant, "open": Glyphs.open, "shut": Glyphs.shut, "home": Glyphs.home,
            "away": Glyphs.away, "bee": Glyphs.bee, "keeper": Glyphs.keeper, "session": Glyphs.session,
            "window": Glyphs.window, "shell": Glyphs.shell, "questions": Glyphs.questions, "later": Glyphs.later,
        ]
        #expect(marks == look.symbols)
    }

    @Test func theSpinnerTurnsOnItsOwnClock() {
        #expect(Glyphs.spinner == look.spinner)
        #expect(Glyphs.spinnerFrameMs == look.spinnerMs)
        #expect(Glyphs.spinnerFrame(0) == 0)
        #expect(Glyphs.spinnerFrame(Glyphs.spinnerFrameMs - 1) == 0)
        #expect(Glyphs.spinnerFrame(Glyphs.spinnerFrameMs) == 1)
        #expect(Glyphs.spinnerFrame(Glyphs.spinnerFrameMs * Int64(Glyphs.spinner.count)) == 0)
    }

    @Test func nerdFontIconsGetTheBundledFontTheRestStays() {
        let text = AttributedString.withSymbols("a " + glyph(0xE0A0) + " b " + glyph(0xF0CA0), size: 14)
        let icons = text.runs.filter { $0.font != nil }.map { String(text[$0.range].characters) }
        #expect(icons == [glyph(0xE0A0), glyph(0xF0CA0)])
    }

    @Test func windowsHaveTheAppsColours() {
        #expect(look.windows.count == 7)
        for (number, colour) in look.windows {
            #expect(Honey.window(number) == colour, "window \(number)")
        }
    }

    @Test func theThemesColoursAreTheTUIs() {
        let honey = [
            "accent": Honey.accent, "accentDim": Honey.accentDim, "onAccent": Honey.onAccent,
            "danger": Honey.danger, "success": Honey.success, "blue": Honey.blue, "cyan": Honey.cyan,
            "magenta": Honey.magenta, "orange": Honey.orange, "muted": Honey.muted, "subtle": Honey.subtle,
            "background": Honey.background, "surface": Honey.surface, "text": Honey.text,
        ]
        #expect(honey == look.colours)
    }

    /// The character at `codePoint`, as the TUI writes it with `char::from_u32`.
    private func glyph(_ codePoint: UInt32) -> String {
        String(Character(Unicode.Scalar(codePoint) ?? " "))
    }
}
