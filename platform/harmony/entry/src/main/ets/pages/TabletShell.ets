import { display } from '@kit.ArkUI';
import { Breakpoint } from '../model/Breakpoint';
import { Theme } from '../model/Theme';
import { PlayerModel } from '../model/PlayerModel';
import { TButton } from '../components/TButton';
import { BrowsePage } from './Browse';
import { LibraryPage } from './Library';
import { NowPlayingPage } from './NowPlaying';
import { PlaylistPage } from './Playlist';
import { SettingsPage } from './Settings';

/** 文本溢出配置（模块级常量，避免每帧新建对象）。 */
const ELLIPSIS: TextOverflowOptions = { overflow: TextOverflow.Ellipsis };

/** 平板外壳侧栏的导航项。 */
class TabletNavItem {
  page: string;
  label: string;

  constructor(page: string, label: string) {
    this.page = page;
    this.label = label;
  }
}

const TABLET_NAV: TabletNavItem[] = [
  new TabletNavItem('now', '正在播放'),
  new TabletNavItem('browse', '浏览'),
  new TabletNavItem('settings', '设置')
];

/**
 * 平板 / 大折叠横屏外壳（提案 `20261220_004` §五）：骨架与 PC tuneux-max 一致——
 * 顶部曲目条、左面板（封面 / 媒体库）、播放列表、底部功能键栏；一级导航走系统侧栏。
 * 现状：引擎桥尚未暴露频谱与电平，顶条只有曲目信息、底部没有频谱区，待可视化接入后补入；
 * 播放模型暂无上一曲 / 定位 / 音量 / 播放顺序，功能键栏只放已有能力。
 * 页面内容都是本组件的 @State，由 500ms 轮询统一刷新（PlayerModel 字段变更不触发重绘）。
 */
@Component
export struct TabletShell {
  @Prop bp: Breakpoint;
  @ObjectLink player: PlayerModel;
  /** 非空时在内容区上叠一层全屏页面（侧栏入口），空串表示不叠加。 */
  @Link overlayPage: string;
  @Prop samplePath: string = '';
  @Prop flacSamplePath: string = '';
  @State showSideBar: boolean = false;
  @State pane: string = 'cover';
  @State paneWidth: string = '280';
  @State title: string = '';
  @State artist: string = '';
  @State album: string = '';
  @State detailText: string = '';
  @State coverUri: string = '';
  @State timeText: string = '0:00 / 0:00';
  @State progressWidth: string = '0%';
  @State canPause: boolean = false;
  @State canResume: boolean = false;
  @State canStop: boolean = false;
  @State hasQueue: boolean = false;
  private syncTimer: number = -1;

  aboutToAppear(): void {
    // 折叠屏展开态：左面板取半屏，让分界线落在铰链附近（接口只给折叠状态，不给折痕坐标）。
    try {
      if (display.getFoldStatus() === display.FoldStatus.FOLD_STATUS_EXPANDED) {
        this.paneWidth = '50%';
      }
    } catch (err) {
      this.paneWidth = '280';
    }
    this.sync();
    this.syncTimer = setInterval(() => {
      this.sync();
    }, 500);
  }

  aboutToDisappear(): void {
    if (this.syncTimer >= 0) {
      clearInterval(this.syncTimer);
      this.syncTimer = -1;
    }
  }

  /** 把要显示的内容从 player 复制到本组件状态；每次赋值都会触发重绘。 */
  private sync(): void {
    const player = this.player;
    this.title = player.title;
    this.artist = player.artist;
    this.album = player.album;
    this.detailText = player.detailText;
    this.coverUri = player.coverUri;
    const snap = player.snapshot;
    this.timeText = `${clock(snap !== null ? snap.position : 0)} / ${clock(snap !== null ? snap.duration : 0)}`;
    this.progressWidth = `${progressPercent(player)}%`;
    this.canPause = snap !== null && snap.playing;
    this.canResume = player.path.length > 0 && (snap === null || !snap.playing || snap.atEof);
    this.canStop = player.path.length > 0;
    this.hasQueue = player.playlist.length > 0;
  }

  build() {
    SideBarContainer(SideBarContainerType.Embed) {
      Column({ space: 4 }) {
        Text('tuneux-x')
          .fontSize(20)
          .fontWeight(FontWeight.Bold)
          .fontColor(Theme.accent)
          .padding({ left: 16, right: 16, top: 20, bottom: 12 })
          .width('100%')
        ForEach(TABLET_NAV, (item: TabletNavItem) => {
          Text(item.label)
            .fontSize(15)
            .fontColor(Theme.text)
            .padding({ left: 16, right: 16, top: 12, bottom: 12 })
            .width('100%')
            .onClick(() => {
              this.overlayPage = item.page;
              this.showSideBar = false;
            })
        }, (item: TabletNavItem) => item.page)
      }
      .width('100%')
      .height('100%')
      .backgroundColor(Theme.surface)
      .alignItems(HorizontalAlign.Start)

      Stack({ alignContent: Alignment.TopStart }) {
        Column({ space: 0 }) {
          this.topStrip()
          Row({ space: 0 }) {
            this.leftPane()
            Divider()
              .vertical(true)
              .color(Theme.line)
              .height('100%')
            // 播放列表占剩余宽度：自身 width('100%') 直接入 Row 会与左面板固定宽叠加横向溢出。
            Column() {
              Column() {
              PlaylistPage({ bp: 'sm', player: this.player })
            }
            // 播放列表内部是 width('100%')：不包这层会溢出到左面板右侧之外。
            .layoutWeight(1)
            }
            .layoutWeight(1)
            .height('100%')
          }
          .width('100%')
          .layoutWeight(1)
          this.functionBar()
        }
        .width('100%')
        .height('100%')
        .backgroundColor(Theme.bg)

        if (this.overlayPage.length > 0) {
          this.overlayLayer()
        }
      }
      .width('100%')
      .height('100%')
    }
    .sideBarWidth(240)
    .sideBarPosition(SideBarPosition.Start)
    .showSideBar(this.showSideBar)
    .showControlButton(false)
    .onChange((show: boolean) => {
      this.showSideBar = show;
    })
  }

  /** 顶部曲目条：菜单入口 + 标题 / 歌手 / 专辑 / 技术参数。 */
  @Builder
  topStrip() {
    Row({ space: 12 }) {
      Text('菜单')
        .fontSize(14)
        .fontColor(Theme.accent)
        .padding({ left: 12, right: 12, top: 6, bottom: 6 })
        .backgroundColor(Theme.surface)
        .borderRadius(12)
        .onClick(() => {
          this.showSideBar = !this.showSideBar;
        })
      Column({ space: 4 }) {
        Text(this.title.length > 0 ? this.title : '未选择曲目')
          .fontSize(16)
          .fontWeight(FontWeight.Bold)
          .fontColor(Theme.accent)
          .maxLines(1)
          .textOverflow(ELLIPSIS)
        if (this.artist.length > 0) {
          Text(`歌手：${this.artist}`)
            .fontSize(13)
            .fontColor(Theme.text)
            .maxLines(1)
            .textOverflow(ELLIPSIS)
        }
        if (this.album.length > 0) {
          Text(`专辑：${this.album}`)
            .fontSize(13)
            .fontColor(Theme.text)
            .maxLines(1)
            .textOverflow(ELLIPSIS)
        }
        if (this.detailText.length > 0) {
          Text(this.detailText)
            .fontSize(12)
            .fontColor(Theme.textDim)
            .maxLines(1)
            .textOverflow(ELLIPSIS)
        }
      }
      .layoutWeight(1)
      .alignItems(HorizontalAlign.Start)
    }
    .width('100%')
    .padding({ left: 12, right: 16, top: 10, bottom: 10 })
    .backgroundColor(Theme.surface)
    .border({ width: { bottom: 1 }, color: Theme.line })
  }

  /** 左面板：封面 / 媒体库二选一（PC 左面板的封面与浏览器两态）。 */
  @Builder
  leftPane() {
    Column({ space: 8 }) {
      Row({ space: 8 }) {
        this.paneTab('cover', '封面')
        this.paneTab('library', '媒体库')
      }
      .width('100%')
      .padding({ left: 12, right: 12, top: 8 })
      if (this.pane === 'cover') {
        Column() {
          if (this.coverUri.length > 0) {
            Image(this.coverUri)
              .width('100%')
              .aspectRatio(1)
              .objectFit(ImageFit.Contain)
              .backgroundColor(Theme.bg)
              .onError(() => {
                this.player.advanceCoverCandidate();
              })
          } else {
            Column() {
              Text('暂无封面')
                .fontSize(13)
                .fontColor(Theme.textDim)
            }
            .width('100%')
            .aspectRatio(1)
            .backgroundColor(Theme.surface)
            .justifyContent(FlexAlign.Center)
          }
        }
        .width('100%')
        .layoutWeight(1)
        .padding(12)
        .justifyContent(FlexAlign.Center)
        TButton({
          label: '正在播放 / 歌词',
          active: true,
          onTap: () => {
            this.overlayPage = 'now';
          }
        })
      } else {
        LibraryPage({ bp: 'sm' })
      }
    }
    .width(this.paneWidth)
    .height('100%')
    .backgroundColor(Theme.bg)
  }

  @Builder
  paneTab(key: string, label: string) {
    Text(label)
      .fontSize(14)
      .fontColor(this.pane === key ? Theme.onAccent : Theme.textDim)
      .padding({ left: 14, right: 14, top: 6, bottom: 6 })
      .backgroundColor(this.pane === key ? Theme.accent : Theme.surface)
      .borderRadius(14)
      .onClick(() => {
        this.pane = key;
      })
  }

  /** 功能键栏：暂停 / 继续 / 停止 / 下一曲、进度与时间（随播放模型已有能力）。 */
  @Builder
  functionBar() {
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
      TButton({
        label: '下一曲',
        active: this.hasQueue,
        onTap: () => {
          this.player.next();
        }
      })
      Stack({ alignContent: Alignment.Start }) {
        Column()
          .width('100%')
          .height(4)
          .backgroundColor(Theme.line)
          .borderRadius(2)
        Column()
          .width(this.progressWidth)
          .height(4)
          .backgroundColor(Theme.accent)
          .borderRadius(2)
      }
      .layoutWeight(1)
      Text(this.timeText)
        .fontSize(13)
        .fontColor(Theme.textDim)
    }
    .width('100%')
    .padding({ left: 12, right: 16, top: 8, bottom: 8 })
    .backgroundColor(Theme.surface)
    .border({ width: { top: 1 }, color: Theme.line })
  }

  /** 侧栏入口的全屏页面：左上角返回回到外壳。 */
  @Builder
  overlayLayer() {
    Column({ space: 0 }) {
      Row({ space: 12 }) {
        Text('返回')
          .fontSize(14)
          .fontColor(Theme.accent)
          .padding({ left: 12, right: 12, top: 6, bottom: 6 })
          .onClick(() => {
            this.overlayPage = '';
          })
        Blank()
      }
      .width('100%')
      .padding({ left: 4, right: 16, top: 8, bottom: 8 })
      .backgroundColor(Theme.surface)
      .border({ width: { bottom: 1 }, color: Theme.line })
      if (this.overlayPage === 'now') {
        NowPlayingPage({ bp: this.bp, player: this.player })
      } else if (this.overlayPage === 'browse') {
        BrowsePage({
          bp: this.bp,
          player: this.player,
          initialPath: this.samplePath,
          flacSamplePath: this.flacSamplePath
        })
      } else {
        SettingsPage({ bp: this.bp })
      }
    }
    .width('100%')
    .height('100%')
    .backgroundColor(Theme.bg)
  }
}

function clock(secs: number): string {
  const total: number = Math.floor(secs > 0 ? secs : 0);
  const minutes: number = Math.floor(total / 60);
  const seconds: number = total % 60;
  return `${minutes}:${seconds < 10 ? '0' : ''}${seconds}`;
}

function progressPercent(player: PlayerModel): number {
  const snap = player.snapshot;
  if (snap === null || snap.duration <= 0 || snap.position <= 0) {
    return 0;
  }
  const percent: number = (snap.position / snap.duration) * 100;
  return Math.min(100, Math.max(0, percent));
}
