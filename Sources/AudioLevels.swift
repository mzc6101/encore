import SwiftUI

/// Live 5-band level meter. The Rust engine captures the system output mix with a Core Audio process tap and
/// sends band magnitudes about 10 times a second; audio is never stored or written anywhere.
@MainActor final class AudioLevels: ObservableObject {
    static let shared = AudioLevels()

    @Published private(set) var bands: [Float] = Array(repeating: 0, count: 5)
    @Published private(set) var isLive = false

    /// Capture only runs between start() and stop(); bands that arrive after stop() are ignored.
    private var running = false

    func start() {
        guard !running else { return }
        running = encore_levels_start()
        isLive = running
    }

    func stop() {
        if running { encore_levels_stop() }
        running = false
        isLive = false
        if bands.contains(where: { $0 != 0 }) { bands = Array(repeating: 0, count: 5) }
    }

    func apply(bands: [Float]) {
        guard running, bands.count == 5 else { return }
        self.bands = bands
    }
}

struct WaveformBars: View {
    @ObservedObject var levels: AudioLevels
    let isPlaying: Bool

    init(levels: AudioLevels, isPlaying: Bool) {
        self.levels = levels
        self.isPlaying = isPlaying
    }

    var body: some View {
        if levels.isLive && isPlaying {
            HStack(alignment: .center, spacing: 1.5) {
                ForEach(0..<5, id: \.self) { i in
                    Capsule()
                        .fill(Color.white.opacity(0.7))
                        .frame(width: 2.4, height: max(2.4, 14 * CGFloat(levels.bands[i])))
                }
            }
            .frame(width: 18, height: 14)
            // No interpolation: each level update draws once instead of animating the glass at 60 fps.
        } else {
            Image(systemName: "waveform")
                .font(.system(size: 14))
                .foregroundStyle(Color.white.opacity(0.7))
                // Static on purpose: any running animation inside the glass card redraws the glass every frame.
                .frame(width: 18, height: 14)
        }
    }
}
