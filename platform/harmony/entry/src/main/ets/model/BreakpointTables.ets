/**
 * 断点取值表（模块级常量，避免在 build 中每帧重建对象）。
 * 每张表五个档位显式给出；相同值即表示该档位沿用更小档位的设置。
 */

import { BpNumber, BpString } from './Breakpoint';

/** 页面内边距（vp）。 */
export const PAGE_PADDING: BpNumber = new BpNumber(16, 16, 16, 32, 32);

/** 页面主标题字号。 */
export const TITLE_SIZE: BpNumber = new BpNumber(20, 20, 20, 28, 28);

/** 正在播放页曲名字号。 */
export const NOW_TITLE_SIZE: BpNumber = new BpNumber(18, 18, 20, 26, 26);

/** 播放列表列数。 */
export const LIST_LANES: BpNumber = new BpNumber(1, 1, 1, 2, 3);

/** 列数字样（随 LIST_LANES）。 */
export const LANE_LABEL: BpString = new BpString('', '', '', '2 列', '3 列');

/** 宽屏侧边导航宽度（vp）。 */
export const SIDE_NAV_WIDTH: BpNumber = new BpNumber(168, 168, 168, 168, 200);
