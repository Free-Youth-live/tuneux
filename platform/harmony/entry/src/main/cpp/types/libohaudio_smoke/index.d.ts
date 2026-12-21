export interface PlaybackSnapshot {
  position: number;
  duration: number;
  sampleRate: number;
  channels: number;
  playing: boolean;
  atEof: boolean;
  bitstream: boolean;
  error?: string;
}

/** 文件内部标签；缺失的字段为 null，trackNumber 无标签时为 0。 */
export interface ProbeTags {
  title: string | null;
  artist: string | null;
  album: string | null;
  trackNumber: number;
}

declare const ohaudio: {
  play: (path: string) => string;
  playFd: (fd: number, hint: string) => string;
  abi: () => number;
  pause: () => number;
  resume: () => number;
  stop: () => number;
  snapshot: () => PlaybackSnapshot | number;
  fingerprintStart: (path: string) => number;
  fingerprintResult: () => string;
  /** 读取本地路径文件的内部标签；fd 版本的描述符所有权随调用移交原生层。失败返回负数。 */
  probePath: (path: string) => ProbeTags | number;
  probeFd: (fd: number, hint: string) => ProbeTags | number;
};

export default ohaudio;
