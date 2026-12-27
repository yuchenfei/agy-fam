import { useId } from 'react'
import { setThemeMode, themeOptions, useTheme, type ThemeMode } from './theme'

function ThemeIcon({ mode }: { mode: ThemeMode }) {
  if (mode === 'auto') {
    return (
      <svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true">
        <circle cx="8" cy="8" r="6" fill="none" stroke="currentColor" strokeWidth="1.5" />
        <path d="M8 2a6 6 0 0 1 0 12Z" fill="currentColor" />
      </svg>
    )
  }
  if (mode === 'light') {
    return (
      <svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true">
        <circle cx="8" cy="8" r="3.2" fill="none" stroke="currentColor" strokeWidth="1.5" />
        <path
          d="M8 1.5v1.6M8 12.9v1.6M1.5 8h1.6M12.9 8h1.6M3.4 3.4l1.1 1.1M11.5 11.5l1.1 1.1M12.6 3.4l-1.1 1.1M4.5 11.5l-1.1 1.1"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.5"
          strokeLinecap="round"
        />
      </svg>
    )
  }
  return (
    <svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true">
      <path
        d="M12.8 10.2A5.5 5.5 0 0 1 5.8 3.2a5.5 5.5 0 1 0 7 7Z"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.5"
        strokeLinejoin="round"
      />
    </svg>
  )
}

export function ThemeSwitch() {
  const { mode, resolved } = useTheme()
  const name = useId()
  return (
    <fieldset className="theme-switch">
      <legend className="sr-only">主题模式</legend>
      {themeOptions.map(({ value, label }) => {
        const title =
          value === 'auto'
            ? `跟随系统（当前：${resolved === 'dark' ? '夜间' : '亮色'}）`
            : `${label}模式`
        return (
          <label key={value} title={title}>
            <input
              type="radio"
              name={name}
              value={value}
              checked={mode === value}
              onChange={() => setThemeMode(value)}
            />
            <span>
              <ThemeIcon mode={value} />
              {label}
            </span>
          </label>
        )
      })}
    </fieldset>
  )
}
