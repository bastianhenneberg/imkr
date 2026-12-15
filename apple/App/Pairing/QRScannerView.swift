import SwiftUI
import VisionKit

/// The camera, reading QR codes until the first one: VisionKit's scanner,
/// on devices that have it (not the simulator).
struct QRScannerView: UIViewControllerRepresentable {
    let found: (String) -> Void
    let failed: () -> Void

    static var canScan: Bool {
        DataScannerViewController.isSupported && DataScannerViewController.isAvailable
    }

    func makeUIViewController(context: Context) -> DataScannerViewController {
        let scanner = DataScannerViewController(
            recognizedDataTypes: [.barcode(symbologies: [.qr])], isHighlightingEnabled: true)
        scanner.delegate = context.coordinator
        return scanner
    }

    func updateUIViewController(_ scanner: DataScannerViewController, context: Context) {
        guard !scanner.isScanning else { return }
        do {
            try scanner.startScanning()
        } catch {
            // Not available after all (the camera was taken away).
            // Told after this update: state changes during one are refused.
            context.coordinator.found = nil
            Task { @MainActor in failed() }
        }
    }

    func makeCoordinator() -> Coordinator {
        Coordinator(found: found)
    }

    @MainActor
    final class Coordinator: NSObject, DataScannerViewControllerDelegate {
        var found: ((String) -> Void)?

        init(found: @escaping (String) -> Void) {
            self.found = found
        }

        func dataScanner(
            _ dataScanner: DataScannerViewController, didAdd addedItems: [RecognizedItem],
            allItems: [RecognizedItem]
        ) {
            for item in addedItems {
                if case .barcode(let code) = item, let text = code.payloadStringValue, let found {
                    self.found = nil
                    found(text)
                    return
                }
            }
        }
    }
}
