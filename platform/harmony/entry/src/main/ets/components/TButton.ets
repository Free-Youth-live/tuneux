import { Theme } from '../model/Theme';

/**
 * 主题按钮：统一品牌色 / 次级 / 禁用三态，供各页复用。
 * primary：品牌绿底深色字（主操作）；非 primary：面板色底浅字（次操作）。
 * 禁用时外观明显弱化且不响应点击。
 * 注：属性名用 active 而非 enabled——后者与组件内置的 enabled() 方法重名。
 */
@Component
export struct TButton {
  label: string = '';
  primary: boolean = false;
  @Prop active: boolean = true;
  wide: boolean = false;
  onTap: () => void = () => {};

  build() {
    Button(this.label)
      .enabled(this.active)
      .type(ButtonType.Capsule)
      .width(this.wide ? '100%' : undefined)
      .fontSize(15)
      .fontWeight(this.primary ? FontWeight.Medium : FontWeight.Normal)
      .fontColor(this.resolvedText())
      .backgroundColor(this.resolvedBg())
      .onClick(() => {
        if (this.active) {
          this.onTap();
        }
      })
  }

  private resolvedBg(): string {
    if (!this.active) {
      return Theme.disabledBg;
    }
    return this.primary ? Theme.accent : Theme.control;
  }

  private resolvedText(): string {
    if (!this.active) {
      return Theme.disabledText;
    }
    return this.primary ? Theme.onAccent : Theme.text;
  }
}
