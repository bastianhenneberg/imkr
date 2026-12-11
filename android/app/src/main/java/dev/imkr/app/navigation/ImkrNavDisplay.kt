package dev.imkr.app.navigation

import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import androidx.lifecycle.viewmodel.navigation3.rememberViewModelStoreNavEntryDecorator
import androidx.navigation3.runtime.entryProvider
import androidx.navigation3.runtime.rememberSaveableStateHolderNavEntryDecorator
import androidx.navigation3.ui.NavDisplay
import dev.imkr.app.AppGraph
import dev.imkr.app.pairing.PairScreen
import dev.imkr.app.pairing.PairViewModel
import dev.imkr.app.pairing.phoneName
import dev.imkr.app.pane.PaneActions
import dev.imkr.app.pane.PaneAddress
import dev.imkr.app.pane.PaneScreen
import dev.imkr.app.pane.PaneViewModel
import dev.imkr.app.sessions.SessionsActions
import dev.imkr.app.sessions.SessionsScreen
import dev.imkr.app.sessions.SessionsUiState
import dev.imkr.app.sessions.SessionsViewModel
import dev.imkr.app.ui.SecureWindow
import uniffi.imkr_mobile.PaneKey

/** The app's screens, by [AppViewModel.backStack]. */
@Composable
fun ImkrNavDisplay(
    graph: AppGraph,
    navigation: AppViewModel,
) {
    NavDisplay(
        backStack = navigation.backStack,
        onBack = navigation::back,
        // One ViewModel per screen, gone with it.
        entryDecorators =
            listOf(
                rememberSaveableStateHolderNavEntryDecorator(),
                rememberViewModelStoreNavEntryDecorator(),
            ),
        entryProvider =
            entryProvider {
                entry<Route.Starting> { }
                entry<Route.Pair> { route ->
                    SecureWindow()
                    val context = LocalContext.current
                    val pairing =
                        viewModel {
                            PairViewModel(graph.core, graph.store, graph.io, phoneName(context), route.link)
                        }
                    val state by pairing.state.collectAsStateWithLifecycle()
                    state.paired?.let { paired -> LaunchedEffect(paired) { navigation.onPaired(paired) } }
                    LifecycleEventEffect(Lifecycle.Event.ON_STOP) { pairing.forgetCode() }
                    PairScreen(state, route.reason, pairing)
                }
                entry<Route.Sessions> {
                    val paired = navigation.paired ?: return@entry
                    val sessions =
                        viewModel {
                            SessionsViewModel(graph.core.connect(paired), graph.io, graph.folds, graph.appVersion)
                        }
                    // Collected only while the app is in the foreground: the polling stops behind it.
                    val state by sessions.state.collectAsStateWithLifecycle()
                    if (state == SessionsUiState.Unpaired) {
                        LaunchedEffect(Unit) { navigation.forget(PairAgain.Revoked) }
                    }
                    val actions =
                        remember(sessions) {
                            object : SessionsActions {
                                override fun refresh() = sessions.refresh()

                                override fun open(
                                    at: PaneAddress,
                                    label: String,
                                ) = navigation.open(Route.Pane(at, label))

                                override fun fold(
                                    key: String,
                                    open: Boolean,
                                ) = sessions.fold(key, open)

                                override fun unpair() = navigation.forget(reason = null)
                            }
                        }
                    SessionsScreen(paired.machine, paired.name, state, actions)
                }
                entry<Route.Pane> { route ->
                    // Terminal content is private: no screenshots, no recents thumbnail.
                    SecureWindow()
                    val paired = navigation.paired ?: return@entry
                    val pane = viewModel { PaneViewModel(graph.core.connect(paired), graph.io, route.at) }
                    val state by pane.state.collectAsStateWithLifecycle()
                    if (state.unpaired) {
                        LaunchedEffect(Unit) { navigation.forget(PairAgain.Revoked) }
                    }
                    val actions =
                        remember(pane) {
                            object : PaneActions {
                                override fun send(enter: Boolean) = pane.send(enter)

                                override fun key(key: PaneKey) = pane.key(key)

                                override fun back() = navigation.back()
                            }
                        }
                    PaneScreen(route.label, state, pane.draft, actions)
                }
            },
    )
}
