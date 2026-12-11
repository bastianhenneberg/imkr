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
import dev.imkr.app.ui.ImkrTheme

class MainActivity : ComponentActivity() {
    private val graph get() = (application as ImkrApplication).graph

    private val navigation: AppViewModel by viewModels {
        viewModelFactory { initializer { AppViewModel(graph.store, graph.core, graph.io) } }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        // Once per launch, not again after a rotation.
        if (savedInstanceState == null) openPairLink(intent)
        setContent {
            ImkrTheme {
                ImkrNavDisplay(graph, navigation)
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        openPairLink(intent)
    }

    /**
     * A pairing link opened on the phone. Only its text is passed on: the
     * core reads it, and the pairing screen asks before anything happens.
     */
    private fun openPairLink(intent: Intent) {
        if (intent.action == Intent.ACTION_VIEW) intent.dataString?.let(navigation::openLink)
    }
}
