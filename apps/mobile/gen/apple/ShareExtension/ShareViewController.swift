// Share sheet entry: hands the shared page to the app, which opens the host's
// add form with it filled in. Nothing is downloaded on the phone.

import UIKit
import UniformTypeIdentifiers

final class ShareViewController: UIViewController {
    private let label = UILabel()

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = UIColor(red: 9 / 255, green: 9 / 255, blue: 11 / 255, alpha: 1)
        label.textColor = .white
        label.numberOfLines = 0
        label.textAlignment = .center
        label.font = .preferredFont(forTextStyle: .headline)
        label.text = NSLocalizedString("opening", value: "正在開啟 VideoDownloader…", comment: "")
        label.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(label)
        NSLayoutConstraint.activate([
            label.centerXAnchor.constraint(equalTo: view.centerXAnchor),
            label.centerYAnchor.constraint(equalTo: view.centerYAnchor),
            label.leadingAnchor.constraint(greaterThanOrEqualTo: view.leadingAnchor, constant: 24),
        ])
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        Task { await handOff() }
    }

    @MainActor
    private func handOff() async {
        guard let shared = await sharedURL(),
              var components = URLComponents(string: "videodownloader://add") else {
            finish(message: NSLocalizedString("no_link", value: "找不到影片網址。", comment: ""))
            return
        }
        components.queryItems = [URLQueryItem(name: "url", value: shared.absoluteString)]
        if let link = components.url, openContainingApp(link) {
            extensionContext?.completeRequest(returningItems: nil)
        } else {
            // Fallback: keep the link so it can be pasted in the app.
            UIPasteboard.general.url = shared
            finish(message: NSLocalizedString("copied", value: "已複製網址，請打開 VideoDownloader 貼上。", comment: ""))
        }
    }

    private func finish(message: String) {
        label.text = message
        DispatchQueue.main.asyncAfter(deadline: .now() + 1.6) { [weak self] in
            self?.extensionContext?.completeRequest(returningItems: nil)
        }
    }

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

    /// Extensions cannot call UIApplication.open directly; find the application
    /// in the responder chain and call it through the Objective-C runtime.
    private func openContainingApp(_ url: URL) -> Bool {
        let selector = sel_registerName("openURL:options:completionHandler:")
        var responder: UIResponder? = self
        while let current = responder {
            if current.responds(to: selector), current.isKind(of: NSClassFromString("UIApplication") ?? NSObject.self) {
                typealias Open = @convention(c) (AnyObject, Selector, URL, NSDictionary, Any?) -> Void
                let open = unsafeBitCast(current.method(for: selector), to: Open.self)
                open(current, selector, url, NSDictionary(), nil)
                return true
            }
            responder = current.next
        }
        return false
    }
}
