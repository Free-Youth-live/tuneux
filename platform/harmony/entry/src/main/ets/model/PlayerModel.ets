import ohaudio, { PlaybackSnapshot } from 'libohaudio_smoke.so';
import fs from '@ohos.file.fs';

const EXPECTED_FFI_ABI: number = 2;

/**
 * 播放快照（界面层可观察的显式类）。
 *
 * 原生声明里的 PlaybackSnapshot 是接口，且 napi 模块未经编译器校验，
 * 直接用于状态观察会被当作未校验类型；故在边界处复制为显式类的字段。
 */
@Observed
export class PlayerSnapshot {
  position: number = 0;
  duration: number = 0;
  sampleRate: number = 0;
  channels: number = 0;
  playing: boolean = false;
  atEof: boolean = false;
  bitstream: boolean = false;
  error: string = '';
}

/** 播放器状态：封装 Node-API 桥，是各页面共用的唯一数据源。 */
@Observed
export class PlayerModel {
  /** 当前显示路径或音源名称（空表示未加载）。 */
  path: string = '';
  /** 描述符源的原始 URI；重播时据此重新打开，避免重复移交同一 fd。 */
  sourceUri: string = '';
  /** 当前队列（URI 或路径），与正在播放页共享。 */
  playlist: string[] = [];
  currentIndex: number = -1;
  statusText: string = '未播放';
  detailText: string = '';
  /** 当前引擎快照；停止后为空。 */
  snapshot: PlayerSnapshot | null = null;
  /** 最近一次错误；空串表示无。 */
  error: string = '';
  private timer: number = -1;
  private advancing: boolean = false;
  private abiChecked: boolean = false;
  /** 状态变化通知，由界面层注册（每帧轮询后调用）。 */
  onChange: () => void = () => {};

  private notify(): void {
    this.onChange();
  }

  private ensureAbi(): boolean {
    if (this.abiChecked) {
      return true;
    }
    const actual: number = ohaudio.abi() as number;
    if (actual !== EXPECTED_FFI_ABI) {
      this.error = `内核接口版本不匹配：期望 ${EXPECTED_FFI_ABI}，实际 ${actual}`;
      this.statusText = this.error;
      this.notify();
      return false;
    }
    this.abiChecked = true;
    return true;
  }

  private registerCurrent(path: string, sourceUri: string): void {
    const key = sourceUri.length > 0 ? sourceUri : path;
    if (!this.playlist.includes(key)) {
      this.playlist.push(key);
    }
    this.currentIndex = this.playlist.indexOf(key);
  }

  /** 提交路径播放。返回空串表示已受理，否则为错误文本。 */
  play(path: string): string {
    if (!this.ensureAbi()) {
      return this.error;
    }
    const err: string = ohaudio.play(path) as string;
    this.path = path;
    this.sourceUri = '';
    this.error = err;
    this.snapshot = null;
    if (err.length === 0) {
      this.registerCurrent(path, '');
      this.statusText = '已提交播放命令';
      this.startPolling('play');
    } else {
      this.statusText = `无法播放：${err}`;
    }
    this.notify();
    return err;
  }

  /** 系统文件选择器 URI → 独立 fd → 内核；fd 所有权随命令移交。 */
  playUri(uri: string): string {
    if (!this.ensureAbi()) {
      return this.error;
    }
    try {
      const file = fs.openSync(uri, fs.OpenMode.READ_ONLY);
      const hint = fileName(uri);
      const err: string = ohaudio.playFd(file.fd, hint) as string;
      this.path = hint;
      this.sourceUri = uri;
      this.error = err;
      this.snapshot = null;
      if (err.length === 0) {
        this.registerCurrent(hint, uri);
        this.statusText = '已提交播放命令';
        this.startPolling('playUri');
      } else {
        this.statusText = `无法播放：${err}`;
      }
      this.notify();
      return err;
    } catch (error) {
      this.error = `无法打开音源：${JSON.stringify(error)}`;
      this.statusText = this.error;
      this.notify();
      return this.error;
    }
  }

  pause(): void {
    ohaudio.pause();
    this.refresh();
  }

  resume(): void {
    if (this.path.length === 0) {
      return;
    }
    // 末尾或停止态已无已加载源，重新起播当前项；描述符源重新打开 fd。
    if (this.snapshot === null || this.snapshot.atEof) {
      if (this.sourceUri.length > 0) {
        this.playUri(this.sourceUri);
      } else {
        this.play(this.path);
      }
      return;
    }
    ohaudio.resume();
    this.startPolling('resume');
  }

  next(): void {
    if (this.playlist.length === 0) {
      return;
    }
    const nextIndex = this.currentIndex >= 0 ? (this.currentIndex + 1) % this.playlist.length : 0;
    this.playQueueItem(nextIndex);
  }

  playQueueItem(index: number): void {
    if (index < 0 || index >= this.playlist.length) {
      return;
    }
    const key = this.playlist[index];
    if (key.startsWith('file://') || key.startsWith('content://') || key.startsWith('datashare://')) {
      this.playUri(key);
    } else {
      this.play(key);
    }
  }

  stop(): void {
    ohaudio.stop();
    this.stopPolling('stop');
    this.statusText = '已停止';
    this.detailText = '';
    this.snapshot = null;
    this.notify();
  }

  /** 页面不可见时停止轮询；播放由原生层继续。 */
  suspendPolling(): void {
    this.stopPolling('页面隐藏');
  }

  /** 页面重新可见时恢复轮询（仅在仍有活动播放时）。 */
  resumePolling(): void {
    if (this.snapshot !== null && !this.snapshot.atEof && this.error.length === 0) {
      this.startPolling('页面恢复');
    }
  }

  private refresh = (): void => {
    const raw: PlaybackSnapshot | number = ohaudio.snapshot() as PlaybackSnapshot | number;
    if (typeof raw === 'number') {
      this.detailText = `快照错误：${raw}`;
      this.notify();
      return;
    }
    const current: PlaybackSnapshot = raw as PlaybackSnapshot;
    const snap: PlayerSnapshot = new PlayerSnapshot();
    snap.position = current.position;
    snap.duration = current.duration;
    snap.sampleRate = current.sampleRate;
    snap.channels = current.channels;
    snap.playing = current.playing;
    snap.atEof = current.atEof;
    snap.bitstream = current.bitstream;
    snap.error = current.error === undefined || current.error === null ? '' : String(current.error);
    this.snapshot = snap;
    this.detailText =
      `${snap.position.toFixed(2)} / ${snap.duration.toFixed(2)} 秒 · ` +
      `${snap.sampleRate} Hz / ${snap.channels} 声道 · ` +
      (snap.bitstream ? '原生采样率' : '重采样');
    if (snap.error.length > 0) {
      this.error = snap.error;
      this.statusText = snap.error;
      this.stopPolling('出错');
    } else if (snap.atEof) {
      this.statusText = '播放完成';
      this.stopPolling('播放完成');
      this.advanceNext();
    } else {
      this.statusText = snap.playing ? '正在播放' : '已暂停';
    }
    this.notify();
  };

  private advanceNext(): void {
    if (this.advancing || this.playlist.length === 0) {
      return;
    }
    this.advancing = true;
    const nextIndex = this.currentIndex >= 0 ? (this.currentIndex + 1) % this.playlist.length : 0;
    this.playQueueItem(nextIndex);
    this.advancing = false;
  }

  private startPolling(reason: string): void {
    if (this.timer < 0) {
      this.timer = setInterval(this.refresh, 200);
      console.info(`[tuneux] 轮询启动（${reason}）`);
    }
  }

  private stopPolling(reason: string): void {
    if (this.timer >= 0) {
      clearInterval(this.timer);
      this.timer = -1;
      console.info(`[tuneux] 轮询停止（${reason}）`);
    }
  }
}

function fileName(path: string): string {
  const cut = path.lastIndexOf('/');
  return cut >= 0 ? path.substring(cut + 1) : path;
}
