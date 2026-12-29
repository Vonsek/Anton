import CoreGraphics
import Foundation
import ImageIO

/// Measure source frames against time, independently of display refresh rate.
struct PlasmaClock {
    let origin: TimeInterval
    let speed: Double
    private var offset: Double = 0

    init(origin: TimeInterval, speed: Double) {
        self.origin = origin
        self.speed = speed
    }

    func position(at time: TimeInterval) -> Double {
        let elapsed = max(0, time - origin)
        return (offset + elapsed * 24 * speed).truncatingRemainder(dividingBy: 160)
    }

    func changingSpeed(to next: Double, at time: TimeInterval) -> Self {
        var clock = Self(origin: time, speed: next)
        clock.offset = position(at: time)
        return clock
    }
}

enum PlasmaPhase: Int, Sendable {
    case ready, listen, speak, analyse, recall, think, build, test, wait, error

    init(_ name: String?) {
        switch name {
        case "Lyssnar": self = .listen
        case "Talar": self = .speak
        case "Analyserar": self = .analyse
        case "Söker": self = .recall
        case "Tänker": self = .think
        case "Arbetar": self = .build
        case "Kontrollerar": self = .test
        case "Väntar på dig": self = .wait
        case "Fel": self = .error
        default: self = .ready
        }
    }

    private var appearance: (Double, Double, Double, Double) {
        switch self {
        case .ready: return (255, 123, 46, 1)
        case .listen: return (54, 225, 222, 1.15)
        case .speak: return (255, 138, 169, 1.35)
        case .analyse: return (99, 171, 255, 1.38)
        case .recall: return (185, 136, 255, 1.25)
        case .think: return (148, 130, 255, 1.48)
        case .build: return (255, 88, 37, 1.6)
        case .test: return (53, 233, 148, 1.12)
        case .wait: return (255, 156, 42, 0.62)
        case .error: return (255, 44, 55, 0.52)
        }
    }

    var speed: Double { appearance.3 }

    // Premultiplied BGRA, matching the Windows disk and its cool shadow palette.
    func palette() -> [UInt32] {
        let (red, green, blue, _) = appearance
        return (0..<256).map { raw in
            let i = Double(raw)
            let e = i * i / (107 * 107)
            func light(_ factor: Double, _ shift: Double) -> UInt32 {
                let base = 255 * (1 - exp(-e * factor))
                let change = shift * (1 - exp(-e * 2.7)) / (1 + e * 0.49)
                return UInt32(min(255, max(0, base + change)))
            }
            let cool = max(0, i - 224) * 4
            let r = raw < 224 ? light(2.67, red - 255) : UInt32(cool * 0.71)
            let g = raw < 224 ? light(0.852, green - 123) : UInt32(cool * 0.88)
            let b = raw < 224 ? light(0.34, blue - 46) : UInt32(cool)
            let alpha = max(r, g, b)
            return alpha << 24 | r << 16 | g << 8 | b
        }
    }
}

struct PlasmaStrip: Sendable {
    static let width = 480
    static let height = 384
    static let frames = 160
    private let bytes: Data
    private let stride: Int
    private let mask: [UInt32]

    static let shared = Task.detached(priority: .utility) {
        try PlasmaStrip(url: Assets.file("glod.png"))
    }

    init(url: URL) throws {
        guard let source = CGImageSourceCreateWithURL(url as CFURL, nil),
              let image = CGImageSourceCreateImageAtIndex(source, 0, nil),
              image.bitsPerPixel == 8, image.bitsPerComponent == 8,
              image.width == Self.width, image.height == Self.height * Self.frames,
              image.bytesPerRow >= Self.width,
              let raw = image.dataProvider?.data,
              CFDataGetLength(raw) >= image.bytesPerRow * image.height else {
            throw CocoaError(.fileReadCorruptFile)
        }
        bytes = raw as Data
        stride = image.bytesPerRow
        mask = (0..<(Self.width * Self.height)).map { i in
            let x = Double(i % Self.width - Self.width / 2)
            let y = Double(i / Self.width - Self.height / 2)
            let radius = hypot(x, y)
            return UInt32(max(0, min(255, (96 - radius) * 21.25))) << 24
        }
    }

    func pixels(index: Int, phase: PlasmaPhase) -> [UInt32]? {
        guard (0..<Self.frames).contains(index) else { return nil }
        let lut = phase.palette()
        var pixels = [UInt32](repeating: 0, count: mask.count)
        bytes.withUnsafeBytes { (raw: UnsafeRawBufferPointer) in
            for y in 0..<Self.height {
                let start = (index * Self.height + y) * stride
                let row = y * Self.width
                for x in 0..<Self.width {
                    let pixel = lut[Int(raw[start + x])]
                    let opacity = max(pixel & 0xff000000, mask[row + x])
                    pixels[row + x] = pixel & 0x00ffffff | opacity
                }
            }
        }
        return pixels
    }

    private static let cache: NSCache<NSNumber, CGImage> = {
        let cache = NSCache<NSNumber, CGImage>()
        cache.countLimit = 6
        return cache
    }()

    func image(index: Int, phase: PlasmaPhase) -> CGImage? {
        guard (0..<Self.frames).contains(index) else { return nil }
        let key = NSNumber(value: phase.rawValue * Self.frames + index)
        if let frame = Self.cache.object(forKey: key) { return frame }
        guard let values = pixels(index: index, phase: phase) else { return nil }
        let data = values.withUnsafeBytes { Data($0) }
        let info = CGBitmapInfo.byteOrder32Little.union(
            CGBitmapInfo(rawValue: CGImageAlphaInfo.premultipliedFirst.rawValue))
        guard let provider = CGDataProvider(data: data as CFData),
              let frame = CGImage(width: Self.width, height: Self.height,
                                  bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: Self.width * 4,
                                  space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: info,
                                  provider: provider, decode: nil, shouldInterpolate: true,
                                  intent: .defaultIntent) else { return nil }
        Self.cache.setObject(frame, forKey: key)
        return frame
    }
}
