import UIKit
import UniformTypeIdentifiers

final class ShareController: UIViewController {
    private var started = false

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        guard !started else { return }
        started = true
        let items = extensionContext?.inputItems.compactMap { $0 as? NSExtensionItem } ?? []
        let providers = items.flatMap { $0.attachments ?? [] }
        guard providers.count == 1, let provider = providers.first else {
            finish("Välj en fil, en bild eller en länk i taget.", saved: false)
            return
        }
        if provider.hasItemConformingToTypeIdentifier(UTType.url.identifier)
            && !provider.hasItemConformingToTypeIdentifier(UTType.fileURL.identifier) {
            provider.loadItem(forTypeIdentifier: UTType.url.identifier, options: nil) { item, error in
                do {
                    if let error { throw error }
                    guard let link = item as? URL, ["https", "http"].contains(link.scheme?.lowercased() ?? ""),
                          link.host != nil else { throw CocoaError(.fileReadUnsupportedScheme) }
                    try SharedDraft.stage(file: nil, name: nil, text: link.absoluteString)
                    Task { @MainActor in self.saved() }
                } catch {
                    Task { @MainActor in self.finish(error.localizedDescription, saved: false) }
                }
            }
            return
        }
        guard let type = provider.registeredTypeIdentifiers.compactMap({ UTType($0) }).first(where: {
            $0.conforms(to: .data) && !$0.conforms(to: .url)
        }) else {
            finish("Kunde inte läsa filen.", saved: false)
            return
        }
        let suggested = provider.suggestedName
        provider.loadFileRepresentation(forTypeIdentifier: type.identifier) { url, error in
            do {
                if let error { throw error }
                guard let url else { throw CocoaError(.fileNoSuchFile) }
                var name = suggested ?? url.lastPathComponent
                if (name as NSString).pathExtension.isEmpty, let suffix = type.preferredFilenameExtension {
                    name += "." + suffix
                }
                try SharedDraft.stage(file: url, name: name, text: "")
                Task { @MainActor in self.saved() }
            } catch {
                Task { @MainActor in self.finish("Kunde inte spara filen. Max 50 MB. " + error.localizedDescription, saved: false) }
            }
        }
    }

    private func saved() {
        finish("Öppna Anton för att granska och skicka utkastet till din dator.", saved: true)
    }

    private func finish(_ message: String, saved: Bool) {
        let alert = UIAlertController(title: saved ? "Utkast sparat" : "Delning misslyckades",
                                      message: message, preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "OK", style: .default) { _ in
            if saved {
                self.extensionContext?.completeRequest(returningItems: nil)
            } else {
                self.extensionContext?.cancelRequest(withError: CocoaError(.userCancelled))
            }
        })
        present(alert, animated: true)
    }
}
