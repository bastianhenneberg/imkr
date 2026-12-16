@preconcurrency import AVFoundation
import Foundation

/// Where dictation's recordings come from: the phone's microphone, or a fake
/// in tests (Android: pane/Microphone.kt).
protocol Microphone: Sendable {
    /// Records 16-bit little-endian mono samples at `sampleRate` into memory
    /// while `keepGoing` says so, up to `limitBytes`; what was heard.
    /// Cancelling the caller ends it too. Throws `MicrophoneError` when there
    /// is no microphone to use.
    func record(limitBytes: Int, keepGoing: @escaping @Sendable () -> Bool) async throws -> Data
}

/// What the phone's microphone records at: Whisper's own rate, which
/// speech-to-text services take without converting.
enum Recording {
    static let sampleRate = 16_000
    /// Bytes of a second at `sampleRate`, two bytes a sample.
    static let bytesPerSecond = sampleRate * 2
}

/// The microphone cannot be used: no permission, or another app holds it.
struct MicrophoneError: Error, Equatable {
    let message: String
}

/// Whether the app may use the microphone, and asking for it.
protocol MicrophoneAccess: Sendable {
    /// Allowed already.
    var allowed: Bool { get }
    /// Asks the person, the first time; after that iOS answers by itself, as the person answered.
    func ask() async -> Bool
}

/// The microphone permission, as iOS keeps it.
struct SystemMicrophoneAccess: MicrophoneAccess {
    var allowed: Bool {
        AVAudioApplication.shared.recordPermission == .granted
    }

    func ask() async -> Bool {
        await AVAudioApplication.requestRecordPermission()
    }
}

/// The phone's microphone through `AVAudioEngine`, its samples turned into
/// 16 kHz mono as they come. The recording stays in memory: nothing of it is
/// written anywhere, and nothing goes to Apple.
struct AudioMicrophone: Microphone {
    func record(limitBytes: Int, keepGoing: @escaping @Sendable () -> Bool) async throws -> Data {
        guard AVAudioApplication.shared.recordPermission == .granted else {
            throw MicrophoneError(
                message: String(localized: "The app may not use the microphone: allow it in Settings."))
        }
        let session = AVAudioSession.sharedInstance()
        do {
            try session.setCategory(.record, mode: .measurement)
            try session.setActive(true)
        } catch {
            throw MicrophoneError(message: String(localized: "The microphone did not open: another app may have it."))
        }
        defer { try? session.setActive(false, options: .notifyOthersOnDeactivation) }
        let engine = AVAudioEngine()
        let input = engine.inputNode
        let heard = input.outputFormat(forBus: 0)
        guard heard.sampleRate > 0, heard.channelCount > 0,
            let wanted = AVAudioFormat(
                commonFormat: .pcmFormatInt16, sampleRate: Double(Recording.sampleRate), channels: 1,
                interleaved: true),
            let converter = AVAudioConverter(from: heard, to: wanted)
        else {
            throw MicrophoneError(message: String(localized: "This phone has no microphone that records speech."))
        }
        let collected = Collected(converter: converter, format: wanted, limit: limitBytes)
        input.installTap(onBus: 0, bufferSize: 4096, format: heard) { buffer, _ in
            collected.take(buffer)
        }
        defer {
            input.removeTap(onBus: 0)
            engine.stop()
        }
        do {
            try engine.start()
        } catch {
            throw MicrophoneError(message: String(localized: "Another app is recording: try again when it is done."))
        }
        // Looked at twenty times a second: a release is noticed within this.
        while keepGoing() && !collected.full && !Task.isCancelled {
            try? await Task.sleep(for: .milliseconds(50))
        }
        return collected.data
    }
}

/// What the microphone heard so far, turned into the wanted format on the
/// audio thread, read on another: behind a lock.
private final class Collected: @unchecked Sendable {
    private let lock = NSLock()
    private let converter: AVAudioConverter
    private let format: AVAudioFormat
    private let limit: Int
    private var heard = Data()

    init(converter: AVAudioConverter, format: AVAudioFormat, limit: Int) {
        self.converter = converter
        self.format = format
        self.limit = limit
    }

    var data: Data { lock.withLock { heard } }
    var full: Bool { lock.withLock { heard.count >= limit } }

    func take(_ buffer: AVAudioPCMBuffer) {
        let ratio = format.sampleRate / buffer.format.sampleRate
        let room = AVAudioFrameCount(Double(buffer.frameLength) * ratio) + 16
        guard let out = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: room) else { return }
        nonisolated(unsafe) var given = false
        var problem: NSError?
        converter.convert(to: out, error: &problem) { _, status in
            if given {
                status.pointee = .noDataNow
                return nil
            }
            given = true
            status.pointee = .haveData
            return buffer
        }
        guard problem == nil, let samples = out.int16ChannelData else { return }
        let bytes = Int(out.frameLength) * 2
        lock.withLock {
            let left = limit - heard.count
            guard left > 0 else { return }
            heard.append(Data(bytes: samples[0], count: min(bytes, left)))
        }
    }
}

/// What this app records with, and asks for the microphone through.
enum Microphones {
    /// The phone's microphone; in a debug build the UI tests may ask for a fake (`FakeMicrophone`).
    static var microphone: any Microphone {
        #if DEBUG
            if FakeMicrophone.asked != nil { return QuietMicrophone() }
        #endif
        return AudioMicrophone()
    }

    static var access: any MicrophoneAccess {
        #if DEBUG
            if let asked = FakeMicrophone.asked { return FixedMicrophoneAccess(allowed: asked == "granted") }
        #endif
        return SystemMicrophoneAccess()
    }
}

#if DEBUG
    /// For the UI tests, which run where no microphone is: `IMKR_FAKE_MICROPHONE`
    /// says `granted` (it records quiet at the real pace) or `denied` (the
    /// person said no). Only in debug builds.
    enum FakeMicrophone {
        static var asked: String? {
            ProcessInfo.processInfo.environment["IMKR_FAKE_MICROPHONE"]
        }
    }

    /// Quiet, as long as it is held, at the pace of a real one.
    struct QuietMicrophone: Microphone {
        func record(limitBytes: Int, keepGoing: @escaping @Sendable () -> Bool) async throws -> Data {
            var heard = Data()
            while keepGoing() && heard.count < limitBytes && !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(50))
                heard.append(Data(count: min(Recording.bytesPerSecond / 20, limitBytes - heard.count)))
            }
            return heard
        }
    }

    /// Given or refused, as the test asks.
    struct FixedMicrophoneAccess: MicrophoneAccess {
        let allowed: Bool
        func ask() async -> Bool { allowed }
    }
#endif
