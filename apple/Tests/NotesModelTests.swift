import ImkrCore
import Testing

@testable import Imkr

@MainActor
struct NotesModelTests {
    let client = FakeClient()

    func model() -> NotesModel {
        NotesModel(client: client, address: address)
    }

    @Test func readsTheNotepadAndCountsWhatWaits() async {
        client.notes.set([PaneNote(text: "one", sent: false), PaneNote(text: "two", sent: true)])
        let model = model()
        #expect(model.notes == nil && model.open == nil, "not read yet")
        await model.refresh()
        #expect(model.notes?.map(\.text) == ["one", "two"])
        #expect(model.open == 1, "the note handed over does not count")
        #expect(client.notepadEdits.get == [nil], "only read")
    }

    @Test func addsTheDraftTrimmedAndEmptiesIt() async {
        let model = model()
        model.draft = "  check the fold  \n"
        await model.add()
        #expect(client.notepadEdits.get == [.add(text: "check the fold")])
        #expect(model.notes == [PaneNote(text: "check the fold", sent: false)])
        #expect(model.draft.isEmpty)
    }

    @Test func aBlankDraftIsNoNote() async {
        let model = model()
        model.draft = "  \n "
        await model.add()
        #expect(client.notepadEdits.get.isEmpty)
    }

    @Test func aDraftThatWasNotAddedStays() async {
        client.notepadFailure.set(.Unreachable(host: "laptop", port: 4658, reason: "timed out"))
        let model = model()
        model.draft = "keep me"
        await model.add()
        #expect(model.draft == "keep me")
        #expect(model.said == ClientError.Unreachable(host: "laptop", port: 4658, reason: "timed out").shown)
    }

    @Test func handsANoteOverByItsPlaceAndText() async {
        client.notes.set([PaneNote(text: "one", sent: false), PaneNote(text: "two", sent: false)])
        let model = model()
        await model.refresh()
        await model.send(1)
        #expect(client.notepadEdits.get.last == .send(index: 1, text: "two"))
        #expect(model.notes?[1] == PaneNote(text: "two", sent: true))
        #expect(model.open == 1)
    }

    @Test func removesANoteByItsPlaceAndText() async {
        client.notes.set([PaneNote(text: "one", sent: false), PaneNote(text: "two", sent: true)])
        let model = model()
        await model.refresh()
        await model.remove(0)
        #expect(client.notepadEdits.get.last == .remove(index: 0, text: "one"))
        #expect(model.notes == [PaneNote(text: "two", sent: true)])
    }

    @Test func aRefusalReadsTheNotepadAgainAndSaysWhy() async {
        client.notes.set([PaneNote(text: "one", sent: false)])
        let model = model()
        await model.refresh()
        // Changed at the computer meanwhile: the note this phone names is no longer there.
        client.notes.set([PaneNote(text: "new at the computer", sent: false)])
        await model.send(0)
        #expect(model.said?.contains("the notepad changed") == true)
        #expect(model.notes == [PaneNote(text: "new at the computer", sent: false)], "read again")
    }

    @Test func aMachineTooOldSaysSo() async {
        client.notepadFailure.set(.TooOld)
        let model = model()
        await model.refresh()
        #expect(model.problem == .TooOld)
        #expect(model.said == ClientError.TooOld.shown)
    }

    @Test func notPairedAnyMoreIsSaid() async {
        client.notepadFailure.set(.NotPaired)
        let model = model()
        await model.refresh()
        #expect(model.unpaired)
    }

    @Test func aCountFromTheListThatDiffersReadsAgain() async {
        client.notes.set([PaneNote(text: "one", sent: false)])
        let model = model()
        await model.refresh()
        await model.counted(1)
        #expect(client.notepadEdits.get.count == 1, "the same count: nothing to read")
        client.notes.set([PaneNote(text: "one", sent: false), PaneNote(text: "at the computer", sent: false)])
        await model.counted(2)
        #expect(client.notepadEdits.get.count == 2)
        #expect(model.open == 2)
    }

    @Test func theNumberOnTheButtonIsTheReadOneElseTheListsCount() {
        let plain = pane(3, "claude", 1, "~")
        let noted = Pane(
            id: plain.id, program: plain.program, window: plain.window, dir: plain.dir, agent: nil, since: 0,
            title: "", rect: nil, notes: 4)
        let work = session("work", noted)
        #expect(notesWaiting(read: nil, session: work, pane: 3) == 4)
        #expect(notesWaiting(read: 1, session: work, pane: 3) == 1)
        #expect(notesWaiting(read: nil, session: work, pane: 4) == 0)
        #expect(notesWaiting(read: nil, session: nil, pane: 3) == 0)
    }
}
