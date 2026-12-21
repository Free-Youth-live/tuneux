import { Breakpoint, BREAKPOINT_VALUES, breakpointForWidth, navAtSide, tabletLandscape } from '../model/Breakpoint';
import { Theme } from '../model/Theme';
import { PlayerModel } from '../model/PlayerModel';
import { NowPlayingPage } from './NowPlaying';
import { PlaylistPage } from './Playlist';
import { LibraryPage } from './Library';
import { BrowsePage } from './Browse';
import { SettingsPage } from './Settings';
import { TabletShell } from './TabletShell';
import { BusinessError } from '@kit.BasicServicesKit';
import { common } from '@kit.AbilityKit';
import fs from '@ohos.file.fs';
import { hilog } from '@kit.PerformanceAnalysisKit';

/** 一级导航项；顺序即窄屏底部 / 宽屏侧栏的排列顺序。 */
const TABS: string[] = ['正在播放', '浏览', '播放列表', '媒体库', '设置'];

/** 窄屏底部导航高度（vp）。 */
const BOTTOM_BAR_HEIGHT: number = 56;

/** 分隔线粗细（vp）。 */
const HAIRLINE: number = 1;

/** 文本左右内边距（vp）。 */
const TEXT_INSET: number = 8;

/** 宽屏导航项内边距（vp）。 */
const SIDE_ITEM_INSET: number = 12;

/** 宽屏导航项水平内边距（vp）。 */
const SIDE_ITEM_HINSET: number = 16;

/**
 * 应用外壳（阶段 1）：断点驱动的响应式框架。
 * 窄屏（xs–md）：内容占满，一级导航在底部。
 * 宽屏（lg–xl）：一级导航占左侧 2 列，内容占其余列。
 * 平板与大折叠横屏（横向、短边 ≥600vp、宽 ≥700vp）：改用与 PC 同骨架的平板外壳（TabletShell）。
 * 断点取自窗口宽度而非设备类型，折叠、分屏、自由多窗均随宽度切换。
 */
@Entry
@Component
struct Index {
  @State bp: Breakpoint = 'sm';
  @State selected: number = 0;
  @State samplePath: string = '';
  /** 随包 FLAC 样本释放后的沙盒路径（空表示未就位）。 */
  @State flacSamplePath: string = '';
  /** 必须是装饰过的观察属性，才能作为子组件 @ObjectLink 的数据源。 */
  @State player: PlayerModel = new PlayerModel();
  /** 内容区尺寸（vp），用于平板 / 大折叠横屏判定。 */
  @State areaW: number = 0;
  @State areaH: number = 0;
  /** 平板外壳上叠加的全屏页面（侧栏入口）；空串表示不叠加。 */
  @State tabletOverlay: string = '';

  aboutToAppear(): void {
    this.prepareSample();
  }

  aboutToDisappear(): void {
    this.player.stop();
  }

  /** 页面隐藏：停轮询；后台播放能力未接入，此处不声称可后台续播。 */
  onPageHide(): void {
    this.player.suspendPolling();
  }

  onPageShow(): void {
    this.player.resumePolling();
  }

  /** 把随包验证样本释放到应用沙盒，供「浏览」页直接播放。
   *  WAV 为阶段 0 样本；FLAC 为真实编码器产出的 16 位 / 44.1kHz 立体声文件，
   *  用于跨端解码指纹对拍与真实播放验证。
   *  FLAC 以**中文文件名**释放：随包资源名必须为 ASCII，但释放到沙盒后的名字可以是
   *  任意的。中文路径经 Node-API → Rust 传递是否无损需要实测，故让样本本身就带中文路径，
   *  使每次指纹校验同时覆盖这一点（预期值与 ASCII 文件名时相同）。 */
  private async prepareSample(): Promise<void> {
    const context: common.UIAbilityContext =
      this.getUIContext().getHostContext() as common.UIAbilityContext;
    this.player.enableLog(`${context.filesDir}/logs/tuneux-x.log`);
    this.samplePath = await this.releaseRawFile(context, 'tuneux-stage0.wav', 'tuneux-stage0.wav');
    this.flacSamplePath =
      await this.releaseRawFile(context, 'tuneux-flac-16-44.flac', '测试样本 - 无损 16位 44.1kHz.flac');
  }

  /** 把单个随包文件释放到沙盒（已存在则跳过），返回其路径；失败返回空串。
   *  rawName 为随包资源名（ASCII），sandboxName 为释放后的文件名（可含中文）。 */
  private async releaseRawFile(
    context: common.UIAbilityContext,
    rawName: string,
    sandboxName: string
  ): Promise<string> {
    const path: string = `${context.filesDir}/${sandboxName}`;
    try {
      if (!fs.accessSync(path)) {
        const data: Uint8Array = await context.resourceManager.getRawFileContent(rawName);
        const file: fs.File = fs.openSync(path, fs.OpenMode.READ_WRITE | fs.OpenMode.CREATE);
        fs.writeSync(file.fd, data.buffer);
        fs.closeSync(file);
      }
      return path;
    } catch (error) {
      const err = error as BusinessError;
      console.warn(`[tuneux] 样本释放失败 ${rawName}：${err.code} ${err.message}`);
      return '';
    }
  }

  @Builder
  navItem(index: number) {
    Text(TABS[index])
      .fontSize(navAtSide(this.bp) ? 15 : 12)
      .fontColor(this.selected === index ? Theme.accent : Theme.textDim)
      .fontWeight(this.selected === index ? FontWeight.Bold : FontWeight.Normal)
      .padding(navAtSide(this.bp)
        ? {
            left: SIDE_ITEM_HINSET,
            right: SIDE_ITEM_HINSET,
            top: SIDE_ITEM_INSET,
            bottom: SIDE_ITEM_INSET
          }
        : { left: TEXT_INSET, right: TEXT_INSET, top: TEXT_INSET, bottom: TEXT_INSET })
      .onClick(() => {
        this.selected = index;
      })
  }

  @Builder
  content() {
    if (this.selected === 0) {
      NowPlayingPage({ bp: this.bp, player: this.player })
    } else if (this.selected === 1) {
      BrowsePage({ bp: this.bp, player: this.player, initialPath: this.samplePath, flacSamplePath: this.flacSamplePath })
    } else if (this.selected === 2) {
      PlaylistPage({ bp: this.bp, player: this.player })
    } else if (this.selected === 3) {
      LibraryPage({ bp: this.bp })
    } else {
      SettingsPage({ bp: this.bp })
    }
  }

  @Builder
  sideNavigation() {
    Column({ space: 4 }) {
      Text('tuneux')
        .fontSize(20)
        .fontWeight(FontWeight.Bold)
        .fontColor(Theme.accent)
        .padding({ left: SIDE_ITEM_HINSET, right: SIDE_ITEM_HINSET, top: SIDE_ITEM_HINSET, bottom: SIDE_ITEM_INSET })
        .width('100%')
      ForEach(TABS, (tab: string, index: number) => {
        this.navItem(index)
      }, (tab: string) => tab)
    }
    .width('100%')
    .height('100%')
    .backgroundColor(Theme.surface)
    .alignItems(HorizontalAlign.Start)
  }

  @Builder
  bottomNavigation() {
    Row({ space: 0 }) {
      ForEach(TABS, (tab: string, index: number) => {
        Column() {
          this.navItem(index)
        }
        .layoutWeight(1)
        .justifyContent(FlexAlign.Center)
      }, (tab: string) => tab)
    }
    .width('100%')
    .height(BOTTOM_BAR_HEIGHT)
    .backgroundColor(Theme.surface)
  }

  build() {
    Stack() {
      if (tabletLandscape(this.areaW, this.areaH)) {
        // 平板与大折叠横屏（提案 `20261220_004` §四）：PC 同骨架外壳；其余形态走原有断点外壳。
        TabletShell({
          bp: this.bp,
          player: this.player,
          overlayPage: $tabletOverlay,
          samplePath: this.samplePath,
          flacSamplePath: this.flacSamplePath
        })
      } else {
        this.phoneShell()
      }
    }
    .width('100%')
    .height('100%')
    .backgroundColor(Theme.bg)
    .onAreaChange((_oldValue: Area, newValue: Area) => {
      this.areaW = Number(newValue.width);
      this.areaH = Number(newValue.height);
      // 断点按窗口宽度同步：平板外壳不挂 GridRow，onBreakpointChange 不会触发。
      this.bp = breakpointForWidth(this.areaW);
    })
  }

  /** 手机 / 竖屏的断点外壳：窄屏底部导航，宽屏左侧导航。 */
  @Builder
  phoneShell() {
    GridRow({ columns: 12, breakpoints: { value: BREAKPOINT_VALUES } }) {
      // 左列：宽屏为侧边导航；窄屏不占列（span 为 0）并隐藏。
      GridCol({ span: { xs: 0, sm: 0, md: 0, lg: 2, xl: 2 } }) {
        this.sideNavigation()
      }
      .height('100%')
      .visibility(navAtSide(this.bp) ? Visibility.Visible : Visibility.None)

      // 右列：内容区；窄屏时下方为底部导航。
      GridCol({ span: { xs: 12, sm: 12, md: 12, lg: 10, xl: 10 } }) {
        Column({ space: 0 }) {
          Column() {
            this.content()
          }
          .width('100%')
          .layoutWeight(1)

          if (!navAtSide(this.bp)) {
            Column()
              .width('100%')
              .height(HAIRLINE)
              .backgroundColor(Theme.line)
            this.bottomNavigation()
          }
        }
        .width('100%')
        .height('100%')
      }
      .height('100%')
    }
    .width('100%')
    .height('100%')
    .onBreakpointChange((bp: string) => {
      hilog.info(0x0000, 'tuneux', 'breakpoint=%{public}s', bp);
      this.bp = bp as Breakpoint;
    })
    .backgroundColor(Theme.bg)
  }
}
