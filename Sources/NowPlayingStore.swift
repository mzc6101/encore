import Foundation
import AppKit
import ImageIO

/// What's playing, as the Rust engine reports it (it picks the source and finds hi-res artwork).
/// This side only decodes images for the views and forwards commands.
@MainActor
final class NowPlayingStore: ObservableObject {
    @Published private(set) var snapshot = PlaybackSnapshot.empty
    /// Audio format of the current track, when the player exposes it.
    @Published private(set) var audioFormat: String?
    @Published private var artworkEntry: (trackID: String, data: Data)?

    /// Best artwork for the current track: hi-res when the engine found it, else what the player reported.
    var artwork: Data? {
        guard let entry = artworkEntry, entry.trackID == snapshot.track?.id else { return nil }
        return entry.data
    }

    /// Decoded artwork, cached so views don't re-decode the image on every update.
    var artworkImage: NSImage? {
        guard let track = snapshot.track, let data = artwork else { return nil }
        let key = "\(track.id)|\(data.count)"
        if let cached = imageCache, cached.key == key { return cached.image }
        let image = NSImage(data: data)
        imageCache = image.map { (key, $0) }
        return image
    }
    private var imageCache: (key: String, image: NSImage)?

    /// Small copy of the artwork for the blurred backdrop: blurring a 256 px image is far cheaper than a 2000 px one.
    var backdropImage: NSImage? {
        guard let track = snapshot.track, let data = artwork else { return nil }
        let key = "\(track.id)|\(data.count)"
        if let cached = backdropCache, cached.key == key { return cached.image }
        let opts = [kCGImageSourceCreateThumbnailFromImageAlways: true, kCGImageSourceThumbnailMaxPixelSize: 256] as CFDictionary
        guard let src = CGImageSourceCreateWithData(data as CFData, nil),
              let cg = CGImageSourceCreateThumbnailAtIndex(src, 0, opts) else { return nil }
        let image = NSImage(cgImage: cg, size: NSSize(width: cg.width, height: cg.height))
        backdropCache = (key, image)
        return image
    }
    private var backdropCache: (key: String, image: NSImage)?

    var position: TimeInterval { encore_position() }

    func send(_ c: TransportCommand) {
        switch c {
        case .play: encore_send(ENCORE_COMMAND_PLAY, 0)
        case .pause: encore_send(ENCORE_COMMAND_PAUSE, 0)
        case .togglePlayPause: encore_send(ENCORE_COMMAND_TOGGLE, 0)
        case .next: encore_send(ENCORE_COMMAND_NEXT, 0)
        case .previous: encore_send(ENCORE_COMMAND_PREVIOUS, 0)
        case .seek(let t): encore_send(ENCORE_COMMAND_SEEK, t)
        }
    }

    /// Favourite / like state of the current track (after flipping it when `toggle`); nil when the player can't say.
    func favorite(toggle: Bool) async -> Bool? {
        guard let id = snapshot.track?.id else { return nil }
        let state: Int32 = await withCheckedContinuation { cont in
            DispatchQueue.global(qos: .userInitiated).async { cont.resume(returning: encore_favorite(id, toggle)) }
        }
        return state < 0 ? nil : state == 1
    }

    // MARK: Engine events

    func apply(_ next: PlaybackSnapshot) {
        if next != snapshot { snapshot = next }
    }

    func apply(artwork data: Data?, for trackID: String?) {
        guard let trackID, let data, !data.isEmpty else { artworkEntry = nil; return }
        artworkEntry = (trackID, data)
    }

    func apply(format: String?, for trackID: String?) {
        guard trackID == snapshot.track?.id else { return }
        if format != audioFormat { audioFormat = format }
    }
}
