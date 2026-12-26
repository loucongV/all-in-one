# All-in-One UI Design System (`UI-SYSTEM.md`)

Single Source of Truth for AIO's visual language, dual-theme semantic tokens, typography rhythm, and reusable UI primitives.

## 1. Source of Truth Locations

| Asset | Path |
| --- | --- |
| Design specification | `docs/UI-SYSTEM.md` |
| Dual-theme semantic tokens & GPUI theme sync | `crates/app/src/theme.rs` |
| Reusable UI primitives (menus, badges, shadows, triggers) | `crates/app/src/ui.rs` |
| Reusable chart & telemetry primitives (ring gauge, sparkline, bar, IEC formatters) | `crates/app/src/charts.rs` |
| Shared Agent/Bot composer shell & popovers | `crates/app/src/views/agent_stage/composer/controls.rs` |
| Theme preference persistence (`UiThemeMode`) | `crates/workbench/src/models.rs` (`UiPrefs::theme_mode`) |

**Hard rules**:
- Never scatter raw `c(0x...)` hex literals in view code when a semantic token exists in `crates/app/src/theme.rs`.
- All floating menus, dropdowns, section headers, and inline badges must compose from `crates/app/src/ui.rs`.
- Never use raw pixel sizes, Tailwind `.text_xs/sm/base/lg()`, or ad-hoc fractional `fs(...)` calls in views. Always use the 7-tier semantic typography tokens (`text_micro`..`text_title` / `TypographyExt::typo_*`) in `crates/app/src/theme.rs`, where `fs()` is intentionally module-private.
- Never auto-rescale UI font size by physical screen resolution or window width: keep a fixed `16px` logical root baseline (`UI_FONT_SIZE_DEFAULT`), let OS DPI handle HiDPI displays, and let users adjust explicitly via Settings presets or `Ctrl/Cmd + / - / 0`.

## 2. Dual Themes (Vibrancy Obsidian × Neutral Alabaster)

### Vibrancy Obsidian (Default Dark — Twin-Island Obsidian)
- **Window Backdrop**: Native translucent desktop shell (`MicaAltBackdrop` on Windows 11, `Blurred` on macOS, `Transparent` on Linux) tinted once at the root with the deepest obsidian trough `BG_SHELL` (`#09090CE8`, subtle `145°` gradient `#0C0C10E6 -> #09090CE8`). Titlebar, island gutter (`8px`), and bottom status bar inherit this recessed base with zero double-alpha seams.
- **4-Tier Luminance Hierarchy**: Deep Shell Trough `BG_SHELL` (`#09090CE8`) → Recessed Left Navigation Island `BG_SIDEBAR` (`#0E0E12`) → Elevated Right Workspace Island `BG_CANVAS` (`#141418`) → Grouped Panel `BG_PANEL` (`#18181E`) → Elevated Card `BG_CARD` (`#1F1F26`) → Floating Menu/Modal `BG_FLOAT` (`rgba(23,23,28,0.97)`).
- **Borders & Specular Rims**: Translucent white hairline scale (`BORDER_SUBTLE` `white@8%`, `BORDER_FLOAT` `white@14%`, `BORDER_STRONG` `white@16%`) paired with native GPUI `inset 0 1px 0` top rim highlights (`white@5%..14%`).
- **Text**: Pure Neutral Silver `#F4F4F6` / Prose `#CFCFD8` / Secondary `#A6A6B2` / Muted `#7A7A86`
- **Restrained Accents**: Sky Blue `#60A5FA`, Emerald `#34D399`, Amber `#FBBF24`, Coral `#F87171` (each with `14%–15%` translucent soft backgrounds)
- **High-Contrast CTA**: Restrained Silver-White `#ECECEF` (`#FFFFFF` hover) with `#09090B` ink text and top specular highlight
- **Code, Diff & Prose**: Deep Obsidian code surface (`#0F1014` bg, `#15161C` header, `#E4E6EC` text, `white@4.5%` active line), clean `11%` translucent green/coral diff bands, and unified `apply_prose_text_view()` Markdown code blocks, single-layer inline code highlight (`white@6.3%`), blockquote rails (`white@34%`), and tables.

### Neutral Alabaster (Light — Eye-Comfort Twin-Island Alabaster)
- **Window Backdrop**: Calm neutral stone shell `BG_SHELL` (`#E2E4E8E8`) over native MicaAlt / macOS Blurred.
- **4-Tier Luminance Hierarchy**: Neutral Stone Trough `BG_SHELL` (`#E2E4E8E8`) → Soft Alabaster Navigation Island `BG_SIDEBAR` (`#ECEDF0`) → Glare-Free Gypsum Workspace Island `BG_CANVAS` (`#F5F6F8`) → Grouped Panel `BG_PANEL` (`#EFEFF3`) → Gently Lifted Card `BG_CARD` (`#FAFAFC`) → Frosted Floating Menu/Modal `BG_FLOAT` (`rgba(250,250,252,0.97)`).
- **Borders & Specular Rims**: Neutral graphite hairlines (`rgba(31,35,41,0.10..0.19)`) paired with soft pure-white `inset 0 1px 0` rim highlights and neutral optical elevation shadows.
- **Text**: Soft Matte Charcoal `#272C35` / Prose `#3B414C` / Secondary `#4B5360` / Muted `#5E6775`
- **Restrained Accents**: Cobalt `#2D68D6`, Emerald `#15855E`, Deep Amber `#9A5B08`, Crimson `#CC3B48` (each with `10%–11%` translucent soft backgrounds)
- **High-Contrast CTA**: Crisp Cobalt `#2D68D6` (`#2356B8` hover) with `#FFFFFF` ink text
- **Code, Diff & Prose**: Glare-free Alabaster code surface (`#F5F6F8` bg & gutter, `#ECEEF2` header, `#2B313B` text, `cobalt@5%` active line) + crisp `8%–9%` emerald/crimson diff bands.

### Embedded Terminal Invariant
- Interactive PTY surfaces (Terminal & SSH) share `--ui-code-bg` (`#0F1014`, `#E4E6EC` foreground) in both themes so standard ANSI escape colors remain crisp and seamlessly matched to code surfaces.

## 3. Typography & Visual Discipline

- **Harmonic 7-Tier Paired Scale (Size + Line Height, CJK ≥ 12px Floor)**: Anchored to a fixed `16px` logical root (`theme.rs` helpers `text_*` / `lh_*` and `TypographyExt::typo_*`):
  - `Micro` (`11px / 13px`, `1.18×`): ASCII/numeric micro-badges only (`DEV`, `Ctrl K`, unread/count badges, HTTP method tags) — never used for CJK text.
  - `Caption` (`12px / 17px`, `1.42×`): CJK legibility floor — status bar, metadata, context/quota pills, execution trace, branch chips, timestamps, helper hints.
  - `Nav` (`13px / 18px`, `1.38×`): Compact navigation & dense tree rows — topbar domain tabs, sidebar session/tree labels, tool-window tabs.
  - `Ui` (`14px / 20px`, `1.43×`): Primary interactive chrome — buttons, inputs, search bar, model/mode pickers, menu rows, modal controls (matches WinUI 3 Fluent 2 `14epx / 20px` and crisp 96-DPI CJK hinting).
  - `Body` (`15px / 24px`, `1.60×`): Editorial reading & writing prose — AI Markdown replies, Wiki reader, user message bubbles, composer textarea. Markdown surfaces pair this with `markdown_prose_style()` (`0.875rem` paragraph gap + Islands syntax highlight) and `PROSE_MAX_WIDTH_REMS` (`50rem` / `800px`) comfortable line measure.
  - `Subtitle` (`16px / 22px`, `1.38×`): Section, card, and modal headings.
  - `Title` (`20px / 26px`, `1.30×`): Top-level page titles (Settings, Onboarding, Welcome hero).
- **Fixed Logical Baseline (Desktop Standard)**: Never scale fonts automatically with screen resolution or window width. HiDPI displays (2K / 4K / Retina) are handled by OS DPI scaling; users adjust zoom explicitly via Settings presets (`紧凑 15px` / `标准 16px` / `舒适 17px` / `大号 18px`) or `Ctrl/Cmd + / - / 0`.
- **Sans-serif content + Monospace metadata**: Labels and body prose use the UI sans-serif family; counts, shortcuts (`Ctrl K`), timestamps, line numbers, token/quota figures, and uppercase section labels use monospace (`mono_font_size = 0.88 × root`) for crisp scanning rhythm.
- **No box-in-box clutter**: Sidebar items sit directly on `BG_SIDEBAR` without resting borders; only the active selection (`sidebar_selectable_row`) elevates with `BG_ACTIVE` + crisp border + `2.5px` left vertical accent bar (`CTA_BG` Dark / `ACCENT_BLUE` Light).
- **De-noised icons**: Navigation and tree icons default to muted neutral tones (`TEXT_MUTED` / `TEXT_SECONDARY`) and illuminate only on active/running semantic states.
- **Tree hierarchy**: Parent → child collections (Projects → Sessions) use hairline tree guides rather than heavy nested cards.

## 4. Component Primitives & Concentric Geometry (`ui.rs` + `theme.rs`)

- **Concentric Radius Scale**: Never invent arbitrary `2px` sharp corners (`rounded_sm`). Use the 3-tier scale: `RADIUS_SM` (`6px` badges/inline chips), `RADIUS_MD` (`8px` buttons/inputs/menu rows/pills), `RADIUS_LG` (`14px` twin islands/cards/popovers/modals/composer).
- **Flat-to-Surface Borderless Controls (`ghost_pill_trigger`)**: Titlebar actions, status-bar toggles, subbar actions, and composer telemetry pills are transparent and borderless at rest, surfacing a soft `BG_HOVER` / `BG_ACTIVE` pill on interaction.
- **Segmented Controls (`segmented_track` + `segmented_item`)**: Recessed `BG_INPUT` track with a concentric floating `BG_CARD` active thumb and `tactile_shadow()` — shared across Settings presets, Diff modes, and Markdown editor modes.
- **Unified Filter Input (`ui::search_filter_input`)**: `32px` height (`h-8`), `RADIUS_MD`, `BG_INPUT` → `BG_CARD` on focus, `BORDER_SUBTLE` → `BORDER_STRONG` on focus, `control_inset_shadow()`, round clear `×` button, and native click-outside blur (`on_mouse_down_out`).
- **Top Navigation Bar (`chrome.rs`, `46px` header + hairline)**: Replaces the legacy left icon rail with a clean borderless horizontal domain switcher (`对话 | 代码 | 终端 | 主机 | 数据 | 知识库`) where only the active tab elevates into a crisp bordered rounded pill, paired on the right with `命令面板 Ctrl K`, `Bot`, and `主题 / 设置` capsules.
- **Twin-Island Shell Architecture**: Both the recessed left navigation sidebar (`SidebarLayout::panel()` on `BG_SIDEBAR`) and the lifted right main workspace (`island_surface()` on `BG_CANVAS`) float symmetrically (`14px` corners, `12px` outer inset, `8px` center trough) on top of the deeper translucent `shell_background()` backdrop (Windows 11 `MicaAltBackdrop` / macOS `Blurred`), giving clear left-vs-right luminance hierarchy across all domains.
