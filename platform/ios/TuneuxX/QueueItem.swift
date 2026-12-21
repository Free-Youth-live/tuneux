import Foundation

struct QueueItem: Identifiable, Codable, Hashable, Sendable {
    let id: UUID
    let audioPath: String
    let cueIndex: Int?
    let title: String
    let performer: String?
    let album: String?
    let albumPerformer: String?
    let startSecs: Double
    let endSecs: Double?
    let scopeBookmark: Data?
    /// 音频实际所在目录的书签：跨目录 CUE（FILE ../）超出 CUE 目录授权时，
    /// 与 scopeBookmark 一并恢复访问；旧持久化状态无此字段时按 nil 解码。
    let audioScopeBookmark: Data? = nil
    let sourcePath: String?

    var isCue: Bool { cueIndex != nil }
}

enum RepeatMode: String, Codable, CaseIterable {
    case off
    case single
    case list

    func next() -> RepeatMode {
        switch self {
        case .off: .single
        case .single: .list
        case .list: .off
        }
    }

    var title: String {
        switch self {
        case .off: "顺序"
        case .single: "单曲"
        case .list: "循环"
        }
    }
}

struct PersistedPlaybackState: Codable {
    let queue: [QueueItem]
    let currentItemID: UUID?
    let position: Double
    let duration: Double
    let volume: Double
    let replayGainEnabled: Bool
    let shuffleEnabled: Bool
    let repeatMode: RepeatMode
    let userStopped: Bool
}

final class PlaybackStateStore {
    private let fileURL: URL

    init() {
        let directory = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("TuneuxX", isDirectory: true)
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        fileURL = directory.appendingPathComponent("playback-state.json")
    }

    func load() -> PersistedPlaybackState? {
        guard let data = try? Data(contentsOf: fileURL) else { return nil }
        return try? JSONDecoder().decode(PersistedPlaybackState.self, from: data)
    }

    func save(_ state: PersistedPlaybackState) {
        guard let data = try? JSONEncoder().encode(state) else { return }
        try? data.write(to: fileURL, options: .atomic)
    }
}
