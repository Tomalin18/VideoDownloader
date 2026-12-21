// Regression tests for the 0.5.0 library crash (EXC_BREAKPOINT in
// EnvironmentValues.subscript during NSHostingView.layout).
//
// On macOS the content of a `.contextMenu` / `Menu` item is realised in its own
// NSHostingView that does NOT carry the scene's injected `AppModel`. A menu-item
// view that reads `@Environment(AppModel.self)` therefore asserts ("No Observable
// object of type AppModel found") the moment the menu is shown. These tests host
// each menu-item view the way AppKit does — a fresh NSHostingView with no ambient
// environment — and fail (the process traps) if the view depends on it.

import XCTest
import SwiftUI
import AppKit
@testable import Reelden_Library

final class MenuEnvironmentTests: XCTestCase {

    @MainActor
    private func layoutInBareHost(_ view: some View) {
        let host = NSHostingView(rootView: view)
        host.frame = NSRect(x: 0, y: 0, width: 240, height: 240)
        host.layout()
        host.layoutSubtreeIfNeeded()
    }

    @MainActor
    func testFolderMenuItemsRenderWithoutAmbientEnvironment() {
        let model = AppModel()
        layoutInBareHost(FolderMenuItems(model: model, folder: "動畫/進撃の巨人", action: .constant(nil)))
    }

    @MainActor
    func testCategoryMenuItemsRenderWithoutAmbientEnvironment() {
        let model = AppModel()
        layoutInBareHost(CategoryMenuItems(model: model, category: "動畫", action: .constant(nil)))
    }
}
