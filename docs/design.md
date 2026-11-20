# Design direction

lifefs is a calm, fast Mac tool that people trust with private data. It should feel native, quiet
and exact. Impeccable enforces the floor. This file sets the direction until
`/impeccable init` writes `PRODUCT.md` and `/impeccable document` writes `DESIGN.md`.

## References

| Site | Borrow |
|---|---|
| voiceos.com | Apple system type, frosted panels (`blur(20px) saturate(180%)`), ease `cubic-bezier(.25,1,.5,1)`, 80 ms press feedback, privacy shown as real toggles |
| yogurt.so | One saturated accent with tints from `color-mix()`, named easing tokens, live HTML product mocks instead of screenshots, reduced-motion fallback on every animation |
| Linear | Neutral dark ramp, 1 px hairlines, keyboard-first command menu |
| Raycast | Command palette as the main entry point, crisp icon grid |
| Granola | Notes UI that stays calm during a live meeting |
| Things 3 | Native spacing, small completion animations |

## Rules

- One accent hue. Every other colour is neutral. Tints derive from the accent with `color-mix()`.
- UI text uses the system font. One display face for headings on the docs site only. A mono face
  for keys, ids and timestamps.
- Motion tokens: `--ease-out: cubic-bezier(.23,1,.32,1)`, `--ease-sheet: cubic-bezier(.32,.72,0,1)`.
  Durations: 120 ms for hover and press, 200 ms for UI changes, 320 ms for panels, 400 ms for
  reveals. Nothing over 500 ms.
- Animate `transform` and `opacity` only. Every animation has a `prefers-reduced-motion` fallback.
- Shared layout transitions (Motion `layoutId`) between list and detail views.
- Cmd+K reaches every screen and every action.
- Light and dark themes from day one. Both meet WCAG AA.
- Status uses shape and text with colour, never colour alone (recording, degraded, failed).

## Surfaces

| Surface | Job |
|---|---|
| Menu bar menu | Native `NSMenu` (decision 71): call status row, Recent notes and Sources submenus, Pause all sources. Checkmarks and text suffixes, no colours |
| Main window | Timeline, search, meetings, people, threads, sources, jobs, settings |
| Extension popup | Meet tab state, stop and resume, debug report |
| Docs site | Concepts, static SVG architecture views with hover descriptions, library list, Cmd+K search |
