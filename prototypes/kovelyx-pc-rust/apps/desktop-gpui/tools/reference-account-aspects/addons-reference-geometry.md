# Official 0.1.44-beta installed Addons manager

Release and tagged source: the same public versions and SHA-256 as the account
reference (tag source commit `e0625970a7e5770780c90afb5daf435492607394`).
The tool renders actual packaged Compose components from the Linux DEB using
ImageComposeScene on Swing's Event Dispatch Thread, dark theme, density 1 and
desktop UI scale 1. In the released theme, desktop font scale is 1.08; all
seven viewport heights are below the 820dp UI-scale minimum baseline.
This is component-level evidence; it does not demonstrate OS startup,
hardware, live sign-in, cloud synchronization, source admission or execution.

Both network socket creation and io_uring are denied and preflight checks
require EPERM for IPv4, IPv6 and Unix sockets. The real wide Settings shell
attempts its usual watch-party availability check, which fails locally with
EPERM before any network transport. No credentials, real session, account,
production metadata, install/refresh/configure/delete click or plugin
execution are used; no requests can leave the process. Only disposable
HOME/XDG paths and synthetic metadata repository state are used.

## Reproduction and route

The seven viewports have the same dimensions as the account matrix.
The released `MainTabsDestination` renders a collapsed 68dp desktop sidebar
in default Sidebar mode at outer width >=768dp. In this shell the Settings
content uses the split drawer only if available width >=960dp. Thus with the
collapsed sidebar it begins at outer width >=1028dp; 1280+ captures use
the genuine Settings shell, inline Addons requested page, and the 280dp category
drawer. Manual Addons navigation from narrow Content & Discovery uses
`AddonsSettingsRoute` -> `AddonsSettingsScreen` (standalone NuvioScreen with
sticky Back/title/fullscreen header and no outer navigation), so the narrow
captures call this exact released destination component. The named source
files at the public tag are:

- `composeApp/src/commonMain/kotlin/com/nuvio/app/MainTabsDestination.kt`
- `composeApp/src/commonMain/kotlin/com/nuvio/app/MainAppContent.kt`
- `composeApp/src/commonMain/kotlin/com/nuvio/app/features/settings/SettingsScreen.kt`
- `composeApp/src/commonMain/kotlin/com/nuvio/app/features/settings/SettingsFullScreenPages.kt`
- `composeApp/src/commonMain/kotlin/com/nuvio/app/features/addons/AddonsScreen.kt`
- `composeApp/src/commonMain/kotlin/com/nuvio/app/core/ui/Components.kt`
- `composeApp/src/commonMain/kotlin/com/nuvio/app/core/ui/Theme.kt`

The tag exposes the installed addon manager; it does not contain a separate
Addons Archive route. For each viewport the empty manager and two-row populated
manager render initial frames 63 and 79. Only the installed manager receives
wheel events at frames 90,135,180, saving additional frames 120,165,200.
Initial empty and installed frame 63 = 79 byte-for-byte in all 14 cases.

Fixtures: synthetic profile `fixture`, avatar #A459D1. Rows:

- Fixture Movies 1.2.3, enabled, synthetic movie catalog description,
  type movie, resources catalog + meta, one catalog Fixture catalog.
- Fixture Series 2.0.0, disabled, synthetic series catalog description,
  type series, one catalog resource, one catalog Fixture series, configurable.
- Both manifest URLs use reserved .invalid origins, no logo URL, no service
  interaction. Overview reads 2 Addons, 1 Active, 1 Catalogs (only enabled catalogs).

## Measured original geometry

All bounds inclusive, extracted from connected solid-color components at
frame79 (not anti-aliased borders). Source color samples: background #0D0D0D;
outer surface #1A1A1A; field/badge #222222; disabled Install #6D6D6D;
title #F5F7F8, muted text #969CA3, fallback extension icon #71BDE8.

| viewport | Overview | Add Addon | Empty Installed | Input fill | Install fill |
|---|---|---|---|---|---|
| 1280×720 | 388,193–1239,292 | 388,332–1239,493 | 388,533–1239,618 | 407,351–1220,404 | 406,424–1221,475 |
| 1280×800 | 388,193–1239,292 | 388,332–1239,493 | 388,533–1239,618 | 407,351–1220,404 | 406,424–1221,475 |
| 1680×720 | 388,193–1639,292 | 388,332–1639,493 | 388,533–1639,618 | 407,351–1620,404 | 406,424–1621,475 |
| 2560×720 | 388,193–2519,292 | 388,332–2519,493 | 388,533–2519,618 | 407,351–2500,404 | 406,424–2501,475 |
| 1024×576 | 16,101–1007,200 | 16,240–1007,401 | 16,441–1007,526 | 35,259–988,312 | 34,332–989,383 |
| 1024×768 | 16,101–1007,200 | 16,240–1007,401 | 16,441–1007,526 | 35,259–988,312 | 34,332–989,383 |
| 700×576 | 16,101–683,200 | 16,240–683,401 | 16,441–683,550 | 35,259–664,312 | 34,332–665,383 |

At bottom scroll frame200, the two installed cards in the wide 720px-high
viewports have y92–376 and y395–679 with x388..W-41, while 800px-high wide
uses y172–456 and y475–759. At narrow 576px height the first card is clipped
by the sticky header to y52–260, second y273–557, x16..W-17. Narrow 768px
height shows both (first y168–452, second y465–749). The first card's
large badge icon is 64px and contains a #71BDE8 extension glyph.
Observed full card height 285px; wide gap 18px, standalone gap 12px.

Wide shell: profile rail x0–67, category drawer x68–347, selected Media
row x80–335, y313–368. Inline Addons title around x435 y119, Back center
(406,130). Standalone header Back center (40,34), Addons x72, y18,
fullscreen icon center (W-40,34); sticky header Back shifts to y24 on scroll.

## Source rules for controls

Overview has three equal weighted stat columns separated by one-pixel,
64dp-high dividers and horizontal 10dp padding. Add section uses a single-line
URL field (56dp nominal), 18dp vertical gap, 52dp Install button disabled
when the input is blank. Outer cards use 18dp padding and 24dp radius.
Installed cards: 64dp badge, radius20, gap16, headline title + 8dp gap to
version; gap12 to toggle. Then vertical gap12, right-aligned reorder,
refresh, optional configure, delete controls separated by 8dp; delete
requires confirmation. After gap12/divider/gap18, status/resource/catalog
and conditional configurable badges (surface #222222, pill shape, 10dp
horizontal/6dp vertical padding, 10dp gaps). Description and type/resource
summary use body sizes with 16dp and 14dp spacing. Compact reorder drag
omits detail section, not normal compact window state.

Desk typography uses JetBrains Sans, factor 1.08; headlineLarge source
26sp/30sp line height, semibold, tracking -0.8sp; titleLarge 18/24sp
semibold; titleMedium 16/20sp semibold; bodyLarge 15/22sp, bodyMedium
14/20sp; labelMedium 12/14sp with +0.8sp tracking. Original font
licensing is independent of this capture tool; no fonts are copied or included.

Frame hashes are host-specific reference receipts, not universal expected
raster identity. Native comparison should explicitly identify geometry,
color and text mismatches, and never claim full parity from screenshots alone.
