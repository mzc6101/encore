import Foundation

/// Bridge to the Rust engine (engine/, declared in engine/include/encore.h). The engine runs the now-playing
/// sources, lyrics, artwork lookups, audio levels and lock detection, and pushes changes here as events.
/// Events arrive on engine threads; their buffers are copied at once and handled on the main queue.
@MainActor
final class Engine {
    static let shared = Engine()

    private weak var store: NowPlayingStore?
    private weak var lyrics: LyricsStore?
    private weak var motion: MotionArtworkProvider?
    var onLockChange: ((Bool) -> Void)?

    private let decoder = JSONDecoder()

    func start(store: NowPlayingStore, lyrics: LyricsStore, motion: MotionArtworkProvider, config: [String: Any]) {
        self.store = store
        self.lyrics = lyrics
        self.motion = motion
        encore_start(Self.json(config), { _, kind, json, bytes, len in
            let text = json.map { String(cString: $0) } ?? "{}"
            let data = bytes.map { Data(bytes: $0, count: len) }
            DispatchQueue.main.async { MainActor.assumeIsolated { Engine.shared.handle(kind, text, data) } }
        }, nil)
    }

    /// Sends changed settings to the engine. Safe from any thread.
    nonisolated static func configure(_ settings: [String: Any]) {
        encore_configure(json(settings))
    }

    nonisolated private static func json(_ object: [String: Any]) -> String {
        guard let data = try? JSONSerialization.data(withJSONObject: object) else { return "{}" }
        return String(decoding: data, as: UTF8.self)
    }

    // MARK: Events

    private struct SnapshotEvent: Decodable {
        let track: TrackInfo?
        let playing: Bool
        let elapsed: Double
        let timestamp: Double
    }
    private struct Keyed: Decodable { let trackID: String? }
    private struct FormatEvent: Decodable { let trackID: String?; let format: String? }
    private struct LyricsEvent: Decodable { let trackID: String?; let result: LyricsResult }
    private struct ActiveLineEvent: Decodable { let index: Int? }
    private struct MotionEvent: Decodable { let trackID: String?; let url: String? }
    private struct LockEvent: Decodable { let locked: Bool }

    private func decode<T: Decodable>(_ type: T.Type, _ text: String) -> T? {
        try? decoder.decode(type, from: Data(text.utf8))
    }

    private func handle(_ kind: Int32, _ text: String, _ data: Data?) {
        switch kind {
        case ENCORE_EVENT_SNAPSHOT:
            guard let e = decode(SnapshotEvent.self, text) else { return }
            store?.apply(PlaybackSnapshot(track: e.track, isPlaying: e.playing, elapsed: e.elapsed,
                                          timestamp: Date(timeIntervalSince1970: e.timestamp)))
        case ENCORE_EVENT_ARTWORK:
            guard let e = decode(Keyed.self, text) else { return }
            store?.apply(artwork: data, for: e.trackID)
        case ENCORE_EVENT_FORMAT:
            guard let e = decode(FormatEvent.self, text) else { return }
            store?.apply(format: e.format, for: e.trackID)
        case ENCORE_EVENT_LYRICS:
            guard let e = decode(LyricsEvent.self, text) else { return }
            lyrics?.apply(e.result)
        case ENCORE_EVENT_ACTIVE_LINE:
            guard let e = decode(ActiveLineEvent.self, text) else { return }
            lyrics?.apply(activeIndex: e.index)
        case ENCORE_EVENT_MOTION:
            guard let e = decode(MotionEvent.self, text) else { return }
            motion?.apply(url: e.url.flatMap(URL.init(string:)))
        case ENCORE_EVENT_LEVELS:
            guard let data, data.count >= 20 else { return }
            let bands = (0..<5).map { i in
                Float(bitPattern: UInt32(littleEndian: data.withUnsafeBytes { $0.loadUnaligned(fromByteOffset: i * 4, as: UInt32.self) }))
            }
            AudioLevels.shared.apply(bands: bands)
        case ENCORE_EVENT_LOCK:
            guard let e = decode(LockEvent.self, text) else { return }
            onLockChange?(e.locked)
        default:
            break
        }
    }
}

/// The motion-artwork HLS URL for the current track (nil while loading, disabled, or unavailable), from the engine.
@MainActor
final class MotionArtworkProvider: ObservableObject {
    @Published private(set) var url: URL?

    fileprivate func apply(url: URL?) {
        if url != self.url { self.url = url }
    }
}

/// ENCORE_DEMO=1: a made-up track with generated cover art and original lyrics, and no system lock-screen views,
/// for screenshots with no personal or third-party content. ENCORE_DEMO_NOLYRICS=1 shows the no-lyrics layout.
enum Demo {
    static let isOn = encore_demo_enabled()
}
