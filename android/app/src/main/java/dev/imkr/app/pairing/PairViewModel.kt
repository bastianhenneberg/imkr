package dev.imkr.app.pairing

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dev.imkr.app.core.Answer
import dev.imkr.app.core.Core
import dev.imkr.app.core.Problem
import dev.imkr.app.core.asking
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.imkr_mobile.PairLink
import uniffi.imkr_mobile.PairLinkException
import uniffi.imkr_mobile.Paired

/** Why a pasted or opened text is no pairing link. */
enum class LinkProblem { NotAPairLink, MissingCode, BadCertificate }

data class PairUiState(
    /** What was pasted, while it is not yet read. */
    val linkText: String = "",
    val linkProblem: LinkProblem? = null,
    /** The link read: the screen asks to confirm it. */
    val link: PairLink? = null,
    val deviceName: String = "",
    val pairing: Boolean = false,
    val problem: Problem? = null,
    /** Paired: the app moves on. */
    val paired: Paired? = null,
    /** What happened to the stored pairing, once asked for: shown to copy. */
    val details: String? = null,
)

/**
 * Pairs the device: a link pasted or opened, read by the core, confirmed,
 * then `pair()`; the pairing is stored before the app moves on.
 */
class PairViewModel(
    private val core: Core,
    private val store: PairingStore,
    private val log: PairingLog,
    private val io: CoroutineDispatcher,
    deviceName: String,
    openedLink: String?,
) : ViewModel(),
    PairActions {
    private val mutableState = MutableStateFlow(PairUiState(deviceName = deviceName))
    val state: StateFlow<PairUiState> = mutableState.asStateFlow()

    init {
        if (openedLink != null) {
            onLinkChange(openedLink)
            onReadLink()
        }
    }

    override fun onLinkChange(text: String) = mutableState.update { it.copy(linkText = text, linkProblem = null) }

    override fun onDeviceNameChange(name: String) = mutableState.update { it.copy(deviceName = name) }

    /** Reads the pasted link; on success the screen asks to confirm. */
    override fun onReadLink() {
        val text = mutableState.value.linkText
        mutableState.update {
            try {
                it.copy(link = core.parsePairLink(text), linkProblem = null, problem = null)
            } catch (_: PairLinkException.NotAPairLink) {
                it.copy(linkProblem = LinkProblem.NotAPairLink)
            } catch (_: PairLinkException.MissingCode) {
                it.copy(linkProblem = LinkProblem.MissingCode)
            } catch (_: PairLinkException.BadCertificate) {
                it.copy(linkProblem = LinkProblem.BadCertificate)
            }
        }
    }

    override fun onDetails() {
        viewModelScope.launch {
            val text = withContext(io) { log.text() }
            mutableState.update { it.copy(details = text) }
        }
    }

    /** Back from the confirmation to the link. */
    override fun onEditLink() = mutableState.update { it.copy(link = null, problem = null) }

    override fun onConfirm() {
        val now = mutableState.value
        val link = now.link ?: return
        if (now.pairing) return
        val name = now.deviceName.trim()
        mutableState.update { it.copy(pairing = true, problem = null) }
        viewModelScope.launch {
            val answer =
                withContext(io) {
                    asking { core.pair(link, name) }.also { if (it is Answer.Ok) store.save(it.value) }
                }
            mutableState.update {
                when (answer) {
                    is Answer.Ok -> it.copy(pairing = false, paired = answer.value, linkText = "", link = null)
                    is Answer.Err -> it.copy(pairing = false, problem = answer.problem)
                }
            }
        }
    }

    /**
     * The screen went to the background: the code in the link is a secret
     * and does not stay on screen. A pairing under way finishes.
     */
    fun forgetCode() =
        mutableState.update {
            if (it.pairing) it else it.copy(linkText = "", link = null, linkProblem = null)
        }
}
