import Foundation

/// Temporary diagnostics for the lock-screen password gap: appends to ~/Library/Logs/Encore.log.
enum Diag {
    static func log(_ message: String) {
        let url = FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Library/Logs/Encore.log")
        let line = "\(Date()) \(message)\n"
        if let h = try? FileHandle(forWritingTo: url) { h.seekToEndOfFile(); h.write(Data(line.utf8)); try? h.close() }
        else { try? Data(line.utf8).write(to: url) }
    }
}
