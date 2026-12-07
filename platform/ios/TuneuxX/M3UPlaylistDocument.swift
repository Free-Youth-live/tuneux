import SwiftUI
import UniformTypeIdentifiers

struct M3UPlaylistDocument: FileDocument {
    static var readableContentTypes: [UTType] {
        [UTType(filenameExtension: "m3u") ?? .plainText]
    }

    var text: String

    init(text: String = "") {
        self.text = text
    }

    init(configuration: ReadConfiguration) throws {
        guard let data = configuration.file.regularFileContents else {
            throw CocoaError(.fileReadCorruptFile)
        }
        text = String(decoding: data, as: UTF8.self)
    }

    func fileWrapper(configuration: WriteConfiguration) throws -> FileWrapper {
        FileWrapper(regularFileWithContents: Data(text.utf8))
    }
}
