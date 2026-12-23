# All-in-One UI Design System (`UI-SYSTEM.md`)

Single Source of Truth for AIO's visual language, dual-theme semantic tokens, typography rhythm, and reusable UI primitives.

## 1. Source of Truth Locations

| Asset | Path |
| --- | --- |
| Design specification | `docs/UI-SYSTEM.md` |
| Dual-theme semantic tokens & GPUI theme sync | `crates/app/src/theme.rs` |
| Reusable UI primitives (menus, badges, shadows, triggers) | `crates/app/src/ui.rs` |
| Shared Agent/Bot composer shell & popovers | `crates/app/src/views/agent_stage/composer/controls.rs` |
| Theme preference persistence (`UiThemeMode`) | `crates/workbench/src/models.rs` (`UiPrefs::theme_mode`) |

**Hard rules**:
- Never scatter raw `c(0x...)` hex literals in view code when a semantic token exists in `crates/app/src/theme.rs`.
- All floating menus, dropdowns, section headers, and inline badges must compose from `crates/app/src/ui.rs`.
- All text sizes must use `fs(base_px)` (`Rems`) so adaptive display scaling and `Ctrl+=/-` zoom stay proportional.

## 2. Dual Themes (Swiss Editorial × Precision Craft)

### Graphite Dark (Default — Precision Telemetry)
- **Surfaces**: Canvas `#111215` → Chrome `#141519` → Panel/Sidebar `#16171B` → Input `#1A1C21` → Elevated Card `#1E2026` → Hover `#252830` → Active Pill `#2C303A`
- **Borders**: Hairline Subtle `#25272E` / Strong `#343844`
- **Text**: Primary `#ECEEF2` / Secondary `#9CA2AE` / Muted `#69707E`
- **Restrained Accents**: Slate Blue `#5A92E8`, Mint Green `#5EC293`, Warm Amber `#E2AE4B`, Coral Red `#E06C75`
- **High-Contrast CTA**: Light Mist `#E8EAF0` fill with `#131417` ink text
- **Code & Diff**: Refined Islands Dark syntax + calm blue/green/rose IDEA diff bands

### Warm Paper Light (Editorial Craft)
- **Surfaces**: Warm Ivory Canvas `#FAF8F4` → Chrome `#F2EFE7` → Panel/Sidebar `#F5F2EA` → Input `#FFFFFF` → Elevated Card `#FFFFFF` → Hover `#EAE5DB` → Active Pill `#E2DCD0`
- **Borders**: Hairline Warm Subtle `#D6D0C4` / Strong `#B8B0A2`
- **Text**: Deep Ink `#141312` / Secondary `#3D3B36` (~10:1) / Muted `#605C55` (~6:1, WCAG AA+)
- **Restrained Accents**: Editorial Blue `#1E56B8`, Forest Mint `#186E48`, Burnt Amber `#9A5804`, Crimson Ink `#B82E37`
- **High-Contrast CTA**: Pure Charcoal `#1C1C1B` fill with `#FAF8F4` warm white text
- **Code & Diff**: Islands Light syntax (`#FCFBF8` canvas) + crisp ice-blue/mint/blush IDEA light diff bands

### Embedded Terminal Invariant
- Interactive PTY surfaces (Terminal & SSH) remain deep charcoal (`#131417`) in both themes so standard ANSI escape colors remain legible and never wash out on light surfaces.

## 3. Typography & Visual Discipline

- **Harmonic 6-Tier Scale (CJK ≥ 12px Floor)**: Anchored to `16px` root (`theme.rs` helpers `text_micro` / `text_caption` / `text_ui` / `text_body` / `text_subtitle` / `text_title`):
  - `text_micro` (`11px`): ASCII/numeric micro-badges only (`DEV`, `Ctrl K`, unread/count badges)
  - `text_caption` (`12px`): CJK legibility floor — rail labels, status bar, context/quota pills, execution trace, branch chips, timestamps
  - `text_ui` (`13px`): Primary chrome — sidebar items, buttons, inputs, search bar, model/mode pickers, menu rows
  - `text_body` (`14px`): Reading & writing prose — AI Markdown replies, user message bubbles, composer textarea
  - `text_subtitle` (`16px`) / `text_title` (`18px`): Section/modal headings and page titles
- **Sans-serif content + Monospace metadata**: Labels and body prose use the UI sans-serif family; counts, shortcuts (`Ctrl K`), timestamps, line numbers, token/quota figures, and uppercase section labels use monospace (`mono_font_size = 0.88 × root`) for crisp scanning rhythm.
- **No box-in-box clutter**: Sidebar items sit directly on `BG_PANEL` without resting borders; only the active selection uses a borderless soft rounded pill (`BG_ACTIVE`).
- **De-noised icons**: Navigation and tree icons default to muted neutral tones (`TEXT_MUTED` / `TEXT_SECONDARY`) and illuminate only on active/running semantic states.
- **Tree hierarchy**: Parent → child collections (Projects → Sessions) use hairline tree guides rather than heavy nested cards.
