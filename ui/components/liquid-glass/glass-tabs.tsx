'use client'

// 延用 UI SDK 的方向键、互斥选择和表单行为，只用一块真实 DOM 底片。
import { useLayoutEffect, useRef } from 'react'
import { SegmentedControl, SegmentedControlItem } from '@ui-sdk/react/segmented-control'
import type { ReactNode } from 'react'



export type GlassTabOption<T extends string> = { value: T; label: ReactNode; icon?: ReactNode; 'aria-label'?: string }

export type GlassTabsProps<T extends string> = {
  options: readonly GlassTabOption<T>[]
  value: T | null
  onValueChange: (value: T) => void
  'aria-label': string
  /** Side by side (default) or stacked. */
  orientation?: 'horizontal' | 'vertical'
  /** Submits the selected value under this name with the form around it. */
  name?: string
  size?: 'sm' | 'md' | 'lg'
  /** Classes of the selected (resting) pill; its background colour is the lens colour. */
  highlightClassName?: string
  className?: string
}

const sizes = {
  sm: 'h-7 px-3 text-xs gap-1.5 [&_svg]:size-3.5',
  md: 'h-8 px-3.5 text-[13px] gap-1.5 [&_svg]:size-4',
  lg: 'h-10 px-4 text-sm gap-2 [&_svg]:size-4',
}

// Outer corners concentric with the pill items (`item half-height + p-1`).
const stacked = {
  sm: 'rounded-[18px]',
  md: 'rounded-[20px]',
  lg: 'rounded-[24px]',
}

export function GlassTabs<T extends string>({
  options,
  value,
  onValueChange,
  orientation = 'horizontal',
  name,
  size = 'md',
  highlightClassName = 'bg-white dark:bg-neutral-700',
  className = '',
  ...aria
}: GlassTabsProps<T>) {
  const marker = useRef<HTMLSpanElement>(null)
  // 同一个组件也会在隐藏页面和弹窗里挂载。监听项的实际宽度，文字、数量、
  // 语言和布局变化时都能重新对齐；外观不需要逐帧读取 DOM 或截图。
  useLayoutEffect(() => {
    const face = marker.current
    const host = face?.parentElement
    if (!face || !host) return
    const align = () => {
      const item = host.querySelector<HTMLElement>('[role=radio][aria-checked=true]')
      if (!item?.offsetWidth) {
        face.hidden = true
        return
      }
      const { offsetLeft, offsetTop, offsetWidth, offsetHeight } = item
      face.hidden = false
      Object.assign(face.style, {
        width: offsetWidth + 'px', height: offsetHeight + 'px',
        transform: `translate3d(${offsetLeft}px,${offsetTop}px,0)`,
      })
    }
    align()
    const observer = new ResizeObserver(align)
    observer.observe(host)
    host.querySelectorAll('[role=radio]').forEach(el => observer.observe(el))
    return () => observer.disconnect()
  }, [value, options.length, orientation])
  const vertical = orientation === 'vertical'
  const corners = /(^|\s)!?rounded-/.test(className) ? '' : vertical ? stacked[size] : 'rounded-full'
  return (
    <SegmentedControl<T>
      aria-label={aria['aria-label']}
      value={value}
      onValueChange={(next) => {
        if (next !== null) onValueChange(next)
      }}
      orientation={orientation}
      name={name}
      data-glass-host=""
      className={`relative isolate inline-flex ${vertical ? 'flex-col items-stretch' : 'items-center'} gap-1 ${corners} bg-black/[0.05] p-1 dark:bg-white/[0.08] ${className}`}
    >
      <span aria-hidden ref={marker} data-glass-highlight="" className={`tab-face rounded-full ${highlightClassName}`} />
      {options.map((o) => {
        const selected = o.value === value
        return (
          <SegmentedControlItem
            key={o.value}
            value={o.value}
            aria-label={o['aria-label']}
            className={`relative inline-flex cursor-pointer items-center justify-center rounded-full font-semibold whitespace-nowrap transition-colors duration-200 outline-none select-none focus-visible:ring-2 focus-visible:ring-[#3291FF] [&_svg]:shrink-0 ${sizes[size]} ${
              selected
                ? 'text-neutral-900 dark:text-white'
                : 'text-neutral-500 hover:text-neutral-900 dark:text-neutral-400 dark:hover:text-white'
            }`}
          >
            {o.icon && <span className="relative z-20 flex">{o.icon}</span>}
            {o.label !== undefined && o.label !== null && o.label !== '' && <span className="relative z-20">{o.label}</span>}
          </SegmentedControlItem>
        )
      })}
    </SegmentedControl>
  )
}

export default GlassTabs
