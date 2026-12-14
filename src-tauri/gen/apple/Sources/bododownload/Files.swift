import UIKit

private typealias Completion = @convention(c) (Int32) -> Void

@_cdecl("bodo_exclude_from_backup")
func excludeDownloadsFromBackup(_ path: UnsafePointer<CChar>) -> Bool {
    var folder = URL(fileURLWithPath: String(cString: path), isDirectory: true)
    var flags = URLResourceValues()
    flags.isExcludedFromBackup = true
    do {
        try folder.setResourceValues(flags)
        return true
    } catch {
        return false
    }
}

@_cdecl("bodo_export_file")
func exportFile(_ path: UnsafePointer<CChar>, _ completion: @escaping @convention(c) (Int32) -> Void) {
    let url = URL(fileURLWithPath: String(cString: path))
    Task { @MainActor in
        FileExport.present(url, completion: completion)
    }
}

@MainActor
private final class FileExport: NSObject, UIDocumentPickerDelegate, UIAdaptivePresentationControllerDelegate {
    private static var active: FileExport?
    private let completion: Completion

    private init(completion: @escaping Completion) {
        self.completion = completion
    }

    static func present(_ url: URL, completion: @escaping Completion) {
        let window = UIApplication.shared.connectedScenes
            .compactMap { $0 as? UIWindowScene }
            .first { $0.activationState == .foregroundActive }?
            .windows.first { $0.isKeyWindow }
        guard active == nil, let host = window?.rootViewController, host.presentedViewController == nil else {
            completion(-1)
            return
        }
        let export = FileExport(completion: completion)
        active = export
        let picker = UIDocumentPickerViewController(forExporting: [url], asCopy: true)
        picker.delegate = export
        picker.presentationController?.delegate = export
        host.present(picker, animated: true)
    }

    func documentPicker(_ controller: UIDocumentPickerViewController, didPickDocumentsAt urls: [URL]) {
        finish(urls.isEmpty ? 0 : 1)
    }

    func documentPickerWasCancelled(_ controller: UIDocumentPickerViewController) {
        finish(0)
    }

    func presentationControllerDidDismiss(_ presentationController: UIPresentationController) {
        finish(0)
    }

    private func finish(_ result: Int32) {
        guard Self.active === self else { return }
        Self.active = nil
        completion(result)
    }
}
