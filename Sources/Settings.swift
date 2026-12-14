import Foundation
import SwiftUI

/// App preferences, stored in the app's standard defaults.
final class Settings: ObservableObject {
    static let shared = Settings()

    private let defaults = UserDefaults.standard

    @Published var showOnLockScreen: Bool { didSet { defaults.set(showOnLockScreen, forKey: "showOnLockScreen") } }
    @Published var showFullscreenHotkeyEnabled: Bool { didSet { defaults.set(showFullscreenHotkeyEnabled, forKey: "showFullscreenHotkeyEnabled") } }
    @Published var useClearGlass: Bool { didSet { defaults.set(useClearGlass, forKey: "useClearGlass") } }
    @Published var useAnimatedArtwork: Bool {
        didSet { defaults.set(useAnimatedArtwork, forKey: "useAnimatedArtwork"); Engine.configure(["useAnimatedArtwork": useAnimatedArtwork]) }
    }
    @Published var lyricsEnabled: Bool { didSet { defaults.set(lyricsEnabled, forKey: "lyricsEnabled") } }
    @Published var storefront: String { didSet { defaults.set(storefront, forKey: "storefront"); Engine.configure(["storefront": storefront]) } }
    @Published var preferredBackend: String { didSet { defaults.set(preferredBackend, forKey: "preferredBackend") } }
    /// Apple Music "media-user-token" for Apple's syllable-synced lyrics. Kept in a file only this user can read,
    /// not the Keychain, so ad-hoc rebuilds don't trigger Keychain prompts. Only ever sent to amp-api.music.apple.com.
    @Published var appleMusicToken: String {
        didSet { Self.saveToken(appleMusicToken); Engine.configure(["appleMusicToken": appleMusicToken]) }
    }

    /// The settings the Rust engine uses, in its JSON key names.
    var engineSettings: [String: Any] {
        ["storefront": storefront, "appleMusicToken": appleMusicToken, "useAnimatedArtwork": useAnimatedArtwork]
    }

    private init() {
        let d = defaults
        func bool(_ key: String, _ fallback: Bool) -> Bool { d.object(forKey: key) as? Bool ?? fallback }
        showOnLockScreen = bool("showOnLockScreen", true)
        showFullscreenHotkeyEnabled = bool("showFullscreenHotkeyEnabled", false)
        useClearGlass = bool("useClearGlass", true)
        useAnimatedArtwork = bool("useAnimatedArtwork", true)
        lyricsEnabled = bool("lyricsEnabled", true)
        storefront = d.string(forKey: "storefront") ?? "us"
        preferredBackend = d.string(forKey: "preferredBackend") ?? "auto"
        appleMusicToken = (try? String(contentsOf: Self.tokenURL, encoding: .utf8)) ?? ""
    }

    private static var tokenURL: URL {
        let support = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
        return support.appendingPathComponent("Encore/apple-music-token")
    }

    private static func saveToken(_ token: String) {
        let fm = FileManager.default, url = tokenURL
        let trimmed = token.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { try? fm.removeItem(at: url); return }
        try? fm.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        fm.createFile(atPath: url.path, contents: Data(trimmed.utf8), attributes: [.posixPermissions: 0o600])
    }
}

struct SettingsView: View {
    @ObservedObject private var settings = Settings.shared

    var body: some View {
        Form {
            Section("Display") {
                Toggle("Show on lock screen", isOn: $settings.showOnLockScreen)
                Toggle("Fullscreen hotkey", isOn: $settings.showFullscreenHotkeyEnabled)
                Toggle("Clear glass", isOn: $settings.useClearGlass)
                Toggle("Lyrics", isOn: $settings.lyricsEnabled)
            }
            Section("Animated artwork") {
                Toggle("Use animated artwork", isOn: $settings.useAnimatedArtwork)
                TextField("Storefront", text: $settings.storefront)
            }
            Section {
                SecureField("Apple Music token", text: $settings.appleMusicToken)
            } header: {
                Text("Syllable-synced lyrics")
            } footer: {
                Text("Optional. Uses Apple Music's own word-by-word lyrics (needs a subscription). Sign in at music.apple.com, then copy the media-user-token cookie here. Without it, lyrics come from LRCLIB.")
                    .font(.caption).foregroundStyle(.secondary)
            }
            Section("Playback source") {
                Picker("Backend", selection: $settings.preferredBackend) {
                    Text("Automatic").tag("auto")
                    Text("MediaRemote").tag("mediaremote")
                    Text("Browser / AppleScript").tag("applescript")
                }
            }
        }
        .formStyle(.grouped)
        .frame(width: 440)
        .padding(.vertical, 8)
    }
}
