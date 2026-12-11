@file:OptIn(ExperimentalCoroutinesApi::class)

package dev.imkr.app.pairing

import dev.imkr.app.FakeCore
import dev.imkr.app.FakeLog
import dev.imkr.app.FakeStore
import dev.imkr.app.GOOD_LINK
import dev.imkr.app.LINK
import dev.imkr.app.MainDispatcherRule
import dev.imkr.app.core.Problem
import dev.imkr.app.paired
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import uniffi.imkr_mobile.ClientException
import uniffi.imkr_mobile.InternalException

class PairViewModelTest {
    @get:Rule val main = MainDispatcherRule()

    private val core = FakeCore()
    private val store = FakeStore()
    private val log = FakeLog()

    private fun viewModel(openedLink: String? = null) =
        PairViewModel(core, store, log, main.dispatcher, deviceName = "Pixel 9", openedLink = openedLink)

    @Test
    fun `a pasted link is read and asks to confirm`() {
        val vm = viewModel()
        vm.onLinkChange(GOOD_LINK)
        vm.onReadLink()
        assertEquals(LINK, vm.state.value.link)
        assertNull(vm.state.value.linkProblem)
    }

    @Test
    fun `other text is no pairing link`() {
        val vm = viewModel()
        vm.onLinkChange("https://example.com/")
        vm.onReadLink()
        assertNull(vm.state.value.link)
        assertEquals(LinkProblem.NotAPairLink, vm.state.value.linkProblem)
    }

    @Test
    fun `a link without code says so`() {
        val vm = viewModel()
        vm.onLinkChange("http://100.64.1.2:7681/pair?code=")
        vm.onReadLink()
        assertEquals(LinkProblem.MissingCode, vm.state.value.linkProblem)
    }

    @Test
    fun `a link with a damaged certificate part says so`() {
        val vm = viewModel()
        vm.onLinkChange("$GOOD_LINK&tls=100.64.1.2:4658&fp=bad")
        vm.onReadLink()
        assertNull(vm.state.value.link)
        assertEquals(LinkProblem.BadCertificate, vm.state.value.linkProblem)
    }

    @Test
    fun `an opened link goes straight to the confirmation, nothing paired yet`() {
        val vm = viewModel(openedLink = GOOD_LINK)
        assertEquals(LINK, vm.state.value.link)
        assertTrue(core.pairedAs.isEmpty())
    }

    @Test
    fun `confirming pairs with the device name and stores the pairing`() =
        runTest(main.dispatcher) {
            val vm = viewModel(openedLink = GOOD_LINK)
            vm.onDeviceNameChange("  my phone ")
            vm.onConfirm()
            assertTrue(vm.state.value.pairing)
            advanceUntilIdle()
            assertEquals(listOf(LINK to "my phone"), core.pairedAs)
            assertEquals(paired(), vm.state.value.paired)
            assertEquals(Stored.Found(paired()), store.stored)
            assertFalse(vm.state.value.pairing)
            assertEquals("", vm.state.value.linkText)
        }

    @Test
    fun `a refused code is shown and nothing is stored`() =
        runTest(main.dispatcher) {
            core.pairing = { throw ClientException.WrongCode("wrong or expired code") }
            val vm = viewModel(openedLink = GOOD_LINK)
            vm.onConfirm()
            advanceUntilIdle()
            assertEquals(Problem.WrongCode("wrong or expired code"), vm.state.value.problem)
            assertNull(vm.state.value.paired)
            assertEquals(Stored.Nothing, store.stored)
            assertEquals(LINK, vm.state.value.link)
        }

    @Test
    fun `a panic in the core is a problem, not a crash`() =
        runTest(main.dispatcher) {
            core.pairing = { throw InternalException("boom") }
            val vm = viewModel(openedLink = GOOD_LINK)
            vm.onConfirm()
            advanceUntilIdle()
            assertEquals(Problem.Internal("boom"), vm.state.value.problem)
        }

    @Test
    fun `confirming twice pairs once`() =
        runTest(main.dispatcher) {
            val vm = viewModel(openedLink = GOOD_LINK)
            vm.onConfirm()
            vm.onConfirm()
            advanceUntilIdle()
            assertEquals(1, core.pairedAs.size)
        }

    @Test
    fun `the code does not stay when the screen goes to the background`() {
        val vm = viewModel(openedLink = GOOD_LINK)
        vm.forgetCode()
        assertNull(vm.state.value.link)
        assertEquals("", vm.state.value.linkText)
    }

    @Test
    fun `a pairing under way is not interrupted by the background`() =
        runTest(main.dispatcher) {
            val vm = viewModel(openedLink = GOOD_LINK)
            vm.onConfirm()
            vm.forgetCode()
            advanceUntilIdle()
            assertEquals(paired(), vm.state.value.paired)
        }

    @Test
    fun `details show what the pairing log noted`() =
        runTest(main.dispatcher) {
            log.note("unreadable by main: javax.crypto.AEADBadTagException: null")
            val vm = viewModel()
            assertNull(vm.state.value.details)
            vm.onDetails()
            advanceUntilIdle()
            assertEquals("unreadable by main: javax.crypto.AEADBadTagException: null", vm.state.value.details)
        }
}
