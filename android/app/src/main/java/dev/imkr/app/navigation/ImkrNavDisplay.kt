package dev.imkr.app.navigation

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import androidx.activity.compose.LocalActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalResources
import androidx.core.content.ContextCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.createSavedStateHandle
import androidx.lifecycle.viewmodel.compose.viewModel
import androidx.lifecycle.viewmodel.navigation3.rememberViewModelStoreNavEntryDecorator
import androidx.navigation3.runtime.NavEntry
import androidx.navigation3.runtime.entryProvider
import androidx.navigation3.runtime.rememberSaveableStateHolderNavEntryDecorator
import androidx.navigation3.ui.NavDisplay
import dev.imkr.app.AppGraph
import dev.imkr.app.R
import dev.imkr.app.answers.AnswersActions
import dev.imkr.app.answers.AnswersScreen
import dev.imkr.app.answers.AnswersViewModel
import dev.imkr.app.core.Answer
import dev.imkr.app.notify.NoticeActions
import dev.imkr.app.notify.NoticesDialog
import dev.imkr.app.notify.NoticesViewModel
import dev.imkr.app.pairing.PairScreen
import dev.imkr.app.pairing.PairViewModel
import dev.imkr.app.pairing.phoneName
import dev.imkr.app.pane.Changed
import dev.imkr.app.pane.Changes
import dev.imkr.app.pane.DictateStep
import dev.imkr.app.pane.Microphone
import dev.imkr.app.pane.Notepad
import dev.imkr.app.pane.NotesActions
import dev.imkr.app.pane.NotesViewModel
import dev.imkr.app.pane.OnThePhone
import dev.imkr.app.pane.PaneActions
import dev.imkr.app.pane.PaneAddress
import dev.imkr.app.pane.PaneChange
import dev.imkr.app.pane.PaneHeading
import dev.imkr.app.pane.PaneScreen
import dev.imkr.app.pane.PaneViewModel
import dev.imkr.app.pane.Typed
import dev.imkr.app.pane.WindowsViewModel
import dev.imkr.app.pane.notesWaiting
import dev.imkr.app.questions.Entry
import dev.imkr.app.questions.QuestionsActions
import dev.imkr.app.questions.QuestionsScreen
import dev.imkr.app.questions.QuestionsViewModel
import dev.imkr.app.sessions.ListFilter
import dev.imkr.app.sessions.SessionsActions
import dev.imkr.app.sessions.SessionsBar
import dev.imkr.app.sessions.SessionsScreen
import dev.imkr.app.sessions.SessionsUiState
import dev.imkr.app.sessions.SessionsViewModel
import dev.imkr.app.sessions.waitingPane
import dev.imkr.app.sessions.withAnswers
import dev.imkr.app.sessions.withLaunches
import dev.imkr.app.sessions.withUpdate
import dev.imkr.app.settings.SettingsActions
import dev.imkr.app.settings.SettingsFacts
import dev.imkr.app.settings.SettingsScreen
import dev.imkr.app.start.Launch
import dev.imkr.app.start.NewSessionActions
import dev.imkr.app.start.NewSessionScreen
import dev.imkr.app.start.NewSessionViewModel
import dev.imkr.app.talk.Conversation
import dev.imkr.app.talk.TalkViewModel
import dev.imkr.app.talk.takesKeys
import dev.imkr.app.ui.SecureWindow
import dev.imkr.app.update.Release
import uniffi.imkr_mobile.NoticeKind
import uniffi.imkr_mobile.Paired
import uniffi.imkr_mobile.Pane
import uniffi.imkr_mobile.PaneFit
import uniffi.imkr_mobile.PaneKey
import uniffi.imkr_mobile.Session
import uniffi.imkr_mobile.SessionStarts

/** The app's screens, by [AppViewModel.backStack]. */
@Composable
fun ImkrNavDisplay(
    graph: AppGraph,
    navigation: AppViewModel,
) {
    // Each screen is kept per pairing: paired anew, by link or by the move to TLS,
    // the screens are built anew on the new pairing, and the old ones close their
    // connections as they go. Navigation 3 reads the entries again only when the
    // back stack changes, so the pairing is part of it here.
    val pairing = navigation.pairings
    val screens = screens(graph, navigation)
    NavDisplay(
        backStack = navigation.backStack.map { OnPairing(it, pairing) },
        onBack = navigation::back,
        // One ViewModel per screen, gone with it.
        entryDecorators =
            listOf(
                rememberSaveableStateHolderNavEntryDecorator(),
                rememberViewModelStoreNavEntryDecorator(),
            ),
        entryProvider = { shown ->
            val screen = screens(shown.route)
            NavEntry(shown, metadata = screen.metadata) { screen.Content() }
        },
    )
}

/** [route], shown while the app works with its [pairing]-th pairing. */
private data class OnPairing(
    val route: Route,
    val pairing: Int,
)

/** The screen of each route. */
private fun screens(
    graph: AppGraph,
    navigation: AppViewModel,
): (Route) -> NavEntry<Route> =
    entryProvider {
        entry<Route.Starting> { }
        entry<Route.Pair> { route ->
            SecureWindow()
            val context = LocalContext.current
            val pairing =
                viewModel {
                    PairViewModel(
                        graph.core,
                        graph.store,
                        graph.pairingLog,
                        graph.io,
                        phoneName(context),
                        route.link,
                    )
                }
            val state by pairing.state.collectAsStateWithLifecycle()
            state.paired?.let { paired -> LaunchedEffect(paired) { navigation.onPaired(paired) } }
            LifecycleEventEffect(Lifecycle.Event.ON_STOP) { pairing.forgetCode() }
            PairScreen(state, route.reason, pairing)
        }
        entry<Route.Sessions> {
            val paired = navigation.paired ?: return@entry
            Sessions(graph, navigation, paired)
        }
        entry<Route.Pane> { route ->
            // Terminal content is private: no screenshots, no recents thumbnail.
            SecureWindow()
            val paired = navigation.paired ?: return@entry
            PaneEntry(graph, navigation, paired, route)
        }
        entry<Route.Questions> { route -> Questions(graph, navigation, route) }
        entry<Route.Answers> { route -> Answers(graph, navigation, route) }
        entry<Route.NewSession> {
            val paired = navigation.paired ?: return@entry
            NewSession(graph, navigation, paired)
        }
        entry<Route.Settings> { route ->
            val paired = navigation.paired ?: return@entry
            Settings(graph, navigation, paired, route)
        }
    }

/** One pane of [paired]'s machine, with its session's windows over it. */
@Composable
private fun PaneEntry(
    graph: AppGraph,
    navigation: AppViewModel,
    paired: Paired,
    route: Route.Pane,
) {
    val pane =
        viewModel {
            PaneViewModel(
                graph.core.connect(paired),
                graph.io,
                route.at,
                OnThePhone(
                    graph.phoneSize,
                    graph.microphone,
                    graph.core.dictationLimitSeconds() * Microphone.BYTES_PER_SECOND,
                    createSavedStateHandle(),
                    graph.drafts,
                    graph.talks,
                ),
                graph.scope,
            )
        }
    val windows =
        viewModel {
            WindowsViewModel(graph.core.connect(paired), graph.io, route.at.host, route.at.session, graph.seen)
        }
    val notes = viewModel { NotesViewModel(graph.core.connect(paired), graph.io, route.at) }
    val state by pane.state.collectAsStateWithLifecycle()
    val session by windows.session.collectAsStateWithLifecycle()
    val others by windows.waiting.collectAsStateWithLifecycle()
    val notepad by notes.state.collectAsStateWithLifecycle()
    var noting by rememberSaveable { mutableStateOf(false) }
    val resources = LocalResources.current
    if (state.unpaired || notepad.unpaired) {
        LaunchedEffect(Unit) { navigation.forget(PairAgain.Revoked) }
    }
    val actions =
        remember(pane, resources) {
            object : PaneActions {
                override fun send(enter: Boolean) = pane.send(enter)

                override fun key(key: PaneKey) = pane.key(key)

                override fun direct(typed: List<Typed>) = pane.typist.type(typed)

                override fun back() = navigation.back()

                override fun fit(fit: PaneFit) = pane.fit(fit)

                override fun phoneSize(on: Boolean) = pane.phoneSize(on)

                override fun talk(on: Boolean) = pane.view.talk(on)

                override fun wheel(lines: Int) = pane.wheel.turn(lines)

                override fun toEnd() = pane.wheel.toEnd()

                override fun answers() = navigation.open(Route.Answers(route.at.host, route.at.session))

                override fun showLayout(on: Boolean) {
                    navigation.paneLayout = on
                }

                override fun switchTo(pane: Pane) {
                    val at = route.at.copy(pane = pane.id)
                    val label = resources.getString(R.string.pane_label, pane.program, at.session)
                    navigation.switchTo(Route.Pane(at, label))
                }

                override fun notes() {
                    notes.refresh()
                    noting = true
                }

                override fun dictate(step: DictateStep) = pane.dictation.take(step)

                override fun nextWaiting() {
                    val next = windows.waiting.value.firstOrNull() ?: return
                    val shown = waitingPane(next) ?: return
                    val at = PaneAddress(next.host, next.name, shown.id)
                    val label = resources.getString(R.string.pane_label, shown.program, at.session)
                    navigation.switchTo(Route.Pane(at, label))
                }

                override fun change(change: PaneChange) =
                    when (change) {
                        is PaneChange.Split -> windows.split(route.at.pane, change.how)
                        is PaneChange.Shut -> windows.shut(change.what, route.at.pane)
                    }
            }
        }
    val change = followChanges(windows, navigation, route)
    val counted = notesWaiting(null, session, route.at.pane)
    LaunchedEffect(counted) { notes.counted(counted) }
    val waiting = notesWaiting(notepad.open, session, route.at.pane)
    val heading =
        PaneHeading(route.label, session, route.at.pane, navigation.paneLayout, waiting, change, others)
    // Only once the conversation is chosen: a pane's terminal needs none.
    val talk =
        if (state.talk) viewModel { TalkViewModel(graph.core.connect(paired), graph.io, route.at) } else null
    PaneScreen(heading, state.copy(typing = takesKeys(talk)), pane.draft, actions) { place ->
        if (talk != null) {
            Conversation(talk, place, onUnpaired = { navigation.forget(PairAgain.Revoked) }) { pane.view.talk(false) }
        }
    }
    if (noting) {
        val noteActions =
            remember(notes) {
                object : NotesActions {
                    override fun add() = notes.add()

                    override fun send(index: Int) = notes.send(index)

                    override fun remove(index: Int) = notes.remove(index)

                    override fun close() {
                        noting = false
                    }
                }
            }
        Notepad(notepad, notes.draft, noteActions)
    }
}

/** The question board of [route]'s session, read and answered through the pairing. */
@Composable
private fun Questions(
    graph: AppGraph,
    navigation: AppViewModel,
    route: Route.Questions,
) {
    // The questions and answers are as private as the panes they come from.
    SecureWindow()
    val paired = navigation.paired ?: return
    val board =
        viewModel {
            QuestionsViewModel(graph.core.connect(paired), graph.io, route.host, route.session, route.open)
        }
    val state by board.state.collectAsStateWithLifecycle()
    if (state.unpaired) {
        LaunchedEffect(Unit) { navigation.forget(PairAgain.Revoked) }
    }
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) { board.refresh() }
    val actions =
        remember(board) {
            object : QuestionsActions {
                override fun refresh() = board.refresh()

                override fun open(entry: Entry) = board.open(entry)

                override fun close() = board.close()

                override fun recommend() = board.recommend()

                override fun answer() = board.answer()

                override fun back() = navigation.back()
            }
        }
    QuestionsScreen(route.session, state, board.draft, actions)
}

/** What the keeper of [route]'s session answered the person, read through the pairing. */
@Composable
private fun Answers(
    graph: AppGraph,
    navigation: AppViewModel,
    route: Route.Answers,
) {
    // As private as the pane the answers were given in.
    SecureWindow()
    val paired = navigation.paired ?: return
    val answers = viewModel { AnswersViewModel(graph.core.connect(paired), graph.io, route.host, route.session) }
    val state by answers.state.collectAsStateWithLifecycle()
    if (state.unpaired) {
        LaunchedEffect(Unit) { navigation.forget(PairAgain.Revoked) }
    }
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) { answers.refresh() }
    val actions =
        remember(answers) {
            object : AnswersActions {
                override fun refresh() = answers.refresh()

                override fun open(id: UInt) = answers.open(id)

                override fun close() = answers.close()

                override fun reply() = answers.reply()

                override fun back() = navigation.back()
            }
        }
    AnswersScreen(route.session, state, answers.draft, actions)
}

/** The sessions of [paired]'s machine, and the notification settings over them. */
@Composable
private fun Sessions(
    graph: AppGraph,
    navigation: AppViewModel,
    paired: Paired,
) {
    val sessions =
        viewModel {
            SessionsViewModel(
                graph.core.connect(paired),
                graph.io,
                graph.folds,
                graph.appVersion,
                graph.seen,
            )
        }
    // Collected only while the app is in the foreground: the polling stops behind it.
    val state by sessions.state.collectAsStateWithLifecycle()
    if (state == SessionsUiState.Unpaired) {
        LaunchedEffect(Unit) { navigation.forget(PairAgain.Revoked) }
    }
    val resources = LocalResources.current
    val actions =
        remember(sessions, resources) {
            object : SessionsActions {
                override fun refresh() = sessions.refresh()

                override fun open(
                    at: PaneAddress,
                    label: String,
                ) = navigation.open(Route.Pane(at, label))

                override fun questions(
                    host: String?,
                    session: String,
                ) = navigation.open(Route.Questions(host, session))

                override fun answers(
                    host: String?,
                    session: String,
                ) = navigation.open(Route.Answers(host, session))

                override fun openLaunch(launch: Launch) {
                    graph.launches.drop(launch.id)
                    val started = (launch.outcome as? Answer.Ok)?.value ?: return
                    navigation.open(paneOf(started, launch.asked.starts, resources))
                }

                override fun dropLaunch(launch: Launch) = graph.launches.drop(launch.id)

                override fun later(
                    session: Session,
                    on: Boolean,
                ) = sessions.later(session.host, session.name, on)

                override fun fold(
                    key: String,
                    open: Boolean,
                ) = sessions.fold(key, open)

                override fun settings(device: String) = navigation.open(Route.Settings(device))

                override fun filter(filter: ListFilter) = sessions.filter(filter)

                override fun close(session: Session) = sessions.close(session.host, session.name)

                override fun newSession() = navigation.open(Route.NewSession)

                override fun update(release: Release) = graph.updater.start(release)

                override fun cancelUpdate() = graph.updater.cancel()
            }
        }
    val updating by graph.updater.state.collectAsStateWithLifecycle()
    val launches by graph.launches.all.collectAsStateWithLifecycle()
    val answers by graph.answersButton.shown.collectAsStateWithLifecycle()
    val shown = state.withUpdate(updating).withLaunches(launches).withAnswers(answers)
    SessionsScreen(SessionsBar(paired.machine, paired.name), shown, actions)
}

/**
 * Follows what a split or close from [route]'s pane came to: the new pane,
 * the pane left in its place, or back to the sessions once nothing is left.
 */
@Composable
private fun followChanges(
    windows: WindowsViewModel,
    navigation: AppViewModel,
    route: Route.Pane,
): Changes {
    val change by windows.change.collectAsStateWithLifecycle()
    val resources = LocalResources.current
    change.done?.let { done ->
        LaunchedEffect(done) {
            windows.followed()
            val next =
                when (done) {
                    is Changed.Split -> done.pane to resources.getString(R.string.start_shell)
                    is Changed.Shut -> done.next?.let { it.id to it.program }
                }
            if (next == null) {
                navigation.back()
            } else if (next.first != route.at.pane) {
                val at = route.at.copy(pane = next.first)
                navigation.switchTo(Route.Pane(at, resources.getString(R.string.pane_label, next.second, at.session)))
            }
        }
    }
    return change
}

/** The form for a new session on [paired]'s machine or one behind it; started, its pane takes its place. */
@Composable
private fun NewSession(
    graph: AppGraph,
    navigation: AppViewModel,
    paired: Paired,
) {
    val form =
        viewModel {
            NewSessionViewModel(graph.core.connect(paired), graph.io, graph.seen, graph.launches) {
                graph.core.connect(paired)
            }
        }
    val state by form.state.collectAsStateWithLifecycle()
    val resources = LocalResources.current
    state.started?.let { started ->
        LaunchedEffect(started) { navigation.switchTo(paneOf(started, state.starts, resources)) }
    }
    val actions =
        remember(form) {
            object : NewSessionActions {
                override fun back() = navigation.back()

                override fun choose(host: String?) = form.choose(host)

                override fun into(folder: String) = form.into(folder)

                override fun up() = form.up()

                override fun home() = form.home()

                override fun starts(starts: SessionStarts) = form.starts(starts)

                override fun start() = form.start()
            }
        }
    NewSessionScreen(state, form.name, form.message, actions)
}

/** The settings, with the notification settings over them when opened. */
@Composable
private fun Settings(
    graph: AppGraph,
    navigation: AppViewModel,
    paired: Paired,
    route: Route.Settings,
) {
    var notifying by rememberSaveable { mutableStateOf(false) }
    // Read again when the notification settings close: the row says whether they are on.
    var noticesOn by remember { mutableStateOf(graph.notices.load().on) }
    if (notifying) {
        Notices(graph) {
            notifying = false
            noticesOn = graph.notices.load().on
        }
    }
    val actions =
        remember(navigation) {
            object : SettingsActions {
                override fun back() = navigation.back()

                override fun notices() {
                    notifying = true
                }

                override fun answers(on: Boolean) = graph.answersButton.show(on)

                override fun unpair() = navigation.forget(reason = null)
            }
        }
    val answers by graph.answersButton.shown.collectAsStateWithLifecycle()
    SettingsScreen(SettingsFacts(paired.machine, route.device, noticesOn, answers, graph.appVersion), actions)
}

/**
 * The notification settings. Turning them on asks for the permission to
 * notify first (Android 13 and later), at the moment it is needed.
 */
@Composable
private fun Notices(
    graph: AppGraph,
    onClose: () -> Unit,
) {
    val context = LocalContext.current
    val activity = LocalActivity.current ?: return
    val notices =
        viewModel { NoticesViewModel(graph.notices, graph.push, graph.pushes, graph.live, graph.background, context) }
    val setup by notices.state.collectAsStateWithLifecycle()
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) { notices.recheck(context) }
    val permission =
        rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
            if (granted) notices.turnOn(activity)
        }
    val actions =
        remember(notices) {
            object : NoticeActions {
                override fun turn(on: Boolean) {
                    when {
                        !on -> notices.turnOff(context)
                        needsPermission(context) -> permission.launch(Manifest.permission.POST_NOTIFICATIONS)
                        else -> notices.turnOn(activity)
                    }
                }

                override fun switch(
                    kind: NoticeKind,
                    on: Boolean,
                ) = notices.switch(kind, on)

                override fun allowBackground() = graph.background.allow(activity)

                override fun close() = onClose()
            }
        }
    NoticesDialog(setup, actions)
}

/** Whether notifying needs a permission not given yet: from Android 13 on. */
private fun needsPermission(context: Context): Boolean =
    Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
        ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) !=
        PackageManager.PERMISSION_GRANTED
