import ohaudio, { PlaybackSnapshot, ProbeTags } from 'libohaudio_smoke.so';
import fs from '@ohos.file.fs';
import fileUri from '@ohos.file.fileuri';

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
  /** 与 playlist 逐项对应的显示标题（加入队列时已探测的内部标签；无标签为去扩展名的文件名）。 */
  playlistTitles: string[] = [];
  currentIndex: number = -1;
  statusText: string = '未播放';
  detailText: string = '';
  /** 文件夹封面 URI；空串表示未找到，内嵌封面桥尚未接入。 */
  coverUri: string = '';
  /** 当前曲目标题：文件内部标签优先，缺失时回退去扩展名的文件名。 */
  title: string = '';
  /** 文件内部标签的艺人 / 专辑 / 曲号；无标签时留空，不以文件名或目录名顶替。 */
  artist: string = '';
  album: string = '';
  trackNumber: number = 0;
  /** 当前引擎快照；停止后为空。 */
  snapshot: PlayerSnapshot | null = null;
  /** 最近一次错误；空串表示无。 */
  error: string = '';
  private coverGeneration: number = 0;
  private coverCandidates: string[] = [];
  private coverCandidateIndex: number = 0;
  private timer: number = -1;
  private advancing: boolean = false;
  private abiChecked: boolean = false;
  /** 状态变化通知，由界面层注册（轮询或封面加载完成后调用）。 */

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
      this.playlistTitles.push(this.title);
    }
    this.currentIndex = this.playlist.indexOf(key);
    if (this.currentIndex >= 0 && this.title.length > 0) {
      this.playlistTitles[this.currentIndex] = this.title;
    }
  }

  /** 启用应用沙盒内的滚动诊断日志；失败不影响播放。 */
  enableLog(path: string): void {
    ohaudio.enableLog(path);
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
    this.updateCover(path);
    this.applyTags(ohaudio.probePath(path) as ProbeTags | number, fileName(path));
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

  /** 系统文件选择器 URI → 独立 fd → 内核；仅受理成功时由内核接管，失败路径本地关闭防泄漏。 */
  playUri(uri: string): string {
    if (!this.ensureAbi()) {
      return this.error;
    }
    let file: fs.File | null = null;
    let handedOver: boolean = false;
    try {
      file = fs.openSync(uri, fs.OpenMode.READ_ONLY);
      const hint = fileName(uri);
      const err: string = ohaudio.playFd(file.fd, hint) as string;
      if (err.length === 0) {
        handedOver = true;
      }
      this.path = hint;
      this.sourceUri = uri;
      this.error = err;
      this.snapshot = null;
      this.updateCover(uri);
      this.applyTags(probeUriTags(uri, hint), hint);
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
    } finally {
      if (file !== null && !handedOver) {
        try {
          fs.closeSync(file);
        } catch (_) {}
      }
    }
  }

  private updateCover(source: string): void {
    this.coverGeneration += 1;
    const ticket: number = this.coverGeneration;
    this.coverCandidates = [];
    this.coverCandidateIndex = 0;
    this.coverUri = '';
    try {
      const audioUri: fileUri.FileUri = new fileUri.FileUri(source);
      const directoryUri: string = audioUri.getFullDirectoryUri();
      const folder: string = new fileUri.FileUri(directoryUri).name;
      fs.listFile(directoryUri).then((names: string[]) => {
        if (ticket !== this.coverGeneration) {
          return;
        }
        const selected: string[] = selectFolderCovers(names, folder, this.album);
        const separator: string = directoryUri.endsWith('/') ? '' : '/';
        this.coverCandidates = selected.map(
          (name: string): string => `${directoryUri}${separator}${encodeURIComponent(name)}`,
        );
        this.coverCandidateIndex = 0;
        this.coverUri = this.coverCandidates.length > 0 ? this.coverCandidates[0] : '';
        this.notify();
      }).catch(() => {});
    } catch (_) {}
  }

  /** 当前文件夹封面解码失败时切换到下一张候选；全部失败后清空。 */
  advanceCoverCandidate(): void {
    const nextIndex: number = this.coverCandidateIndex + 1;
    if (nextIndex < this.coverCandidates.length) {
      this.coverCandidateIndex = nextIndex;
      this.coverUri = this.coverCandidates[nextIndex];
    } else {
      this.coverCandidates = [];
      this.coverCandidateIndex = 0;
      this.coverUri = '';
    }
    this.notify();
  }

  /** 以文件内部标签更新显示信息：标题缺失时回退去扩展名的文件名，其余缺失留空。 */
  private applyTags(raw: ProbeTags | number, fallbackName: string): void {
    const tags: ProbeTags | null = typeof raw === 'number' ? null : raw;
    this.title = cleanTag(tags?.title) || baseName(fallbackName);
    this.artist = cleanTag(tags?.artist);
    this.album = cleanTag(tags?.album);
    this.trackNumber = tags?.trackNumber ?? 0;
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
    this.title = '';
    this.artist = '';
    this.album = '';
    this.trackNumber = 0;
    this.detailText = '';
    this.snapshot = null;
    this.coverGeneration += 1;
    this.coverCandidates = [];
    this.coverCandidateIndex = 0;
    this.coverUri = '';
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


/** 标签文本去首尾空白；原生未返回该标签（null）按缺失处理。 */
function cleanTag(value: string | null | undefined): string {
  return value === null || value === undefined ? '' : value.trim();
}

/** 去掉末尾的文件扩展名（扩展名不超过 4 个字符才视为扩展名，与桌面各端的 file_stem 口径一致）。 */
function baseName(name: string): string {
  const dot: number = name.lastIndexOf('.');
  return dot > 0 && dot >= name.length - 5 ? name.substring(0, dot) : name;
}

/** 另开一个只读句柄探测内部标签；该句柄的所有权随调用移交原生层，调用未能发出时本地关闭。 */
function probeUriTags(uri: string, hint: string): ProbeTags | number {
  try {
    const probeFile: fs.File = fs.openSync(uri, fs.OpenMode.READ_ONLY);
    let handedOver: boolean = false;
    try {
      const raw: ProbeTags | number = ohaudio.probeFd(probeFile.fd, hint) as ProbeTags | number;
      handedOver = true;
      return raw;
    } finally {
      if (!handedOver) {
        try {
          fs.closeSync(probeFile);
        } catch (_) {}
      }
    }
  } catch (_) {
    return -1;
  }
}

function selectFolderCovers(names: string[], folder: string, album: string | null | undefined): string[] {
  const stems: string[] = ['cover', 'folder', 'front', 'album'];
  const extensions: string[] = ['jpg', 'jpeg', 'png', 'bmp'];
  const candidates: string[] = names
    .filter((name: string) => extensions.includes(coverExtension(name)))
    .sort((left: string, right: string) => left.toLowerCase().localeCompare(right.toLowerCase()));
  const selected: string[] = [];
  const pushUnique = (value: string): void => {
    if (!selected.includes(value)) {
      selected.push(value);
    }
  };
  for (const stem of stems) {
    for (const ext of extensions) {
      const expected: string = `${stem}.${ext}`;
      const match: string | undefined = candidates.find((name: string) => name.toLowerCase() === expected);
      if (match !== undefined) {
        pushUnique(match);
      }
    }
  }
  const normalized: string = normalizeCoverName(folder);
  const aliases: string[] = [];
  const albumAlias: string = normalizeCoverName(album ?? '');
  if (albumAlias.length > 0) {
    aliases.push(albumAlias);
  }
  if (normalized.length > 0) {
    const leading: boolean = normalized.length > 4 && /^[0-9]{4}/.test(normalized);
    const trailing: boolean = normalized.length > 4 && /[0-9]{4}$/.test(normalized);
    if (leading) {
      aliases.push(normalized.substring(4));
    }
    if (trailing) {
      aliases.push(normalized.substring(0, normalized.length - 4));
    }
    if (leading && trailing && normalized.length > 8) {
      aliases.push(normalized.substring(4, normalized.length - 4));
    }
    aliases.push(normalized);
  }
  for (const alias of aliases) {
    for (const ext of extensions) {
      const match: string | undefined = candidates.find((name: string) =>
        coverExtension(name) === ext && normalizeCoverName(coverStem(name)) === alias);
      if (match !== undefined) {
        pushUnique(match);
      }
    }
  }
  return selected;
}

function normalizeCoverName(value: string): string {
  return value.toLowerCase().replace(/[^\p{L}\p{N}]/gu, '');
}

function coverStem(name: string): string {
  const dot: number = name.lastIndexOf('.');
  return dot >= 0 ? name.substring(0, dot) : name;
}

function coverExtension(name: string): string {
  const dot: number = name.lastIndexOf('.');
  return dot >= 0 ? name.substring(dot + 1).toLowerCase() : '';
}
