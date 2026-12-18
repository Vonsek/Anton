import XCTest
@testable import JarvisKit

final class WAVTests: XCTestCase {
    func testMakeWritesTheClassicHeader() throws {
        let wav = WAV.make(pcm: [0, 1000, -1000, 32767], sampleRate: 16000)
        XCTAssertEqual(wav.count, 44 + 8)
        let b = [UInt8](wav)
        XCTAssertEqual(String(decoding: b[0..<4], as: UTF8.self), "RIFF")
        XCTAssertEqual(String(decoding: b[8..<16], as: UTF8.self), "WAVEfmt ")
        XCTAssertEqual(String(decoding: b[36..<40], as: UTF8.self), "data")
        XCTAssertEqual(try WAV.format(of: wav), WAV.Format(channels: 1, sampleRate: 16000, bitsPerSample: 16))
        XCTAssertEqual(Array(b[44..<46]), [0, 0])
        XCTAssertEqual(Array(b[46..<48]), [0xE8, 0x03], "little-endian samples")
    }

    /// What AVAudioRecorder writes: an extra padding chunk between fmt and data, and an
    /// odd-sized chunk that needs its pad byte skipped.
    func testExtraChunksAreDropped() throws {
        let samples: [UInt8] = [1, 0, 2, 0, 3, 0, 4, 0]
        var b = [UInt8]()
        b += Array("RIFF".utf8) + WAV.le32(0) + Array("WAVE".utf8)
        b += Array("fmt ".utf8) + WAV.le32(18)
        b += WAV.le16(1) + WAV.le16(1) + WAV.le32(16000) + WAV.le32(32000) + WAV.le16(2) + WAV.le16(16) + WAV.le16(0)
        b += Array("FLLR".utf8) + WAV.le32(3) + [9, 9, 9, 0]
        b += Array("data".utf8) + WAV.le32(samples.count) + samples
        let out = try WAV.canonical(Data(b))
        XCTAssertEqual(out.count, 44 + samples.count)
        XCTAssertEqual(Array([UInt8](out)[44...]), samples)
        XCTAssertEqual(try WAV.duration(of: out), 4.0 / 16000.0, accuracy: 1e-9)
    }

    func testDataChunkLongerThanTheFileIsClamped() throws {
        var b = [UInt8](WAV.make(pcm: [5, 6, 7], sampleRate: 16000))
        b.replaceSubrange(40..<44, with: WAV.le32(0x7fff_ffff))
        XCTAssertEqual(try WAV.canonical(Data(b)).count, 44 + 6)
    }

    func testRejectsWhatIsNotPCM() {
        XCTAssertThrowsError(try WAV.canonical(Data("hello world, not audio".utf8))) {
            XCTAssertEqual($0 as? WAV.Problem, .notWAV)
        }
        var b = [UInt8](WAV.make(pcm: [1], sampleRate: 16000))
        b.replaceSubrange(34..<36, with: WAV.le16(32))
        XCTAssertThrowsError(try WAV.canonical(Data(b)))
        let empty = WAV.make(pcm: [], sampleRate: 16000)
        XCTAssertThrowsError(try WAV.canonical(empty)) { XCTAssertEqual($0 as? WAV.Problem, .empty) }
    }
}
