import AppKit
import JarvisKit
import SwiftUI

/// An image from the clipboard has no file, and the draft needs one to send.
enum PastedImage {
    static let folder = FileManager.default.temporaryDirectory
        .appendingPathComponent("org.antonlocal.mac.pasted", isDirectory: true)

    /// Drafts with files end with the app, so earlier images are never needed.
    static func removeOld() { try? FileManager.default.removeItem(at: folder) }

    static func save(_ png: Data) throws -> URL {
        let place = folder.appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: place, withIntermediateDirectories: true)
        let file = place.appendingPathComponent("image.png")
        try png.write(to: file)
        return file
    }

    static func png(on board: NSPasteboard) -> Data? {
        // A copied table or web page also carries a picture of itself.
        guard board.availableType(from: [.string, .rtf]) == nil else { return nil }
        if let png = board.data(forType: .png) { return png }
        return board.data(forType: .tiff).flatMap(NSBitmapImageRep.init(data:))?.representation(using: .png, properties: [:])
    }
}

extension Workspace {
    /// Puts one dropped or pasted file in the draft, like the file picker.
    /// False when there is no file, so that text is pasted as usual.
    func attach(from board: NSPasteboard) -> Bool {
        guard let destination = attachmentDestination else { return false }
        let files = board.readObjects(forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]) as? [URL] ?? []
        if files.count > 1 {
            alert = "Share one file, image or link at a time."
            return true
        }
        if let file = files.first {
            alert = nil
            let regular = (try? file.resourceValues(forKeys: [.isRegularFileKey]))?.isRegularFile == true
            finishAttachment(regular ? .success(file) : .failure(FileProblem.invalid), for: destination)
            return true
        }
        guard let png = PastedImage.png(on: board) else { return false }
        alert = nil
        finishAttachment(Result { try PastedImage.save(png) }, for: destination)
        return true
    }
}

/// Lies over the conversation for drops and ⌘V only. A focused text field would
/// otherwise take a dropped file and write its path.
struct FileCatcher: NSViewRepresentable {
    let model: Workspace
    @Binding var over: Bool

    func makeNSView(context: Context) -> CatcherView { CatcherView() }

    func updateNSView(_ view: CatcherView, context: Context) {
        view.model = model
        view.over = { over = $0 }
    }
}

final class CatcherView: NSView {
    var model: Workspace?
    var over: (Bool) -> Void = { _ in }

    override init(frame: NSRect) {
        super.init(frame: frame)
        registerForDraggedTypes([.fileURL, .png, .tiff])
    }

    required init?(coder: NSCoder) { nil }

    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    override func draggingEntered(_ sender: NSDraggingInfo) -> NSDragOperation {
        guard model?.attachmentDestination != nil else { return [] }
        over(true)
        return .copy
    }

    override func draggingExited(_ sender: NSDraggingInfo?) { over(false) }
    override func draggingEnded(_ sender: NSDraggingInfo) { over(false) }

    override func performDragOperation(_ sender: NSDraggingInfo) -> Bool {
        model?.attach(from: sender.draggingPasteboard) ?? false
    }

    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        let held = event.modifierFlags.intersection([.command, .shift, .option, .control])
        guard held == .command, [event.characters, event.charactersIgnoringModifiers].contains("v") else { return false }
        return model?.attach(from: .general) ?? false
    }
}
