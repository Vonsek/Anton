import XCTest
@testable import AntonMac

final class HorizonTests: XCTestCase {
    func testCadenceIsIndependentOfTheDisplayRefreshRate() {
        let clock = PlasmaClock(origin: 10, speed: 1)
        XCTAssertEqual(clock.position(at: 11), 24, accuracy: 0.0001)
        let samples = (0..<120).map { clock.position(at: 10 + Double($0) / 120) }
        XCTAssertEqual(Set(samples).count, 120)
        XCTAssertEqual(clock.position(at: 17), 8, accuracy: 0.0001)
        let fast = clock.changingSpeed(to: 1.6, at: 11)
        XCTAssertEqual(fast.position(at: 11), 24, accuracy: 0.0001)
        XCTAssertEqual(fast.position(at: 12), 62.4, accuracy: 0.0001)
        XCTAssertEqual(PlasmaPhase("Arbetar").speed, 1.6)
        XCTAssertEqual(PlasmaPhase("Väntar på dig").speed, 0.62)
        XCTAssertEqual(PlasmaPhase(nil).speed, 1)
    }

    func testBundledFramesKeepThePupilOpaqueAndSpaceTransparent() throws {
        let strip = try PlasmaStrip(url: Assets.file("glod.png"))
        let a = try XCTUnwrap(strip.pixels(index: 0, phase: PlasmaPhase(nil)))
        let b = try XCTUnwrap(strip.pixels(index: 1, phase: PlasmaPhase(nil)))
        let c = try XCTUnwrap(strip.pixels(index: 0, phase: PlasmaPhase("Kontrollerar")))
        XCTAssertEqual(a.count, 480 * 384)
        XCTAssertEqual(a[192 * 480 + 240] >> 24, 255)
        XCTAssertLessThan(a[0] >> 24, 16)
        XCTAssertNotEqual(a, b)
        XCTAssertNotEqual(a, c)
        XCTAssertNil(strip.pixels(index: 160, phase: PlasmaPhase(nil)))
        XCTAssertNil(strip.pixels(index: -1, phase: PlasmaPhase(nil)))
    }
}
