import SwiftUI
import UniformTypeIdentifiers

private enum ImportMode {
    case file
    case folder
}

struct ContentView: View {
    @ObservedObject var model: PlayerModel
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    @AppStorage("settings.colorMode") private var colorMode = "dark"
    @State private var showImporter = false
    @State private var showPlaylistExporter = false
    @State private var playlistDocument = M3UPlaylistDocument()
    @State private var importMode = ImportMode.file
    @State private var selectedPage = AppPage.nowPlaying

    private var sidebarSelection: Binding<AppPage?> {
        Binding(
            get: { selectedPage },
            set: { if let page = $0 { selectedPage = page } }
        )
    }

    private var preferredScheme: ColorScheme? {
        switch colorMode {
        case "dark": .dark
        case "light": .light
        default: nil
        }
    }

    var body: some View {
        Group {
            if horizontalSizeClass == .regular {
                NavigationSplitView {
                    List(AppPage.primaryPages, selection: sidebarSelection) { page in
                        Label(page.title, systemImage: page.symbol)
                            .foregroundStyle(selectedPage == page ? BrandStyle.onAccent : .primary)
                            .tag(page)
                    }
                    .navigationTitle("tuneux-x")
                } detail: {
                    pageWithMiniPlayer(selectedPage)
                }
            } else {
                TabView(selection: $selectedPage) {
                    ForEach(AppPage.primaryPages) { page in
                        pageWithMiniPlayer(page)
                            .tabItem {
                                Label(page.title, systemImage: page.symbol)
                            }
                            .tag(page)
                    }
                }
                .toolbarBackground(BrandStyle.contentBackground, for: .tabBar)
                .toolbarBackground(.visible, for: .tabBar)
            }
        }
        .tint(BrandStyle.accent)
        .preferredColorScheme(preferredScheme)
        .fileImporter(
            isPresented: $showImporter,
            allowedContentTypes: importMode == .folder
                ? [.folder]
                : [
                    .audio,
                    UTType(filenameExtension: "cue") ?? .data,
                    UTType(filenameExtension: "m3u") ?? .plainText,
                    UTType(filenameExtension: "m3u8") ?? .plainText
                ]
        ) { result in
            switch importMode {
            case .file:
                handleFileResult(result)
            case .folder:
                handleFolderResult(result)
            }
        }
        .fileExporter(
            isPresented: $showPlaylistExporter,
            document: playlistDocument,
            contentType: M3UPlaylistDocument.readableContentTypes[0],
            defaultFilename: "tuneux-playlist.m3u"
        ) { result in
            if case .failure(let error) = result {
                model.status = "播放列表导出失败：\(error.localizedDescription)"
            }
        }
        .onAppear {
            model.prepare()
            handleLaunchArguments()
        }
        .onChange(of: scenePhase) { phase in
            if phase == .background {
                model.enterBackground()
            } else if phase == .active {
                model.prepare()
            }
        }
    }

    @ViewBuilder
    private func pageWithMiniPlayer(_ page: AppPage) -> some View {
        pageView(page)
            .safeAreaInset(edge: .bottom, spacing: 0) {
                if (page == .library || page == .playlist || page == .browse), model.currentAudioURL != nil {
                    MiniPlayerView(model: model) {
                        selectedPage = .nowPlaying
                    }
                }
            }
    }

    @ViewBuilder
    private func pageView(_ page: AppPage) -> some View {
        switch page {
        case .library:
            MediaLibraryView(
                model: model,
                onAdd: { presentImporter(mode: .folder) },
                onShowPlayer: { selectedPage = .nowPlaying }
            )
        case .nowPlaying:
            NowPlayingView(
                model: model,
                onShowPlaylist: { selectedPage = .playlist },
                onShowVisual: { selectedPage = .visual }
            )
        case .playlist:
            PlaylistView(
                model: model,
                onAdd: { presentImporter(mode: .folder) },
                onShowPlayer: { selectedPage = .nowPlaying },
                onExport: exportPlaylist
            )
        case .visual:
            VisualizationView(model: model)
        case .browse:
            BrowseView(
                model: model,
                onAddFile: { presentImporter(mode: .file) },
                onAddFolder: { presentImporter(mode: .folder) }
            )
        case .settings:
            SettingsView(
                model: model,
                onAddFile: { presentImporter(mode: .file) },
                onAddFolder: { presentImporter(mode: .folder) }
            )
        }
    }

    private func exportPlaylist() {
        playlistDocument.text = model.exportPlaylistText()
        showPlaylistExporter = true
    }

    private func presentImporter(mode: ImportMode) {
        importMode = mode
        showImporter = true
    }

    private func handleFileResult(_ result: Result<URL, Error>) {
        switch result {
        case .success(let url):
            model.playSelectedFile(url)
            selectedPage = .nowPlaying
        case .failure(let error):
            model.status = "文件选择失败：\(error.localizedDescription)"
        }
    }

    private func handleFolderResult(_ result: Result<URL, Error>) {
        switch result {
        case .success(let url):
            model.openSelectedFolder(url)
            selectedPage = .nowPlaying
        case .failure(let error):
            model.status = "文件夹选择失败：\(error.localizedDescription)"
        }
    }

    private func handleLaunchArguments() {
        let arguments = ProcessInfo.processInfo.arguments
        if arguments.contains("-verify-companions") || arguments.contains("-verify-external")
            || arguments.contains("-verify-flac-natural") || arguments.contains("-verify-flac")
            || arguments.contains("-verify-queue") || arguments.contains("-verify-queue-restore") {
            selectedPage = .settings
        }
        if arguments.contains("-verify-queue") {
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.5) {
                model.runQueueVerification()
            }
        } else if arguments.contains("-verify-companions") {
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.5) {
                model.runCompanionVerification()
            }
        } else if let index = arguments.firstIndex(of: "-verify-external"), index + 1 < arguments.count {
            let url = URL(fileURLWithPath: arguments[index + 1])
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.5) {
                model.runExternalFolderVerification(url)
            }
        } else if arguments.contains("-restore-external") {
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.5) {
                model.restoreLastSelection()
            }
        } else if arguments.contains("-verify-flac-natural") {
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.5) {
                model.runNaturalFlacVerification()
            }
        } else if arguments.contains("-verify-flac") {
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.5) {
                model.runFlacVerification()
            }
        } else if arguments.contains("-autoplay-flac") {
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.5) {
                model.playBundledFlac()
            }
        } else if arguments.contains("-autoplay-stage0") {
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.5) {
                model.playBundledSample()
            }
        } else if arguments.contains("-open-folder-picker") {
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.5) {
                presentImporter(mode: .folder)
            }
        }
    }
}
