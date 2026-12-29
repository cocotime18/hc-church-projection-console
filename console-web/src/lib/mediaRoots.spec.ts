import { describe, expect, it } from 'vitest'
import {
  defaultMediaRoots,
  findMediaRoot,
  localRootFromRoots,
  materialRootsForLocalRoot,
  mergeMediaRoots,
  normalizeDirPath,
} from './mediaRoots'

describe('素材文件夹设置（materials.json roots）', () => {
  it('路径规范化：反斜杠转正斜杠、去多余结尾斜杠、保留盘根', () => {
    expect(normalizeDirPath('D:\\date\\video\\')).toBe('D:/date/video')
    expect(normalizeDirPath('  E:\\Media\\Videos  ')).toBe('E:/Media/Videos')
    expect(normalizeDirPath('D:\\')).toBe('D:/')
    expect(normalizeDirPath('   ')).toBe('')
    expect(normalizeDirPath(null)).toBe('')
  })

  it('没有 roots 时回落到默认 D:/date/video 与 D:/date/image', () => {
    const r = mergeMediaRoots(undefined)
    expect(r.map((x) => x.path)).toEqual(['D:/date/video', 'D:/date/image'])
    expect(findMediaRoot(r, 'app')?.label).toBe('本机素材总库')
    expect(defaultMediaRoots()).not.toBe(defaultMediaRoots())
  })

  it('只改视频目录：保留原 label 与图片目录', () => {
    const raw = [
      { key: 'app', label: '我的视频', path: 'D:/date/video' },
      { key: 'img', label: '素材总库（图片）', path: 'D:/date/image' },
    ]
    const r = mergeMediaRoots(raw, { app: 'E:\\教堂素材\\背景\\' })
    expect(r[0]).toEqual({ key: 'app', label: '我的视频', path: 'E:/教堂素材/背景' })
    expect(r[1]).toEqual({ key: 'img', label: '素材总库（图片）', path: 'D:/date/image' })
  })

  it('后端只给了视频根时自动补图片根；空 patch 不覆盖', () => {
    const r = mergeMediaRoots([{ key: 'app', path: 'F:/media' }], { img: '', app: '' })
    expect(r).toEqual([
      { key: 'app', label: '本机素材总库', path: 'F:/media' },
      { key: 'img', label: '素材总库（图片）', path: 'D:/date/image' },
    ])
  })

  it('恢复默认：用默认两项覆盖当前 roots', () => {
    const cur = [
      { key: 'app', label: '本机素材总库', path: 'E:/a' },
      { key: 'img', label: '素材总库（图片）', path: 'E:/b' },
    ]
    const r = mergeMediaRoots(defaultMediaRoots(), {
      app: findMediaRoot(cur, 'app')!.path,
      img: findMediaRoot(cur, 'img')!.path,
    })
    expect(r.map((x) => x.path)).toEqual(['E:/a', 'E:/b'])
    const back = mergeMediaRoots(r, { app: 'D:/date/video', img: 'D:/date/image' })
    expect(back.map((x) => x.path)).toEqual(['D:/date/video', 'D:/date/image'])
  })

  it('本地资源存放路径 → 自动派生 video/image 扫描根并保留原 label', () => {
    const cur = [
      { key: 'app', label: '我的视频', path: 'D:/date/video' },
      { key: 'img', label: '素材总库（图片）', path: 'D:/date/image' },
    ]
    const r = materialRootsForLocalRoot('E:\\教堂素材\\', cur)
    expect(r).toEqual([
      { key: 'app', label: '我的视频', path: 'E:/教堂素材/video' },
      { key: 'img', label: '素材总库（图片）', path: 'E:/教堂素材/image' },
    ])
    expect(materialRootsForLocalRoot('D:/').map((x) => x.path)).toEqual(['D:/video', 'D:/image'])
    expect(materialRootsForLocalRoot('').map((x) => x.path)).toEqual(['D:/date/video', 'D:/date/image'])
  })

  it('从旧 materials.json roots 反推本地资源存放路径', () => {
    expect(localRootFromRoots([{ key: 'app', path: 'D:/date/video' }])).toBe('D:/date')
    expect(localRootFromRoots([{ key: 'app', path: 'F:/素材/video' }])).toBe('F:/素材')
    expect(localRootFromRoots([])).toBe('D:/date')
  })
})