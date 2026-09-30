# Zeron design system & UI architecture recon

Repo root (R): /tmp/claude-0/-home-user-seiton/f21d0a57-114d-56b8-8c23-6c07fd686596/scratchpad/ref/zeron
All paths below are relative to R. Source is Rust workspace v0.2.99, edition 2024.

## 0. Key finding
There is NO reusable component library. `crates/ui` (zeron-ui, ~105k LOC) is the whole app frontend: shell.rs (16k lines), composer.rs (14k), transcript.rs (14k), pickers.rs (7.8k). "Components" are free functions returning `gpui::Div` styled from a `Theme` global (e.g. `popover_card(theme)`, `btn_ghost(theme,..)`), NOT structs with builder APIs. zeron-ui depends on zeron-proto/doc/engine/harness/rpc/update/syntax/markdown, so it cannot be copied wholesale. The reusable value is (a) `crates/theme` (schema, mostly pure), (b) the token/paint logic in `crates/ui/src/{theme,motion,popover,frost,typography,icons}.rs` and `settings/widgets.rs`, (c) assets (Geist fonts, icons, file-icons), which can be lifted file by file.

## 1. Toolchain / deps
- rust-toolchain.toml: channel "stable" + rustfmt, clippy. Edition 2024. License field: MIT.
- GPUI: NOT crates.io, NOT Zed directly. `gpui`, `gpui_platform`, `gpui_tokio` from git `https://github.com/zeronsh/zui` rev `18a89af04cfe079d55275b111ac349d5640d9cda` (Cargo.toml L79-87). Fork extracted from wingleeio/zed e2ddcc6; adds BackdropBlur, EdgeFade primitives, wgpu blur (frosted glass on Linux), rounded image masks, ImageSource::evict, GPL tracing crates removed. Apache-2.0 (Zed's LICENSE-APACHE, (c) Zed Industries). gpui_platform features: wayland, x11, font-kit, runtime_shaders.
- `gpui-base` = git `zeronsh/gpui-component` rev 103f13da91ff2c7c52941bdc2b1910f29716dc19 (fork of longbridge gpui-component core, v0.5.2, Apache-2.0). Used for: `gpui_base::init(cx)`, text `input` (Rope, Position, Undo/Redo/Paste/SelectAll actions, InputEvent) and scrollbar styling (`gpui_base::Theme::global_mut(cx).scrollbar.styles`, synced in ui/src/theme.rs `sync_gpui_base_scrollbar`). ARCHITECTURE.md L173 says they deliberately avoid Zed's GPL `ui`/`theme`/`markdown`/`editor` crates.
- Other: tokio 1 (full) bridged via `gpui_tokio`; reqwest 0.12 (rustls-tls, json, stream, system-proxy) is the HTTP client (client/engine/harness/sync/update/ui); tokio-tungstenite 0.24 (WS); rusqlite 0.32 bundled; serde/serde_json/json5; loro 1.13 (CRDT); pulldown-cmark 0.12; alacritty_terminal 0.26; tree-sitter 0.26 (zeron-syntax); usvg 0.46 + image 0.25 (svg/raster); mermaid-rs-renderer =0.3.1; rust-embed =8.7.2; fontdb + ttf-parser (font probing); mimalloc 0.1 (v2, macOS only); wry 0.56 (macOS webview); anyhow, thiserror, tracing, uuid, chrono.

## 2. Theme
### 2.1 Architecture
- Two layers. `crates/theme` (zeron-theme; deps only serde/json5/plist/sha2/clap/anyhow, NO gpui) holds source-neutral `ThemeFamily`/`ThemeVariant`/`ThemeColors`/`AccentRoles`/`TerminalPalette`/`SurfaceTreatment`, the built-in registry (`builtins.rs`, 30 variants / 19 families: Zeron, VS Code, Catppuccin, Tokyo Night, Dracula, GitHub, Ayu, Gruvbox, Rose Pine, Nord, One Dark, ...), a custom library (`library.rs`) and a VS Code theme importer (`vscode.rs`). Docs: docs/theme-system.md.
- `crates/ui/src/theme.rs` (3028 lines) resolves that into a gpui-typed `Theme` struct of `Hsla` tokens and installs it as a gpui `Global` (`impl Global for Theme`, read with `Theme::of(cx)`; `cx.set_global(next)` in `Theme::install`). Because many paint helpers have no `cx`, appearance is mirrored in an `AtomicU8` (`current_appearance()`), plus `style_generation()` counter to invalidate caches. Context-free helpers: `ink(a)`, `hairline(a)`, `wash(a)`, `scrim(a)`, `band()`, `glass_selected_bg()`, `card_selected_bg()`, `user_bubble_bg()`, `card_selected_shadows()`, `neutral(l)`, `grey(u8)`, `oklch(l,c,h)`.
- Principle: "numbers drive layout, colors are paint". Alphas are quoted in dark-mode terms; light derives (INK_FILL_SCALE=1.0, INK_HAIRLINE_SCALE=1.35 capped 0.5).
- Appearance: `Appearance::{Dark,Light}` (default Dark), follows OS via `Appearance::from_window` / `appearance::observe_window`; user pref in ui/src/appearance.rs. Accent presets: Zeron(indigo default), Orange, Amber, Green, Cyan, Blue, Pink. `SurfacePreference`: ThemeDefault/Frosted/Opaque. Zeron variants default to Frosted.

### 2.2 Zeron Dark tokens (theme.rs `dark_with_accent`, L1147)
oklch neutrals = Tailwind v4 neutral scale (chroma 0). Approx hex in parens.
- bg (main panel) grey(6) #060606; surface (shell/sidebar) grey(13) #0d0d0d; surface_raised neutral(.235) (~#222); surface_raised_hover neutral(.29)
- surface_card #0e0e0e; surface_dialog #101010; surface_overlay (popover/palette) #161616
- element_hover white-ish hsla(0,0,.92,.11); element_active hsla(0,0,.92,.16)
- border white@0.08; border_strong white@0.14; input_bg white@0.03; band black@0.16
- text neutral(.922) (#e5e5e5); text_muted neutral(.708) (#a1a1a1); text_faint neutral(.556) (#737373); text_dim #989898
- solid (primary button plate) neutral(.922); on_solid #0e0e0e
- accent primary oklch(.673 .182 276.935) (indigo-400); accent_strong oklch(.585 .233 277.117); accent_wash = strong@0.45; selection = accent@0.35; on_accent neutral(.985); caret = accent; code_wash accent@0.12
- danger oklch(.704 .191 22.216); danger_muted oklch(.808 .114 19.571); danger_strong oklch(.58 .16 25)
- warning oklch(.828 .189 84.429); warning_muted oklch(.924 .12 95.746)
- success oklch(.765 .177 163.223); success_muted oklch(.845 .143 164.978)
- diff_add = success, diff_del = danger, diff_hunk_bg hsla(.6,.35,.6,.05); cursor white@.35
- scrim black@0.60 (`SCRIM_ALPHA_DARK`); modals use 0.35.
### 2.3 Zeron Light tokens (L1228)
- bg #ffffff; surface neutral(.968) (~#f5f5f5); surface_raised neutral(.940); raised_hover neutral(.900); card/dialog/overlay all #ffffff (separation via border+shadow)
- hover hsla(0,0,.10,.06); active hsla(0,0,.10,.10); border black@.10; border_strong black@.17; input_bg #fff; band black@.045
- text neutral(.25); muted neutral(.439) (#525252-ish); faint neutral(.535); dim neutral(.50)
- solid neutral(.205); on_solid neutral(.985)
- accent oklch(.511 .262 276.966) for both primary and strong; wash = primary@0.10; selection @0.24
- danger oklch(.577 .245 27.325); danger_muted oklch(.505 .213 27.518); danger_strong oklch(.51 .20 25)
- warning oklch(.555 .163 48.998); success oklch(.596 .145 163.225); success_muted oklch(.508 .118 165.612)
- scrim black@0.32 * (a/0.6). cursor black@.55.
### 2.4 Other accent pairs (dark primary/strong; light both = primary), oklch
Orange (.75 .18 55)/(.54 .19 55), light .50 .19 55; Amber (.80 .17 84)/(.52 .14 84), light .48 .14 84; Green (.75 .17 150)/(.50 .15 150), light .46 .14 150; Cyan (.76 .13 205)/(.49 .12 205), light .45 .11 205; Blue (.70 .17 255)/(.50 .20 255), light .47 .21 255; Pink (.72 .18 350)/(.51 .20 350), light .48 .20 350. Three-tone pixel glyph palette `GlyphPalette` (light/mid/deep) derived from accent.
### 2.5 Syntax palette (theme.rs SyntaxPalette::dark/light)
Hues from git-graph lanes at 72% saturation: keyword/function/heading/strong = indigo; string/constant/raw = emerald; number/type/attribute/property = amber; tag/link/macro/escape = pink; invalid = danger; variable/punct = text; comment = neutral(.60) dark / (.48) light. Dark oklch: indigo .673/.182/276.9, pink .718/.202/349.8, emerald .765/.177/163.2, amber .828/.189/84.4. Light: indigo .47/.20/276.97, pink .47/.17/.58, emerald .46/.11/163.2, amber .47/.12/49.0.
### 2.6 Layout constants (theme.rs L815-846)
HEADER_HEIGHT 44; TITLEBAR_HEIGHT 38 (+4 top pad); STATUS_STRIP_HEIGHT 24; TRANSCRIPT_FADE_BAND 24; BUBBLE_RADIUS 16; PANEL_RADIUS 10; CONTROL_RADIUS 6; spacing SPACE_XS/SM/MD/LG = 4/8/12/16; TEXT_STACK_GAP 1. Ad hoc radii in use: menu card 12 (`popover::CARD_RADIUS`), menu item = 12-1-4 = 7, dialog 16, dialog field/button 8, key cap 5 (h22), palette 14, Linux window corner 10. Sidebar 224..400 default 256 (settings.rs L34-36); right pane min 360; files panel 220..440; chat panel min 300; transcript width 560..1200 default 736; min window 900x600, default 1320x880; terminal min h 160. Sidebar list gap 2, session slot 61.
### 2.7 Borders/shadows/glass
- Borders = 1px hairlines via `theme.border` or `hairline(0.07..0.10)`. Separator: 1px `hairline(.07)`, bleeds over card inset.
- Shadows: gpui `shadow_lg()` only on OPAQUE cards (drop shadows show through frost). Selection = 0-blur 1px INSET ring (`card_selected_shadows`: dark hairline .09, light black .07). No drop shadow under selected chips.
- Frost/glass: `frost.rs` (`frosted(radius, blur, child)`, MENU_BLUR=16) uses fork's BackdropBlur. Window glass: `GLASS_ALPHA` 0.80 (macOS/Windows), 1.0 (Linux = opaque); `glass()` = surface@alpha, contrast-checked (text 4.5:1, muted 3:1). Panel bg glass = bg@0.4. `for_popup()` adjusts muted text for frosted popovers.
### 2.8 Typography
- Fonts bundled and embedded via include_bytes! in ui/src/typography.rs L253: Geist (Regular/Medium/SemiBold/Bold + Italics) and Geist Mono (same), 16 TTFs in crates/ui/assets/fonts/, v1.7.2 from vercel/geist-font, SIL OFL 1.1 (assets/fonts/licenses/Geist-OFL.txt). Registered via `cx.text_system().add_fonts`. Families: "Geist" (UI), "Geist Mono" (code, terminal). Fallbacks: Helvetica/Menlo (mac), Segoe UI/Consolas (win), DejaVu Sans/Mono (linux). User can pick System UI (".SystemUIFont") or any installed family.
- Sizes are rem-based: `window.set_rem_size(px(base))`, base default 16 (choices 12,13,14,15,16,18,20); `typography::ui_rems(px_at_16)`. Common sizes: 13 (menus, buttons, body dialog), 14 (fields), 15 semibold (dialog title), 12 (chips/notices), 10 medium uppercase hair-space tracked (menu headings), 10.5 (key hints). Code 12.5px, terminal 13px (absolute px, min 8 max 32). Weights used: NORMAL, MEDIUM, SEMIBOLD. No letter-spacing in gpui at this rev (hair spaces U+200A emulate tracking). Line height e.g. 19px for 13px body.
### 2.9 Motion (ui/src/motion.rs, 1421 lines)
Exact CSS cubic-bezier evaluator `CubicBezier`. Curves: EASE_OUT_EXPO (.16,1,.3,1), EASE_OUT_QUINT (.22,1,.36,1), EASE (.25,.1,.25,1), EASE_OUT (0,0,.58,1), EASE_IN_OUT (.42,0,.58,1), EASE_TAILWIND (.4,0,.2,1). `MotionSpec::new(ms, curve)` presets: FADE_IN 500 expo; FADE_QUICK 150 ease; MENU_IN 140 ease; MENU_OUT 100; DIALOG_IN 180; SPLASH_OUT 500+150 delay; RESIZE 200 ease-out; TAB_SLIDE 150 ease-out; COLLAPSE 180 ease-out; NEW_THREAD_TRANSITION 420 quint; CHEVRON 200; SCROLL_GLIDE 500 in-out; HOVER_FADE 150 tailwind; ZERON_PULSE 2400; GRADIENT_SPIN 750. Helpers: `fade_in/settle_down/fade_quick/menu_in/menu_out/dialog_in/splash_out(id, el)` wrapping gpui `with_animation`; `hover_blend(key, rest, hover)` + `hover_listener` (per-key hover fade state, so every hover wash fades 150ms); `set_reduced_motion`, `ReduceMotion::{System,On,Off}`, pause animations in background. Scrollbar (popover.rs L1369+): thumb 3px (5 hover), hit 10, min thumb 24, linger 1400ms, fade 260ms.

## 3. Components (all under crates/ui/src; free functions over `&Theme`, returning gpui elements)
- Buttons: popover.rs `btn_ghost(theme,label,fade_key)` (px12 py6 r8 13px, muted->text, wash 0->ink .06), `btn_primary` (bg theme.text, on_solid, medium, hover opacity .9), `btn_danger` (danger_strong, white). settings/widgets.rs `action_button(theme, ActionTone)`, `text_action`, `ghost_action`. Icon buttons are inline in shell.rs (24/28px squares).
- Inputs: text input is gpui-base `input` (Rope/undo) wrapped in composer.rs (14k-line hand-rolled composer, IME, mentions, attachments); `dialog_field(input)` frame (r8, hairline .08, ink .04, 14px, px12 py8); `search_input_frame`; `settings::widgets::toggle_switch(theme,on,key)` (animated 180ms cubic-out travel), `select`/`Select<V>` + `SelectOption` dropdown (widgets.rs L1178-1300, `select_trigger/select_menu/select_row/select_check`), `dropdown()`, `option_card`.
- Lists / menus: popover.rs `menu_row(theme, active, fade_key)` (gap10 px8 py6 r7, 13px), `menu_row_nav`, `menu_heading` (10px uppercase), `menu_separator`, `menu_section`, `completion_card/list/row_content`, `faded_menu_list`, `menu_scroll_host/list`, `menu_step`, `match_rank/filter_indices` (fuzzy), `classify_key`->`MenuKey`, `skeleton_rows/skeleton_bar`. Transcript virtualization = gpui `list()` + `ListState` (transcript.rs). `rail.rs` = scroll minimap ticks.
- Popovers/menus: `popover_card(theme)` (1px border, r12, inset 4, gap 2, 13px), `anchored_menu{,_below,_below_end,_right,_above,_above_end,_at}`, `nested_menu`, `full_width_menu_above`, `Popup<T>` state machine with animated close (`begin_close/finish_close/reap_popup`), `popover/contained.rs`, `popover/hover_intent.rs`. Pickers: pickers.rs (harness/model, project, branch pickers). Floating layer = `gpui::deferred(anchored())`.
- Modals/dialogs: `modal(id, viewport, card)`/`modal_glass` (full-window scrim .35 + `dialog_in` + frosted card, priority 2), `dialog_card` (w360 p20 r16), `dialog_title` (15 semibold), `dialog_body`, `dialog_field`.
- Command palette: shell/command_palette.rs + popover `palette_card(theme,width,radius)` (hairline .10, shadow_lg), `palette_search_icon`, `key_cap`, `key_hint`, `key_hint_pair`, `kbd_hint`, recessed `band()` header/footer.
- Tabs: shell/tabs.rs (session tabs, drag-reorder 150ms sliding, 112px chips, 36px edge fade); settings section tabs `widgets::section_tab`, `tab_selection_t`.
- Sidebar: inline in shell.rs + shell/sidebar_sections.rs, sidebar_pins.rs, spaces.rs, project_icon.rs; glass surface, `edge_fade.rs` (`edge_faded(band, top, bottom, child)` scroll fade primitive), 28px footer buttons.
- Settings UI: settings.rs (persisted `UiSettings` JSON + pane widths), settings/*.rs pages; widgets.rs: `page_column/header/subtitle`, `section`, `section_card`, `card_row` (mx16 py12 min-h60, top divider), `row_title`, `row_tile`, `meta_line`, `badge/badge_active`, `error_strip/warning_strip`, `field_label`, `PageScroll`, `scroll_faded`, `rail`.
- Tooltips: widgets.rs `TextTooltip` + `text_tooltip(...)`.
- Toasts/notifications: no in-app toast stack. `notice.rs::notice_chip(theme, warning, label, msg, NoticeChipIcon)` = tinted inline error/warn chip (border accent@.16, bg accent@.05, r10/12); OS notifications via notify.rs (`post`, `on_click`); update banner app_update.rs; sounds in assets/sounds/*.wav (sound.rs).
- Loaders: loaders.rs `zeron_mark_loader`, `zeron_loader`, `gradient_spinner`, `mini_glyph_spinner`, `upload_progress_ring`, `splash_overlay`.
- Icons: ui/src/icons.rs. 115 SVGs in crates/ui/assets/icons/ (embedded with `include_bytes!` via `icon_assets!` macro; consts e.g. `icons::SETTINGS`, path "icons/x.svg"); mostly Solar Icons Linear (480 Design, CC BY 4.0 - attribution required) + hand-drawn ports + brand marks (claude/openai/cursor/...). Render: `icons::icon(icons::X).size(px(16.)).text_color(c)` (gpui `svg().path(..)`, tinted by text color). File/folder icons: assets/file-icons/{files,folders}/*.svg from "Symbols" (MIT, LICENSE.symbols) mapped by ui/src/file-icons.json + file_icons.rs. Sounds: appshot/attention/done/request .wav.
- Other: badges.rs, changes.rs (diff pane), history.rs (git graph), terminal/ (alacritty), markdown/ (renderer with selection/links/mermaid), image_viewer.rs, browser/ (wry webview).

## 4. App shell
- Window (ui/src/lib.rs `open_main_window`): 1320x880, min 900x600, geometry persisted; `TitlebarOptions{appears_transparent:true, traffic_light_position:(14,14)}`, `app_owns_titlebar_drag`; Linux `WindowDecorations::Client` with self-drawn caption buttons (shell.rs `render_linux_caption_controls`), Windows caption buttons 36px each (`WINDOWS_CAPTION_BUTTON_WIDTH`); `window_background` from theme (blurred on macOS/Windows). app_id "zeron".
- Custom unified 38px titlebar: traffic-light spacer + sidebar toggle/back/forward cluster (24px buttons, gap 2, group gap 8) + tabs. Content is an inset rounded card (PANEL_RADIUS) over the glass shell. Sidebar (left, resizable, animated `WidthTween`), main panel, optional right pane (changes/files/browser), bottom terminal dock, composer dock. Routes + browser-style nav history (shell.rs L813). Everything in one `shell::Shell` view (16k lines).
- Keybindings: gpui `actions!` (shell.rs L95, composer.rs L818, app_menus.rs, terminal/panel.rs, browser/mod.rs) + `cx.bind_keys([KeyBinding::new(&platform_combo("mod-k"), ToggleCommandPalette, None)])` in `shell::apply_keymap` (L399); user-remappable, settings/shortcuts.rs. macOS native menus in app_menus.rs (`cx.set_menus`).
- Entry: apps/zeron/src/main.rs -> `zeron_ui::run_app(UiConfig)`.

## 5. Assets / state / async
- Assets: `gpui_platform::application().with_assets(icons::Assets)`; `Assets` implements `gpui::AssetSource` chaining `ControlAssets` (icons, include_bytes!) and `file_icons::Assets`. Fonts via include_bytes! + `text_system().add_fonts`. (rust-embed is a dep, used for file icons.)
- Init order (lib.rs run_app): gpui_tokio init -> gpui_base::init -> settings -> typography::register_fonts -> typography::init -> theme_library::init -> appearance::init -> motion::init -> composer::init -> `cx.new(AppState)` -> bootstrap -> open window -> set_menus.
- State: one big `Entity<state::AppState>` (state.rs, 5k lines; `cx.notify()` on mutation, `EventEmitter` for events) held by `Shell` view; globals for Theme, settings, typography, motion; `Entity`/`WeakEntity` + `cx.observe/subscribe`; debounced settings persistence (`SavePolicy::Debounced`). Loadable<T> enum for async data (popover.rs).
- Async: gpui `cx.spawn(async move |cx| ..)`, `background_spawn` for markdown/syntax; engine on its own tokio Runtime, bridged with `gpui_tokio::Tokio::spawn(cx, fut)` -> gpui `Task`. futures mpsc channels for OS callbacks. HTTP: reqwest 0.12 (via engine/client crates).

## 6. Reuse map and license
License: MIT, (c) 2026 Wing (LICENSE). Bundled/derived: Geist fonts OFL-1.1; Solar Icons CC BY 4.0 (attribution needed; noted in icons.rs comments, check THIRD_PARTY_NOTICES lacks a dedicated Solar entry); Symbols file icons MIT; gpui/zui + gpui-component Apache-2.0; theme palette adaptations MIT (VS Code, Catppuccin, ...; Shades of Purple has "with condition" MIT). Keep LICENSE + THIRD_PARTY_NOTICES text if copying.
Copy-friendly:
- crates/theme (zeron-theme): no gpui, small deps; but `vscode.rs`/`library.rs` importers are optional bloat. `builtins.rs` Zeron variants are the source of the palette. (Note the ui crate reads `ThemeRegistry::active()` for terminal palette.)
- crates/ui/src/{motion.rs, frost.rs, edge_fade.rs, popover.rs, typography.rs, icons.rs, theme.rs}: portable in principle but each has crate-internal cross-refs (`crate::settings`, `crate::composer`, `zeron_syntax::HighlightKind`, `zeron_theme`); they need trimming. They also REQUIRE the zeronsh/zui gpui fork (BackdropBlur, EdgeFade, `Window::with_edge_fade`), not upstream Zed gpui.
- Assets: crates/ui/assets/fonts (16 TTF + OFL), assets/icons (pick needed SVGs), assets/file-icons.
Coupled to Zeron domain (do not copy): shell.rs, state.rs, transcript.rs, composer*.rs, pickers.rs, changes.rs, history.rs, queue.rs, files/, terminal/, browser/, settings/{accounts,harnesses,devices,...}, appshots*, proto/doc/engine/harness/rpc/sync/mcp/client/update crates, apps/ios, apps/landing, edge/.

## 7. Visual references
- README.md L7 embeds apps/landing/public/assets/app-screenshot.jpg; docs/screenshot.png (1.4MB).
- docs/screenshots/{command-palette,sidebar-layout,sidebar-sections,sidebar-view-menu,project-selector,browser,context-usage,...}/ (each has README.md + PNGs incl. light.png); docs/media/; docs/theme-system.md; docs/research/feature-inventory.md §1.12 (animation catalog) and docs/research/gpui.md (referenced by ARCHITECTURE.md §4; may need checking).

## 8. Recommendation
Re-implement, borrowing selectively. Do not copy crates/ui. Reproduce the look by (1) porting the token tables in section 2 into a small `theme.rs` Global with the ink/hairline/wash helpers, (2) copying assets/fonts + selected icons, (3) copying motion.rs curve/spec table and popover/dialog recipes (section 3 numbers), (4) depending on the same `zeronsh/zui` gpui rev if frosted glass/edge fades are wanted (otherwise upstream gpui and skip frost; Zeron's non-frost path is `input_glass_bg` + shadow_lg opaque cards). `crates/theme` can be vendored as-is if you want multi-theme support.
