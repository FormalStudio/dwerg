# Feature table

"Daily driver" is one person on a laptop with an external monitor, touchpad, Wi-Fi, Bluetooth and calls, who comes from
GNOME (see `docs/VISION.md`). **Must**: missed within a day. **Should**: missed within a month. **Skip**: not
needed for that person now.

Every parity test runs headless with scripted input, GNOME and Dwerg side by side where a picture is compared.
"Shot" means a comparison with the picture of that name in `shots/`. "Trace" means the logged geometry per
frame against the duration and curve in the file that is linked.

## Bar and menus ([panel.md](panel.md))

| Feature | Where in GNOME | Need | Parity test |
| --- | --- | --- | --- |
| Top bar with clock and status icons | `panel.js` | must | shot `topbar-notification`, bar 32 high, both schemes and scales |
| Workspace indicator in Activities | `panel.js:WorkspaceIndicators` | must | swipe halfway: bar and dot widths are halfway too |
| Hot corner | `layout.js:HotCorner` | must | 100 px push opens, 90 px does not, none in full screen |
| Menu open, close, switch by sliding | `boxpointer.js`, `panelMenu.js` | must | trace 150 ms; close at 50% starts from the current value |
| Quick settings grid and submenus | `quickSettings.js` | must | shots `quick-settings`, `quick-settings-menu` |
| Volume, output and input choice | `status/volume.js` | must | change the PipeWire volume outside, the slider follows; two sinks show the arrow |
| Brightness | `status/brightness.js`, `backlight.js` | must | fake backlight follows the slider both ways |
| Wi-Fi with password and list | `status/network.js` | must | NetworkManager mock: connect, wrong password, access point vanishes |
| VPN, wired, mobile, tether | `status/network.js` | should | mock per device type, tile appears and leaves |
| Bluetooth | `status/bluetooth.js` | must | BlueZ mock: toggle, connect, disconnect in place |
| Power mode | `status/powerProfiles.js` | must | profile set over D-Bus shows in the tile |
| Night light, dark style, do not disturb, airplane | `status/*.js` | must | toggle writes the setting, an outside write moves the tile |
| Background apps | `status/backgroundApps.js` | should | portal mock with one app: row, count, close |
| Keyboard backlight, auto rotate | `status/backlight.js`, `autoRotate.js` | should | mock hardware present and absent |
| Thunderbolt | `status/thunderbolt.js` | skip | none |
| Camera, microphone, location, sharing indicators | `status/camera.js`, `remoteAccess.js`, `location.js` | must | open a stream, icon within one frame, gone after |
| Power menu | `status/system.js` | must | logind mock gets the right call |

## Calendar, notifications, OSD ([panel.md](panel.md))

| Feature | Where in GNOME | Need | Parity test |
| --- | --- | --- | --- |
| Calendar month and message list | `calendar.js`, `dateMenu.js` | must | shot `calendar`; opens on today |
| Events from accounts | `calendar.js`, calendar server | should | seeded events: dot on the day, row in the card |
| World clocks, weather | `dateMenu.js`, `misc/weather.js` | should | seeded settings show the rows |
| Banner with actions, hover, idle rule | `messageTray.js` | must | shot `topbar-notification`; leaves after 4000 ms, held by hover, clock waits while idle |
| Urgency, do not disturb, full screen rules | `messageTray.js` | must | the table in panel.md as cases |
| Grouping and stacks | `messageList.js` | must | 4 messages of one app: 3 cards visible, click expands |
| Media controls | `mpris.js` | must | fake MPRIS player: play state both ways |
| Notification replies in place | none in stock GNOME | skip | none |
| OSD for volume and brightness | `osdWindow.js` | must | shot `osd`; gone 1500 ms after the last key |

## Overview ([overview.md](overview.md))

| Feature | Where in GNOME | Need | Parity test |
| --- | --- | --- | --- |
| One progress value for all states | `overviewControls.js` | must | reverse at 20, 50, 80%: no jump over one frame's step |
| Window picker layout | `workspace.js` | must | shot `overview`; order and no overlap for 1 to 20 windows |
| Close, activate, drag windows there | `windowPreview.js` | must | the next close button is under the still pointer |
| Drag a window to a workspace or monitor | `workspaceThumbnail.js` | must | window lands there, workspace is created between two |
| Dynamic workspaces | `windowManager.js:WorkspaceTracker` | must | always one empty at the end, middle one removed |
| Workspaces on the primary monitor only | `workspace.js`, mutter | must | switch: windows on the second monitor stay |
| Dash with pin, reorder, running dots | `dash.js` | must | drag order survives a restart |
| App grid with pages | `appDisplay.js` | must | shot `app-grid`; 8 x 3 at 16:9 |
| Folders | `appDisplay.js:AppFolderDialog` | must | shot `app-folder`; make by drop, rename, empty one vanishes |
| Drag reorder over pages | `appDisplay.js`, `iconGrid.js` | must | order after the drop equals GNOME's saved layout |
| Search for apps | `search.js`, `appDisplay.js` | must | shot `search`; Enter opens the first |
| Search providers over D-Bus | `remoteSearch.js` | must | fake provider, fast and slow, and one that dies |
| System actions in search | `misc/systemActions.js` | should | "lock" finds the lock action |

## Input and gestures ([overview.md](overview.md), [windows.md](windows.md))

| Feature | Where in GNOME | Need | Parity test |
| --- | --- | --- | --- |
| Three-finger overview and workspace swipes | `swipeTracker.js` | must | replay recorded deltas: progress per event equals the rule, end point equals GNOME's |
| Interrupt any animation with a swipe | `swipeTracker.js` | must | begin at 50% of a key switch: starts from 50% |
| Touch screen gestures | `swipeTracker.js`, `windowManager.js` | should | the same with touch events |
| All default keybindings | schemas | must | send every row of the key table, check the action |
| User changes to keybindings | GSettings | must | change one, old key is dead, new one works |
| Super tap | mutter `overlay-key` | must | Super+click and Super+X do not open the overview |

## Windows ([windows.md](windows.md))

| Feature | Where in GNOME | Need | Parity test |
| --- | --- | --- | --- |
| Open, close, minimise, size change effects | `windowManager.js` | must | trace per row of the effect table |
| Half tiling, preview, pairs | mutter `meta-window-drag.c` | must | drag to 47 and 49 px from the edge; resize one of a pair |
| Quarter tiling | none in stock GNOME | should | own rule, not parity |
| Drag loose from maximised | mutter `meta-window-drag.c` | must | loose at 48 px, pointer keeps its share of the bar |
| Placement rules | mutter `place.c` | must | centre, cascade, maximise above 80% |
| Alt+Tab apps and same-app windows | `altTab.js` | must | shot `alt-tab`; tap under 150 ms switches without a popup |
| Window switcher, cyclers | `altTab.js` | should | order equals most recent use |
| Shell region switcher | `ctrlAltTab.js` | should | keyboard reaches the bar without a pointer |
| Window menu | `windowMenu.js` | must | rows and greyed state for a maximised and a fixed-size window |
| Attached modal dialogs | mutter | must | parent drags its dialog along and dims |
| Not responding dialog | `closeDialog.js` | must | stop a client with SIGSTOP: dialog, Wait, SIGCONT removes it |
| Several monitors, mixed scale, hotplug | mutter | must | unplug: windows move, replug: they return |
| Monitor switcher | `switchMonitor.js` | must | Super+P twice gives the layout after the next |
| Shortcut inhibition | `inhibitShortcutsDialog.js` | must | client asks, Deny and Allow, Super+Escape restores |

## Session ([system.md](system.md))

| Feature | Where in GNOME | Need | Parity test |
| --- | --- | --- | --- |
| Lock on key, idle, suspend | `screenShield.js` | must | no frame of the session after wake; kill the shell while locked: still locked |
| Clock, prompt, typed character counts | `unlockDialog.js` | must | shot `lock`; type "abc" blind, the entry has 3 characters |
| Fingerprint and smart card | `gdm/userVerifier.js` | should | mocked fprintd |
| Notifications on the lock screen | `unlockDialog.js` | should | text hidden when the app's setting says so |
| Greeter | `gdm/loginDialog.js` | must | log in as a test user in a virtual machine, wrong password, session choice |
| Enterprise login, web login | `gdm/realmd.js`, `webLogin.js` | skip | none |
| End session dialog and inhibitors | `endSessionDialog.js` | must | shot `end-session`; inhibitor listed, 60 s goes ahead |
| Polkit agent | `components/polkitAgent.js` | must | `pkexec` with right, wrong and cancelled password |
| Keyring prompt | `components/keyring.js` | must | `secret-tool` on a locked keyring |
| Network secret agent | `components/networkAgent.js` | must | NetworkManager mock asks for a key |
| Mount password, busy drive | `shellMountOperation.js` | should | LUKS image, wrong then right password |
| Removable drive notification | `components/automountManager.js` | should | udisks mock |
| Run dialog | `runDialog.js` | should | command, unknown command, history |
| Screenshot UI, three modes | `screenshot.js` | must | shot `screenshot-ui`; an open menu is in the picture; clipboard and file match |
| Screen recording | `screenshot.js`, screencast service | must | file plays, length is right, red pill stops it |
| Screen sharing through the portal | mutter screen cast, portal | must | WebRTC client in a container gets frames |

## Input methods and accessibility ([system.md](system.md))

| Feature | Where in GNOME | Need | Parity test |
| --- | --- | --- | --- |
| Input source switcher | `status/keyboard.js` | must | two layouts, Super+Space order, typed letters change |
| Input methods with candidates | `ibusCandidatePopup.js` | should | ibus engine, popup at the caret |
| On-screen keyboard | `keyboard.js` | should | touch focus opens, typed text arrives, caret stays visible |
| Text scale and reduced motion | `St.Settings` | must | em sizes at 1.25; reduced motion has fades only |
| High contrast | theme | should | contrast measured in shots |
| Screen reader | AT-SPI | should | tree has a name and role for each control in the shell |
| Magnifier | `magnifier.js` | should | zoom 2 follows the pointer |
| Sticky, slow, bounce keys | `kbdA11yDialog.js`, mutter | should | key sequence per feature |
| Dwell click, mouse keys | `status/dwellClick.js` | skip | none |

## Left out on purpose

| Feature | Where in GNOME | Need | Why |
| --- | --- | --- | --- |
| Shell extensions in JavaScript | `extensionSystem.js` | skip | Dwerg has its own plugin system |
| Looking Glass | `lookingGlass.js` | skip | a developer tool of GNOME itself |
| Welcome tour | `welcomeDialog.js` | skip | one user |
| Parental controls | `misc/parentalControlsManager.js` | skip | one user |
| Legacy tray icons | none in stock GNOME | see `docs/research/owner-setup.md` | the owner's extensions decide |
