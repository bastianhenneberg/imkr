import Foundation

/// The core's calls wait until the network answers. Swift's cooperative
/// threads must never wait like that, so each call runs on a thread of its
/// own and the caller awaits it.
enum Blocking {
    /// Runs `work` on a thread of its own.
    static func run<T: Sendable>(_ work: @escaping @Sendable () throws -> T) async throws -> T {
        try await withCheckedThrowingContinuation { continuation in
            Thread {
                continuation.resume(with: Result(catching: work))
            }.start()
        }
    }

    /// What a live watch gives, one after the other, read on a thread of
    /// its own: until `next` gives nil (the watch was stopped) or the reader
    /// goes away, which stops the watch. An error is handed on, and the
    /// watch asked again after `retryAfter` seconds: its next call connects
    /// anew.
    static func updates<T: Sendable>(
        retryAfter: TimeInterval,
        next: @escaping @Sendable () throws -> T?,
        stop: @escaping @Sendable () -> Void
    ) -> AsyncStream<Result<T, any Error>> {
        AsyncStream { continuation in
            continuation.onTermination = { _ in stop() }
            Thread {
                while true {
                    do {
                        guard let value = try next() else { break }
                        if case .terminated = continuation.yield(.success(value)) { break }
                    } catch {
                        if case .terminated = continuation.yield(.failure(error)) { break }
                        Thread.sleep(forTimeInterval: retryAfter)
                    }
                }
                continuation.finish()
            }.start()
        }
    }
}
