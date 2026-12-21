// Share sheet entry: choose a folder and send the page to the host, right here.
// The app is never opened and nothing is downloaded on the phone. The host
// address and device sign-in come from the app through the App Group
// (see Sources/video-mobile/ShareBridge.swift).

import UIKit
import UniformTypeIdentifiers

private enum Palette {
    static let background = UIColor(red: 20 / 255, green: 20 / 255, blue: 24 / 255, alpha: 1)
    static let field = UIColor(red: 37 / 255, green: 37 / 255, blue: 45 / 255, alpha: 1)
    static let secondary = UIColor(red: 163 / 255, green: 163 / 255, blue: 174 / 255, alpha: 1)
    static let accent = UIColor(red: 242 / 255, green: 185 / 255, blue: 94 / 255, alpha: 1)
    static let accentInk = UIColor(red: 27 / 255, green: 19 / 255, blue: 6 / 255, alpha: 1)
    static let danger = UIColor(red: 255 / 255, green: 122 / 255, blue: 122 / 255, alpha: 1)
    static let success = UIColor(red: 111 / 255, green: 214 / 255, blue: 160 / 255, alpha: 1)
}

private func text(_ key: String, _ value: String) -> String {
    NSLocalizedString(key, value: value, comment: "")
}

private struct Host {
    let origin: String
    let token: String
    var name: String { URL(string: origin)?.host ?? origin }
}

private struct Folders: Decodable {
    let folders: [String]
    let categories: [String]
    let unfiled: String
    let disk: Bool
}

final class ShareViewController: UIViewController {
    private let group = "group.app.reelden.mobile"
    private var defaults: UserDefaults? { UserDefaults(suiteName: group) }

    private var shared: URL?
    private var hosts: [Host] = []
    private var host: Host?
    private var folder: String?
    private var unfiled: String?

    private let card = UIView()
    private let titleLabel = UILabel()
    private let pageLabel = UILabel()
    private let linkLabel = UILabel()
    private let folderButton = UIButton(type: .system)
    private let hostButton = UIButton(type: .system)
    private let sendButton = UIButton(type: .system)
    private let statusLabel = UILabel()
    private let spinner = UIActivityIndicatorView(style: .medium)

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = Palette.background
        overrideUserInterfaceStyle = .dark
        build()
        hosts = (defaults?.array(forKey: "hosts") as? [[String: String]] ?? []).compactMap { entry in
            guard let origin = entry["origin"], let token = entry["token"] else { return nil }
            return Host(origin: origin, token: token)
        }
        let last = defaults?.string(forKey: "lastHost")
        host = hosts.first(where: { $0.origin == last }) ?? hosts.first
        Task { await load() }
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        // A compact sheet: just the form, not a full-screen page.
        if let sheet = sheetPresentationController ?? navigationController?.sheetPresentationController {
            sheet.detents = [.custom { _ in 330 }]
            sheet.prefersGrabberVisible = true
        }
    }

    // MARK: Layout

    private func build() {
        card.backgroundColor = Palette.background
        card.layer.cornerRadius = 22
        card.layer.cornerCurve = .continuous
        card.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(card)

        let cancel = UIButton(type: .system)
        cancel.setTitle(text("cancel", "取消"), for: .normal)
        cancel.tintColor = Palette.secondary
        cancel.addAction(UIAction { [weak self] _ in self?.close() }, for: .touchUpInside)

        titleLabel.text = text("title", "加入 Reelden")
        titleLabel.font = .systemFont(ofSize: 17, weight: .semibold)
        titleLabel.textColor = .white
        titleLabel.textAlignment = .center

        let header = UIStackView(arrangedSubviews: [cancel, titleLabel, UIView()])
        header.distribution = .equalCentering
        header.alignment = .center

        pageLabel.font = .systemFont(ofSize: 16, weight: .semibold)
        pageLabel.textColor = .white
        pageLabel.numberOfLines = 2
        linkLabel.font = .systemFont(ofSize: 13)
        linkLabel.textColor = Palette.secondary
        linkLabel.lineBreakMode = .byTruncatingMiddle
        let page = UIStackView(arrangedSubviews: [pageLabel, linkLabel])
        page.axis = .vertical
        page.spacing = 4
        let pageBox = boxed(page)

        style(menuButton: folderButton, symbol: "folder")
        style(menuButton: hostButton, symbol: "desktopcomputer")
        folderButton.configuration?.title = text("loading", "讀取資料夾…")
        folderButton.isEnabled = false
        hostButton.isHidden = hosts.count < 2

        var send = UIButton.Configuration.filled()
        send.baseBackgroundColor = Palette.accent
        send.baseForegroundColor = Palette.accentInk
        send.cornerStyle = .large
        send.title = text("send", "加入下載")
        send.titleTextAttributesTransformer = UIConfigurationTextAttributesTransformer { attributes in
            var attributes = attributes
            attributes.font = .systemFont(ofSize: 17, weight: .semibold)
            return attributes
        }
        send.contentInsets = NSDirectionalEdgeInsets(top: 15, leading: 16, bottom: 15, trailing: 16)
        sendButton.configuration = send
        sendButton.isEnabled = false
        sendButton.addAction(UIAction { [weak self] _ in Task { await self?.send() } }, for: .touchUpInside)

        statusLabel.font = .systemFont(ofSize: 14)
        statusLabel.textColor = Palette.secondary
        statusLabel.textAlignment = .center
        statusLabel.numberOfLines = 0
        spinner.color = Palette.secondary
        spinner.hidesWhenStopped = true

        let stack = UIStackView(arrangedSubviews: [header, pageBox, folderButton, hostButton, sendButton, statusLabel])
        stack.axis = .vertical
        stack.spacing = 14
        stack.setCustomSpacing(18, after: header)
        stack.setCustomSpacing(20, after: hostButton)
        stack.translatesAutoresizingMaskIntoConstraints = false
        card.addSubview(stack)
        sendButton.addSubview(spinner)
        spinner.translatesAutoresizingMaskIntoConstraints = false

        NSLayoutConstraint.activate([
            card.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            card.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            card.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor, constant: 4),
            stack.leadingAnchor.constraint(equalTo: card.leadingAnchor, constant: 20),
            stack.trailingAnchor.constraint(equalTo: card.trailingAnchor, constant: -20),
            stack.topAnchor.constraint(equalTo: card.topAnchor, constant: 16),
            stack.bottomAnchor.constraint(equalTo: card.bottomAnchor, constant: -20),
            spinner.centerYAnchor.constraint(equalTo: sendButton.centerYAnchor),
            spinner.trailingAnchor.constraint(equalTo: sendButton.trailingAnchor, constant: -18),
        ])
    }

    private func boxed(_ content: UIView) -> UIView {
        let box = UIView()
        box.backgroundColor = Palette.field
        box.layer.cornerRadius = 14
        box.layer.cornerCurve = .continuous
        content.translatesAutoresizingMaskIntoConstraints = false
        box.addSubview(content)
        NSLayoutConstraint.activate([
            content.leadingAnchor.constraint(equalTo: box.leadingAnchor, constant: 14),
            content.trailingAnchor.constraint(equalTo: box.trailingAnchor, constant: -14),
            content.topAnchor.constraint(equalTo: box.topAnchor, constant: 12),
            content.bottomAnchor.constraint(equalTo: box.bottomAnchor, constant: -12),
        ])
        return box
    }

    private func style(menuButton button: UIButton, symbol: String) {
        var config = UIButton.Configuration.filled()
        config.baseBackgroundColor = Palette.field
        config.baseForegroundColor = .white
        config.image = UIImage(systemName: symbol)
        config.imagePadding = 10
        config.imagePlacement = .leading
        config.cornerStyle = .large
        config.contentInsets = NSDirectionalEdgeInsets(top: 13, leading: 14, bottom: 13, trailing: 14)
        config.indicator = .popup
        button.configuration = config
        button.contentHorizontalAlignment = .leading
        button.showsMenuAsPrimaryAction = true
    }

    // MARK: Data

    @MainActor
    private func load() async {
        let item = (extensionContext?.inputItems as? [NSExtensionItem])?.first
        shared = await sharedURL()
        guard let shared else {
            return fail(text("no_link", "找不到影片網址。"))
        }
        pageLabel.text = item?.attributedContentText?.string.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
            ?? item?.attributedTitle?.string.nonEmpty ?? shared.host ?? shared.absoluteString
        linkLabel.text = shared.absoluteString
        guard host != nil else {
            folderButton.isHidden = true
            return fail(text("not_paired", "請先打開 Reelden App 連上你的電腦，之後就能在這裡直接加入下載。"))
        }
        updateHostMenu()
        await loadFolders()
    }

    @MainActor
    private func loadFolders() async {
        guard let host else { return }
        folderButton.isEnabled = false
        sendButton.isEnabled = false
        status(nil)
        do {
            let (data, response) = try await URLSession.shared.data(for: request(host, path: "/api/folders"))
            switch (response as? HTTPURLResponse)?.statusCode ?? 0 {
            case 200:
                let list = try JSONDecoder().decode(Folders.self, from: data)
                unfiled = list.unfiled
                let remembered = defaults?.string(forKey: "lastFolder")
                folder = list.folders.contains(remembered ?? "") ? remembered : list.unfiled
                updateFolderMenu(list)
                sendButton.isEnabled = true
                if !list.disk { status(text("disk", "電腦上的影片硬碟沒有接上，下載會先排隊。"), color: Palette.secondary) }
            case 401: fail(text("signed_out", "這支手機的配對已失效，請打開 Reelden 重新配對。"))
            default: fail(text("host_error", "電腦暫時無法回應，請稍後再試。"))
            }
        } catch {
            fail(text("offline", "連不到你的電腦。確認電腦已開機、Reelden 正在執行。"))
        }
    }

    private func request(_ host: Host, path: String) -> URLRequest {
        var request = URLRequest(url: URL(string: host.origin + path)!, timeoutInterval: 8)
        request.httpShouldHandleCookies = false
        request.setValue("\(ShareStoreKeys.cookie)=\(host.token)", forHTTPHeaderField: "Cookie")
        request.setValue(host.origin, forHTTPHeaderField: "Origin")
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        return request
    }

    private func label(for folder: String) -> String {
        folder == unfiled ? text("unfiled", "未分類") : folder.replacingOccurrences(of: "/", with: " / ")
    }

    private func updateFolderMenu(_ list: Folders) {
        let choose: (String) -> UIAction = { [weak self] name in
            UIAction(title: name.split(separator: "/").last.map(String.init) ?? name,
                     state: name == self?.folder ? .on : .off) { _ in
                self?.folder = name
                self?.updateFolderMenu(list)
            }
        }
        var sections: [UIMenuElement] = [choose(list.unfiled)]
        for category in list.categories {
            let inside = list.folders.filter { $0.hasPrefix(category + "/") && $0 != list.unfiled }
            if !inside.isEmpty {
                sections.append(UIMenu(title: category, options: .displayInline, children: inside.map(choose)))
            }
        }
        if let first = sections.first as? UIAction {
            first.title = text("unfiled", "未分類")
        }
        folderButton.menu = UIMenu(title: text("save_to", "存到"), children: sections)
        folderButton.configuration?.title = label(for: folder ?? list.unfiled)
        folderButton.isEnabled = true
    }

    private func updateHostMenu() {
        guard hosts.count > 1, let host else { return }
        hostButton.menu = UIMenu(title: text("host", "傳到哪台電腦"), children: hosts.map { candidate in
            UIAction(title: candidate.name, state: candidate.origin == host.origin ? .on : .off) { [weak self] _ in
                self?.host = candidate
                self?.updateHostMenu()
                Task { await self?.loadFolders() }
            }
        })
        hostButton.configuration?.title = host.name
    }

    // MARK: Sending

    @MainActor
    private func send() async {
        guard let host, let shared, let folder else { return }
        sendButton.isEnabled = false
        folderButton.isEnabled = false
        spinner.startAnimating()
        status(nil)
        var request = request(host, path: "/api/jobs")
        request.httpMethod = "POST"
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.httpBody = try? JSONSerialization.data(withJSONObject: ["urls": shared.absoluteString, "folder": folder])
        defer { spinner.stopAnimating() }
        do {
            let (_, response) = try await URLSession.shared.data(for: request)
            switch (response as? HTTPURLResponse)?.statusCode ?? 0 {
            case 201:
                defaults?.set(folder, forKey: "lastFolder")
                defaults?.set(host.origin, forKey: "lastHost")
                return done()
            case 401: fail(text("signed_out", "這支手機的配對已失效，請打開 Reelden 重新配對。"))
            case 409: fail(text("disk_missing", "電腦上的影片硬碟沒有接上。"))
            case 400: fail(text("unsupported", "這個網址無法加入下載。"))
            default: fail(text("host_error", "電腦暫時無法回應，請稍後再試。"))
            }
        } catch {
            fail(text("offline", "連不到你的電腦。確認電腦已開機、Reelden 正在執行。"))
        }
        sendButton.isEnabled = true
        folderButton.isEnabled = true
    }

    private func done() {
        var config = sendButton.configuration
        config?.title = text("added", "已加入下載")
        config?.image = UIImage(systemName: "checkmark")
        config?.imagePadding = 8
        config?.baseBackgroundColor = Palette.success
        sendButton.configuration = config
        // Stays enabled so the success colour shows; taps are simply ignored.
        sendButton.isEnabled = true
        sendButton.isUserInteractionEnabled = false
        UINotificationFeedbackGenerator().notificationOccurred(.success)
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.9) { [weak self] in self?.close() }
    }

    private func status(_ message: String?, color: UIColor = Palette.danger) {
        statusLabel.text = message
        statusLabel.textColor = color
        statusLabel.isHidden = message == nil
    }

    private func fail(_ message: String) {
        status(message)
        sendButton.isEnabled = false
    }

    private func close() {
        extensionContext?.completeRequest(returningItems: nil)
    }

    // MARK: Shared item

    /// First web URL among the shared items (a URL, or text containing one).
    private func sharedURL() async -> URL? {
        let providers = (extensionContext?.inputItems as? [NSExtensionItem] ?? []).flatMap { $0.attachments ?? [] }
        for provider in providers where provider.hasItemConformingToTypeIdentifier(UTType.url.identifier) {
            if let url = try? await provider.loadItem(forTypeIdentifier: UTType.url.identifier) as? URL, isWeb(url) {
                return url
            }
        }
        for provider in providers where provider.hasItemConformingToTypeIdentifier(UTType.plainText.identifier) {
            if let text = try? await provider.loadItem(forTypeIdentifier: UTType.plainText.identifier) as? String,
               let url = firstLink(in: text) {
                return url
            }
        }
        return nil
    }

    private func isWeb(_ url: URL) -> Bool {
        url.scheme == "https" || url.scheme == "http"
    }

    private func firstLink(in text: String) -> URL? {
        let detector = try? NSDataDetector(types: NSTextCheckingResult.CheckingType.link.rawValue)
        let range = NSRange(text.startIndex..., in: text)
        return detector?.matches(in: text, range: range).compactMap(\.url).first(where: isWeb)
    }
}

private enum ShareStoreKeys {
    static let cookie = "__Host-video-device"
}

private extension String {
    var nonEmpty: String? { isEmpty ? nil : self }
}
