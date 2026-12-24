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

### Pure Light (Clean Neutral — ChatGPT Desktop Inspired)
- **Surfaces**: Pure Airy White Canvas `#FFFFFF` → Chrome `#F7F7F8` → Panel/Sidebar `#F9F9FA` → Input `#FFFFFF` → Elevated Card `#FFFFFF` → Hover `#EFEFF1` → Active Pill `#E9E9EC`
- **Borders**: Hairline Neutral Zinc Subtle `#E4E4E7` / Strong `#D1D1D6`
- **Text**: Deep Obsidian `#0D0D0D` / Secondary `#4B4B52` (~8.6:1) / Muted `#6B6B76` (~5.3:1, WCAG AA+)
- **Restrained Accents**: Modern Blue `#2563EB`, Clean Emerald `#10A37F`, Burnt Amber `#B45309`, Pure Red `#DC2626`
- **High-Contrast CTA**: Pure Obsidian `#0D0D0D` fill with `#FFFFFF` text
- **Code & Diff**: Pure White syntax (`#FFFFFF` canvas) + crisp blue/emerald/rose IDEA light diff bands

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

## 4. Component Primitives & Concentric Geometry (`ui.rs` + `theme.rs`)

- **Concentric Radius Scale**: Never invent arbitrary `2px` sharp corners (`rounded_sm`). Use the 4-tier scale: `RADIUS_SM` (`6px` badges/inline chips), `RADIUS_MD` (`8px` buttons/inputs/menu rows/pills), `RADIUS_LG` (`12px` cards/popovers/modals), `RADIUS_XL` (`18px` elevated Composer).
- **Flat-to-Surface Borderless Controls (`ghost_pill_trigger`)**: Titlebar actions, status-bar toggles, subbar actions, and composer telemetry pills are transparent and borderless at rest, surfacing a soft `BG_HOVER` / `BG_ACTIVE` pill on interaction.
- **Segmented Controls (`segmented_track` + `segmented_item`)**: Recessed `BG_HOVER` track with a concentric floating `BG_CARD` active thumb and `tactile_shadow()` — shared across Settings presets, Diff modes, and Markdown editor modes.
- **Recessed Search Capsule (`search_pill_trigger` + `kbd_hint`)**: Borderless soft-filled search bar with clean monospace shortcut hint.
- **Pure-Icon Activity Rail (`rail_icon_button`, `46px` wide)**: `34x34px` icon-only square controls (`18px` icons) with tactile white keycap elevation in Light mode, graphite pill in Dark mode, hairline group divider, and hover tooltips — zero cramped text stacked underneath.
- **Continuous Shell + Floating Rounded Islands (`island_surface`)**: Titlebar, 46px Activity Rail, Sidebar (`SidebarLayout::panel()`), and Status Bar share one seamless borderless `BG_CHROME` shell (`#F3F4F6` Light / `#111215` Dark). Every workspace stage and the right Bot drawer float inside a `12px`-rounded `BG_CANVAS` island (`#FFFFFF` Light / `#16171B` Dark) with a single 1px hairline border — eliminating multi-line partition clutter.
