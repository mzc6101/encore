import Foundation

/// The playing track as the Rust engine reports it. Artwork travels separately (see `NowPlayingStore.artwork`).
struct TrackInfo: Equatable, Decodable {
    var id: String
    var title: String
    var artist: String
    var album: String
    var duration: TimeInterval
    var sourceBundleID: String?

    private enum CodingKeys: String, CodingKey { case id, title, artist, album, duration, sourceBundleID = "source" }
}

enum TransportCommand: Equatable {
    case play, pause, togglePlayPause, next, previous, seek(TimeInterval)
}

struct PlaybackSnapshot: Equatable {
    var track: TrackInfo?
    var isPlaying: Bool
    var elapsed: TimeInterval
    var timestamp: Date

    static let empty = PlaybackSnapshot(track: nil, isPlaying: false, elapsed: 0, timestamp: .distantPast)
}

struct LyricLine: Equatable, Identifiable, Decodable {
    var id: Int
    var time: TimeInterval
    var text: String
    /// Syllable timing (Apple Music, or enhanced LRC word tags); empty for line-synced lyrics.
    var words: [LyricWord] = []
}

/// One sung piece of a line. `text` carries its own trailing space when a word ends there.
struct LyricWord: Equatable, Decodable {
    var start: TimeInterval
    var end: TimeInterval
    var text: String
}

enum LyricsResult: Equatable, Decodable {
    case none, loading
    case plain(String)
    case synced([LyricLine])

    private enum CodingKeys: String, CodingKey { case kind, text, lines }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        switch try c.decode(String.self, forKey: .kind) {
        case "loading": self = .loading
        case "plain": self = .plain(try c.decode(String.self, forKey: .text))
        case "synced": self = .synced(try c.decode([LyricLine].self, forKey: .lines))
        default: self = .none
        }
    }
}

enum DisplayMode { case lockScreen, fullscreen }
