@file:OptIn(ExperimentalCoroutinesApi::class)

package dev.imkr.app.update

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.fail
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.ByteArrayInputStream
import java.io.File
import java.io.InputStream
import java.net.HttpURLConnection
import java.net.URL
import java.security.MessageDigest

class DownloadTest {
    @get:Rule val temp = TemporaryFolder()

    private val release = Release(0, 21, 218)
    private val apk = ByteArray(200_000) { (it % 251).toByte() }
    private val asset = "https://release-assets.githubusercontent.com/asset"
    private val base = "https://github.com/bastianhenneberg/imkr/releases/download/v0.21.218/imkr-android.apk"

    /** What each address answers: code, Location, body. */
    private val server = mutableMapOf<String, Triple<Int, String?, ByteArray>>()
    private val asked = mutableListOf<String>()

    init {
        server["$base.sha256"] = Triple(200, null, "${hex(apk)}  imkr-android.apk\n".toByteArray())
        server[base] = Triple(302, asset, ByteArray(0))
        server[asset] = Triple(200, null, apk)
    }

    private fun download(dir: File = temp.newFolder()) =
        Download(dir, UnconfinedTestDispatcher(), Source.GITHUB, reserve = { _, _ -> }) { url ->
            asked += url.toString()
            Answer(url, server[url.toString()] ?: Triple(404, null, ByteArray(0)))
        }

    @Test
    fun `the release's APK is downloaded through GitHub's redirect and checked`() =
        runTest {
            val progress = mutableListOf<Int>()
            val file = download().fetch(release) { progress += it }
            assertArrayEquals(apk, file.readBytes())
            assertEquals(listOf("$base.sha256", base, asset), asked)
            assertEquals(100, progress.last())
        }

    @Test
    fun `an APK that is not the checksum's is refused and deleted`() =
        runTest {
            server["$base.sha256"] = Triple(200, null, "${hex(apk + 1)}  imkr-android.apk\n".toByteArray())
            val dir = temp.newFolder("update")
            assertProblem(UpdateProblem.Refused(Refusal.ChecksumMismatch)) { download(dir).fetch(release) {} }
            assertEquals(emptyList<String>(), dir.list()!!.toList())
        }

    @Test
    fun `a release without its checksum is not downloaded`() =
        runTest {
            server["$base.sha256"] = Triple(200, null, "Not Found".toByteArray())
            assertProblem(UpdateProblem.Refused(Refusal.NoChecksum)) { download().fetch(release) {} }
            server.remove("$base.sha256")
            asked.clear()
            assertProblem(UpdateProblem.Server(404)) { download().fetch(release) {} }
            assertEquals(listOf("$base.sha256"), asked)
        }

    @Test
    fun `a redirect away from GitHub is not followed`() =
        runTest {
            server[base] = Triple(302, "https://example.com/imkr-android.apk", ByteArray(0))
            server["https://example.com/imkr-android.apk"] = Triple(200, null, apk)
            assertProblem(UpdateProblem.Elsewhere) { download().fetch(release) {} }
            assertFalse(asked.any { it.startsWith("https://example.com") })
        }

    @Test
    fun `a body shorter than announced is a broken download, and no file stays`() =
        runTest {
            val dir = temp.newFolder("update")
            server[asset] = Triple(200, null, apk)
            val short =
                Download(dir, UnconfinedTestDispatcher(), Source.GITHUB, reserve = { _, _ -> }) { url ->
                    val (code, location, body) = server[url.toString()] ?: Triple(404, null, ByteArray(0))
                    val announced = if (url.toString() == asset) body.size + 10L else null
                    Answer(url, Triple(code, location, body), announced)
                }
            assertProblem(UpdateProblem.Network) { short.fetch(release) {} }
            assertEquals(emptyList<String>(), dir.list()!!.toList())
        }

    @Test
    fun `what an update left is deleted`() =
        runTest {
            val dir = temp.newFolder("update")
            File(dir, "imkr-android.apk").writeBytes(apk)
            download(dir).clear()
            assertFalse(dir.exists())
        }

    private suspend fun assertProblem(
        expected: UpdateProblem,
        block: suspend () -> Unit,
    ) {
        try {
            block()
            fail("no failure, expected $expected")
        } catch (failure: UpdateFailure) {
            assertEquals(expected, failure.problem)
        }
    }

    private class Answer(
        url: URL,
        private val answer: Triple<Int, String?, ByteArray>,
        private val announced: Long? = null,
    ) : HttpURLConnection(url) {
        override fun connect() = Unit

        override fun disconnect() = Unit

        override fun usingProxy() = false

        override fun getResponseCode() = answer.first

        override fun getHeaderField(name: String): String? = if (name == "Location") answer.second else null

        override fun getContentLengthLong() = announced ?: answer.third.size.toLong()

        override fun getInputStream(): InputStream = ByteArrayInputStream(answer.third)
    }

    private fun hex(bytes: ByteArray): String {
        val digest = MessageDigest.getInstance("SHA-256").digest(bytes)
        return digest.joinToString("") { "%02x".format(it) }
    }
}
