import SwiftUI

struct LyricsView: View {
    let result: LyricsResult
    let activeIndex: Int?
    let position: () -> TimeInterval
    let isPlaying: Bool
    let onSeek: ((TimeInterval) -> Void)?

    init(result: LyricsResult, activeIndex: Int?, position: @escaping () -> TimeInterval, isPlaying: Bool,
         onSeek: ((TimeInterval) -> Void)?) {
        self.result = result
        self.activeIndex = activeIndex
        self.position = position
        self.isPlaying = isPlaying
        self.onSeek = onSeek
    }

    var body: some View {
        switch result {
        case .none: message("No lyrics")
        case .loading: ProgressView().controlSize(.large).frame(maxWidth: .infinity, maxHeight: .infinity)
        case .plain(let text): plain(text)
        case .synced(let lines): synced(lines)
        }
    }

    private func message(_ s: String) -> some View {
        Text(s).font(.title3.weight(.semibold)).foregroundStyle(.white.opacity(0.5))
            .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private func plain(_ text: String) -> some View {
        ScrollView(showsIndicators: false) {
            Text(text)
                .font(.system(size: 22, weight: .semibold))
                .foregroundStyle(.white.opacity(0.85))
                .multilineTextAlignment(.leading)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.vertical, 60)
        }
        .mask(fade)
    }

    private func synced(_ lines: [LyricLine]) -> some View {
        ScrollViewReader { proxy in
            ScrollView(showsIndicators: false) {
                LazyVStack(alignment: .leading, spacing: 14) {
                    ForEach(lines) { line in
                        row(line)
                            .id(line.id)
                    }
                }
                .padding(.vertical, 240)
            }
            .scrollClipDisabled()
            .mask(fade)
            .onAppear {
                if let i = activeIndex, lines.indices.contains(i) { proxy.scrollTo(lines[i].id, anchor: .center) }
            }
            .onChange(of: activeIndex) { _, new in
                guard let new, lines.indices.contains(new) else { return }
                withAnimation(.spring(response: 0.85, dampingFraction: 0.68)) {
                    proxy.scrollTo(lines[new].id, anchor: .center)
                }
            }
        }
    }

    private func row(_ line: LyricLine) -> some View {
        // Focused: the current line is large and bright; neighbours shrink, fade and soften with distance.
        let distance = activeIndex.map { abs($0 - line.id) } ?? 2
        let active = distance == 0
        return lineText(line, active: active)
            .font(.system(size: 38, weight: .bold))
            .foregroundStyle(.white)
            .padding(.vertical, 6).padding(.trailing, 12)  // room for the blur so glyph edges aren't cut off
            .scaleEffect(active ? 1 : 0.78, anchor: .leading)
            .opacity(active ? 1 : max(0.12, 0.42 - Double(distance - 1) * 0.12))
            .blur(radius: active ? 0 : min(4, Double(distance) * 1.5))
            .shadow(color: .black.opacity(0.35), radius: 10)  // legible over sharp artwork
            .frame(maxWidth: .infinity, alignment: .leading)
            .contentShape(Rectangle())
            .onTapGesture { onSeek?(line.time) }
            .animation(.spring(response: 0.75, dampingFraction: 0.62).delay(Double(min(distance, 6)) * 0.035), value: activeIndex)
    }

    /// The current line of syllable-timed lyrics lights up piece by piece; only that one row redraws (30 fps, paused with the music).
    @ViewBuilder private func lineText(_ line: LyricLine, active: Bool) -> some View {
        if active, !line.words.isEmpty {
            TimelineView(.animation(minimumInterval: 1.0 / 30, paused: !isPlaying)) { _ in
                Self.karaoke(line.words, at: position())
            }
        } else {
            Text(line.text.isEmpty ? "♪" : line.text)
        }
    }

    private static func karaoke(_ words: [LyricWord], at t: TimeInterval) -> Text {
        words.reduce(Text("")) { text, w in
            let span = w.end - w.start
            let p = span > 0 ? min(max((t - w.start) / span, 0), 1) : (t >= w.start ? 1 : 0)
            let piece = Text(w.text).foregroundStyle(.white.opacity(0.4 + 0.6 * p))
            return Text("\(text)\(piece)")
        }
    }

    private var fade: some View {
        LinearGradient(stops: [.init(color: .clear, location: 0), .init(color: .black, location: 0.12),
                               .init(color: .black, location: 0.88), .init(color: .clear, location: 1)],
                       startPoint: .top, endPoint: .bottom)
    }
}
