import Foundation

/// Lyrics for the current track and the active line, as the Rust engine reports them
/// (it fetches on track change and follows the playback position at 10 Hz).
@MainActor
final class LyricsStore: ObservableObject {
    @Published private(set) var result: LyricsResult = .none
    @Published private(set) var activeIndex: Int?

    func apply(_ result: LyricsResult) {
        if result != self.result { self.result = result }
    }

    func apply(activeIndex: Int?) {
        if activeIndex != self.activeIndex { self.activeIndex = activeIndex }
    }
}
