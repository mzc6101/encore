import Foundation

enum LRCParser {
    /// Parses LRC text into time-sorted lines. Supports several timestamps per line,
    /// `[mm:ss]`, `[mm:ss.xx]`, `[mm:ss.xxx]`, an `[offset:ms]` tag, and ignores
    /// metadata tags such as `[ar:...]` and inline word-sync `<mm:ss.xx>` tags.
    static func parse(_ lrc: String) -> [LyricLine] {
        var offset: TimeInterval = 0
        var entries: [(time: TimeInterval, text: String, words: [(TimeInterval, String)])] = []

        for raw in lrc.split(whereSeparator: \.isNewline) {
            var rest = Substring(raw)
            var times: [TimeInterval] = []
            while rest.first == "[", let close = rest.firstIndex(of: "]") {
                let tag = rest[rest.index(after: rest.startIndex)..<close]
                rest = rest[rest.index(after: close)...]
                if let t = timestamp(tag) {
                    times.append(t)
                } else if tag.lowercased().hasPrefix("offset:"),
                          let ms = Double(tag.dropFirst(7).trimmingCharacters(in: .whitespaces)) {
                    offset = ms / 1000
                }
            }
            guard !times.isEmpty else { continue }
            let words = wordTags(rest)
            let text = (words.isEmpty ? String(rest) : words.map(\.1).joined()).trimmingCharacters(in: .whitespaces)
            for t in times { entries.append((t, text, words)) }
        }

        entries.sort { $0.time < $1.time }
        while entries.first?.text.isEmpty == true { entries.removeFirst() }
        return entries.enumerated().map { i, e in
            let next = i + 1 < entries.count ? entries[i + 1].time : e.time + 5
            var words: [LyricWord] = []
            for (j, w) in e.words.enumerated() where !w.1.isEmpty {
                let end = j + 1 < e.words.count ? e.words[j + 1].0 : min(next, w.0 + 1.5)
                words.append(LyricWord(start: max(0, w.0 - offset), end: max(0, end - offset), text: w.1))
            }
            if var last = words.popLast() { last.text = last.text.trimmingCharacters(in: .whitespaces); words.append(last) }
            return LyricLine(id: i, time: max(0, e.time - offset), text: e.text, words: words)
        }
    }

    /// Enhanced LRC: "<00:12.30>Hel<00:12.55>lo <00:12.90>world" -> timed pieces; empty when there are no word tags.
    private static func wordTags(_ s: Substring) -> [(TimeInterval, String)] {
        guard s.contains("<") else { return [] }
        var out: [(TimeInterval, String)] = []
        var rest = s
        while let open = rest.firstIndex(of: "<"), let close = rest[open...].firstIndex(of: ">") {
            if !out.isEmpty { out[out.count - 1].1 += rest[..<open] }
            guard let t = timestamp(rest[rest.index(after: open)..<close]) else { return [] }
            out.append((t, ""))
            rest = rest[rest.index(after: close)...]
        }
        if !out.isEmpty { out[out.count - 1].1 += rest }
        return out
    }

    /// "mm:ss", "mm:ss.xx", "mm:ss.xxx" -> seconds; nil for non-time tags.
    private static func timestamp(_ tag: Substring) -> TimeInterval? {
        let parts = tag.split(separator: ":", omittingEmptySubsequences: false)
        guard parts.count == 2, let m = Int(parts[0]), let s = Double(parts[1]), s >= 0 else { return nil }
        return Double(m) * 60 + s
    }
}

extension Array where Element == LyricLine {
    /// Index of the last line whose time <= t, or nil before the first line. Requires time-sorted lines.
    func activeIndex(at t: TimeInterval) -> Int? {
        var lo = 0, hi = count
        while lo < hi {
            let mid = (lo + hi) / 2
            if self[mid].time <= t { lo = mid + 1 } else { hi = mid }
        }
        return lo == 0 ? nil : lo - 1
    }
}
