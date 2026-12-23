'use client'

// Behaviour (role, keyboard, the hidden input a form reads) comes from UI SDK's switch.
// Needs @ui-sdk/core and @ui-sdk/react.

import { Switch as SwitchControl } from '@ui-sdk/react/switch'
import { useId, useRef, useState, type PointerEvent } from 'react'

import { focusRing, useSyncedState, type Theme } from './shared'

export type SwitchProps = {
  checked?: boolean
  onChange?: (checked: boolean) => void
  label?: string
  /** 没有可见标签时，保留独立开关的无障碍名称。 */
  ariaLabel?: string
  description?: string
  theme?: Theme
  /** Colour of the track while on: a hex, rgb() or named colour, not a CSS variable. Defaults to the kit's blue. */
  color?: string
  size?: 'sm' | 'md' | 'lg'
  labelSide?: 'left' | 'right'
  disabled?: boolean
  /** Submits with the form around it under this name while on. */
  name?: string
}

// Design units: a 60-unit-tall track with a 51-unit frosted knob (iOS proportions).
const TRACK = { w: 137, h: 60 }
const KNOB = { w: 81, h: 51 }
const PAD = (TRACK.h - KNOB.h) / 2
const heights = { sm: 22, md: 28, lg: 36 }
/** A flick: let go while the knob still moves at least `speed` px per ms (over the last `window` ms), and it goes the way it was flicked. */
const FLICK = { speed: 0.11, window: 80 }

export function Switch({
  checked = false,
  onChange,
  label = 'Notifications',
  ariaLabel,
  description,
  theme,
  color,
  size = 'md',
  labelSide = 'right',
  disabled = false,
  name,
}: SwitchProps) {
  const id = useId()
  const [on, setOn] = useSyncedState(checked, onChange)
  const unit = heights[size] / TRACK.h
  const w = TRACK.w * unit
  const h = TRACK.h * unit
  const travel = TRACK.w - KNOB.w - PAD * 2

  // 仅记录拖动中的位置，松手后交回布尔状态。圆角、大小和阴影全程固定，
  // 避免变形，也让低功耗设备无需为每个开关启动图形渲染器。
  const [position, setPosition] = useState<number | null>(null)
  // One pointer at a time (a second finger changes nothing), and where it has been lately: a flick toggles whatever the knob's place.
  const drag = useRef<{ id: number; startX: number; startPos: number; moved: boolean; trail: { x: number; t: number }[] } | null>(null)
  const pointerToggled = useRef(false)

  const localX = (e: PointerEvent<HTMLButtonElement>) => e.clientX - e.currentTarget.getBoundingClientRect().left
  const onPointerDown = (e: PointerEvent<HTMLButtonElement>) => {
    if (disabled || e.button !== 0 || drag.current) return
    e.currentTarget.setPointerCapture(e.pointerId)
    drag.current = { id: e.pointerId, startX: localX(e), startPos: on ? 1 : 0, moved: false, trail: [{ x: localX(e), t: e.timeStamp }] }
  }
  const onPointerMove = (e: PointerEvent<HTMLButtonElement>) => {
    const d = drag.current
    if (!d || e.pointerId !== d.id) return
    d.trail.push({ x: localX(e), t: e.timeStamp })
    while (d.trail.length > 2 && e.timeStamp - d.trail[0].t > FLICK.window) d.trail.shift()
    const dx = localX(e) - d.startX
    if (!d.moved && Math.abs(dx) < 3) return
    d.moved = true
    setPosition(Math.min(1, Math.max(0, d.startPos + dx / (travel * unit))))
  }
  const onPointerUp = (e: PointerEvent<HTMLButtonElement>) => {
    const d = drag.current
    if (d && e.pointerId !== d.id) return
    drag.current = null
    setPosition(null)
    if (!d) return
    // Taken by the browser (a scroll, a system gesture): nothing is toggled.
    if (e.type === 'pointercancel') {
      return
    }
    const first = d.trail[0]
    const span = e.timeStamp - first.t
    const speed = span > 0 && span <= FLICK.window * 2 ? (localX(e) - first.x) / span : 0
    const end = d.startPos + (localX(e) - d.startX) / (travel * unit)
    const next = !d.moved ? !on : Math.abs(speed) >= FLICK.speed ? speed > 0 : end > 0.5
    pointerToggled.current = true
    // 如果松手后按钮立即禁用，浏览器可能不再发送 click。下次键盘操作不能被误吞。
    setTimeout(() => { pointerToggled.current = false }, 0)
    if (next !== on) setOn(next)
  }

  const control = (
    <SwitchControl
      id={id}
      aria-label={ariaLabel}
      checked={on}
      // Pointer presses toggle on pointerup; keyboard and label clicks only arrive here.
      onCheckedChange={(next, details) => {
        if (!pointerToggled.current) return setOn(next)
        pointerToggled.current = false
        details.cancel()
      }}
      disabled={disabled}
      name={name}
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={onPointerUp}
      onPointerCancel={onPointerUp}
      className={`relative shrink-0 cursor-pointer touch-none rounded-full disabled:cursor-not-allowed disabled:opacity-40 ${focusRing}`}
      style={{ width: w, height: h, backgroundColor: on ? color : undefined }}
    >
      <span aria-hidden className="switch-thumb" style={{
        width: KNOB.w * unit, height: KNOB.h * unit, left: PAD * unit, top: PAD * unit,
        transition: position === null ? undefined : 'none',
        transform: `translateX(${(position ?? Number(on)) * travel * unit}px)`,
      }} />
    </SwitchControl>
  )

  if (!label) return <span data-theme={theme} className="inline-flex">{control}</span>

  return (
    <div data-theme={theme} className={`inline-flex items-center gap-3 ${labelSide === 'left' ? 'flex-row-reverse' : ''}`}>
      {control}
      <label htmlFor={id} className="relative flex cursor-pointer flex-col select-none">
        <span className="text-[13px] font-medium text-neutral-900 dark:text-white">{label}</span>
        {description && <span className="text-[12px] text-neutral-500">{description}</span>}
      </label>
    </div>
  )
}

export default Switch
