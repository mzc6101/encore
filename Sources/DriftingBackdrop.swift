import SwiftUI
import AppKit
import CoreImage

/// Apple Music-style liquid backdrop: a 4x4 mesh gradient in the cover's colours whose points slowly flow.
/// Colours are sampled once per track from a 4x4 downscale; the GPU draws the mesh, and the app only moves 16 points
/// about 24 times a second (stopped while paused).
struct DriftingBackdrop: View {
    let image: NSImage
    let isPlaying: Bool

    var body: some View {
        let colors = Palette.colors(for: image)
        TimelineView(.animation(minimumInterval: 1.0 / 24, paused: !isPlaying)) { context in
            let t = context.date.timeIntervalSinceReferenceDate
            MeshGradient(width: 4, height: 4, points: Self.points(at: t), colors: colors)
        }
        // Drawn at 1/8 size, blurred there (cheap), then scaled up: soft everywhere, and less GPU work than full size.
        .frame(width: 200, height: 125)
        .blur(radius: 6)
        .drawingGroup()
        .modifier(FillScale())
        .animation(.easeInOut(duration: 1.2), value: colors)
        .allowsHitTesting(false)
    }

    /// Corners stay put, edge points slide along their edge, inner points swirl. Each has its own slow speed and phase.
    private static func points(at t: Double) -> [SIMD2<Float>] {
        var out: [SIMD2<Float>] = []
        for row in 0..<4 {
            for col in 0..<4 {
                let x = Double(col) / 3, y = Double(row) / 3
                let i = Double(row * 4 + col)
                let speed = 0.3 + 0.08 * sin(i * 1.7), phase = i * 2.3
                let onX = col == 0 || col == 3, onY = row == 0 || row == 3
                // Two waves at unrelated speeds per point, so the flow never visibly repeats and folds like liquid.
                let wx = sin(t * speed + phase) * 0.7 + sin(t * speed * 2.3 + phase * 0.6) * 0.3
                let wy = cos(t * speed * 0.8 + phase * 1.3) * 0.7 + cos(t * speed * 1.9 + phase) * 0.3
                let amp = onX || onY ? 0.09 : 0.14  // under half the grid spacing, so the mesh never folds into a crease
                let dx = onX ? 0 : amp * wx
                let dy = onY ? 0 : amp * wy
                out.append(SIMD2(Float(x + dx), Float(y + dy)))
            }
        }
        return out
    }
}

/// Scales the small rendered mesh up to fill the screen.
private struct FillScale: ViewModifier {
    func body(content: Content) -> some View {
        GeometryReader { geo in
            content
                .scaleEffect(x: geo.size.width / 200 * 1.15, y: geo.size.height / 125 * 1.15)
                .frame(width: geo.size.width, height: geo.size.height)
        }
    }
}

private enum Palette {
    private static let context = CIContext(options: [.cacheIntermediates: false])
    private static var cache: (ObjectIdentifier, [Color])?

    /// 16 mesh colours: the cover's 4x4 cells, saturated, spread so neighbours differ, darkened a touch for legibility.
    static func colors(for image: NSImage) -> [Color] {
        if let c = cache, c.0 == ObjectIdentifier(image) { return c.1 }
        let cells = sample(image)
        let colors: [Color] = cells.isEmpty ? Array(repeating: .black, count: 16) : (0..<16).map { i in
            let c = cells[(i * 7) % cells.count]  // shuffle so the mesh isn't just a blurred cover
            return Color(nsColor: c.blended(withFraction: 0.05, of: .black) ?? c)
        }
        cache = (ObjectIdentifier(image), colors)
        return colors
    }

    private static func sample(_ image: NSImage) -> [NSColor] {
        guard let cg = image.cgImage(forProposedRect: nil, context: nil, hints: nil) else { return [] }
        let input = CIImage(cgImage: cg)
        let small = input.applyingFilter("CIColorControls", parameters: [kCIInputSaturationKey: 1.8, kCIInputBrightnessKey: 0.08])
            .transformed(by: CGAffineTransform(scaleX: 4 / input.extent.width, y: 4 / input.extent.height))
        var px = [UInt8](repeating: 0, count: 64)
        context.render(small, toBitmap: &px, rowBytes: 16, bounds: CGRect(x: 0, y: 0, width: 4, height: 4),
                       format: .RGBA8, colorSpace: CGColorSpaceCreateDeviceRGB())
        return stride(from: 0, to: 64, by: 4).map { i in
            NSColor(red: CGFloat(px[i]) / 255, green: CGFloat(px[i + 1]) / 255, blue: CGFloat(px[i + 2]) / 255, alpha: 1)
        }
    }
}
