import AVFoundation
import SwiftUI
import JarvisKit

/// First start: scan the QR code Jarvis shows on the PC, or type the address and key.
struct PairingView: View {
    @Environment(AppModel.self) private var model
    @State private var address = ""
    @State private var key = ""
    @State private var error: String?
    @State private var busy = false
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
                    Text("Öppna Anton på datorn › Inställningar › Kopplingar. Skanna koden som visas där. Tailscale ska vara igång i telefonen.")
                        .foregroundStyle(.secondary)
                }
                Section {
                    Button {
                        Task { await startScan() }
                    } label: {
                        Label("Skanna QR-koden", systemImage: "qrcode.viewfinder")
                    }
                    PasteButton(payloadType: String.self) { strings in
                        guard let text = strings.first else { return }
                        DispatchQueue.main.async { use(text) }
                    }
                }
                Section {
                    TextField("Adress, t.ex. https://dator.tailnet.ts.net", text: $address)
                        .keyboardType(.URL)
                        .textContentType(.URL)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                    SecureField("Nyckel", text: $key)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                } header: {
                    Text("Eller skriv in")
                } footer: {
                    Text("Nyckeln sparas i telefonens nyckelring och skickas bara till din dator.")
                }
                if let error {
                    Section {
                        Label(error, systemImage: "exclamationmark.triangle")
                            .foregroundStyle(.red)
                    }
                }
                Section {
                    Button {
                        Task { await connect() }
                    } label: {
                        HStack {
                            Text("Anslut")
                            Spacer()
                            if busy { ProgressView() }
                        }
                    }
                    .disabled(busy || address.trimmingCharacters(in: .whitespaces).isEmpty)
                }
            }
            .scrollContentBackground(.hidden)
            .background(ChatPalette.paper)
            .navigationTitle("Välkommen till Anton")
            .sheet(isPresented: $scanning) {
                ScannerSheet { code in
                    scanning = false
                    use(code)
                }
            }
        }
    }

    /// A scanned or pasted link carries both address and key: connect right away.
    private func use(_ text: String) {
        address = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if case .success(let p) = Pairing.parse(address: address), !p.key.isEmpty {
            key = ""
            Task { await connect() }
        }
    }

    private func startScan() async {
        error = nil
        switch AVCaptureDevice.authorizationStatus(for: .video) {
        case .authorized:
            scanning = true
        case .notDetermined:
            if await AVCaptureDevice.requestAccess(for: .video) { scanning = true }
        default:
            error = "Anton får inte använda kameran. Slå på det i Inställningar › Anton, eller skriv in adressen."
        }
    }

    private func connect() async {
        busy = true
        error = await model.pair(address: address, key: key)
        busy = false
    }
}

struct ScannerSheet: View {
    @Environment(\.dismiss) private var dismiss
    let onCode: (String) -> Void

    var body: some View {
        NavigationStack {
            QRScanner(onCode: onCode)
                .ignoresSafeArea()
                .navigationTitle("Skanna QR-koden")
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) {
                        Button("Avbryt") { dismiss() }
                    }
                }
        }
    }
}

struct QRScanner: UIViewControllerRepresentable {
    let onCode: (String) -> Void

    func makeUIViewController(context: Context) -> ScannerController {
        let c = ScannerController()
        c.onCode = onCode
        return c
    }

    func updateUIViewController(_ controller: ScannerController, context: Context) {}
}

final class ScannerController: UIViewController, AVCaptureMetadataOutputObjectsDelegate {
    var onCode: ((String) -> Void)?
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
            showMessage("Kameran går inte att använda här.")
            return
        }
        session.addInput(input)
        let output = AVCaptureMetadataOutput()
        guard session.canAddOutput(output) else {
            showMessage("Kameran går inte att använda här.")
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
