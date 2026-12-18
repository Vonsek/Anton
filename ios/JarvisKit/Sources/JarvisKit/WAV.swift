import Foundation

/// The PC's speech-to-text (whisper.cpp or a cloud service) wants a plain 16-bit PCM WAV.
/// iOS writes WAV files with extra chunks (such as `FLLR` padding); this rewrites them as the
/// classic 44-byte header plus samples, which every reader accepts.
public enum WAV {
    public struct Format: Equatable, Sendable {
        public var channels: Int
        public var sampleRate: Int
        public var bitsPerSample: Int
    }

    public enum Problem: Error, Equatable, Sendable {
        case notWAV
        case unsupported(String)
        case empty
    }

    public static func canonical(_ data: Data) throws -> Data {
        let (format, samples) = try parse(data)
        return make(format: format, samples: samples)
    }

    public static func format(of data: Data) throws -> Format {
        try parse(data).0
    }

    /// Length in seconds.
    public static func duration(of data: Data) throws -> Double {
        let (f, samples) = try parse(data)
        let bytesPerSecond = f.sampleRate * f.channels * f.bitsPerSample / 8
        return bytesPerSecond > 0 ? Double(samples.count) / Double(bytesPerSecond) : 0
    }

    public static func make(pcm: [Int16], sampleRate: Int, channels: Int = 1) -> Data {
        var bytes = [UInt8]()
        bytes.reserveCapacity(pcm.count * 2)
        for s in pcm {
            let u = UInt16(bitPattern: s)
            bytes.append(UInt8(u & 0xff))
            bytes.append(UInt8(u >> 8))
        }
        return make(format: Format(channels: channels, sampleRate: sampleRate, bitsPerSample: 16), samples: bytes)
    }

    static func make(format f: Format, samples: [UInt8]) -> Data {
        var out = [UInt8]()
        out.reserveCapacity(44 + samples.count)
        let blockAlign = f.channels * f.bitsPerSample / 8
        out += Array("RIFF".utf8)
        out += le32(36 + samples.count)
        out += Array("WAVE".utf8)
        out += Array("fmt ".utf8)
        out += le32(16)
        out += le16(1)
        out += le16(f.channels)
        out += le32(f.sampleRate)
        out += le32(f.sampleRate * blockAlign)
        out += le16(blockAlign)
        out += le16(f.bitsPerSample)
        out += Array("data".utf8)
        out += le32(samples.count)
        out += samples
        return Data(out)
    }

    static func parse(_ data: Data) throws -> (Format, [UInt8]) {
        let b = [UInt8](data)
        guard b.count >= 12, tag(b, 0) == "RIFF", tag(b, 8) == "WAVE" else { throw Problem.notWAV }
        var format: Format?
        var samples: [UInt8]?
        var pos = 12
        while pos + 8 <= b.count {
            let id = tag(b, pos)
            let size = Int(u32(b, pos + 4))
            let start = pos + 8
            let end = min(b.count, start + size)
            if id == "fmt " {
                guard end - start >= 16 else { throw Problem.notWAV }
                let audioFormat = u16(b, start)
                // 1 = PCM, 0xFFFE = extensible (still PCM for 16-bit mono from iOS).
                guard audioFormat == 1 || audioFormat == 0xFFFE else { throw Problem.unsupported("format \(audioFormat)") }
                format = Format(channels: Int(u16(b, start + 2)), sampleRate: Int(u32(b, start + 4)), bitsPerSample: Int(u16(b, start + 14)))
            } else if id == "data" {
                samples = Array(b[start..<end])
            }
            // Chunks are padded to an even length.
            pos = start + size + (size & 1)
            if format != nil && samples != nil { break }
        }
        guard let f = format, let s = samples else { throw Problem.notWAV }
        guard f.bitsPerSample == 16 else { throw Problem.unsupported("\(f.bitsPerSample) bit") }
        guard f.channels >= 1, f.sampleRate > 0 else { throw Problem.unsupported("empty format") }
        guard !s.isEmpty else { throw Problem.empty }
        let frame = f.channels * 2
        return (f, Array(s.prefix(s.count - s.count % frame)))
    }

    static func tag(_ b: [UInt8], _ at: Int) -> String {
        guard at + 4 <= b.count else { return "" }
        return String(decoding: b[at..<at + 4], as: UTF8.self)
    }

    static func u16(_ b: [UInt8], _ at: Int) -> UInt16 {
        UInt16(b[at]) | UInt16(b[at + 1]) << 8
    }

    static func u32(_ b: [UInt8], _ at: Int) -> UInt32 {
        UInt32(b[at]) | UInt32(b[at + 1]) << 8 | UInt32(b[at + 2]) << 16 | UInt32(b[at + 3]) << 24
    }

    static func le16(_ v: Int) -> [UInt8] {
        [UInt8(v & 0xff), UInt8((v >> 8) & 0xff)]
    }

    static func le32(_ v: Int) -> [UInt8] {
        [UInt8(v & 0xff), UInt8((v >> 8) & 0xff), UInt8((v >> 16) & 0xff), UInt8((v >> 24) & 0xff)]
    }
}
