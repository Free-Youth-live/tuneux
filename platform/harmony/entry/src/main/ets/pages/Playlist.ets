import { Breakpoint, isWide, numAt, strAt } from '../model/Breakpoint';
import { Theme } from '../model/Theme';
import { PlayerModel } from '../model/PlayerModel';
import { LANE_LABEL, LIST_LANES, PAGE_PADDING, TITLE_SIZE } from '../model/BreakpointTables';

/** 播放列表页：与正在播放页共享真实队列，支持点击播放和曲终连播。 */
@Component
export struct PlaylistPage {
  @Prop bp: Breakpoint;
  @ObjectLink player: PlayerModel;
  @State items: string[] = [];
  @State titles: string[] = [];
  private syncTimer: number = -1;

  aboutToAppear(): void {
    this.syncItems();
    this.syncTimer = setInterval(() => {
      this.syncItems();
    }, 500);
  }

  aboutToDisappear(): void {
    if (this.syncTimer >= 0) {
      clearInterval(this.syncTimer);
      this.syncTimer = -1;
    }
  }

  private syncItems(): void {
    this.items = this.player.playlist;
    this.titles = this.player.playlistTitles;
  }

  build() {
    Column({ space: 12 }) {
      Row({ space: 12 }) {
        Text('播放列表')
          .fontSize(numAt(this.bp, TITLE_SIZE))
          .fontWeight(FontWeight.Bold)
          .fontColor(Theme.text)
        Blank()
        if (isWide(this.bp)) {
          Text(strAt(this.bp, LANE_LABEL))
            .fontSize(13)
            .fontColor(Theme.textDim)
        }
      }
      .width('100%')

      if (this.items.length === 0) {
        Column({ space: 6 }) {
          Text('队列为空')
            .fontSize(15)
            .fontColor(Theme.text)
          Text('在浏览页选择音频后会加入这里')
            .fontSize(13)
            .fontColor(Theme.textDim)
        }
        .width('100%')
        .padding(16)
        .backgroundColor(Theme.surface)
        .borderRadius(10)
      } else {
        List({ space: 12 }) {
          ForEach(this.items, (item: string, index: number) => {
            ListItem() {
              Row({ space: 12 }) {
                Text(`${index + 1}. ${this.titles[index] !== undefined && this.titles[index].length > 0
                  ? this.titles[index]
                  : baseName(item)}`)
                  .fontSize(15)
                  .fontColor(index === this.player.currentIndex ? Theme.accent : Theme.text)
                  .maxLines(2)
                  .textOverflow({ overflow: TextOverflow.Ellipsis })
                  .layoutWeight(1)
                if (index === this.player.currentIndex) {
                  Text('当前')
                    .fontSize(12)
                    .fontColor(Theme.accent)
                }
              }
              .width('100%')
              .padding(16)
              .backgroundColor(index === this.player.currentIndex ? Theme.line : Theme.surface)
              .borderRadius(10)
              .onClick(() => {
                this.player.playQueueItem(index);
              })
            }
          }, (item: string, index: number) => `${index}-${item}`)
        }
        .width('100%')
        .layoutWeight(1)
        .lanes(numAt(this.bp, LIST_LANES), 12)
        .scrollBar(BarState.Off)
      }
    }
    .width('100%')
    .height('100%')
    .padding(numAt(this.bp, PAGE_PADDING))
    .backgroundColor(Theme.bg)
  }
}

function fileName(path: string): string {
  const cut = path.lastIndexOf('/');
  return cut >= 0 ? path.substring(cut + 1) : path;
}

/** 尚未取得内部标签时的标题回退：文件名去扩展名（扩展名不超过 4 个字符才视为扩展名）。 */
function baseName(path: string): string {
  const name: string = fileName(path);
  const dot: number = name.lastIndexOf('.');
  return dot > 0 && dot >= name.length - 5 ? name.substring(0, dot) : name;
}
