import { describe, expect, it } from 'vitest'
import {
  clampDrawerHeight,
  clampDrawerWidth,
  defaultBgHeight,
  defaultBgWidth,
  defaultSongWidth,
  maxDrawerHeight,
  maxDrawerWidth,
  migrateSongWidth,
  readStoredNum,
  readStoredNumOrNull,
  resetBgDrawerSize,
  resetSongDrawerWidth,
  resolveStoredBgHeight,
  widthFromLeftEdge,
  widthFromRightEdge,
} from './drawerResize'

describe('T01 抽屉拖拽/夹取', () => {
  it('背景默认宽 clamp(480px,48vw,880px) 且不超屏', () => {
    expect(defaultBgWidth(1920)).toBe(880)
    expect(defaultBgWidth(1280)).toBe(614)
    expect(defaultBgWidth(900)).toBe(480)
    expect(defaultBgWidth(400)).toBe(384)
  })

  it('抽屉宽上限 = min(floor(innerWidth*0.94), innerWidth-80)，不再拖到 innerWidth-8', () => {
    expect(maxDrawerWidth(1280)).toBe(1200)
    expect(maxDrawerWidth(1707)).toBe(1604)
    expect(maxDrawerWidth(1920)).toBe(1804)
    expect(clampDrawerWidth(100, 1280)).toBe(300)
    expect(clampDrawerWidth(900, 1280)).toBe(900)
    expect(clampDrawerWidth(5000, 1280)).toBe(1200)
    expect(clampDrawerWidth(5000, 1707)).toBe(1604)
    // 极小窗口仍保证 min <= max
    expect(clampDrawerWidth(5000, 300)).toBe(300)
  })

  it('右缘（背景左抽屉）clientX=宽；左缘（诗歌本右抽屉）innerW-clientX=宽', () => {
    expect(widthFromRightEdge(760, 1600)).toBe(760)
    expect(widthFromLeftEdge(700, 1600)).toBe(900)
    expect(widthFromLeftEdge(0, 1600)).toBe(1504)
  })

  it('拖高上限 = innerHeight - 8（底部留 8px 间距）', () => {
    expect(maxDrawerHeight(900)).toBe(892)
    expect(maxDrawerHeight(1027)).toBe(1019)
    expect(clampDrawerHeight(100, 900)).toBe(320)
    expect(clampDrawerHeight(600, 900)).toBe(600)
    expect(clampDrawerHeight(2000, 900)).toBe(892)
    expect(clampDrawerHeight(2000, 1027)).toBe(1019)
  })

  it('默认高度与双击复位：宽高回到默认，高度走全高哨兵，localStorage 用同一默认值', () => {
    expect(defaultBgHeight(900)).toBe(900)
    expect(defaultBgHeight(1027)).toBe(1027)
    expect(resetBgDrawerSize(1707, 1027)).toEqual({ width: 819, height: 1027, heightFull: true })
    expect(resetBgDrawerSize(1280, 960)).toEqual({ width: 614, height: 960, heightFull: true })
    expect(resetSongDrawerWidth(1280)).toBe(960)
    expect(resetSongDrawerWidth(1707)).toBe(960)
    expect(defaultSongWidth(1280)).toBe(960)
    expect(defaultSongWidth(1920)).toBe(960)
    expect(defaultSongWidth(400)).toBe(320)
    expect(defaultSongWidth(900)).toBe(756)
  })

  it('诗歌本抽屉宽度迁移：旧默认 420 迁移到宽抽屉，保留用户自定义 620，窄屏受上限夹取', () => {
    expect(migrateSongWidth(null, 1280)).toBe(960)
    expect(migrateSongWidth(420, 1280)).toBe(960)
    expect(migrateSongWidth(320, 1280)).toBe(960)
    expect(migrateSongWidth(620, 1280)).toBe(620)
    expect(migrateSongWidth(1100, 1280)).toBe(1100)
    expect(migrateSongWidth(620, 700)).toBe(620)
    expect(migrateSongWidth(620, 400)).toBe(320)
  })

  it('持久化高度解析：未存/默认全高哨兵→全高；自定义值→夹到 320..innerH-8', () => {
    expect(resolveStoredBgHeight(null, 1027)).toEqual({ height: 1027, heightFull: true })
    expect(resolveStoredBgHeight(1027, 1027)).toEqual({ height: 1027, heightFull: true })
    expect(resolveStoredBgHeight(640, 1027)).toEqual({ height: 640, heightFull: false })
    expect(resolveStoredBgHeight(100, 1027)).toEqual({ height: 320, heightFull: false })
    expect(resolveStoredBgHeight(9999, 1027)).toEqual({ height: 1019, heightFull: false })
  })

  it('双击复位写回 localStorage 的默认值可再次读回为默认宽 + 默认全高', () => {
    const mem = new Map<string, string>()
    const d = resetBgDrawerSize(1707, 1027)
    mem.set('v11.drawerW.bg', String(d.width))
    mem.set('v11.drawerH.bg', String(d.height))
    const w = readStoredNum((k) => mem.get(k) ?? null, 'v11.drawerW.bg', defaultBgWidth(1707), (n) => clampDrawerWidth(n, 1707))
    expect(w).toBe(d.width)
    expect(resolveStoredBgHeight(readStoredNumOrNull((k) => mem.get(k) ?? null, 'v11.drawerH.bg'), 1027)).toEqual({ height: d.height, heightFull: d.heightFull })
    expect(resetSongDrawerWidth(1707)).toBe(defaultSongWidth(1707))
  })

  it('localStorage 坏值/缺省回退默认并夹紧；readStoredNumOrNull 区分未存与数字 0', () => {
    const clamp = (n: number) => clampDrawerWidth(n, 1280)
    expect(readStoredNum(() => null, 'k', 600, clamp)).toBe(600)
    expect(readStoredNum(() => 'abc', 'k', 500, clamp)).toBe(500)
    expect(readStoredNum(() => '100', 'k', 500, clamp)).toBe(300)
    expect(readStoredNum(() => '9999', 'k', 500, clamp)).toBe(1200)
    expect(readStoredNumOrNull(() => null, 'k')).toBeNull()
    expect(readStoredNumOrNull(() => 'abc', 'k')).toBeNull()
    expect(readStoredNumOrNull(() => '640', 'k')).toBe(640)
    expect(readStoredNumOrNull(() => '0', 'k')).toBe(0)
  })
})