import Darwin
import Foundation

/// Runs the bundled `dial` CLI. All account/vault/remote logic lives in Go so
/// the GUI and CLI always agree on state.
enum DialClient {
    static let binary: String = {
        let fm = FileManager.default
        let bundled = Bundle.main.bundleURL.appendingPathComponent("Contents/Helpers/dial").path
        if fm.isExecutableFile(atPath: bundled) { return bundled }
        for p in ["\(NSHomeDirectory())/.local/bin/dial", "/opt/homebrew/bin/dial", "/usr/local/bin/dial"] where fm.isExecutableFile(atPath: p) {
            return p
        }
        return "/usr/local/bin/dial"
    }()

    struct Failure: Error, LocalizedError {
        var message: String
        var errorDescription: String? { message }
    }

    static func environment() -> [String: String] {
        var env = ProcessInfo.processInfo.environment
        env["NO_COLOR"] = "1"
        env.removeValue(forKey: "ELECTRON_RUN_AS_NODE")
        let extra = ["\(NSHomeDirectory())/.local/bin", "/opt/homebrew/bin", "/usr/local/bin"]
        env["PATH"] = (extra + [env["PATH"] ?? "/usr/bin:/bin:/usr/sbin:/sbin"]).joined(separator: ":")
        return env
    }

    /// `qos: .background` runs dial throttled, on efficiency cores, for
    /// work nobody is waiting on.
    static func run(_ args: [String], stdin: Data? = nil, timeout: TimeInterval = 90,
                    qos: QualityOfService = .userInitiated) async throws -> Data {
        try await withCheckedThrowingContinuation { cont in
            DispatchQueue.global(qos: qos == .background ? .background : .userInitiated).async {
                let p = Process()
                p.qualityOfService = qos
                p.executableURL = URL(fileURLWithPath: binary)
                p.arguments = args
                p.environment = environment()
                let out = Pipe(), err = Pipe()
                p.standardOutput = out
                p.standardError = err
                let input = stdin.map { _ in Pipe() }
                p.standardInput = input ?? FileHandle.nullDevice
                do { try p.run() } catch {
                    cont.resume(throwing: Failure(message: "Cannot run dial: \(error.localizedDescription)"))
                    return
                }
                if let input, let stdin {
                    // Secrets go through a pipe, never the argument list.
                    _ = fcntl(input.fileHandleForWriting.fileDescriptor, F_SETNOSIGPIPE, 1)
                    try? input.fileHandleForWriting.write(contentsOf: stdin)
                    try? input.fileHandleForWriting.close()
                }
                let timer = DispatchWorkItem { if p.isRunning { p.terminate() } }
                DispatchQueue.global().asyncAfter(deadline: .now() + timeout, execute: timer)
                let data = out.fileHandleForReading.readDataToEndOfFile()
                let errData = err.fileHandleForReading.readDataToEndOfFile()
                p.waitUntilExit()
                timer.cancel()
                if p.terminationStatus != 0 && data.isEmpty {
                    let msg = String(data: errData, encoding: .utf8)?
                        .replacingOccurrences(of: "error: ", with: "")
                        .trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                    cont.resume(throwing: Failure(message: msg.isEmpty ? "dial exited with \(p.terminationStatus)" : msg))
                    return
                }
                cont.resume(returning: data)
            }
        }
    }

    static func decode<T: Decodable>(_ type: T.Type, _ args: [String], timeout: TimeInterval = 90) async throws -> T {
        let data = try await run(args, timeout: timeout)
        do {
            return try JSONDecoder.dial.decode(T.self, from: data)
        } catch {
            let preview = String(data: data.prefix(200), encoding: .utf8) ?? ""
            throw Failure(message: "Unexpected reply from dial: \(error.localizedDescription) (\(preview))")
        }
    }

    /// Handle for a running `--stream-json` subprocess (login, seed, desktop sign-in, install).
    final class StreamHandle: @unchecked Sendable {
        private let process: Process
        private let stdinPipe: Pipe
        private let lock = NSLock()
        private var cancelled = false

        init(process: Process, stdinPipe: Pipe) {
            self.process = process
            self.stdinPipe = stdinPipe
            _ = fcntl(stdinPipe.fileHandleForWriting.fileDescriptor, F_SETNOSIGPIPE, 1)
        }

        func sendLine(_ text: String) {
            lock.lock()
            let active = !cancelled && process.isRunning
            lock.unlock()
            guard active, let data = (text + "\n").data(using: .utf8) else { return }
            try? stdinPipe.fileHandleForWriting.write(contentsOf: data)
        }

        func cancel() {
            lock.lock()
            let was = cancelled
            cancelled = true
            lock.unlock()
            guard !was, process.isRunning else { return }
            process.terminate()
            DispatchQueue.global().asyncAfter(deadline: .now() + 2) { [weak self] in
                guard let p = self?.process, p.isRunning else { return }
                kill(p.processIdentifier, SIGKILL)
            }
        }

        var isCancelled: Bool {
            lock.lock()
            defer { lock.unlock() }
            return cancelled
        }
    }

    /// Launches `dial <args> --stream-json` and delivers each NDJSON event on MainActor.
    @MainActor
    static func startStream(
        _ args: [String],
        onEvent: @escaping @MainActor (StreamEvent) -> Void,
        onExit: @escaping @MainActor (Int32, Bool) -> Void
    ) -> StreamHandle? {
        let p = Process()
        p.executableURL = URL(fileURLWithPath: binary)
        p.arguments = args + ["--stream-json"]
        p.environment = environment()
        let out = Pipe(), err = Pipe(), stdin = Pipe()
        p.standardOutput = out
        p.standardError = err
        p.standardInput = stdin
        let handle = StreamHandle(process: p, stdinPipe: stdin)

        do { try p.run() } catch {
            onEvent(StreamEvent(event: "done", ok: false, error: "Cannot start dial: \(error.localizedDescription)"))
            onExit(1, false)
            return nil
        }

        DispatchQueue.global(qos: .userInitiated).async {
            let fh = out.fileHandleForReading
            var buffer = Data()
            while true {
                let chunk = fh.availableData
                if chunk.isEmpty { break }
                buffer.append(chunk)
                while let nl = buffer.firstIndex(of: 0x0A) {
                    let line = buffer.subdata(in: buffer.startIndex..<nl)
                    buffer.removeSubrange(buffer.startIndex...nl)
                    if let ev = try? JSONDecoder.dial.decode(StreamEvent.self, from: line) {
                        Task { @MainActor in onEvent(ev) }
                    } else if let txt = String(data: line, encoding: .utf8)?.trimmingCharacters(in: .whitespacesAndNewlines), !txt.isEmpty {
                        Task { @MainActor in onEvent(StreamEvent(event: "log", text: txt)) }
                    }
                }
            }
            let errData = err.fileHandleForReading.readDataToEndOfFile()
            if let errStr = String(data: errData, encoding: .utf8)?.trimmingCharacters(in: .whitespacesAndNewlines), !errStr.isEmpty {
                Task { @MainActor in onEvent(StreamEvent(event: "log", text: errStr)) }
            }
            p.waitUntilExit()
            let code = p.terminationStatus
            let wasCancelled = handle.isCancelled
            Task { @MainActor in onExit(code, wasCancelled) }
        }
        return handle
    }

    // MARK: Typed convenience calls

    static func status(refresh: Bool, force: Bool = false) async throws -> DialStatus {
        var args = ["status", "--json"]
        if force { args.append("--force") } else if refresh { args.append("--refresh") }
        return try await decode(DialStatus.self, args)
    }

    static func use(_ provider: String, _ id: String, flags: [String] = []) async throws -> UseResult {
        try await decode(UseResult.self, ["use", "\(provider):\(id)", "--json"] + flags, timeout: 120)
    }

    static func best(_ provider: String, flags: [String] = []) async throws -> UseResult {
        try await decode(UseResult.self, ["best", provider, "--json"] + flags, timeout: 120)
    }

    static func reload(_ provider: String, includeCLI: Bool = false) async throws -> ReloadResult {
        var args = ["reload", provider, "--json"]
        if includeCLI { args.append("--cli") }
        return try await decode(ReloadResult.self, args, timeout: 60)
    }

    static func whereIs(_ provider: String, _ id: String) async throws -> WhereResult {
        try await decode(WhereResult.self, ["desktop", "where", "\(provider):\(id)", "--json"])
    }

    static func show(_ provider: String, _ id: String) async throws -> SimpleResult {
        try await decode(SimpleResult.self, ["desktop", "show", "\(provider):\(id)", "--json"], timeout: 60)
    }

    static func closeWindow(_ provider: String, _ id: String) async throws -> SimpleResult {
        try await decode(SimpleResult.self, ["desktop", "close", "\(provider):\(id)", "--json"], timeout: 45)
    }

    static func doctor(includeRemotes: Bool = false) async throws -> DoctorReport {
        var args = ["doctor", "--json"]
        if !includeRemotes { args.append("--local") }
        return try await decode(DoctorReport.self, args, timeout: 30)
    }

    static func remoteChecks() async throws -> [RemoteCheck] {
        try await decode([RemoteCheck].self, ["remote", "status", "--json"], timeout: 45)
    }

    static func discoverSSH() async throws -> [DiscoveredHost] {
        try await decode([DiscoveredHost].self, ["remote", "discover", "--json"], timeout: 10)
    }
}
