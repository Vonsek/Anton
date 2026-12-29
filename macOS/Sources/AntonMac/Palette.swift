import SwiftUI

struct Palette {
    let dark: Bool
    var surface: Color { dark ? Color(red: 0.036, green: 0.043, blue: 0.066) : Color(red: 0.982, green: 0.979, blue: 0.968) }
    var rail: Color { dark ? Color(red: 0.062, green: 0.070, blue: 0.098) : Color(red: 0.945, green: 0.944, blue: 0.931) }
    var copper: Color { dark ? Color(red: 1, green: 0.676, blue: 0.490) : Color(red: 0.65, green: 0.264, blue: 0.094) }
    var mint: Color { dark ? Color(red: 0.454, green: 0.816, blue: 0.700) : Color(red: 0.083, green: 0.435, blue: 0.334) }
    var raised: Color { dark ? Color.white.opacity(0.055) : .white }
    var line: Color { Color.primary.opacity(0.09) }
}
