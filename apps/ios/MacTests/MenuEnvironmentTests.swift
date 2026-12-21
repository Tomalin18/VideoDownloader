// Regression guard for the library crash (EXC_BREAKPOINT in
// EnvironmentValues.subscript during NSHostingView.layout) first fixed in PR #31.
//
// On macOS the content of a `.contextMenu` / `Menu` item is realised in its own
// NSHostingView that does NOT carry the scene's injected `AppModel`. A menu-item
// view that reads `@Environment(AppModel.self)` therefore asserts ("No Observable
// object of type AppModel found") the moment the menu is shown — exactly the 0.5.0
// crash (right-clicking a sidebar category/folder) that PR #31 fixed by passing the
// resolved `AppModel` into `FolderMenuItems` / `CategoryMenuItems` instead of reading
// it from the ambient environment.
//
// These tests host each menu-item view the way AppKit does — a fresh NSHostingView
// with no ambient environment — and fail (the process traps) if the view starts
// depending on ambient `AppModel` again. They cover every stand-alone view that the
// Mac library app places inside a context menu:
//
//   * FolderMenuItems    — sidebar folder menu, folder toolbar menu   (takes `model`)
//   * CategoryMenuItems  — sidebar category header / menu              (takes `model`)
//   * VideoMenuItems     — poster / table rename-move-delete entries   (no AppModel)
//
// The remaining context menus (Poster, VideoTable, DownloadsPage, the sidebar list)
// build their items inline and only read `self.model` — a value already resolved
// when the enclosing view's body ran, captured into the menu closure — so they stay
// safe without an explicit hand-off. If a future menu grows a new stand-alone
// menu-item view, give it a `model` parameter and add it here.

import XCTest
import SwiftUI
import AppKit
@testable import Reelden_Library

final class MenuEnvironmentTests: XCTestCase {

    /// Lays the view out the way AppKit lays out a context menu's content: a fresh
    /// NSHostingView with no ambient environment. Traps if the view reads an
    /// `@Environment(AppModel.self)` (or any other observable object) that nothing
    /// injected.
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

    @MainActor
    func testVideoMenuItemsRenderWithoutAmbientEnvironment() {
        // VideoMenuItems carries only a binding; it must never grow an ambient
        // `@Environment(AppModel.self)`, because it too is shown inside a context menu
        // (the poster and table rename/move/delete entries).
        layoutInBareHost(VideoMenuItems(action: .constant(nil)))
    }
}
