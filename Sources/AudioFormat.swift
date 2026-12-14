import AppKit

/// Audio format badge text ("Lossless", "Hi-Res Lossless", "Dolby Atmos"); nothing for plain AAC. Only Music exposes this, via AppleScript; others return nil.
enum AudioFormat {
    private static let queue = DispatchQueue(label: "encore.audio-format")
    /// Set at launch; used to look up which formats Apple offers the song in.
    nonisolated(unsafe) static var catalog: AppleMusicLyricsClient?

    static func current(for track: TrackInfo) async -> String? {
        guard track.sourceBundleID == "com.apple.Music",
              !NSRunningApplication.runningApplications(withBundleIdentifier: "com.apple.Music").isEmpty else { return nil }
        let script = """
        tell application "Music" to tell current track to return (kind as text) & "|" & (bit rate as text) & "|" & (sample rate as text)
        """
        let raw: String? = await withCheckedContinuation { cont in
            queue.async {
                var error: NSDictionary?
                cont.resume(returning: NSAppleScript(source: script)?.executeAndReturnError(&error).stringValue)
            }
        }
        guard let parts = raw?.split(separator: "|", omittingEmptySubsequences: false).map(String.init), parts.count == 3 else { return nil }
        let kind = parts[0].lowercased(), sampleRate = Int(parts[2]) ?? 0
        // Music doesn't script the playing format, but with its default "Automatic" setting it plays Atmos whenever
        // the song has an Atmos version and the output supports it (Mac speakers, AirPods), so use the catalog's traits.
        if let traits = await catalog?.audioTraits(for: track, storefront: Settings.shared.storefront), traits.contains("atmos") {
            return "Dolby Atmos"
        }
        if kind.contains("lossless") || kind.contains("alac") {
            return sampleRate > 48000 ? "Hi-Res Lossless" : "Lossless"
        }
        return nil  // plain AAC: no badge
    }
}
