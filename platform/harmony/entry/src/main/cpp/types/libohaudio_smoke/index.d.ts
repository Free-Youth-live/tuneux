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
};

export default ohaudio;
