# StrokeSpan Design System

Cross-platform visual tokens shared by Windows (`src/gui.rs`), macOS (`macos/ConnectionView.swift`, `macos/SettingsView.swift`), and iPad (`ipad/PencilDisplay/PencilDisplayApp.swift`).

## Principles (Anti-Slop)
- Flat, matte surfaces with `1px` hairline borders — no decorative gradients, no drop-shadow stacking, no glassmorphism on cards.
- One restrained cobalt accent used only for primary actions and active selection.
- Tabular monospace digits (`monospacedDigit` / `monospace`) for IP, port, pairing codes, FPS, and RTT.
- Working Light/Dark themes and persisted `한국어 / English` language toggle on all three platforms.

## Color Tokens

| Token | Light | Dark | Role |
|---|---|---|---|
| `canvas` | `#F7F7F8` | `#111113` | Main background |
| `rail` | `#EBEBEF` | `#141417` | Sidebar / rail |
| `surface` | `#FFFFFF` | `#18181B` | Card / toolbar |
| `inset` | `#F2F2F5` | `#1F1F23` | Recessed field / inactive chip |
| `line` | `#DCDCE0` | `#27272A` | `1px` hairline divider / border |
| `ink` | `#111114` | `#FAFAFA` | Primary text |
| `muted` | `#62626B` | `#A1A1AA` | Secondary text |
| `accent` | `#1D4ED8` | `#3B82F6` | Primary CTA / active selection |
| `ok` | `#16A34A` | `#22C55E` | Connected / healthy |
| `warn` | `#D97706` | `#F59E0B` | Pending / elevated latency |
| `danger` | `#DC2626` | `#EF4444` | Error / high latency |

## Radius Scale
- Cards / sections: `10pt`
- Buttons / inputs / tab tracks: `6pt`–`8pt`
- Status indicator dots & live FPS badges: `Capsule` / `Circle`
