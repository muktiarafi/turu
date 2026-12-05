---
name: Turu Monitor
description: The web dashboard Turu serves itself, for checking on bots left running overnight.
colors:
  nila-ground: "#0e1226"
  nila-field: "#141936"
  nila-raise: "#1c2248"
  nila-sunk: "#0a0d1e"
  indigo-rule: "#2a3266"
  indigo-rule-soft: "#1f2651"
  mori-ink: "#eee6d3"
  mori-ink-2: "#b5b4cc"
  mori-ink-3: "#8d91b5"
  soga: "#d8995e"
  soga-hover: "#e4aa72"
  soga-ink: "#1d1307"
  soga-soft: "rgb(216 153 94 / .14)"
  jade: "#7fd3a7"
  kunyit: "#ebc55c"
  mengkudu: "#ef6f63"
  mana-blue: "#93a6ff"
  wax: "#eee6d3"
  wax-dim: "#343d78"
typography:
  title:
    fontFamily: "system-ui, -apple-system, \"Segoe UI\", Roboto, \"Noto Sans\", sans-serif"
    fontSize: "18px"
    fontWeight: 650
    lineHeight: 1.45
    letterSpacing: "-0.01em"
  headline:
    fontFamily: "system-ui, -apple-system, \"Segoe UI\", Roboto, \"Noto Sans\", sans-serif"
    fontSize: "16px"
    fontWeight: 650
    lineHeight: 1.45
  body:
    fontFamily: "system-ui, -apple-system, \"Segoe UI\", Roboto, \"Noto Sans\", sans-serif"
    fontSize: "14px"
    fontWeight: 400
    lineHeight: 1.45
    fontFeature: "\"tnum\""
  label:
    fontFamily: "system-ui, -apple-system, \"Segoe UI\", Roboto, \"Noto Sans\", sans-serif"
    fontSize: "13px"
    fontWeight: 550
    lineHeight: 1.45
    fontFeature: "\"tnum\""
  caption:
    fontFamily: "system-ui, -apple-system, \"Segoe UI\", Roboto, \"Noto Sans\", sans-serif"
    fontSize: "12px"
    fontWeight: 400
    lineHeight: 1.45
    fontFeature: "\"tnum\""
  mono:
    fontFamily: "ui-monospace, SFMono-Regular, Menlo, Consolas, monospace"
    fontSize: "12px"
    fontWeight: 400
    lineHeight: 1.55
rounded:
  xs: "4px"
  sm: "6px"
  md: "8px"
  lg: "10px"
  pill: "99px"
spacing:
  xxs: "4px"
  xs: "6px"
  sm: "8px"
  md: "12px"
  row: "14px"
  lg: "16px"
  xl: "20px"
components:
  button:
    backgroundColor: "transparent"
    textColor: "{colors.mori-ink}"
    rounded: "{rounded.sm}"
    padding: "0 12px"
    height: "32px"
  button-hover:
    backgroundColor: "{colors.nila-raise}"
  button-primary:
    backgroundColor: "{colors.soga}"
    textColor: "{colors.soga-ink}"
    rounded: "{rounded.sm}"
    padding: "0 12px"
    height: "32px"
  button-primary-hover:
    backgroundColor: "{colors.soga-hover}"
  button-danger:
    backgroundColor: "transparent"
    textColor: "{colors.mengkudu}"
    rounded: "{rounded.sm}"
    padding: "0 12px"
    height: "32px"
  button-pressed:
    backgroundColor: "{colors.soga-soft}"
    textColor: "{colors.soga}"
  button-icon:
    rounded: "{rounded.sm}"
    size: "32px"
  input:
    backgroundColor: "{colors.nila-sunk}"
    textColor: "{colors.mori-ink}"
    rounded: "{rounded.sm}"
    padding: "0 10px"
    height: "34px"
  segmented:
    backgroundColor: "{colors.nila-sunk}"
    rounded: "9px"
    padding: "3px"
  segmented-option:
    backgroundColor: "transparent"
    textColor: "{colors.mori-ink-2}"
    rounded: "{rounded.sm}"
    padding: "0 12px"
    height: "28px"
  segmented-option-selected:
    backgroundColor: "{colors.nila-raise}"
    textColor: "{colors.mori-ink}"
  sheet:
    backgroundColor: "{colors.nila-field}"
    rounded: "{rounded.md}"
  roster-row:
    backgroundColor: "{colors.nila-field}"
    textColor: "{colors.mori-ink}"
    padding: "9px 14px"
    height: "56px"
  roster-row-current:
    backgroundColor: "{colors.nila-raise}"
  roster-row-picked:
    backgroundColor: "{colors.soga-soft}"
  top-bar:
    backgroundColor: "{colors.nila-field}"
    textColor: "{colors.mori-ink-2}"
    padding: "0 20px"
    height: "56px"
  side-panel:
    backgroundColor: "{colors.nila-field}"
    width: "440px"
  dialog:
    backgroundColor: "{colors.nila-field}"
    textColor: "{colors.mori-ink}"
    rounded: "{rounded.lg}"
    padding: "20px"
    width: "420px"
  selection-bar:
    backgroundColor: "{colors.nila-raise}"
    rounded: "{rounded.lg}"
    padding: "8px 8px 8px 14px"
  toast:
    backgroundColor: "{colors.nila-raise}"
    rounded: "{rounded.lg}"
    padding: "9px 14px"
  update-chip:
    backgroundColor: "{colors.soga-soft}"
    textColor: "{colors.soga}"
    rounded: "{rounded.pill}"
    padding: "3px 9px"
  log:
    backgroundColor: "{colors.nila-sunk}"
    textColor: "{colors.mori-ink}"
    typography: "{typography.mono}"
    rounded: "{rounded.sm}"
    padding: "10px 12px"
---

# Design System: Turu Monitor

<!-- impeccable:design-map -->
Name: Turu Monitor
Colors: primary: soga #d8995e; tertiary: jade #7fd3a7; neutral: nila-ground #0e1226; primary: soga-hover #e4aa72; primary: soga-ink #1d1307; primary: soga-soft rgb(216 153 94 / .14) (+13 more in the sidecar)
Fonts: system-ui (title, headline, body, label, caption); ui-monospace (mono)
Spacing: xxs 4px, xs 6px, sm 8px, md 12px, row 14px, lg 16px, xl 20px
Radius: xs 4px, sm 6px, md 8px, lg 10px, pill 99px
North Star: "Reading the Cloth"
Rules:
- The One Mordant Rule. Soga is the only accent, and it marks action or selection.
- The Dye Means State Rule. Jade, kunyit and mengkudu always mean playing, degraded and trouble.
- The Mixed, Not Invented Rule. Tints come from `color-mix()` over existing roles (danger border = mengkudu 40% into rule; hover border = ink 22% into rule; band fill = mengkudu 7% into field).
- The Weight Before Size Rule. The scale runs only from 11 to 18px.
- The Steady Figures Rule. Numbers that update live (gold/h, kills, HP, run time) stay tabular and right-aligned in fixed-width columns.
- The Flat Cloth Rule. Surfaces in the flow of the page have no shadow.
Elevation:
- Float: 0 10px 30px rgb(3 5 15 / .5)
- Segment lift: 0 1px 2px rgb(0 0 0 / .25)
- Focus halo: 0 0 0 3px
Don't:
- Don't apply Nila to the egui desktop/Android UI.
- Don't introduce a purple or violet interface accent.
- Don't build a stat-tile header or a grid of bot cards.
- Don't put shadows on in-flow surfaces (see The Flat Cloth Rule).
- Don't use dye colours to decorate, or soga to signal state.
- Don't add type above 18px or introduce a webfont for the dashboard.
Do:
- Do keep Soga to action and selection: one filled primary per row or dialog, and everything else outlined or ghost.
- Do pair every dye with a word: "Running" in jade with a jade dot, "Script error" in mengkudu with a mengkudu dot.
- Do derive tints with `color-mix()` from the existing roles, and add each new token to both the dark and the light theme.
- Do keep roster columns on fixed grid tracks so live values change in place.
- Do use inline 16px stroke SVG icons (1.75 stroke, round caps) from the page's own symbol sprite.
- (+2 more)
Map: bot/assets/monitor/index.html
Map: egui_ui/src/gui/turu/theme.rs
Map: .impeccable/design.json
Full: .impeccable/design-full.md (read a section when you need its detail)
