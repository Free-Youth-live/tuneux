/**
 * 断点模型：断点面向窗口宽度，不面向设备类型。
 *
 * 切点（vp）与 GridRow.breakpoints 一致：xs [0,320) / sm [320,600) /
 * md [600,840) / lg [840,1440) / xl [1440,+∞)。
 * 各档位值显式给出；需要「向后继承」效果时，把较大档位填成与较小档位相同的值。
 * ArkTS 不支持部分类型与索引访问，故以五个必填字段的类承装载。
 */

export type Breakpoint = 'xs' | 'sm' | 'md' | 'lg' | 'xl';

/** GridRow 使用的切点表（vp 字符串）。 */
export const BREAKPOINT_VALUES: string[] = ['320vp', '600vp', '840vp', '1440vp'];

/** 按断点取值的数值表：五个档位全部显式给出。 */
export class BpNumber {
  xs: number;
  sm: number;
  md: number;
  lg: number;
  xl: number;

  constructor(xs: number, sm: number, md: number, lg: number, xl: number) {
    this.xs = xs;
    this.sm = sm;
    this.md = md;
    this.lg = lg;
    this.xl = xl;
  }
}

/** 按断点取值的字符串表：五个档位全部显式给出。 */
export class BpString {
  xs: string;
  sm: string;
  md: string;
  lg: string;
  xl: string;

  constructor(xs: string, sm: string, md: string, lg: string, xl: string) {
    this.xs = xs;
    this.sm = sm;
    this.md = md;
    this.lg = lg;
    this.xl = xl;
  }
}

/** 取数值：直接按档位读取；「向后继承」靠建表时把大档位填成相同值实现。 */
export function numAt(bp: Breakpoint, table: BpNumber): number {
  if (bp === 'xl') {
    return table.xl;
  }
  if (bp === 'lg') {
    return table.lg;
  }
  if (bp === 'md') {
    return table.md;
  }
  if (bp === 'sm') {
    return table.sm;
  }
  return table.xs;
}

/** 取字符串，规则同 numAt。 */export function strAt(bp: Breakpoint, table: BpString): string {
  if (bp === 'xl') {
    return table.xl;
  }
  if (bp === 'lg') {
    return table.lg;
  }
  if (bp === 'md') {
    return table.md;
  }
  if (bp === 'sm') {
    return table.sm;
  }
  return table.xs;
}

/** 一级导航位置：sm/md 底部，lg/xl 左侧（§2.2）。 */
export function navAtSide(bp: Breakpoint): boolean {
  return bp === 'lg' || bp === 'xl';
}

/** 窗口是否宽到适合多列布局。 */
export function isWide(bp: Breakpoint): boolean {
  return bp === 'lg' || bp === 'xl';
}
