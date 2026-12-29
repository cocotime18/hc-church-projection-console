/* 提词器滚稿引擎（独立模块）
 *
 * 为什么单独一个文件：
 *   提词页的 fitText() 是把「一页文字自适应塞满画布」，滚稿要的是
 *   「固定字号、连续往下走」。两者是两种绘制方式，硬塞进 fitText
 *   会把现有的按页显示改坏（这条已经踩过一次底）。
 *   所以逻辑单独成模块，只挂一个入口 HCScroller，不往提词页里加顶层函数。
 *
 * 用法：
 *   const sc = HCScroller.create({ speed: 60 })   // 60 CSS 像素/秒
 *   sc.start(); sc.stop(); sc.toggle(); sc.bump(+10)
 *   sc.offset(totalHeight, viewHeight, dtMs)      // 每帧取当前偏移
 */
(function (root) {
  'use strict'

  const MIN_SPEED = 10
  const MAX_SPEED = 400

  function create (opts) {
    const o = opts || {}
    let speed = clamp(Number(o.speed) || 60)
    let offsetPx = 0
    let running = false
    let lastTs = 0

    function clamp (v) {
      return Math.max(MIN_SPEED, Math.min(MAX_SPEED, Math.round(v)))
    }

    return {
      get speed () { return speed },
      get offset () { return offsetPx },
      get running () { return running },

      start () {
        running = true
        lastTs = 0
      },
      stop () {
        running = false
        lastTs = 0
      },
      toggle () {
        if (running) { running = false; lastTs = 0 } else { running = true; lastTs = 0 }
        return running
      },
      reset () {
        offsetPx = 0
        lastTs = 0
      },
      /* 调速：正数加速，负数减速；返回调速后的值 */
      bump (delta) {
        speed = clamp(speed + Number(delta || 0))
        return speed
      },
      /* 每帧调用：推进并返回新的偏移量。
         ⛔ 名字不能叫 offset —— 上面已有 `get offset()`，同名方法会覆盖 getter，
         导致 scroller.offset 变成函数、Math.round(函数)=NaN（2026-12-13 实测踩到）。
         total / view 是内容总高与可视高；走到末尾自动停住（不循环，避免念到一半跳回开头）。 */
      advance (total, view, tsMs) {
        const totalH = Math.max(0, Number(total) || 0)
        const viewH = Math.max(0, Number(view) || 0)
        const max = Math.max(0, totalH - viewH)
        if (!running) { lastTs = tsMs || 0; return offsetPx }
        if (!lastTs) { lastTs = tsMs || 0; return offsetPx }
        /* 单帧上限 1000ms 而不是 120ms：小窗在后台会被浏览器把定时器节流到每秒一次，
           限 120ms 会让滚速慢 8 倍（2 秒只走 7px，2026-12-13 实测）。
           1000ms 既能容忍节流，也还能防止「切走两分钟回来跳一大段」。 */
        const dt = Math.max(0, Math.min(1000, (tsMs || 0) - lastTs))
        lastTs = tsMs || 0
        offsetPx = Math.min(max, offsetPx + speed * dt / 1000)
        if (offsetPx >= max - 0.5) { running = false }  // 到末尾停住，不自动回头
        return offsetPx
      }
    }
  }

  root.HCScroller = { create: create, MIN_SPEED: MIN_SPEED, MAX_SPEED: MAX_SPEED }
})(typeof window !== 'undefined' ? window : this)
