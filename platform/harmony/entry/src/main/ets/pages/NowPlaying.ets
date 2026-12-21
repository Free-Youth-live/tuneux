import { Breakpoint, numAt } from '../model/Breakpoint';
import { Theme } from '../model/Theme';
import { PlayerModel } from '../model/PlayerModel';
import { NOW_TITLE_SIZE, PAGE_PADDING } from '../model/BreakpointTables';
import { TButton } from '../components/TButton';

/** 文本溢出配置（模块级常量，避免每帧新建对象）。 */
const ELLIPSIS: TextOverflowOptions = { overflow: TextOverflow.Ellipsis };

/**
 * 正在播放页（阶段 1）。职责：播放控制、进度与技术参数。
 * 频谱与歌词尚未接入：引擎快照暂不含频谱数据，歌词解析在内核侧而桥接未暴露。
 * 进度条宽度由 @State 驱动：PlayerModel 每次轮询后回调写入，其余文本由 @ObjectLink 直接读取。
 */
@Component
export struct NowPlayingPage {
  @Prop bp: Breakpoint;
  @ObjectLink player: PlayerModel;
  /**
   * 页面上显示的全部内容都是本组件自己的 @State，由轮询回调统一刷新。
   * 不能在 build 里直接读 player 的字段：PlayerModel 的字段是普通属性，
   * @ObjectLink 只跟踪「对象被替换」，字段改了不会触发重绘——
   * 这正是此前「时间不动、切页后才更新」的原因（切页会重建组件并重读一次）。
   */
  @State progressWidth: string = '0%';
  @State statusText: string = '';
  @State detailText: string = '';
  @State coverUri: string = '';
  @State hasError: boolean = false;
  @State canPause: boolean = false;
  @State canResume: boolean = false;
  @State canStop: boolean = false;
  @State barHeight: number = 3;
  @State fullRadius: number = 2;
  @State title: string = '';
  @State artist: string = '';
  @State album: string = '';
  @State trackNumber: number = 0;

  aboutToAppear(): void {
    this.player.onChange = (): void => {
      this.syncFromPlayer();
    };
    this.syncFromPlayer();
  }

  aboutToDisappear(): void {
    this.player.onChange = (): void => {};
  }

  /** 把要显示的内容从 player 复制到本组件状态；每次赋值都会触发重绘。 */
  private syncFromPlayer(): void {
    const snap = this.player.snapshot;
    this.progressWidth = `${progressPercent(this.player)}%`;
    this.statusText = this.player.statusText;
    this.detailText = this.player.detailText;
    this.coverUri = this.player.coverUri;
    this.title = this.player.title;
    this.artist = this.player.artist;
    this.album = this.player.album;
    this.trackNumber = this.player.trackNumber;
    this.hasError = this.player.error.length > 0;
    this.canPause = snap !== null && snap.playing;
    this.canResume = this.player.path.length > 0 && (snap === null || !snap.playing || snap.atEof);
    this.canStop = this.player.path.length > 0;
  }

  build() {
    Column({ space: 16 }) {
      if (this.coverUri.length > 0) {
        Image(this.coverUri)
          .width('100%')
          .height(220)
          .objectFit(ImageFit.Contain)
          .backgroundColor(Theme.bg)
          .onError(() => {
            this.player.advanceCoverCandidate();
          })
      }
      // 无封面时保留曲名区；内嵌封面桥尚未接入。
      Column({ space: 6 }) {
        Text(this.title.length > 0
          ? this.title
          : (this.player.path.length > 0 ? fileName(this.player.path) : '未选择曲目'))
          .fontSize(numAt(this.bp, NOW_TITLE_SIZE))
          .fontWeight(FontWeight.Bold)
          .fontColor(Theme.text)
          .maxLines(2)
          .textOverflow(ELLIPSIS)
        // 艺人 / 专辑 / 曲号只来自文件内部标签，缺失时不显示，不以文件名或目录名顶替。
        if (this.artist.length > 0) {
          Text(this.artist)
            .fontSize(14)
            .fontColor(Theme.text)
        }
        if (this.album.length > 0) {
          Text(this.album)
            .fontSize(13)
            .fontColor(Theme.textDim)
        }
        if (this.trackNumber > 0) {
          Text(`曲目 ${this.trackNumber}`)
            .fontSize(12)
            .fontColor(Theme.textDim)
        }
        Text(this.statusText)
          .fontSize(14)
          .fontColor(this.hasError ? Theme.danger : Theme.textDim)
      }
      .width('100%')

      // 进度：按快照比例绘制，无快照时为 0。
      Stack({ alignContent: Alignment.Start }) {
        Column()
          .width('100%')
          .height(this.barHeight)
          .backgroundColor(Theme.line)
          .borderRadius(this.fullRadius)
        Column()
          .width(this.progressWidth)
          .height(this.barHeight)
          .backgroundColor(Theme.accent)
          .borderRadius(this.fullRadius)
      }
      .width('100%')

      Text(this.detailText.length > 0 ? this.detailText : '暂无播放信息')
        .fontSize(13)
        .fontColor(Theme.textDim)
        .width('100%')

      Row({ space: 12 }) {
        TButton({
          label: '暂停',
          active: this.canPause,
          onTap: () => {
            this.player.pause();
          }
        })
        TButton({
          label: '继续',
          primary: true,
          active: this.canResume,
          onTap: () => {
            this.player.resume();
          }
        })
        TButton({
          label: '停止',
          active: this.canStop,
          onTap: () => {
            this.player.stop();
          }
        })
      }
    }
    .width('100%')
    .layoutWeight(1)
    .padding(numAt(this.bp, PAGE_PADDING))
    .justifyContent(FlexAlign.Center)
    .backgroundColor(Theme.bg)
  }
}

function progressPercent(player: PlayerModel): number {
  const snap = player.snapshot;
  if (snap === null || snap.duration <= 0 || snap.position <= 0) {
    return 0;
  }
  const percent = (snap.position / snap.duration) * 100;
  return Math.min(100, Math.max(0, percent));
}

function fileName(path: string): string {
  const cut = path.lastIndexOf('/');
  return cut >= 0 ? path.substring(cut + 1) : path;
}
