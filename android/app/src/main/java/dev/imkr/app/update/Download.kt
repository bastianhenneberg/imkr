package dev.imkr.app.update

import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.File
import java.io.FileDescriptor
import java.io.IOException
import java.io.InputStream
import java.net.HttpURLConnection
import java.net.URL
import java.security.DigestOutputStream
import java.security.MessageDigest

/** Why the update stopped, as the screen says it. */
sealed interface UpdateProblem {
    /** The download was refused after looking at it. */
    data class Refused(
        val refusal: Refusal,
    ) : UpdateProblem

    /** The server answered with HTTP [code]. */
    data class Server(
        val code: Int,
    ) : UpdateProblem

    /** A redirect led away from the release's hosts, or off https. */
    data object Elsewhere : UpdateProblem

    /** The connection broke or the phone is offline. */
    data object Network : UpdateProblem

    /** Not enough space for the APK. */
    data object Space : UpdateProblem

    /** Android's installer said no for a reason of its own ([Installer]). */
    data class Installer(
        val status: Int,
    ) : UpdateProblem

    /** The phone has no installer to ask. */
    data object NoInstaller : UpdateProblem
}

/** An update that stopped, for [problem]. */
class UpdateFailure(
    val problem: UpdateProblem,
    cause: Throwable? = null,
) : IOException(problem.toString(), cause)

/**
 * Downloads a release's APK from [source] into [dir], a folder of its own:
 * emptied before each download, and a half file never stays. The `.sha256`
 * is fetched first and the APK's bytes are compared with it before the file
 * is returned. [reserve] claims the APK's space up front or fails.
 */
class Download(
    private val dir: File,
    private val io: CoroutineDispatcher,
    private val source: Source,
    private val reserve: (FileDescriptor, Long) -> Unit,
    private val open: (URL) -> HttpURLConnection = { it.openConnection() as HttpURLConnection },
) {
    /** Deletes what an update left: after a yes, Android ends the app before it cleans up. */
    suspend fun clear() {
        withContext(io) { dir.deleteRecursively() }
    }

    /** The checked APK of [release]; reports [progress] in percent. Fails only with [UpdateFailure]. */
    suspend fun fetch(
        release: Release,
        progress: (Int) -> Unit,
    ): File =
        withContext(io) {
            dir.deleteRecursively()
            dir.mkdirs()
            val apk = File(dir, "imkr-android.apk")
            var done = false
            try {
                val checksum = String(get(URL(source.checksum(release)), CHECKSUM_MAX) { it.readBytes() })
                val digest = MessageDigest.getInstance("SHA-256")
                get(URL(source.apk(release)), APK_MAX) { save(it, apk, digest, progress) }
                checksumRefusal(checksum, digest.digest())?.let { throw UpdateFailure(UpdateProblem.Refused(it)) }
                done = true
                apk
            } catch (failure: UpdateFailure) {
                throw failure
            } catch (failure: IOException) {
                // Cancelling disconnects; that is not a network failure.
                ensureActive()
                throw UpdateFailure(UpdateProblem.Network, failure)
            } finally {
                if (!done) apk.delete()
            }
        }

    /** Follows redirects itself: every hop must be allowed by [source]. */
    private suspend fun <T> get(
        start: URL,
        max: Long,
        read: CoroutineScope.(Body) -> T,
    ): T {
        var address = start
        repeat(HOPS) {
            if (!source.allows(address)) throw UpdateFailure(UpdateProblem.Elsewhere)
            when (val answer = ask(address, max, read)) {
                is Answer.Moved -> address = answer.to
                is Answer.Read -> return answer.value
            }
        }
        throw UpdateFailure(UpdateProblem.Elsewhere)
    }

    private sealed interface Answer<out T> {
        data class Moved(
            val to: URL,
        ) : Answer<Nothing>

        data class Read<T>(
            val value: T,
        ) : Answer<T>
    }

    /** A response body and its announced length. */
    class Body(
        val stream: InputStream,
        val length: Long,
    ) {
        fun readBytes(): ByteArray =
            stream.readBytes().also { if (it.size.toLong() != length) throw IOException("${it.size} of $length bytes") }
    }

    private suspend fun <T> ask(
        address: URL,
        max: Long,
        read: CoroutineScope.(Body) -> T,
    ): Answer<T> {
        val connection = open(address)
        return coroutineScope {
            // A hanging read ends only when someone disconnects.
            val breaker =
                launch {
                    try {
                        awaitCancellation()
                    } finally {
                        connection.disconnect()
                    }
                }
            try {
                connection.connectTimeout = TIMEOUT_MS
                connection.readTimeout = TIMEOUT_MS
                connection.instanceFollowRedirects = false
                // Android's default names the phone's model and Android version.
                connection.setRequestProperty("User-Agent", "imkr")
                // Compressed, Android would name no length.
                connection.setRequestProperty("Accept-Encoding", "identity")
                val code = connection.responseCode
                val location = connection.getHeaderField("Location")
                when {
                    code == HttpURLConnection.HTTP_OK -> {
                        val length = connection.contentLengthLong
                        if (length !in 1..max) throw IOException("length $length")
                        Answer.Read(connection.inputStream.use { read(Body(it, length)) })
                    }

                    code in REDIRECTS && location != null -> {
                        Answer.Moved(URL(address, location))
                    }

                    else -> {
                        throw UpdateFailure(UpdateProblem.Server(code))
                    }
                }
            } finally {
                breaker.cancel()
            }
        }
    }

    private fun CoroutineScope.save(
        body: Body,
        apk: File,
        digest: MessageDigest,
        progress: (Int) -> Unit,
    ) {
        var got = 0L
        apk.outputStream().use { file ->
            try {
                reserve(file.fd, body.length)
            } catch (failure: IOException) {
                throw UpdateFailure(UpdateProblem.Space, failure)
            }
            DigestOutputStream(file, digest).use { out ->
                val chunk = ByteArray(CHUNK)
                while (true) {
                    val read = body.stream.read(chunk)
                    if (read < 0) break
                    ensureActive()
                    out.write(chunk, 0, read)
                    got += read
                    progress((got * PERCENT / body.length).toInt())
                }
            }
        }
        if (got != body.length) throw IOException("$got of ${body.length} bytes")
    }

    private companion object {
        const val TIMEOUT_MS = 15_000
        const val CHUNK = 64 * 1024
        const val PERCENT = 100
        const val HOPS = 4
        const val CHECKSUM_MAX = 1024L
        const val APK_MAX = 512L * 1024 * 1024
        val REDIRECTS = setOf(301, 302, 303, 307, 308)
    }
}
