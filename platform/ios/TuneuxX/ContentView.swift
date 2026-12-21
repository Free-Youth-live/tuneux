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
    @Environment(\.colorScheme) private var systemColorScheme
    @AppStorage("settings.colorMode") private var colorMode = "dark"
    @AppStorage("settings.theme") private var themeID = BrandTheme.terminal.rawValue
    @AppStorage("settings.barStyle") private var barStyle = SpectrumCharacterStyle.matrix.rawValue
    @State private var showImporter = false
    @State private var showPlaylistExporter = false
    @State private var playlistDocument = M3UPlaylistDocument()
    @State private var importMode = ImportMode.file
    @State private var selectedPage = AppPage.nowPlaying

    private var theme: BrandTheme {
        BrandTheme(rawValue: themeID) ?? .terminal
    }

    private var sidebarSelection: Binding<AppPage?> {
        Binding(
            get: { selectedPage },
            set: { if let page = $0 { selectedPage = page } }
        )
    }

    private var preferredScheme: ColorScheme? {
        if let fixed = theme.fixedColorScheme { return fixed }
        if colorMode == "dark" { return .dark }
        if colorMode == "light" { return .light }
        return nil
    }

    private var palette: BrandPalette {
        theme.palette(for: preferredScheme ?? systemColorScheme)
    }

    var body: some View {
        Group {
            if horizontalSizeClass == .regular {
                NavigationSplitView {
                    List(AppPage.primaryPages + [.player], selection: sidebarSelection) { page in
                        Label(page.title, systemImage: page.symbol)
                            .foregroundStyle(selectedPage == page ? palette.onAccent : palette.foreground)
                            .tag(page)
                    }
                    .scrollContentBackground(.hidden)
                    .background(palette.windowBackground)
                    .navigationTitle("tuneux-x")
                    .navigationSplitViewColumnWidth(min: 180, ideal: 220, max: 260)
                } detail: {
                    GeometryReader { proxy in
                        // 平板横屏（提案 `20261220_004` §四）且选中的是播放器或媒体库时用同骨架布局；
                        // 其余页面与窄窗口（分屏、台前调度）仍走原有页面。
                        let tablet = TabletLayoutView.applies(
                            width: proxy.size.width,
                            height: proxy.size.height
                        )
                        if tablet && (selectedPage == .player || selectedPage == .library) {
                            TabletLayoutView(
                                model: model,
                                barStyle: barStyle,
                                onAdd: { presentImporter(mode: .folder) },
                                onShowPlayer: { selectedPage = .nowPlaying },
                                onExport: exportPlaylist
                            )
                        } else if selectedPage == .player {
                            pageWithMiniPlayer(.nowPlaying)
                        } else {
                            pageWithMiniPlayer(selectedPage)
                        }
                    }
                }
            } else {
                // compact 标签栏没有 .player 标签：宽屏选中「播放器」后窗口变窄时
                // 回落「正在播放」，避免 TabView 选中无对应页而显示空白。
                TabView(selection: Binding(
                    get: { selectedPage == .player ? AppPage.nowPlaying : selectedPage },
                    set: { selectedPage = $0 }
                )) {
                    ForEach(AppPage.primaryPages) { page in
                        pageWithMiniPlayer(page)
                            .tabItem {
                                Label(page.title, systemImage: page.symbol)
                            }
                            .tag(page)
                    }
                }
                .toolbarBackground(palette.contentBackground, for: .tabBar)
                .toolbarBackground(.visible, for: .tabBar)
            }
        }
        .environment(\.brandPalette, palette)
        .foregroundStyle(palette.foreground)
        .tint(palette.accent)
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
        case .player:
            EmptyView()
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
            VisualizationView(model: model, barStyle: barStyle)
        case .browse:
            BrowseView(
                model: model,
                onAddFile: { presentImporter(mode: .file) },
                onAddFolder: { presentImporter(mode: .folder) }
            )
        case .settings:
            SettingsView(
                model: model,
                colorMode: $colorMode,
                themeID: $themeID,
                barStyle: $barStyle,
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
            // 直接选择 M3U/M3U8 走清单导入，不再落入「请改用文件夹导入」分支；
            // 伴生文件的读取权限由 importM3UFile 内部按清单所在目录申请。
            if ["m3u", "m3u8"].contains(url.pathExtension.lowercased()) {
                model.importM3UFile(url)
            } else {
                model.playSelectedFile(url)
            }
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
            || arguments.contains("-verify-queue") || arguments.contains("-verify-queue-restore")
            || arguments.contains("-fingerprint-path") {
            selectedPage = .settings
        }
        if arguments.contains("-open-visual") {
            selectedPage = .visual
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
        } else if let index = arguments.firstIndex(of: "-fingerprint-path"), index + 1 < arguments.count {
            let url = URL(fileURLWithPath: arguments[index + 1])
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.5) {
                model.runFingerprintVerification(url)
            }
        } else if let index = arguments.firstIndex(of: "-play-path"), index + 1 < arguments.count {
            let url = URL(fileURLWithPath: arguments[index + 1])
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.5) {
                model.playSelectedFile(url, persist: false)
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
