// Colours shared with the host's web pages (crates/engine/web/static/app.css).

import SwiftUI

enum Theme {
    static let background = Color(red: 9 / 255, green: 9 / 255, blue: 11 / 255)
    static let surface = Color(red: 21 / 255, green: 21 / 255, blue: 26 / 255)
    static let field = Color(red: 37 / 255, green: 37 / 255, blue: 45 / 255)
    static let secondary = Color(red: 154 / 255, green: 154 / 255, blue: 166 / 255)
    static let accent = Color(red: 242 / 255, green: 185 / 255, blue: 94 / 255)
    static let accentInk = Color(red: 27 / 255, green: 19 / 255, blue: 6 / 255)
    static let danger = Color(red: 255 / 255, green: 122 / 255, blue: 122 / 255)
}

/// Message for a host error code (see Localizable.strings "error.*").
func errorMessage(_ error: Error) -> String {
    if let api = error as? APIError {
        let key = "error.\(api.code)"
        let text = NSLocalizedString(key, comment: "")
        if text != key { return text }
        if api.status == 0 { return NSLocalizedString("error.offline", comment: "") }
    } else if error is URLError {
        return NSLocalizedString("error.offline", comment: "")
    }
    return NSLocalizedString("error.unknown", comment: "")
}

struct PrimaryButtonStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.headline)
            .frame(maxWidth: .infinity, minHeight: 50)
            .foregroundStyle(Theme.accentInk)
            .background(Theme.accent.opacity(configuration.isPressed ? 0.8 : 1), in: .rect(cornerRadius: 14))
    }
}

struct SecondaryButtonStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.headline)
            .frame(maxWidth: .infinity, minHeight: 50)
            .foregroundStyle(.white)
            .background(Theme.field.opacity(configuration.isPressed ? 0.7 : 1), in: .rect(cornerRadius: 14))
    }
}
