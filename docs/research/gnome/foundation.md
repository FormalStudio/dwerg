# Foundation: type, colour, shape, motion

Units are logical pixels. `css:` names a selector in the compiled 51.2 theme (`gnome-shell-dark.css`,
`gnome-shell-light.css`). `sass:` is a file in `data/theme/gnome-shell-sass/`. Other files are in `js/ui/`.

## Units and scale

* The base font is Adwaita Sans 11 pt, 14.667 px at 96 dpi (`sass:_common.scss`; geometry.json reports
  `14.666px` for every body label). `em` in the theme is that size, so `em` lengths grow with the text
  scaling setting and `px` lengths do not.
* Many paddings and icon sizes that look like pixels are `em`: 1.091em = 16, 0.818em = 12, 0.409em = 6,
  2.182em = 32. Icons and the insides of cards follow large text. Gaps between surfaces stay fixed.
* At monitor scale 2 every logical size here doubles in device pixels. The same scenes at both scales have the
  same layout (compare `shots/*-1.png` with `shots/*-2.png`). Text is not measured the same, though: the message in
  `calendar-dark-1.png` is cut and in `calendar-dark-2.png` it just fits.
* The automatic scale targets 110 dpi for laptop and desktop screens and 135 dpi for phone sizes
  (mutter `meta-monitor.c:UI_SCALE_LARGE_TARGET_DPI`, `UI_SCALE_MOBILE_TARGET_DPI`). It never goes below a
  logical area of 600 x 600 (`MINIMUM_LOGICAL_AREA`).

## Type

All from `sass:_common.scss`; the em values are in the compiled theme.

| Role | Size | Weight | Used for |
| --- | --- | --- | --- |
| Lock clock | 72 pt (6.546em) | 800 | `css:.unlock-dialog-clock-time` |
| Title 1 | 20 pt (1.818em) | 800 | folder name; the lock date uses the size at weight 400 |
| Title 2 | 15 pt (1.364em) | 800 | dialog title, big date in the calendar |
| Title 3 | 15 pt (1.364em) | 700 | quick settings submenu header |
| Title 4 | 13 pt (1.182em) | 700 | parental control screens, login buttons |
| Heading | 11 pt | 700 | panel, tile titles, notification titles |
| Body | 11 pt | 400 | menus, message text |
| Caption heading | 9 pt (0.818em) | 700 | submenu subtitle |
| Caption | 9 pt | 400 | tile subtitle, message time |

The panel, the lock clock, week numbers and forecast temperatures use tabular figures
(`css:#panel`, `.unlock-dialog-clock-time`).

## Shape

| Token | Value | Source |
| --- | --- | --- |
| Base padding | 6 | `sass:_common.scss` |
| Base margin | 4 | same |
| Base radius | 8 | same; buttons, entries, menus inside cards |
| Card | radius 12, padding 12, margin 4 | `css:.calendar`, `.events-button` |
| Menu | radius 20, padding 6, item radius 12 | `css:.popup-menu-content` |
| Dialog | radius 18, padding 24 | `css:.modal-dialog` |
| Notification banner | radius 16 | `css:.notification-banner` |
| Message in the calendar | radius 18 | `css:.message-view .message` |
| Calendar popover | radius 30 | `css:.datemenu-popover` |
| Quick settings | radius 36, padding 18 | `css:.quick-settings` |
| Dash, switcher | radius 28 | `css:.dash-background`, `.switcher-list` |
| App tile | radius 24 (16 in the dash) | `css:.overview-tile` |
| Folder dialog | radius 64 | `css:.app-folder-dialog` |
| Workspace in the overview | radius 30 | `workspace.js:BACKGROUND_CORNER_RADIUS_PIXELS` |
| Pill | 999 | tiles, entries, OSD, panel buttons, labels |

## Colour

The shell reads the desktop colour scheme, and its user session mode is `prefer-dark` (`sessionMode.js`). So the
default setting `default` gives **light apps under a dark shell**. Only `prefer-light` loads the light sheet
(`main.js:getStyleVariant`). The Dark Style tile switches between `prefer-dark` and `default`
(`status/darkMode.js`), so it never shows the light shell. The `light` shots use `prefer-light`.

Dark and light differ only for surfaces that sit on the desktop. The overview, dash, search, lock screen,
greeter, OSDs, switchers, the screenshot panel and the on-screen keyboard are dark in both schemes.

| Role | Dark | Light | Source |
| --- | --- | --- | --- |
| Panel | `#000000` | `#fafafb` | `css:#panel` |
| Menu, dialog background | `#36363a` | `#fafafb` | `css:.popup-menu-content`, `.modal-dialog` |
| Menu border | `#424247` | `#e6e6eb` | `css:.popup-menu-content` |
| Text | `#ffffff` | `#222226` | `css:stage` |
| Card | `#47474c` | `#ffffff`, 1 px border black 9% | `css:.events-button` |
| Notification | `#54545a` | `#ffffff` | `css:.message` (the later `.message` rules win per state) |
| Second, third card in a stack | `#45454a`, `#3d3d42` | `whitesmoke`, `#ededed` | `css:.message:second-in-stack`, `:lower-in-stack` |
| Message header text | `#b2b2b4` | `#6b6b6e` | `css:.message-header` |
| Entry | `#48484c` | `#e0e0e1` | `css:StEntry` |
| Slider track | white 10% | `#222226` 10% | `css:.slider` |
| Slider handle | `#e8e8e8` | `#222226` | `css:.slider`; `quick-settings-light-1.png` |
| Switch track, off | white 15% | black 15% | `css:.toggle-switch` |
| Switch handle | `#d7d7d8` | white | `css:.toggle-switch .handle` |
| Separator | white 10% | `#222226` 15% | `css:.popup-separator-menu-item-separator` |
| Submenu inset | `#56565c` | `#cacad4` | `css:.popup-sub-menu` |
| Destructive | `#c01c28` | `#e01b24` | `css:.slider -barlevel-overdrive-color` |
| Warning | `#cd9309` | `#e5a50a` | `css:.end-session-dialog-battery-warning` |

Always dark:

| Role | Colour | Source |
| --- | --- | --- |
| Overview background | `#222226` | `css:#overviewGroup` |
| Dash, search cards, folder dialog | `#38383b` | `css:.dash-background`, `.search-section-content` |
| Search entry | `#404045` in dark, `#47474b` in light | `css:.search-entry` |
| OSD, switcher, keyboard, screenshot panel | `#2e2e33`, 1 px border white 2% | `css:.osd-window`, `.switcher-list` |
| Tooltip, window title, dash label | black 90%, 1 px border white 10% | `css:.dash-label` |
| Thumbnail | `#46464e` | `css:.workspace-thumbnail` |
| Backdrop during a workspace switch | `#2e2e33` | `css:.workspace-animation` |

State colours are computed from the base colour (`sass:_drawing.scss`):

* Raised buttons mix 9% (dark) or 12% (light) of the text colour into the surface. Hover moves lightness by 4%,
  pressed by 9%, checked by 8%. The direction is lighter in dark, darker in light.
* Flat items (menu rows, app tiles) have no fill at rest, 7% on hover and 9% pressed.
* Dialog and lock screen buttons are text colour at 10%, 13% on hover and 16% pressed. Notification buttons are
  15%, 30% and 20%.
* Panel buttons fill with text colour at 17% on hover, 28% when open, 32% when open and hovered.
* Disabled text is 50% in dark, 40% in light.
* Focus is a 2 px inset ring of the accent at 80%. Dark first mixes the accent to 60% with white.
* The accent comes from the desktop setting (default blue). Accent fills use it unmixed, and hover moves it 4%.

Shadows are black 20% in dark and 5% in light: menus `0 2 4`, banners `0 2 4 spread 2`, switcher `0 8 8`,
workspaces in the overview `0 4 16 spread 4`, dialogs `0 12 8 spread 12` at 3%. Cards have a shadow only in
light (`0 1 2`, 3%).

## Motion

GNOME has five curves in regular use. All are duration based; there are no springs.

| Curve | Where |
| --- | --- |
| ease-out-quad | the default: menus, OSD, dialogs, lock screen, overview close |
| ease-out-cubic | workspace switch, page switch, gesture end, workspace dots |
| ease-out-expo | window open, minimise, submenus, folder open |
| ease-out-sine | overview open by key or button |
| ease-out-back | notification slide, "not responding" dialog |

* Every duration passes `misc/animationUtils.js:adjustAnimationTime`: 0 when animations are off, and multiplied
  by a debug slow-down factor.
* Reduced motion is a separate setting (`St.Settings.reduced-motion`). It keeps the fades and removes movement
  and scale (`boxpointer.js`, `screenShield.js`, `windowManager.js`).
* CSS state changes: 100 ms for tiles and menu rows, 150 ms for panel buttons, 300 ms ease-out-quad for borders
  and shadows (`sass:_drawing.scss`, `_panel.scss`).
* A property that is eased again starts from its current value. The old transition is dropped, and velocity is not
  carried over. The exceptions are gestures (`swipeTracker.js`) and window effects, which jump to their end
  state first (`windowManager.js`, "kill-window-effects").
