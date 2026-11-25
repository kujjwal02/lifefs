# @lifefs/ui

The lifefs design system: tokens, motion presets, shared components and the mock engine.
`docs/design.md` sets the direction. Every lifefs screen builds from this package.

## Setup

Import the stylesheet after Tailwind in the app's CSS entry:

```css
@import "tailwindcss";
@import "@lifefs/ui/tokens.css";
```

Wrap the app root in `UiProvider` and call `applyShell` once before the first render.

## Exports

### `@lifefs/ui/tokens.css`

- Colour roles (`ground`, `surface`, `subtle`, `ink`, `muted`, `line`, `control`, `tint`, `accent`,
  status and `rec` families, six speaker colours) for light and dark through `light-dark()`.
- Type steps `text-caption`, `text-body`, `text-title`, `text-heading`, `text-display`; radius
  ladder 6/8/12/16 px. `text-heading` carries its own tracking, so every screen title matches.
- Layout widths `max-w-field` (320 px), `max-w-panel` (640 px), `max-w-note` (72ch), and the
  shell columns `grid-cols-shell` and `grid-cols-shell-ask` (sidebar 180 px, Ask panel 380 px).
- Motion tokens `--ease-out`, `--ease-sheet`, `--duration-press|change|panel|reveal`
  (120/200/320/400 ms).
- Base element styles, themed selection, caret, focus ring and scrollbars, popup and dialog
  keyframes with reduced-motion fallbacks.

### `@lifefs/ui`

| Export | Purpose |
|---|---|
| `UiProvider` | App root wrapper: Motion follows the OS reduced-motion setting, tooltips share one delay. |
| `applyShell`, `ShellState`, `WindowKind`, `ThemePreference` | Writes window kind and theme onto `<html>` for the tokens to read. |
| `cn` | Joins class names; later Tailwind utilities win, including lifefs text sizes. |
| `Button`, `ButtonProps`, `ButtonVariant`, `ButtonSize` | Labelled action in six variants and three sizes; `tinted` is the quiet filled action. `asChild` styles a link. |
| `IconButton`, `IconButtonProps` | Icon-only action that always has a name and a tooltip. |
| `Field`, `FieldProps`, `FieldControlProps` | Label, control and hint or error, wired with ids for screen readers. |
| `Input`, `Textarea` | Text controls styled for use inside `Field`. |
| `Select`, `SelectProps`, `SelectOption` | Dropdown choice over a closed string union. |
| `Segmented`, `SegmentedProps`, `Choice` | Two to five exclusive choices over a closed string union. |
| `Tabs` | Panes over a closed string union: a segmented tab list and one linked, scrolling panel per option. Every panel stays mounted and keeps its scroll position. |
| `Switch` | On/off setting row with label and hint. |
| `Checkbox` | Checkbox row with label and hint. |
| `Badge`, `BadgeProps`, `BadgeTone` | State label with a glyph and a word per tone, so colour is never the only cue. |
| `Kbd` | Keyboard key or chord. |
| `Skeleton` | Placeholder block for loading content. |
| `Tooltip`, `TooltipProps` | Hint on hover and focus. |
| `Popover`, `PopoverProps` | Frosted panel anchored to a trigger. |
| `Menu`, `MenuProps`, `MenuEntry` | Dropdown of actions built from a list of entries. |
| `Dialog`, `DialogProps` | Modal task with title, body and footer actions. |
| `Confirm`, `ConfirmProps` | Asks before an action that cannot be undone; Cancel has focus. |
| `Page`, `PageProps` | One screen: heading row with actions, then content. |
| `Section`, `SectionProps` | Titled group inside a page. |
| `RowList`, `RowListProps` | Bordered list of rows with hairlines between them. |
| `Notice`, `NoticeProps` | Framed line that says why something is absent, or an alert for a failure, with one action. |
| `NavItem`, `NavItemProps` | Sidebar entry: the current page, another page, or a pressed toggle. |
| `ListboxOption`, `ListboxOptionProps` | Option row of a listbox driven by `aria-activedescendant`. |
| `AsyncView`, `AsyncViewProps`, `AsyncState`, `FilledAsyncState` | Renders loading, empty, error or ready from one discriminated union. A filled state, which is never empty, takes no `empty` prop. |
| `Empty`, `EmptyProps` | Empty state that says what appears here and how to get it. |
| `presets`, `MotionPreset` | Entrance props for Motion: `fade`. |
| `transitions` | Motion transitions per duration token. |
| `ease`, `durationMs`, `MotionDuration` | The motion tokens as numbers for Motion. |

### `@lifefs/ui/mock`

| Export | Purpose |
|---|---|
| `createMockEngine`, `MockEngine`, `MockEngineOptions` | In-memory engine over a typed handler map; owns latency, loading and error scenarios. |
| `MockHandlers`, `Operation` | One handler per API operation; a missing handler fails the typecheck. |
| `Scenario`, `DataScenario`, `scenarios` | The mock worlds: populated, empty, loading, error. |
| `scenarioFromQuery` | Reads `?scenario=` and throws on an unknown value. |
| `MockError`, `MockErrorCode` | Typed failure that handlers throw for expected errors. |

## Rules

- Raw colour values live in `src/tokens.css` only. Components use role classes.
- Animate `transform` and `opacity` only. Each animation keeps a fade under reduced motion.
- Change a duration or easing in `tokens.css` and `src/motion.ts` together.
