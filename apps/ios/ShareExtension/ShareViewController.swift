// Share sheet entry: choose a folder and send the page to the host, right here.
// Files are staged in the shared container for background upload. The host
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
    var name: String {
        guard let url = URL(string: origin), let host = url.host else { return origin }
        return host + (url.port.map { ":\($0)" } ?? "")
    }
    var folderKey: String { "share.folder." + origin }
    // Matches Demo.origin in the app; the share sheet answers locally and never dials it.
    var isDemo: Bool { origin == "https://demo.reelden.app" }
}

// Demo library bridge, so the share flow works end to end in demo mode (App Store
// review) without a paired computer and without any network. Folders come from what
// the app published to the app group (so folders the user created in the app appear
// here too); the shared link is queued as its own file in the app group and imported
// by the app's DemoBackend when the reviewer returns. Keys/paths mirror Demo in the app.
private enum DemoShare {
    static let group = "group.app.reelden.mobile"
    static let foldersKey = "demo.folders"
    static let categoriesKey = "demo.categories"
    static let unfiledKey = "demo.unfiled"

    static func list(_ defaults: UserDefaults?) -> Folders {
        let featured = text("demo.category.featured", "精選")
        let lessons = text("demo.category.lessons", "教學")
        let seedUnfiled = "\(featured)/\(text("demo.folder.unfiled", "未整理"))"
        let seedFolders = [seedUnfiled,
                           "\(featured)/\(text("demo.folder.scenery", "風景"))",
                           "\(lessons)/\(text("demo.folder.intro", "入門"))"]
        return Folders(folders: defaults?.stringArray(forKey: foldersKey) ?? seedFolders,
                       categories: defaults?.stringArray(forKey: categoriesKey) ?? [featured, lessons],
                       unfiled: defaults?.string(forKey: unfiledKey) ?? seedUnfiled,
                       disk: true)
    }

    enum ShareError: Error { case containerUnavailable }

    // One JSON file per share, so the extension and the app never write the same
    // object concurrently (matches Demo.inboxDirectory / Demo.enqueueShare in the app).
    // Throws if the shared container is unavailable or the write fails: we never fall
    // back to a per-process temp dir (the app could not read it), so the caller can
    // show an error instead of a false "added".
    static func enqueue(url: String, folder: String, name: String?, audio: Bool = false) throws {
        guard let base = FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: group) else {
            throw ShareError.containerUnavailable
        }
        let dir = base.appendingPathComponent("demo-inbox", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        var entry = ["url": url, "folder": folder]
        if let name, !name.isEmpty { entry["name"] = name }
        if audio { entry["audio"] = "true" }
        let file = dir.appendingPathComponent(UUID().uuidString + ".json")
        let data = try JSONSerialization.data(withJSONObject: entry)
        try data.write(to: file, options: .atomic)
    }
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

    private var attachment: (url: URL, name: String)?
    private var mode = "file"
    private var preparing = false
    private var shared: URL?
    private var hosts: [Host] = []
    private var host: Host?
    private var folder: String?
    private var unfiled: String?
    private var folderLoad: Task<Void, Never>?

    private let dim = UIView()
    private let card = UIView()
    private let titleLabel = UILabel()
    private let pageLabel = UILabel()
    private let nameField = UITextField()
    private var nameBox: UIView?
    private let audioSwitch = UISwitch()
    private var audioBox: UIView?
    private let linkLabel = UILabel()
    private let folderButton = UIButton(type: .system)
    private let hostButton = UIButton(type: .system)
    private let sendButton = UIButton(type: .system)
    private let statusLabel = UILabel()
    private let spinner = UIActivityIndicatorView(style: .medium)

    // A small card over the page being shared, instead of the system's full-height sheet.
    override init(nibName: String?, bundle: Bundle?) {
        super.init(nibName: nibName, bundle: bundle)
        modalPresentationStyle = .overFullScreen
    }

    required init?(coder: NSCoder) {
        super.init(coder: coder)
        modalPresentationStyle = .overFullScreen
    }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .clear
        overrideUserInterfaceStyle = .dark
        build()
        // The device sign-in token now lives in the shared Keychain (see Keychain.swift);
        // older builds stored it inline in the App Group, so fall back to that until the
        // app has launched once and migrated. The demo host's token is a sentinel.
        let tokens = KeychainTokenStore()
        hosts = (defaults?.array(forKey: "hosts") as? [[String: String]] ?? []).compactMap { entry in
            guard let origin = entry["origin"] else { return nil }
            if origin == "https://demo.reelden.app" { return Host(origin: origin, token: "demo") }
            guard let token = tokens.token(forOrigin: origin) ?? entry["token"], !token.isEmpty else { return nil }
            return Host(origin: origin, token: token)
        }
        let last = defaults?.string(forKey: "lastHost")
        host = hosts.first(where: { $0.origin == last }) ?? hosts.first
        audioSwitch.isOn = defaults?.bool(forKey: "lastAudioOnly") ?? false
        Task { await load() }
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        // The system still frames extensions as a full-height sheet; make that frame see-through
        // so only the card shows over the page being shared.
        var container = view.superview
        while let current = container {
            current.backgroundColor = .clear
            current.layer.shadowOpacity = 0
            container = current.superview
        }
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        view.layoutIfNeeded()
        card.transform = CGAffineTransform(translationX: 0, y: card.bounds.height)
        UIView.animate(withDuration: 0.32, delay: 0, usingSpringWithDamping: 0.9, initialSpringVelocity: 0) {
            self.dim.alpha = 1
            self.card.transform = .identity
        }
    }

    // MARK: Layout

    private func build() {
        dim.backgroundColor = UIColor.black.withAlphaComponent(0.25)
        dim.alpha = 0
        dim.frame = view.bounds
        dim.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        dim.addGestureRecognizer(UITapGestureRecognizer(target: self, action: #selector(cancelTapped)))
        view.addSubview(dim)

        card.backgroundColor = Palette.background
        card.layer.cornerRadius = 22
        card.layer.cornerCurve = .continuous
        card.layer.maskedCorners = [.layerMinXMinYCorner, .layerMaxXMinYCorner]
        card.translatesAutoresizingMaskIntoConstraints = false
        // Hidden until it slides up in viewDidAppear.
        card.transform = CGAffineTransform(translationX: 0, y: 1000)
        view.addSubview(card)

        let grabber = UIView()
        grabber.backgroundColor = Palette.field
        grabber.layer.cornerRadius = 2.5
        grabber.translatesAutoresizingMaskIntoConstraints = false
        card.addSubview(grabber)

        let cancel = UIButton(type: .system)
        cancel.setTitle(text("cancel", "取消"), for: .normal)
        cancel.tintColor = Palette.secondary
        cancel.addAction(UIAction { [weak self] _ in self?.cancelTapped() }, for: .touchUpInside)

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

        nameField.placeholder = text("name_placeholder", "檔名（留空則用影片標題）")
        nameField.attributedPlaceholder = NSAttributedString(
            string: nameField.placeholder ?? "", attributes: [.foregroundColor: Palette.secondary])
        nameField.font = .systemFont(ofSize: 16)
        nameField.textColor = .white
        nameField.tintColor = Palette.accent
        nameField.clearButtonMode = .whileEditing
        nameField.returnKeyType = .done
        nameField.autocorrectionType = .no
        nameField.addAction(UIAction { [weak self] _ in self?.nameField.resignFirstResponder() }, for: .editingDidEndOnExit)
        let nameIcon = UIImageView(image: UIImage(systemName: "character.cursor.ibeam"))
        nameIcon.tintColor = .white
        nameIcon.setContentHuggingPriority(.required, for: .horizontal)
        let nameRow = UIStackView(arrangedSubviews: [nameIcon, nameField])
        nameRow.spacing = 10
        nameRow.alignment = .center
        let nameBox = boxed(nameRow)
        self.nameBox = nameBox

        let audioIcon = UIImageView(image: UIImage(systemName: "music.note"))
        audioIcon.tintColor = .white
        audioIcon.setContentHuggingPriority(.required, for: .horizontal)
        audioIcon.isAccessibilityElement = false
        let audioLabel = UILabel()
        audioLabel.text = text("audio_only", "只下載音訊")
        // Dynamic Type: wrap at large sizes instead of pushing the switch off-screen.
        audioLabel.font = .preferredFont(forTextStyle: .body)
        audioLabel.adjustsFontForContentSizeCategory = true
        audioLabel.numberOfLines = 0
        audioLabel.textColor = .white
        audioSwitch.onTintColor = Palette.accent
        audioSwitch.setContentHuggingPriority(.required, for: .horizontal)
        audioSwitch.setContentCompressionResistancePriority(.required, for: .horizontal)
        // VoiceOver reads the toggle's purpose, not just "Switch, Off".
        audioSwitch.accessibilityLabel = audioLabel.text
        let audioRow = UIStackView(arrangedSubviews: [audioIcon, audioLabel, audioSwitch])
        audioRow.spacing = 10
        audioRow.alignment = .center
        let audioBox = boxed(audioRow)
        self.audioBox = audioBox
        // Tapping anywhere on the row toggles it; the boxed row is ≥44pt tall.
        audioBox.addGestureRecognizer(UITapGestureRecognizer(target: self, action: #selector(toggleAudio)))

        style(menuButton: folderButton, symbol: "folder")
        style(menuButton: hostButton, symbol: "desktopcomputer")
        folderButton.configuration?.title = text("loading", "讀取資料夾…")
        folderButton.isEnabled = false
        hostButton.isHidden = true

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
        statusLabel.isHidden = true
        spinner.color = Palette.secondary
        spinner.hidesWhenStopped = true

        let stack = UIStackView(arrangedSubviews: [header, pageBox, audioBox, nameBox, hostButton, folderButton, sendButton, statusLabel])
        stack.axis = .vertical
        stack.spacing = 14
        stack.setCustomSpacing(18, after: header)
        stack.setCustomSpacing(20, after: folderButton)
        stack.translatesAutoresizingMaskIntoConstraints = false
        // The content scrolls inside the card, so an extra row (or a large Dynamic
        // Type size) can never push the top rows off-screen or under the keyboard;
        // when it fits, the card still hugs its content exactly as before.
        let scroll = UIScrollView()
        scroll.translatesAutoresizingMaskIntoConstraints = false
        scroll.showsVerticalScrollIndicator = false
        scroll.alwaysBounceVertical = false
        card.addSubview(scroll)
        scroll.addSubview(stack)
        sendButton.addSubview(spinner)
        spinner.translatesAutoresizingMaskIntoConstraints = false

        // Card hugs its content, but never taller than the space above the keyboard.
        let hug = scroll.contentLayoutGuide.heightAnchor.constraint(equalTo: scroll.heightAnchor)
        hug.priority = .defaultHigh

        NSLayoutConstraint.activate([
            card.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            card.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            card.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            // Never let the card grow above the safe area (then the content scrolls).
            card.topAnchor.constraint(greaterThanOrEqualTo: view.safeAreaLayoutGuide.topAnchor, constant: 8),
            grabber.topAnchor.constraint(equalTo: card.topAnchor, constant: 8),
            grabber.centerXAnchor.constraint(equalTo: card.centerXAnchor),
            grabber.widthAnchor.constraint(equalToConstant: 36),
            grabber.heightAnchor.constraint(equalToConstant: 5),
            scroll.leadingAnchor.constraint(equalTo: card.leadingAnchor),
            scroll.trailingAnchor.constraint(equalTo: card.trailingAnchor),
            scroll.topAnchor.constraint(equalTo: card.topAnchor, constant: 22),
            // Follows the keyboard while the name is edited; the safe area otherwise.
            scroll.bottomAnchor.constraint(equalTo: view.keyboardLayoutGuide.topAnchor, constant: -12),
            stack.leadingAnchor.constraint(equalTo: scroll.contentLayoutGuide.leadingAnchor, constant: 20),
            stack.trailingAnchor.constraint(equalTo: scroll.contentLayoutGuide.trailingAnchor, constant: -20),
            stack.topAnchor.constraint(equalTo: scroll.contentLayoutGuide.topAnchor),
            stack.bottomAnchor.constraint(equalTo: scroll.contentLayoutGuide.bottomAnchor),
            stack.widthAnchor.constraint(equalTo: scroll.frameLayoutGuide.widthAnchor, constant: -40),
            hug,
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
        if let provider = item?.attachments?.first, let type = attachmentType(provider) {
            spinner.startAnimating()
            attachment = await copyFile(provider, type: type.identifier)
            spinner.stopAnimating()
            guard let attachment else { return fail(NSLocalizedString("transfer.error", comment: "")) }
            hosts.removeAll { $0.isDemo }
            if host?.isDemo == true { host = hosts.first }
            guard host != nil else { return fail(NSLocalizedString("not_paired", comment: "")) }
            updateHostMenu()
            titleLabel.text = NSLocalizedString("transfer.title", comment: "")
            pageLabel.text = attachment.name
            linkLabel.isHidden = true
            nameBox?.isHidden = true
            audioBox?.isHidden = true
            sendButton.configuration?.title = NSLocalizedString("transfer.send", comment: "")
            sendButton.isEnabled = true
            let media = type.conforms(to: .audio) || type.conforms(to: .movie) ||
                UTType(filenameExtension: (attachment.name as NSString).pathExtension)?.conforms(to: .audio) == true
            updateModes(media)
            return
        }
        shared = await sharedURL()
        guard let shared else {
            return fail(text("no_link", "找不到影片網址。"))
        }
        pageLabel.text = item?.attributedContentText?.string.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
            ?? item?.attributedTitle?.string.nonEmpty ?? shared.host ?? shared.absoluteString
        linkLabel.text = shared.absoluteString
        guard host != nil else {
            folderButton.isHidden = true
            nameBox?.isHidden = true
            audioBox?.isHidden = true
            return fail(text("not_paired", "請先打開 Reelden App 連上你的電腦，之後就能在這裡直接加入下載。"))
        }
        updateHostMenu()
        loadFolders()
    }

    private func loadFolders() {
        guard let host else { return }
        folderLoad?.cancel()
        folder = nil
        unfiled = nil
        folderButton.menu = nil
        folderButton.configuration?.title = NSLocalizedString("loading", comment: "")
        folderButton.isEnabled = false
        sendButton.isEnabled = false
        status(nil)
        folderLoad = Task { [weak self] in
            guard let self else { return }
            do {
                let list: Folders
                if host.isDemo {
                    list = DemoShare.list(defaults)
                } else {
                    let (data, response) = try await URLSession.shared.data(for: request(host, path: "/api/folders"))
                    guard !Task.isCancelled else { return }
                    switch (response as? HTTPURLResponse)?.statusCode {
                    case 200: list = try JSONDecoder().decode(Folders.self, from: data)
                    case 401: return folderError("signed_out")
                    default: return folderError("host_error")
                    }
                }
                guard !Task.isCancelled else { return }
                unfiled = list.unfiled
                let remembered = defaults?.string(forKey: host.folderKey)
                folder = remembered.flatMap { list.folders.contains($0) ? $0 : nil } ?? list.unfiled
                updateFolderMenu(list)
                sendButton.isEnabled = true
                if !list.disk { status(NSLocalizedString("disk", comment: ""), color: Palette.secondary) }
            } catch {
                if !Task.isCancelled { folderError("offline") }
            }
        }
    }

    private func folderError(_ key: String) {
        folderButton.configuration?.title = NSLocalizedString("save_to", comment: "")
        fail(NSLocalizedString(key, comment: ""))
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
            UIAction(title: name.split(separator: "/", maxSplits: 1).last.map(String.init) ?? name,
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
        guard let host else { return }
        hostButton.isHidden = false
        hostButton.menu = UIMenu(title: NSLocalizedString("host", comment: ""), children: hosts.map { candidate in
            UIAction(title: candidate.name, state: candidate.origin == host.origin ? .on : .off) { [weak self] _ in
                self?.host = candidate
                self?.updateHostMenu()
                if self?.attachment == nil { self?.loadFolders() }
            }
        })
        hostButton.configuration?.title = host.name
    }

    // MARK: Sending

    @MainActor
    private func send() async {
        if let attachment, let host {
            guard !preparing else { return }
            preparing = true
            [sendButton, folderButton, hostButton].forEach { $0.isEnabled = false }
            spinner.startAnimating()
            do {
                let job = try await Outbox.stage(attachment.url, name: attachment.name, mode: mode, origin: host.origin, token: host.token)
                try await job.submit(token: host.token)
                guard !job.paused else {
                    preparing = false
                    spinner.stopAnimating()
                    return fail(NSLocalizedString("transfer.error", comment: ""))
                }
                defaults?.set(host.origin, forKey: "lastHost")
                spinner.stopAnimating()
                done()
            } catch {
                preparing = false
                spinner.stopAnimating()
                fail(NSLocalizedString("transfer.error", comment: ""))
            }
            return
        }
        guard sendButton.isEnabled, sendButton.isUserInteractionEnabled, let host, let shared, let folder else { return }
        hostButton.isEnabled = false
        defer { hostButton.isEnabled = sendButton.isUserInteractionEnabled }
        nameField.resignFirstResponder()
        // Snapshot the audio choice before the awaited request: the toggle stays
        // interactive during the send, so reading it live when the response returns
        // could miss a warning (switched off after an audio send) or warn falsely
        // (switched on after a video send). Everything below uses this value.
        let requestedAudio = audioSwitch.isOn
        sendButton.isEnabled = false
        folderButton.isEnabled = false
        spinner.startAnimating()
        status(nil)
        if host.isDemo {
            // Queue into the app group; the app's DemoBackend imports it on return,
            // so the shared link really appears in the demo library. Only show success
            // if the write into the shared container actually succeeded.
            do {
                try DemoShare.enqueue(url: shared.absoluteString, folder: folder,
                                      name: nameField.text?.trimmingCharacters(in: .whitespacesAndNewlines),
                                      audio: requestedAudio)
            } catch {
                spinner.stopAnimating()
                fail(text("share_failed", "無法加入，請再試一次。"))
                sendButton.isEnabled = true
                folderButton.isEnabled = true
                return
            }
            defaults?.set(folder, forKey: host.folderKey)
            defaults?.set(host.origin, forKey: "lastHost")
            defaults?.set(requestedAudio, forKey: "lastAudioOnly")
            spinner.stopAnimating()
            return done()
        }
        var request = request(host, path: "/api/jobs")
        // The host tries the link before accepting it.
        request.timeoutInterval = 45
        status(NSLocalizedString("checking", comment: ""), color: Palette.secondary)
        request.httpMethod = "POST"
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        var body: [String: Any] = ["urls": shared.absoluteString, "folder": folder, "check": true]
        if let name = nameField.text?.trimmingCharacters(in: .whitespacesAndNewlines), !name.isEmpty {
            body["name"] = name
        }
        if requestedAudio { body["audio"] = true }
        request.httpBody = try? JSONSerialization.data(withJSONObject: body)
        defer { spinner.stopAnimating() }
        do {
            let (data, response) = try await URLSession.shared.data(for: request)
            switch (response as? HTTPURLResponse)?.statusCode ?? 0 {
            case 201:
                // A host before jobs.kind ignores the audio flag and has already
                // queued a normal video; it omits `kind`. Leave the warning on the
                // card's status label (fail() does not close the sheet) and tell the
                // user a video was created (see audioUnsupportedWarningNeeded / add).
                if let result = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                   result["added"] as? Int == 0 {
                    spinner.stopAnimating()
                    return done(duplicate: true)
                }
                if audioUnsupportedWarningNeeded(requestedAudio: requestedAudio, responseBody: data) {
                    fail(text("audio_unsupported",
                              "這台電腦上的 Reelden 需要更新才能只下載音訊。這次已改成下載整部影片，可到下載清單移除；請更新電腦上的 Reelden 後再試。"))
                    sendButton.isEnabled = true
                    folderButton.isEnabled = true
                    return
                }
                defaults?.set(folder, forKey: host.folderKey)
                defaults?.set(host.origin, forKey: "lastHost")
                defaults?.set(requestedAudio, forKey: "lastAudioOnly")
                return done()
            case 401: fail(text("signed_out", "這支手機的配對已失效，請打開 Reelden 重新配對。"))
            case 409: fail(text("disk_missing", "電腦上的影片硬碟沒有接上。"))
            case 400:
                let result = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
                let key = result?["error"] as? String == "playlist_required" ? "playlist_required" : "unsupported"
                fail(NSLocalizedString(key, comment: ""))
            case 422:
                let result = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
                let key = "reason." + (result?["error"] as? String ?? "")
                let message = NSLocalizedString(key, comment: "")
                fail(message == key ? NSLocalizedString("reason.download_failed", comment: "") : message)
            default: fail(text("host_error", "電腦暫時無法回應，請稍後再試。"))
            }
        } catch {
            fail(text("offline", "連不到你的電腦。確認電腦已開機、Reelden 正在執行。"))
        }
        sendButton.isEnabled = true
        folderButton.isEnabled = true
    }

    private func done(duplicate: Bool = false) {
        status(nil)
        var config = sendButton.configuration
        config?.title = attachment == nil ? text("added", "已加入下載") : NSLocalizedString("transfer.queued", comment: "")
        if duplicate { config?.title = NSLocalizedString("duplicate", comment: "") }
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

    @objc private func toggleAudio() {
        audioSwitch.setOn(!audioSwitch.isOn, animated: true)
    }

    private func updateModes(_ media: Bool) {
        let modes = media ? ["file", "transcript", "meeting"] : ["file"]
        folderButton.menu = UIMenu(children: modes.map { value in
            UIAction(title: NSLocalizedString("transfer." + value, comment: ""), state: value == mode ? .on : .off) { [weak self] _ in
                self?.mode = value
                self?.updateModes(media)
            }
        })
        sendButton.configuration?.title = NSLocalizedString(mode == "meeting" ? "transfer.sendMeeting" : "transfer.send", comment: "")
        folderButton.configuration?.title = NSLocalizedString("transfer." + mode, comment: "")
        folderButton.isEnabled = true
    }

    private func attachmentType(_ provider: NSItemProvider) -> UTType? {
        let types = provider.registeredTypeIdentifiers.compactMap { UTType($0) }
        // Some recorders advertise both a share URL and an audio representation.
        if let audio = types.first(where: { $0.conforms(to: .audio) }) { return audio }
        let file = types.contains(.fileURL)
        if !file && types.contains(.url) { return nil }
        return types.first {
            $0.conforms(to: .data) && !$0.conforms(to: .url) &&
            (!$0.conforms(to: .text) || file || provider.suggestedName != nil)
        } ?? (file ? .fileURL : nil)
    }

    private func copyFile(_ provider: NSItemProvider, type: String) async -> (URL, String)? {
        return await withCheckedContinuation { continuation in
            let save: (URL?) -> Void = { url in
                guard let url, let root = Outbox.root else { continuation.resume(returning: nil); return }
                let copy = root.appendingPathComponent(UUID().uuidString)
                do {
                    try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
                    let scoped = url.startAccessingSecurityScopedResource()
                    defer { if scoped { url.stopAccessingSecurityScopedResource() } }
                    guard try url.resourceValues(forKeys: [.isRegularFileKey]).isRegularFile == true else { throw URLError(.badURL) }
                    guard (try url.resourceValues(forKeys: [.fileSizeKey]).fileSize ?? 0) <= 16 * 1024 * 1024 * 1024 else {
                        throw URLError(.dataLengthExceedsMaximum)
                    }
                    try FileManager.default.copyItem(at: url, to: copy)
                    continuation.resume(returning: (copy, url.lastPathComponent))
                } catch { continuation.resume(returning: nil) }
            }
            if type == UTType.fileURL.identifier {
                provider.loadItem(forTypeIdentifier: type, options: nil) { value, _ in save(value as? URL) }
            } else {
                provider.loadFileRepresentation(forTypeIdentifier: type) { url, _ in save(url) }
            }
        }
    }

    @objc private func cancelTapped() {
        guard !preparing else { return }
        if let attachment { try? FileManager.default.removeItem(at: attachment.url) }
        close()
    }

    private func close() {
        UIView.animate(withDuration: 0.22, animations: {
            self.dim.alpha = 0
            self.card.transform = CGAffineTransform(translationX: 0, y: self.card.bounds.height)
        }, completion: { _ in
            self.extensionContext?.completeRequest(returningItems: nil)
        })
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
