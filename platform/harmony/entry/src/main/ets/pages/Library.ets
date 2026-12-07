import { Breakpoint, numAt } from '../model/Breakpoint';
import { Theme } from '../model/Theme';
import { PAGE_PADDING, TITLE_SIZE } from '../model/BreakpointTables';

/** 媒体库页的视图页签。 */
const VIEW_TABS: string[] = ['文件夹', '媒体库'];

/**
 * 媒体库页骨架（阶段 1）。职责：文件夹与媒体库双视图、检索。
 * 现状：系统媒体库访问尚未接入；当前唯一可用音源是应用沙盒内文件
 *（阶段 0 验证样本即存放于此）。
 */
@Component
export struct LibraryPage {
  @Prop bp: Breakpoint;
  @State activeTab: string = VIEW_TABS[0];

  build() {
    Column({ space: 12 }) {
      Text('媒体库')
        .fontSize(numAt(this.bp, TITLE_SIZE))
        .fontWeight(FontWeight.Bold)
        .fontColor(Theme.text)
        .width('100%')

      Row({ space: 8 }) {
        ForEach(VIEW_TABS, (tab: string) => {
          Text(tab)
            .fontSize(14)
            .fontColor(this.activeTab === tab ? Theme.accent : Theme.textDim)
            .padding({ left: 12, right: 12, top: 6, bottom: 6 })
            .backgroundColor(Theme.surface)
            .borderRadius(8)
            .onClick(() => {
              this.activeTab = tab;
            })
        }, (tab: string) => tab)
      }
      .width('100%')

      Column({ space: 6 }) {
        Text(this.activeTab === VIEW_TABS[0] ? '文件夹视图尚未接入' : '系统媒体库访问尚未接入')
          .fontSize(15)
          .fontColor(Theme.text)
        Text(this.activeTab === VIEW_TABS[0]
          ? '需接入目录枚举与沙盒外的用户授权目录访问'
          : '需申请媒体读取权限并接入系统媒体库；当前仅支持应用沙盒内文件')
          .fontSize(13)
          .fontColor(Theme.textDim)
          .textAlign(TextAlign.Center)
      }
      .width('100%')
      .layoutWeight(1)
      .justifyContent(FlexAlign.Center)
    }
    .width('100%')
    .height('100%')
    .padding(numAt(this.bp, PAGE_PADDING))
    .backgroundColor(Theme.bg)
  }
}
