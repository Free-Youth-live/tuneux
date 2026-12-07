import { Breakpoint, numAt } from '../model/Breakpoint';
import { Theme } from '../model/Theme';
import { PAGE_PADDING, TITLE_SIZE } from '../model/BreakpointTables';

/**
 * 设置页骨架（阶段 1）。职责：输出与音质、界面与语言、关于。
 * 现状：以下各项均为只读展示，尚无对应的引擎开关或持久化项。
 * 采样率优先跟随音源，声道由设备协商，当前 API 基线使用 S16LE 出口。
 */
@Component
export struct SettingsPage {
  @Prop bp: Breakpoint;

  build() {
    Column({ space: 12 }) {
      Text('设置')
        .fontSize(numAt(this.bp, TITLE_SIZE))
        .fontWeight(FontWeight.Bold)
        .fontColor(Theme.text)
        .width('100%')

      List({ space: 0 }) {
        ListItem() {
          SettingRow({ title: '输出口径', value: '原生采样率优先 / 设备协商声道 / S16LE（只读）' })
        }
        ListItem() {
          SettingRow({ title: '输出切换', value: '尚未提供（需引擎开关）' })
        }
        ListItem() {
          SettingRow({ title: '界面语言', value: '随系统（中文文案为当前唯一目录）' })
        }
        ListItem() {
          SettingRow({ title: '版本', value: '阶段 1 骨架 · 非发布版本' })
        }
      }
      .width('100%')
      .layoutWeight(1)
      .scrollBar(BarState.Off)
      .divider({ strokeWidth: 1, color: Theme.line })
    }
    .width('100%')
    .height('100%')
    .padding(numAt(this.bp, PAGE_PADDING))
    .backgroundColor(Theme.bg)
  }
}

/** 单行设置项：左标题、右取值。独立组件以保证取值区域可正确截断。 */
@Component
struct SettingRow {
  title: string = '';
  value: string = '';

  build() {
    Row({ space: 12 }) {
      Text(this.title)
        .fontSize(15)
        .fontColor(Theme.text)
      Blank()
      Text(this.value)
        .fontSize(13)
        .fontColor(Theme.textDim)
        .maxLines(2)
        .textOverflow({ overflow: TextOverflow.Ellipsis })
        .layoutWeight(1)
        .textAlign(TextAlign.End)
    }
    .width('100%')
    .padding({ top: 14, bottom: 14 })
  }
}
