import { Breakpoint, numAt } from '../model/Breakpoint';
import { Theme } from '../model/Theme';
import { PlayerModel } from '../model/PlayerModel';
import { PAGE_PADDING, TITLE_SIZE } from '../model/BreakpointTables';
import { TButton } from '../components/TButton';
import { picker } from '@kit.CoreFileKit';
import { common } from '@kit.AbilityKit';
import ohaudio from 'libohaudio_smoke.so';

/** 轮询指纹结果的间隔（毫秒）。 */
const FP_POLL_MS: number = 200;

/**
 * 浏览页（阶段 1）。职责：选择音源并播放，以及跨端解码指纹校验。
 *
 * 支持两条音源路径：应用可读的绝对路径，以及系统文件选择器返回的 URI。
 * URI 经 fs.open 取得独立描述符后交给内核；重播时重新打开，避免重复移交 fd。
 *
 * 指纹校验调用内核的离线解码（不经引擎与输出），用于与桌面端参照值比对。
 */
@Component
export struct BrowsePage {
  @Prop bp: Breakpoint;
  @ObjectLink player: PlayerModel;
  /** 随包 WAV 样本路径；为空表示未就位。 */
  @Prop initialPath: string = '';
  /** 随包 FLAC 样本路径；为空表示未就位。 */
  @Prop flacSamplePath: string = '';
  @State chosenPath: string = '';
  @State message: string = '';
  @State fpStatus: string = '';
  private initialized: boolean = false;
  private fpTimer: number = -1;

  aboutToAppear(): void {
    if (!this.initialized) {
      this.chosenPath = this.initialPath;
      this.initialized = true;
    }
  }

  aboutToDisappear(): void {
    this.stopFpPolling();
  }

  private async chooseAndPlay(): Promise<void> {
    try {
      const context: common.UIAbilityContext =
        this.getUIContext().getHostContext() as common.UIAbilityContext;
      const viewPicker = new picker.DocumentViewPicker(context);
      const uris = await viewPicker.select({ maxSelectNumber: 1 });
      if (uris.length === 0) {
        return;
      }
      this.chosenPath = uris[0];
      this.message = this.player.playUri(uris[0]);
    } catch (error) {
      this.message = `选择音源失败：${JSON.stringify(error)}`;
    }
  }

  /** 对指定文件启动后台指纹计算，非空结果到达后停止轮询。 */
  private startFingerprint(path: string): void {
    const code: number = ohaudio.fingerprintStart(path) as number;
    if (code !== 0) {
      this.fpStatus = `无法开始校验：${code}`;
      return;
    }
    this.fpStatus = '正在后台解码校验…';
    this.stopFpPolling();
    this.fpTimer = setInterval(() => {
      const result: string = ohaudio.fingerprintResult() as string;
      if (result.length > 0) {
        this.stopFpPolling();
        this.fpStatus = result;
      }
    }, FP_POLL_MS);
  }

  private stopFpPolling(): void {
    if (this.fpTimer >= 0) {
      clearInterval(this.fpTimer);
      this.fpTimer = -1;
    }
  }

  build() {
    Column({ space: 12 }) {
      Text('浏览')
        .fontSize(numAt(this.bp, TITLE_SIZE))
        .fontWeight(FontWeight.Bold)
        .fontColor(Theme.text)
        .width('100%')

      Text('可从系统文件选择器选曲，或输入应用可读的绝对路径播放。')
        .fontSize(13)
        .fontColor(Theme.textDim)
        .width('100%')

      TButton({
        label: '选择音频文件',
        primary: true,
        wide: true,
        onTap: () => {
          this.chooseAndPlay();
        }
      })

      if (this.flacSamplePath.length > 0) {
        Row({ space: 12 }) {
          TButton({
            label: '播放 FLAC 样本',
            primary: true,
            onTap: () => {
              this.chosenPath = this.flacSamplePath;
              this.message = this.player.play(this.flacSamplePath);
            }
          })
          TButton({
            label: '校验 FLAC 指纹',
            onTap: () => {
              this.chosenPath = this.flacSamplePath;
              this.startFingerprint(this.flacSamplePath);
            }
          })
        }
        .width('100%')
      }

      TextInput({ text: this.chosenPath, placeholder: '应用可读的音频文件绝对路径' })
        .width('100%')
        .fontColor(Theme.text)
        .onChange((value: string) => {
          this.chosenPath = value;
          this.message = '';
        })

      TButton({
        label: '播放',
        wide: true,
        active: this.chosenPath.trim().length > 0,
        onTap: () => {
          this.message = this.player.play(this.chosenPath.trim());
        }
      })

      // 对输入框中的任意路径做指纹校验：与样本按钮解耦，换文件不必改代码。
      TButton({
        label: '校验输入框路径的指纹',
        wide: true,
        active: this.chosenPath.trim().length > 0,
        onTap: () => {
          this.message = '';
          this.startFingerprint(this.chosenPath.trim());
        }
      })

      if (this.message.length > 0) {
        Text(this.message)
          .fontSize(13)
          .fontColor(Theme.danger)
          .width('100%')
      }

      // 指纹是验证信息，需完整可见且便于抄录，不截断。
      if (this.fpStatus.length > 0) {
        Text(this.fpStatus)
          .fontSize(13)
          .fontColor(Theme.accent)
          .copyOption(CopyOptions.LocalDevice)
          .width('100%')
      }
    }
    .width('100%')
    .height('100%')
    .padding(numAt(this.bp, PAGE_PADDING))
    .backgroundColor(Theme.bg)
  }
}
