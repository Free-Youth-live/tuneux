/**
 * 主题令牌：终端原生配色，尽量贴近 tuneux 桌面版的配色与信息层级
 * （移动端使用平台原生设计语言，再贴近 tuneux 风格）。
 * 全部为中性命名，不含外部产品名。
 */

export class Theme {
  /** 页面底色。 */
  static readonly bg: string = '#101512';
  /** 卡片 / 面板底色。 */
  static readonly surface: string = '#171d1a';
  /** 分隔线。 */
  static readonly line: string = '#243029';
  /** 主文字。 */
  static readonly text: string = '#d5ddd8';
  /** 次要文字。 */
  static readonly textDim: string = '#a0aaa4';
  /** 品牌绿（当前项、强调、进度）。 */
  static readonly accent: string = '#20c878';
  /** 品牌绿上的文字色。 */
  static readonly onAccent: string = '#0b120e';
  /** 次级按钮底色（描边感）。 */
  static readonly control: string = '#222b26';
  /** 错误。 */
  static readonly danger: string = '#e0605a';
  /** 禁用态：底色。 */
  static readonly disabledBg: string = '#181d1a';
  /** 禁用态：文字。 */
  static readonly disabledText: string = '#4f5a54';
  /** 叠加层（弹层遮罩）。 */
  static readonly scrim: string = '#66000000';
}
