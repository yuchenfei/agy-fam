import { useLayoutEffect, useRef } from 'react'
import { init, use, type ECharts } from 'echarts/core'
import { GridComponent } from 'echarts/components'
import { BarChart, LineChart } from 'echarts/charts'
import { SVGRenderer } from 'echarts/renderers'
import type { ResolvedTheme } from './theme'
import { themeSeriesColors, windows, type Charts, type Dimension, type Legend, type Metric, type View } from './TrendsPanel'
import { reduceLine } from './trends'

use([GridComponent, BarChart, LineChart, SVGRenderer])

type Props = {
  charts: Charts
  bars: Legend
  metric: Metric
  dimension: Dimension
  view: View
  hidden: Set<string>
  width: number
  start: number
  left: number
  right: number
  index: number
  theme: ResolvedTheme
  move: (mid: number, size: number) => void
  setCursor: (offset: number, tapY?: number) => void
  onHover: (hover: { x: number; y: number } | null) => void
}

const chartPalette = {
  light: { axis: '#b8c8cd', label: '#48616d', split: '#d5e0e3' },
  dark: { axis: '#39505d', label: '#97b0bc', split: '#243843' },
} as const

const compact = new Intl.NumberFormat('en', { notation: 'compact', maximumFractionDigits: 2 })
function options(
  { charts, bars, metric, dimension, view, hidden, width, start, left, right, theme }: Props,
  pixels: number,
) {
  const remaining = view === 'remaining',
    show = view !== 'hidden'
  const palette = chartPalette[theme]
  const lineColors = themeSeriesColors[theme]
  const span = right - left
  const unit = metric === 'usd' ? 'USD' : metric === 'tokens' ? 'Token' : '次'
  const x = (i: number) => start + width * (i + 0.5)
  const time = new Intl.DateTimeFormat(
    'zh-CN',
    span >= 86400
      ? { month: 'numeric', day: 'numeric', hour: '2-digit', hour12: false }
      : { hour: '2-digit', minute: '2-digit', hour12: false },
  )
  return {
    animation: false,
    grid: charts.map((_, i) => ({
      top: 250 * i + 72,
      height: 145,
      left: 52,
      right: show ? 46 : 12,
      outerBoundsMode: 'none',
    })),
    xAxis: charts.map((_, i) => ({
      gridIndex: i,
      type: 'value',
      containShape: false,
      min: start + left,
      max: start + right,
      interval: span / (pixels < 450 ? 3 : 6),
      splitLine: { show: false },
      axisLine: { lineStyle: { color: palette.axis } },
      axisTick: { lineStyle: { color: palette.axis } },
      axisLabel: { color: palette.label, hideOverlap: true, formatter: (v: number) => time.format(v * 1000) },
    })),
    yAxis: charts.flatMap((_, i) => [
      {
        gridIndex: i,
        type: 'value',
        name: unit,
        nameTextStyle: { color: palette.label },
        min: 0,
        splitNumber: 3,
        minInterval: metric === 'usd' ? 0 : 1,
        axisLine: { lineStyle: { color: palette.axis } },
        axisLabel: { color: palette.label, formatter: (v: number) => compact.format(v) },
        splitLine: { lineStyle: { color: palette.split } },
      },
      {
        gridIndex: i,
        type: 'value',
        position: 'right',
        show,
        name: remaining ? '剩余 %' : '百分点',
        nameTextStyle: { color: palette.label },
        min: 0,
        max: remaining ? 100 : undefined,
        interval: remaining ? 25 : undefined,
        axisLine: { lineStyle: { color: palette.axis } },
        axisLabel: { color: palette.label },
        splitLine: { show: false },
      },
    ]),
    series: charts.flatMap(({ bins, lines, models }, i) => {
      const columns = bars
        .filter((b) => !hidden.has(b.key) && (dimension === 'members' || models.has(b.key)))
        .map((b) => ({
          type: 'bar',
          xAxisIndex: i,
          yAxisIndex: i * 2,
          stack: 'usage-' + i,
          silent: true,
          barWidth: Math.max(1, ((pixels * width) / span) * 0.76),
          itemStyle: { color: b.color, opacity: 0.83 },
          data: bins.map((bin, k) => [x(k), bin[dimension].get(b.key)?.[metric] ?? null]),
        }))
      const paths = lines.flatMap(({ line, usageLine, resets }, j) => {
        const w = windows[j]
        if (!show || hidden.has(w)) return []
        const points = remaining
          ? reduceLine(line, Math.ceil((pixels * ((charts[0].bins.length * width) / span)) / 5), resets)
          : usageLine
        return [
          {
            type: 'line',
            xAxisIndex: i,
            yAxisIndex: i * 2 + 1,
            z: 6,
            silent: true,
            step: remaining ? 'end' : false,
            connectNulls: false,
            symbol: 'circle',
            symbolSize: (_: unknown, p: { dataIndex: number }) => {
              const k = p.dataIndex
              return points[k - 1]?.[1] == null && points[k + 1]?.[1] == null ? 7 : 0
            },
            lineStyle: { width: 2, color: lineColors[w], type: j ? 'dashed' : 'solid' },
            itemStyle: { color: lineColors[w] },
            data: points,
          },
        ]
      })
      return [...columns, ...paths]
    }),
  }
}

export default function UsageChart(props: Props) {
  const { charts, bars, metric, dimension, view, hidden, width, start, left, right, index, theme } = props
  const node = useRef<HTMLDivElement>(null)
  const chart = useRef<ECharts | null>(null)
  const latest = useRef(props)
  const margin = view === 'hidden' ? 12 : 46
  useLayoutEffect(() => {
    latest.current = props
  })
  useLayoutEffect(() => {
    const el = node.current!
    const instance = init(el, undefined, { renderer: 'svg' })
    chart.current = instance
    const resize = new ResizeObserver(() => {
      instance.resize()
      instance.setOption(options(latest.current, el.clientWidth - 52 - margin), true)
    })
    resize.observe(el)
    return () => {
      resize.disconnect()
      instance.dispose()
      chart.current = null
    }
  }, [margin])
  useLayoutEffect(() => {
    chart.current?.setOption(options(latest.current, node.current!.clientWidth - 52 - margin), true)
  }, [charts, bars, metric, dimension, view, hidden, width, start, left, right, margin, theme])

  const surface = useRef<HTMLDivElement>(null)
  useLayoutEffect(() => {
    const el = surface.current!
    const fraction = (clientX: number) => (clientX - el.getBoundingClientRect().left) / el.clientWidth
    let drag: { x: number; y: number; mid: number; span: number } | undefined
    const pointers = new Map<number, number>()
    let pinch = 0
    let moved = false
    function down(e: PointerEvent) {
      el.setPointerCapture(e.pointerId)
      pointers.set(e.pointerId, e.clientX)
      const { left, right } = latest.current
      drag = { x: e.clientX, y: e.clientY, mid: (left + right) / 2, span: right - left }
      pinch = distance()
      moved = pointers.size > 1
      if (e.pointerType === 'mouse') inspect(e)
    }
    function distance() {
      const [a, b] = pointers.values()
      return Math.abs(a - b) || 0
    }
    function inspect(e: PointerEvent) {
      const { left, right, width, index, setCursor, onHover } = latest.current
      const rect = el.getBoundingClientRect()
      const frac = Math.min(1, Math.max(0, (e.clientX - rect.left) / el.clientWidth))
      const offset = left + frac * (right - left)
      const bucket = Math.floor(offset / width)
      const snapped = (bucket + 0.5) * width
      if (e.pointerType === 'touch') setCursor(snapped, e.clientY)
      else {
        onHover({ x: frac, y: e.clientY - rect.top })
        if (bucket !== index || e.type === 'pointerdown') setCursor(snapped)
      }
    }
    function motion(e: PointerEvent) {
      if (pointers.has(e.pointerId)) pointers.set(e.pointerId, e.clientX)
      if (drag && !moved) {
        const dx = Math.abs(e.clientX - drag.x)
        const dy = Math.abs(e.clientY - drag.y)
        if (Math.max(dx, dy) < 6) return
        moved = true
        latest.current.onHover(null)
        if (dy > dx && e.pointerType === 'touch') {
          drag = undefined
          return
        }
      }
      if (drag && pinch && distance()) latest.current.move(drag.mid, (drag.span * pinch) / distance())
      else if (drag) latest.current.move(drag.mid - ((e.clientX - drag.x) * drag.span) / el.clientWidth, drag.span)
      else if (e.pointerType === 'mouse') inspect(e)
    }
    function release(e: PointerEvent) {
      if (drag && !moved && e.type === 'pointerup' && e.pointerType === 'touch') inspect(e)
      pointers.delete(e.pointerId)
      drag = undefined
    }
    function leave() {
      latest.current.onHover(null)
    }
    function wheel(e: WheelEvent) {
      if (!e.ctrlKey) return
      e.preventDefault()
      const { left, right, move } = latest.current
      const span = right - left,
        size = span * (e.deltaY > 0 ? 1.25 : 0.8)
      move(left + size / 2 + fraction(e.clientX) * (span - size), size)
    }
    el.addEventListener('wheel', wheel, { passive: false })
    el.onpointerdown = down
    el.onpointermove = motion
    el.onpointerup = el.onpointercancel = release
    el.onpointerleave = leave
    return () => {
      el.removeEventListener('wheel', wheel)
      el.onpointerdown = el.onpointermove = el.onpointerup = el.onpointercancel = el.onpointerleave = null
    }
  }, [])
  const position = ((index + 0.5) * width - left) / (right - left)
  return (
    <>
      <div className="chart-host" ref={node} aria-hidden="true" />
      <div className="plot-surface" ref={surface} style={{ right: margin }}>
        {[72, 322].map((top) => (
          <i key={top} style={{ top, left: Math.min(100, Math.max(0, position * 100)) + '%' }} />
        ))}
      </div>
    </>
  )
}
