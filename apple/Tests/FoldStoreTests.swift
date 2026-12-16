import Foundation
import Testing

@testable import Imkr

/// Android's FoldStoreTest: the filter in the app's defaults.
struct FoldStoreTests {
    private let suite = "imkr.tests.folds.\(UUID().uuidString)"

    @Test func theFilterStartsOffAndAllMachinesAndIsReadBackAsSaved() {
        let store = DefaultsFoldStore(suite: suite)
        defer { UserDefaults.standard.removePersistentDomain(forName: suite) }
        #expect(store.loadFilter() == ListFilter())
        store.saveFilter(ListFilter(needsMe: true, machine: "laptop"))
        #expect(DefaultsFoldStore(suite: suite).loadFilter() == ListFilter(needsMe: true, machine: "laptop"))
        store.saveFilter(ListFilter(needsMe: false, machine: nil))
        #expect(DefaultsFoldStore(suite: suite).loadFilter() == ListFilter())
    }

    @Test func theFilterIsNotTakenForAFold() {
        let store = DefaultsFoldStore(suite: suite)
        defer { UserDefaults.standard.removePersistentDomain(forName: suite) }
        store.save("session::work", open: false)
        store.saveFilter(ListFilter(needsMe: true, machine: "laptop"))
        #expect(store.load() == ["session::work": false])
    }
}
