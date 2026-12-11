package dev.imkr.app.pane

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.MediaRecorder
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.withContext
import java.io.ByteArrayOutputStream

/** Where dictation's recordings come from: the phone's microphone, or a fake in tests. */
interface Microphone {
    /**
     * Records 16-bit little-endian mono samples at [SAMPLE_RATE] into memory while
     * [keepGoing] says so, up to [limitBytes]; what was heard. Cancelling the caller
     * ends it too. Throws [MicrophoneException] when there is no microphone to use.
     */
    suspend fun record(
        limitBytes: Int,
        keepGoing: () -> Boolean,
    ): ByteArray

    companion object {
        /** Whisper's own rate: what speech-to-text services take without converting. */
        const val SAMPLE_RATE = 16_000

        /** Bytes of a second at [SAMPLE_RATE], two bytes a sample. */
        const val BYTES_PER_SECOND = SAMPLE_RATE * 2
    }
}

/** The microphone cannot be used: no permission, or another app holds it. */
class MicrophoneException(
    message: String,
) : Exception(message)

/**
 * The phone's microphone through [AudioRecord], tuned for speech recognition.
 * The recording stays in memory: nothing of it is written anywhere.
 */
class AudioMicrophone(
    private val context: Context,
    private val io: CoroutineDispatcher,
) : Microphone {
    override suspend fun record(
        limitBytes: Int,
        keepGoing: () -> Boolean,
    ): ByteArray =
        withContext(io) {
            if (context.checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
                throw MicrophoneException("The app may not use the microphone: allow it in Android's settings.")
            }
            val least = AudioRecord.getMinBufferSize(Microphone.SAMPLE_RATE, CHANNEL, ENCODING)
            if (least <= 0) throw MicrophoneException("This phone has no microphone that records speech.")
            val buffer = maxOf(least, Microphone.BYTES_PER_SECOND / READS_PER_SECOND * 2)
            val source = MediaRecorder.AudioSource.VOICE_RECOGNITION
            val recorder = AudioRecord(source, Microphone.SAMPLE_RATE, CHANNEL, ENCODING, buffer)
            try {
                if (recorder.state != AudioRecord.STATE_INITIALIZED) {
                    throw MicrophoneException("The microphone did not open: another app may have it.")
                }
                recorder.startRecording()
                if (recorder.recordingState != AudioRecord.RECORDSTATE_RECORDING) {
                    throw MicrophoneException("Another app is recording: try again when it is done.")
                }
                val heard = ByteArrayOutputStream()
                val chunk = ByteArray(Microphone.BYTES_PER_SECOND / READS_PER_SECOND)
                while (keepGoing() && heard.size() < limitBytes) {
                    ensureActive()
                    val read = recorder.read(chunk, 0, minOf(chunk.size, limitBytes - heard.size()))
                    if (read < 0) throw MicrophoneException("The microphone stopped ($read).")
                    heard.write(chunk, 0, read)
                }
                heard.toByteArray()
            } finally {
                if (recorder.recordingState == AudioRecord.RECORDSTATE_RECORDING) recorder.stop()
                recorder.release()
            }
        }

    private companion object {
        const val CHANNEL = AudioFormat.CHANNEL_IN_MONO
        const val ENCODING = AudioFormat.ENCODING_PCM_16BIT

        /** Reads a second: a release is noticed within this. */
        const val READS_PER_SECOND = 20
    }
}
