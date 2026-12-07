import { AbilityConstant, UIAbility, Want } from '@kit.AbilityKit';
import { hilog } from '@kit.PerformanceAnalysisKit';
import { window } from '@kit.ArkUI';
import { BusinessError } from '@kit.BasicServicesKit';

/** 状态栏文字与图标色（应用为深色主题，取浅色）。 */
const STATUS_BAR_CONTENT: string = '#D5DDD8';

export default class EntryAbility extends UIAbility {
  onCreate(want: Want, launchParam: AbilityConstant.LaunchParam): void {
    hilog.info(0x0000, 'tuneux', 'Ability onCreate');
  }

  onWindowStageCreate(windowStage: window.WindowStage): void {
    hilog.info(0x0000, 'tuneux', 'onWindowStageCreate');
    windowStage.loadContent('pages/Index', (err) => {
      if (err.code) {
        hilog.error(0x0000, 'tuneux', 'Failed to load content: %{public}s', JSON.stringify(err));
        return;
      }
      hilog.info(0x0000, 'tuneux', 'Content loaded');
      this.applyWindowTheme(windowStage);
    });
  }

  /**
   * 内容加载生效后设置状态栏。页面底色由各页面的 Theme.bg 提供；
   * 窗口级底色接口不适用于当前声明的 phone/tablet 设备，不调用。
   * 同步接口可能抛异常，此处兜住并记日志，不让其影响启动。
   */
  private applyWindowTheme(windowStage: window.WindowStage): void {
    try {
      const mainWindow: window.Window = windowStage.getMainWindowSync();
      const props: window.SystemBarProperties = { statusBarContentColor: STATUS_BAR_CONTENT };
      mainWindow.setWindowSystemBarProperties(props).catch((barErr: BusinessError) => {
        hilog.warn(0x0000, 'tuneux', 'setWindowSystemBarProperties failed: %{public}s', barErr.message);
      });
    } catch (error) {
      const err = error as BusinessError;
      hilog.warn(0x0000, 'tuneux', 'applyWindowTheme failed: %{public}s', err.message);
    }
  }
}
