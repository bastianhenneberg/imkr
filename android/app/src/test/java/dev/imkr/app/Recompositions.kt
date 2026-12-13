package dev.imkr.app

import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.ExperimentalComposeRuntimeApi
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.RecomposeScope
import androidx.compose.runtime.currentComposer
import androidx.compose.runtime.tooling.CompositionObserver
import androidx.compose.runtime.tooling.ObservableComposition
import androidx.compose.runtime.tooling.setObserver

/**
 * Counts how often a written state ([MutableState]) read in composition
 * forces a recomposition, in a composition and its subcompositions (a
 * Scaffold's content, a lazy list's items): what a test measures
 * recomposition with. A derived state is not counted: Compose checks its
 * value first and recomposes only if it changed.
 * [forced] is set back to 0 by hand, once the screen is up.
 */
@OptIn(ExperimentalComposeRuntimeApi::class)
class Recompositions {
    var forced = 0

    private val scopes =
        object : CompositionObserver {
            override fun onBeginComposition(composition: ObservableComposition) = Unit

            override fun onScopeEnter(scope: RecomposeScope) = Unit

            override fun onReadInScope(
                scope: RecomposeScope,
                value: Any,
            ) = Unit

            override fun onScopeExit(scope: RecomposeScope) = Unit

            override fun onEndComposition(composition: ObservableComposition) = Unit

            override fun onScopeInvalidated(
                scope: RecomposeScope,
                value: Any?,
            ) {
                if (value is MutableState<*>) forced++
            }

            override fun onScopeDisposed(scope: RecomposeScope) = Unit
        }

    /** Observes the composition [content] is shown in, its subcompositions too, then shows it. */
    @Composable
    fun Counted(content: @Composable () -> Unit) {
        val composition = currentComposer.composition
        DisposableEffect(composition) {
            val handle = composition.setObserver(scopes)
            onDispose { handle?.dispose() }
        }
        content()
    }
}
