package dev.imkr.app

import android.content.Intent
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.viewModels
import androidx.lifecycle.viewmodel.initializer
import androidx.lifecycle.viewmodel.viewModelFactory
import dev.imkr.app.navigation.AppViewModel
import dev.imkr.app.navigation.ImkrNavDisplay
import dev.imkr.app.notify.tapped
import dev.imkr.app.ui.ImkrTheme
import dev.imkr.app.update.UpdateQuestion
import uniffi.imkr_mobile.Paired

class MainActivity : ComponentActivity() {
    private val graph get() = (application as ImkrApplication).graph

    private val navigation: AppViewModel by viewModels {
        viewModelFactory { initializer { AppViewModel(graph.store, graph.core, graph.io, onForget = ::forgotten) } }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        // Once per launch, not again after a rotation.
        if (savedInstanceState == null) {
            opened(intent)
            // Back if the system or the person ended it: it runs while notifications are on.
            if (graph.notices.load().on) graph.live.start()
        }
        setContent {
            ImkrTheme {
                ImkrNavDisplay(graph, navigation)
                UpdateQuestion(graph.updater)
            }
        }
    }

    override fun onResume() {
        super.onResume()
        graph.inFront.value = true
    }

    override fun onPause() {
        graph.inFront.value = false
        super.onPause()
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        opened(intent)
    }

    /**
     * A pairing link opened on the phone, or a tapped notification. Only a
     * link's text is passed on: the core reads it, and the pairing screen
     * asks before anything happens. A notification opens its pane or question.
     */
    private fun opened(intent: Intent) {
        if (intent.action == Intent.ACTION_VIEW) intent.dataString?.let(navigation::openLink)
        tapped(intent)?.let(navigation::openTapped)
    }

    /**
     * Unpaired: what is being started there is no longer listed, drafts for its
     * panes and the choice of their view go, the distributor
     * forgets this app, the live connection ends, and no notification is told any more.
     */
    private fun forgotten(paired: Paired) {
        graph.launches.clear()
        graph.drafts.clear()
        graph.talks.clear()
        graph.live.stop()
        graph.push.unregister(this)
        graph.pushes.unpaired(paired)
    }
}
