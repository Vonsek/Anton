import AVFoundation
import SwiftUI
import JarvisKit

/// First start: scan the code Anton shows on the PC, or paste its private link.
struct PairingView: View {
    @EnvironmentObject private var desk: Workspace
    @Environment(\.words) private var words
    @Environment(\.dismiss) private var dismiss
    @State private var link = ""
    @State private var cameraDenied = false
    @State private var scanning = false

    var body: some View {
        NavigationStack {
            Form {
                Horizon().frame(maxHeight: 205)
                    .frame(maxWidth: .infinity)
                    .listRowInsets(EdgeInsets())
                    .listRowBackground(ChatPalette.paper)
                    .accessibilityHidden(true)
                Section {
                    Text(words("On Windows, open Settings and choose Connections. Scan the code shown there. Tailscale must be on in this iPhone."))
                        .foregroundStyle(.secondary)
                }
                Section {
                    Button {
                        Task { await startScan() }
                    } label: {
                        Label(words("Scan the QR code"), systemImage: "qrcode.viewfinder")
                    }
                    if cameraDenied {
                        Text(words("Allow the camera for Anton in iPhone Settings, or paste the link.")).font(.footnote)
                    }
                    PasteButton(payloadType: String.self) { strings in
                        guard let text = strings.first else { return }
                        DispatchQueue.main.async { connect(text) }
                    }
                }
                Section {
                    SecureField(words("Private link"), text: $link)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .onSubmit { connect(link) }
                    Button { connect(link) } label: {
                        HStack {
                            Text(words("Connect"))
                            Spacer()
                            if desk.working { ProgressView() }
                        }
                    }
                    .disabled(link.trimmingCharacters(in: .whitespaces).isEmpty)
                } footer: {
                    Text(words("The link stays in the Keychain on this iPhone."))
                }
                Section { LanguagePicker() }
            }
            .disabled(desk.working)
            .scrollContentBackground(.hidden)
            .background(ChatPalette.paper)
            .navigationTitle(words("Connect to your Windows PC"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                if desk.paired {
                    ToolbarItem(placement: .cancellationAction) { Button(words("Cancel")) { dismiss() } }
                }
            }
            // Shown as a sheet, this page covers the app's own message line.
            .overlay(alignment: .bottom) { if desk.paired { ToastView() } }
            .onChange(of: desk.refusal) { _, refusal in
                if refusal == nil { dismiss() }
            }
            .sheet(isPresented: $scanning) {
                ScannerSheet { code in
                    scanning = false
                    connect(code)
                }
            }
        }
    }

    private func connect(_ text: String) {
        link = ""
        Task { await desk.pair(text) }
    }

    private func startScan() async {
        cameraDenied = false
        switch AVCaptureDevice.authorizationStatus(for: .video) {
        case .authorized:
            scanning = true
        case .notDetermined:
            scanning = await AVCaptureDevice.requestAccess(for: .video)
        default:
            cameraDenied = true
        }
    }
}

struct ScannerSheet: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.words) private var words
    let onCode: (String) -> Void

    var body: some View {
        NavigationStack {
            QRScanner(unavailable: words("The camera is not available."), onCode: onCode)
                .ignoresSafeArea()
                .navigationTitle(words("Scan the QR code"))
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) {
                        Button(words("Cancel")) { dismiss() }
                    }
                }
        }
    }
}

struct QRScanner: UIViewControllerRepresentable {
    let unavailable: String
    let onCode: (String) -> Void

    func makeUIViewController(context: Context) -> ScannerController {
        let c = ScannerController()
        c.onCode = onCode
        c.unavailable = unavailable
        return c
    }

    func updateUIViewController(_ controller: ScannerController, context: Context) {}
}

final class ScannerController: UIViewController, AVCaptureMetadataOutputObjectsDelegate {
    var onCode: ((String) -> Void)?
    var unavailable = ""
    private let session = AVCaptureSession()
    private var preview: AVCaptureVideoPreviewLayer?
    private var found = false

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .black
        guard let device = AVCaptureDevice.default(for: .video),
              let input = try? AVCaptureDeviceInput(device: device),
              session.canAddInput(input)
        else {
            showMessage(unavailable)
            return
        }
        session.addInput(input)
        let output = AVCaptureMetadataOutput()
        guard session.canAddOutput(output) else {
            showMessage(unavailable)
            return
        }
        session.addOutput(output)
        output.setMetadataObjectsDelegate(self, queue: .main)
        output.metadataObjectTypes = [.qr]
        let layer = AVCaptureVideoPreviewLayer(session: session)
        layer.videoGravity = .resizeAspectFill
        view.layer.addSublayer(layer)
        preview = layer
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        preview?.frame = view.bounds
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        let s = session
        DispatchQueue.global(qos: .userInitiated).async { s.startRunning() }
    }

    override func viewWillDisappear(_ animated: Bool) {
        super.viewWillDisappear(animated)
        let s = session
        DispatchQueue.global(qos: .userInitiated).async { s.stopRunning() }
    }

    // The delegate queue is the main queue, so hopping onto the main actor is safe.
    nonisolated func metadataOutput(_ output: AVCaptureMetadataOutput, didOutput metadataObjects: [AVMetadataObject], from connection: AVCaptureConnection) {
        let code = metadataObjects.compactMap({ $0 as? AVMetadataMachineReadableCodeObject }).first?.stringValue
        MainActor.assumeIsolated { self.handle(code) }
    }

    private func handle(_ code: String?) {
        guard !found, let code else { return }
        found = true
        UINotificationFeedbackGenerator().notificationOccurred(.success)
        onCode?(code)
    }

    private func showMessage(_ text: String) {
        let label = UILabel()
        label.text = text
        label.textColor = .white
        label.numberOfLines = 0
        label.textAlignment = .center
        label.font = .preferredFont(forTextStyle: .body)
        label.adjustsFontForContentSizeCategory = true
        label.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(label)
        NSLayoutConstraint.activate([
            label.centerYAnchor.constraint(equalTo: view.centerYAnchor),
            label.leadingAnchor.constraint(equalTo: view.leadingAnchor, constant: 24),
            label.trailingAnchor.constraint(equalTo: view.trailingAnchor, constant: -24),
        ])
    }
}
