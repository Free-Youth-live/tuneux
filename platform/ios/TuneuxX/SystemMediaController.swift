import Foundation
import AVFoundation
import MediaPlayer
import UIKit

@MainActor
final class SystemMediaController {
    var onPlay: () -> Void = {}
    var onPause: () -> Void = {}
    var onTogglePlayback: () -> Void = {}
    var onStop: () -> Void = {}
    var onNext: () -> Void = {}
    var onPrevious: () -> Void = {}
    var onSeek: (Double) -> Void = { _ in }
    var onInterruptionBegan: () -> Void = {}
    var onInterruptionEnded: (Bool) -> Void = { _ in }
    var onRouteRemoved: () -> Void = {}
    var onMediaServicesReset: () -> Void = {}

    private var configured = false
    private var observerTokens: [NSObjectProtocol] = []
    private var lastUpdate = Date.distantPast
    private var artworkPath: String?
    private var artwork: MPMediaItemArtwork?
    private var artworkGeneration = 0

    func configure() {
        guard !configured else { return }
        configured = true
        configureRemoteCommands()
        configureAudioSessionObservers()
    }

    func enterBackground() {
        lastUpdate = .distantPast
    }

    func updateNowPlaying(
        title: String,
        artist: String?,
        album: String?,
        audioPath: String?,
        position: Double,
        duration: Double,
        playing: Bool,
        hasNext: Bool,
        hasPrevious: Bool,
        force: Bool = false
    ) {
        let now = Date()
        guard force || now.timeIntervalSince(lastUpdate) >= 1 else { return }
        lastUpdate = now
        if artworkPath != audioPath {
            artworkPath = audioPath
            artwork = nil
            artworkGeneration += 1
            let ticket = artworkGeneration
            if let audioPath {
                let url = URL(fileURLWithPath: audioPath)
                // 封面读取与解码移到后台线程；只允许最近一次曲目的结果回填。
                Task.detached(priority: .utility) { [weak self] in
                    let image = resolveCoverImage(for: url, album: album)
                    await MainActor.run {
                        guard let self, self.artworkGeneration == ticket, self.artworkPath == audioPath else { return }
                        if let image {
                            self.artwork = MPMediaItemArtwork(boundsSize: image.size) { _ in image }
                            MPNowPlayingInfoCenter.default().nowPlayingInfo?[MPMediaItemPropertyArtwork] = self.artwork
                        }
                    }
                }
            }
        }
        var info: [String: Any] = [
            MPMediaItemPropertyTitle: title,
            MPMediaItemPropertyPlaybackDuration: max(0, duration),
            MPNowPlayingInfoPropertyElapsedPlaybackTime: max(0, position),
            MPNowPlayingInfoPropertyPlaybackRate: playing ? 1.0 : 0.0,
            MPNowPlayingInfoPropertyDefaultPlaybackRate: 1.0
        ]
        info[MPMediaItemPropertyArtist] = artist
        info[MPMediaItemPropertyAlbumTitle] = album
        info[MPMediaItemPropertyArtwork] = artwork
        MPNowPlayingInfoCenter.default().nowPlayingInfo = info

        let commands = MPRemoteCommandCenter.shared()
        commands.nextTrackCommand.isEnabled = hasNext
        commands.previousTrackCommand.isEnabled = hasPrevious
        commands.changePlaybackPositionCommand.isEnabled = duration > 0
    }

    private func configureRemoteCommands() {
        let commands = MPRemoteCommandCenter.shared()
        commands.playCommand.addTarget { [weak self] _ in
            Task { @MainActor in self?.onPlay() }
            return .success
        }
        commands.pauseCommand.addTarget { [weak self] _ in
            Task { @MainActor in self?.onPause() }
            return .success
        }
        commands.togglePlayPauseCommand.addTarget { [weak self] _ in
            Task { @MainActor in self?.onTogglePlayback() }
            return .success
        }
        commands.stopCommand.addTarget { [weak self] _ in
            Task { @MainActor in self?.onStop() }
            return .success
        }
        commands.nextTrackCommand.addTarget { [weak self] _ in
            Task { @MainActor in self?.onNext() }
            return .success
        }
        commands.previousTrackCommand.addTarget { [weak self] _ in
            Task { @MainActor in self?.onPrevious() }
            return .success
        }
        commands.changePlaybackPositionCommand.addTarget { [weak self] event in
            guard let event = event as? MPChangePlaybackPositionCommandEvent else {
                return .commandFailed
            }
            Task { @MainActor in self?.onSeek(event.positionTime) }
            return .success
        }
    }

    private func configureAudioSessionObservers() {
        let center = NotificationCenter.default
        let session = AVAudioSession.sharedInstance()
        for name in [
            AVAudioSession.interruptionNotification,
            AVAudioSession.routeChangeNotification,
            AVAudioSession.mediaServicesWereResetNotification
        ] {
            let token = center.addObserver(forName: name, object: session, queue: .main) { [weak self] notification in
                Task { @MainActor in
                    if notification.name == AVAudioSession.interruptionNotification {
                        self?.handleInterruption(notification)
                    } else if notification.name == AVAudioSession.routeChangeNotification {
                        self?.handleRouteChange(notification)
                    } else {
                        self?.onMediaServicesReset()
                    }
                }
            }
            observerTokens.append(token)
        }
    }

    private func handleInterruption(_ notification: Notification) {
        guard let rawType = notification.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt,
              let type = AVAudioSession.InterruptionType(rawValue: rawType) else { return }
        switch type {
        case .began:
            onInterruptionBegan()
        case .ended:
            let rawOptions = notification.userInfo?[AVAudioSessionInterruptionOptionKey] as? UInt ?? 0
            let options = AVAudioSession.InterruptionOptions(rawValue: rawOptions)
            onInterruptionEnded(options.contains(.shouldResume))
        @unknown default:
            break
        }
    }

    private func handleRouteChange(_ notification: Notification) {
        guard let rawReason = notification.userInfo?[AVAudioSessionRouteChangeReasonKey] as? UInt,
              let reason = AVAudioSession.RouteChangeReason(rawValue: rawReason),
              reason == .oldDeviceUnavailable else { return }
        onRouteRemoved()
    }

    deinit {
        observerTokens.forEach(NotificationCenter.default.removeObserver)
    }
}
