import CoreText
import SwiftUI

@MainActor
enum Typography {
    static let headingName = "InstrumentSerif-Italic"

    // A standalone Swift package run has no ATSApplicationFontsPath. Register
    // the same OFL typeface for this process only, once, before the first title.
    static let prepare: Void = {
        guard NSFont(name: headingName, size: 43) == nil else { return }
        do {
            let resource = try Bundle.main.url(forResource: "InstrumentSerif", withExtension: "ttf")
                ?? Assets.file("fonts/instrumentserif.ttf")
            var registrationError: Unmanaged<CFError>?
            if !CTFontManagerRegisterFontsForURL(resource as CFURL, .process, &registrationError) {
                let error = registrationError?.takeRetainedValue()
                NSLog("Anton could not register its headline font (code %ld).", error.map(CFErrorGetCode) ?? -1)
            }
        } catch {
            NSLog("Missing headline font. Using the system font.")
        }
    }()
}
