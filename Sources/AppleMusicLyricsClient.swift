import Foundation
import CryptoKit

/// Apple Music's own time-synced lyrics, with syllable timing where Apple has it. Needs the user's Apple Music
/// "media-user-token" (an active subscription); the developer token is the public one music.apple.com's web player uses.
/// Returns nil when there's no token, no catalog match or no lyrics, so the caller falls back to LRCLIB.
final class AppleMusicLyricsClient: @unchecked Sendable {
    private let session: URLSession
    private let cacheDirectory: URL
    private let lock = NSLock()
    private var developerToken: String?
    private var misses: [String: Date] = [:]
    private static let missTTL: TimeInterval = 24 * 3600
    private static let safari = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15"

    init(session: URLSession = .shared, cacheDirectory: URL) {
        self.session = session
        self.cacheDirectory = cacheDirectory
    }

    func lyrics(for track: TrackInfo, storefront: String, userToken: String) async -> LyricsResult? {
        guard !userToken.isEmpty, !track.title.isEmpty else { return nil }
        let cacheURL = cacheDirectory.appendingPathComponent("am-" + Self.hash(track.id) + ".ttml")
        if let ttml = try? String(contentsOf: cacheURL, encoding: .utf8) { return TTMLParser.parse(ttml) }
        if let missed = locked({ misses[track.id] }), Date().timeIntervalSince(missed) < Self.missTTL { return nil }

        guard let songID = await catalogID(for: track, storefront: storefront) else { remember(miss: track.id); return nil }
        var status = 0
        var ttml: String?
        for attempt in 0..<2 {
            guard let dev = await token(refresh: attempt > 0) else { return nil }
            (ttml, status) = await fetch(songID: songID, storefront: storefront, developer: dev, user: userToken)
            if status != 401 && status != 403 { break }
        }
        guard let ttml, let result = TTMLParser.parse(ttml) else {
            if status == 200 || status == 404 { remember(miss: track.id) }  // not a network or auth failure
            return nil
        }
        try? FileManager.default.createDirectory(at: cacheDirectory, withIntermediateDirectories: true)
        try? ttml.write(to: cacheURL, atomically: true, encoding: .utf8)
        return result
    }

    /// Formats Apple offers this song in ("atmos", "lossless", "hi-res-lossless", ...). Needs no user token.
    func audioTraits(for track: TrackInfo, storefront: String) async -> [String] {
        guard let id = await catalogID(for: track, storefront: storefront), let dev = await token(refresh: false),
              let url = URL(string: "https://amp-api.music.apple.com/v1/catalog/\(storefront)/songs/\(id)?extend=audioTraits") else { return [] }
        var req = URLRequest(url: url, timeoutInterval: 15)
        req.setValue("Bearer \(dev)", forHTTPHeaderField: "Authorization")
        req.setValue("https://music.apple.com", forHTTPHeaderField: "Origin")
        guard let (data, _) = try? await session.data(for: req),
              let json = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any],
              let attrs = (json["data"] as? [[String: Any]])?.first?["attributes"] as? [String: Any] else { return [] }
        return attrs["audioTraits"] as? [String] ?? []
    }

    // MARK: Network

    private func fetch(songID: String, storefront: String, developer: String, user: String) async -> (String?, Int) {
        guard let url = URL(string: "https://amp-api.music.apple.com/v1/catalog/\(storefront)/songs/\(songID)/syllable-lyrics") else { return (nil, 0) }
        var req = URLRequest(url: url, timeoutInterval: 15)
        req.setValue("Bearer \(developer)", forHTTPHeaderField: "Authorization")
        req.setValue(user, forHTTPHeaderField: "media-user-token")
        req.setValue("https://music.apple.com", forHTTPHeaderField: "Origin")
        req.setValue(Self.safari, forHTTPHeaderField: "User-Agent")
        guard let (data, resp) = try? await session.data(for: req) else { return (nil, 0) }
        let status = (resp as? HTTPURLResponse)?.statusCode ?? 0
        guard status == 200, let json = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any],
              let attrs = (json["data"] as? [[String: Any]])?.first?["attributes"] as? [String: Any] else { return (nil, status) }
        let ttml = attrs["ttml"] as? String ?? (attrs["ttmlLocalizations"] as? String)
        return (ttml, status)
    }

    /// Catalog song ID from the public iTunes Search API, matched on title and lead artist.
    private func catalogID(for track: TrackInfo, storefront: String) async -> String? {
        var c = URLComponents(string: "https://itunes.apple.com/search")!
        c.queryItems = [.init(name: "term", value: "\(track.title) \(TrackMatch.leadArtistName(track.artist))"),
                        .init(name: "entity", value: "song"), .init(name: "limit", value: "10"), .init(name: "country", value: storefront)]
        guard let url = c.url, let (data, _) = try? await session.data(from: url),
              let json = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any],
              let results = json["results"] as? [[String: Any]] else { return nil }
        let matches = results.filter { TrackMatch.matches(title: $0["trackName"] as? String, artist: $0["artistName"] as? String, track: track) }
        // Prefer the closest duration (same recording), when the player reports one.
        let best = matches.min { a, b in
            func gap(_ r: [String: Any]) -> Double { abs(Double(r["trackTimeMillis"] as? Int ?? 0) / 1000 - track.duration) }
            return track.duration > 0 && gap(a) < gap(b)
        }
        return (best?["trackId"] as? Int).map(String.init)
    }

    /// The web player's developer token, read from its JavaScript bundle and kept for the session.
    private func token(refresh: Bool) async -> String? {
        if !refresh, let t = locked({ developerToken }) { return t }
        func get(_ url: URL) async -> String? {
            var req = URLRequest(url: url, timeoutInterval: 15)
            req.setValue(Self.safari, forHTTPHeaderField: "User-Agent")
            guard let (data, _) = try? await session.data(for: req) else { return nil }
            return String(data: data, encoding: .utf8)
        }
        guard let page = await get(URL(string: "https://music.apple.com/us/browse")!),
              let path = page.range(of: #"/assets/index[~-][A-Za-z0-9_-]+\.js"#, options: .regularExpression),
              let js = await get(URL(string: "https://music.apple.com" + page[path])!),
              let jwt = js.range(of: #"eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+"#, options: .regularExpression)
        else { return nil }
        let t = String(js[jwt])
        locked { developerToken = t }
        return t
    }

    private func remember(miss id: String) {
        locked {
            if misses.count > 200 { misses.removeAll() }
            misses[id] = Date()
        }
    }

    private func locked<T>(_ body: () -> T) -> T { lock.lock(); defer { lock.unlock() }; return body() }
    private static func hash(_ s: String) -> String { SHA256.hash(data: Data(s.utf8)).map { String(format: "%02x", $0) }.joined() }
}

/// Apple's TTML lyrics: `<p begin end>` lines holding `<span begin end>` syllables (itunes:timing="Word"),
/// plain line text (timing "Line"), or no timing at all ("None"). Background-vocal spans (ttm:role="x-bg") are skipped.
enum TTMLParser {
    static func parse(_ ttml: String) -> LyricsResult? {
        guard let data = ttml.data(using: .utf8) else { return nil }
        let d = Delegate()
        let parser = XMLParser(data: data)
        parser.delegate = d
        guard parser.parse(), !d.lines.isEmpty else { return nil }
        if d.timing?.lowercased() == "none" { return .plain(d.lines.map(\.text).joined(separator: "\n")) }
        let sorted = d.lines.sorted { $0.time < $1.time }
        return .synced(sorted.enumerated().map { i, l in LyricLine(id: i, time: l.time, text: l.text, words: l.words) })
    }

    private final class Delegate: NSObject, XMLParserDelegate {
        var timing: String?
        var lines: [(time: TimeInterval, text: String, words: [LyricWord])] = []
        private var inLine = false, lineBegin: TimeInterval = 0, lineText = ""
        private var words: [LyricWord] = []
        private var spans: [(timed: Bool, background: Bool)] = []

        func parser(_ parser: XMLParser, didStartElement name: String, namespaceURI: String?, qualifiedName: String?,
                    attributes: [String: String] = [:]) {
            switch name.split(separator: ":").last.map(String.init) ?? name {
            case "tt": timing = attributes["itunes:timing"]
            case "p":
                inLine = true; lineText = ""; words = []; spans = []
                lineBegin = attributes["begin"].flatMap(TTMLParser.time) ?? 0
            case "span" where inLine:
                let background = attributes["ttm:role"] == "x-bg" || spans.last?.background == true
                let begin = attributes["begin"].flatMap(TTMLParser.time), end = attributes["end"].flatMap(TTMLParser.time)
                let timed = !background && begin != nil
                if timed, let begin { words.append(LyricWord(start: begin, end: end ?? begin, text: "")) }
                spans.append((timed, background))
            default: break
            }
        }

        func parser(_ parser: XMLParser, foundCharacters s: String) {
            guard inLine, spans.last?.background != true else { return }
            if spans.last?.timed == true, !words.isEmpty {
                words[words.count - 1].text += s
            } else if s.allSatisfy(\.isWhitespace), !words.isEmpty {
                if words[words.count - 1].text.last != " " { words[words.count - 1].text += " " }  // gap between words
                lineText += " "; return
            }
            lineText += s
        }

        func parser(_ parser: XMLParser, didEndElement name: String, namespaceURI: String?, qualifiedName: String?) {
            switch name.split(separator: ":").last.map(String.init) ?? name {
            case "span" where inLine: _ = spans.popLast()
            case "p":
                inLine = false
                if var last = words.popLast() { last.text = last.text.trimmingCharacters(in: .whitespaces); words.append(last) }
                let text = (words.isEmpty ? lineText : words.map(\.text).joined())
                    .replacingOccurrences(of: #"\s+"#, with: " ", options: .regularExpression)
                    .trimmingCharacters(in: .whitespacesAndNewlines)
                lines.append((lineBegin, text, words))
            default: break
            }
        }
    }

    /// "1:02.345", "0:01:02.345", "62.345" or "62.345s" -> seconds.
    static func time(_ s: String) -> TimeInterval? {
        let v = s.hasSuffix("s") ? String(s.dropLast()) : s
        var total: Double = 0
        for part in v.split(separator: ":") {
            guard let n = Double(part) else { return nil }
            total = total * 60 + n
        }
        return total
    }
}
