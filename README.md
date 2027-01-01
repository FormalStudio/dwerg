<p align="center"><img src="docs/images/dwerg.png" width="104" alt="Dwerg logo"></p>

<h1 align="center">Dwerg</h1>

<p align="center">A Linux desktop that follows your fingers, even when you change your mind.</p>

<p align="center">
  <img src="https://img.shields.io/badge/Wayland-3584e4?style=for-the-badge&labelColor=161616&logo=wayland&logoColor=white" alt="Wayland">
  <img src="https://img.shields.io/badge/Rust-3584e4?style=for-the-badge&labelColor=161616&logo=rust&logoColor=white" alt="Rust">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-cccccc?style=for-the-badge&labelColor=161616" alt="MIT licence"></a>
</p>

> [!WARNING]
> Dwerg is a work in progress. Some features don't work yet.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/images/hero-light.webp">
    <img src="docs/images/hero-dark.webp" width="860" alt="Three windows shrink into the overview, turn back halfway as the fingers do, open fully, and one of them is picked">
  </picture>
</p>

Swipe up to see your windows. Stop halfway and slide your fingers back down. The windows follow you all the
way back to your desk.

Dwerg draws the desktop on the GPU, right down to the clock. When nothing moves, the desktop sleeps.

## Everything comes back to its place

Unlock, and your windows glide in from the edges to exactly where you left them, while the bar opens above them. Lock it, and
they slip away again.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/images/unlock-light.webp">
    <img src="docs/images/unlock-dark.webp" width="860" alt="Three windows slip away to the edges as the screen locks, and glide back to their places when it unlocks">
  </picture>
</p>

## Keep watching

Drag a picture-in-picture video towards a corner and let go. Pinch to resize it. Need that corner back?
Flick the video off the side of the screen and tap the little arrow to bring it back.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/images/pip-light.webp">
    <img src="docs/images/pip-dark.webp" width="860" alt="A player snaps to the top left, slips off the edge and returns when its arrow is clicked">
  </picture>
</p>

## Let your windows sort themselves

Hold <kbd>Super</kbd> and tap <kbd>T</kbd>. Your windows tile themselves, or line up on a strip that you scroll with three
fingers. One more tap and they're back where you left them.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/images/layouts-light.webp">
    <img src="docs/images/layouts-dark.webp" width="860" alt="Three free windows become tiles, then a strip that scrolls sideways, and return to their places">
  </picture>
</p>

Every workspace and monitor can have its own layout, so the laptop can scroll while the big screen tiles.
In Scrolling, swipe sideways through windows and vertically between workspaces. You can pick the direction
for each layout in Settings.

Open the overview and the dock appears on both screens. Pick an app on the screen where you want it to open.

## Catch a gesture halfway

Start an area capture while you're swiping. The picture freezes the moment you press the shortcut,
so you can finish the gesture and take your time drawing a rectangle.

| Capture | MacBook | Keyboard with Print |
| --- | --- | --- |
| Select an area | <kbd>⌘</kbd> <kbd>Control</kbd> <kbd>4</kbd> | <kbd>Print</kbd> |
| Save the whole screen | <kbd>⌘</kbd> <kbd>Control</kbd> <kbd>3</kbd> | <kbd>Shift</kbd> <kbd>Print</kbd> |
| Choose a window | <kbd>⌘</kbd> <kbd>Control</kbd> <kbd>5</kbd> | <kbd>Alt</kbd> <kbd>Print</kbd> |

On other keyboards without Print, use <kbd>Super</kbd> in place of <kbd>⌘</kbd>.
You can also open the picker with the camera button in Quick Settings.

## Keep a window to yourself

Mark an app as private and its windows stay visible on your desk while Dwerg covers them in the screen share.
Dwerg covers 1Password, Bitwarden and KeePassXC by default.

In **Settings → Privacy**, choose which remote desktop apps can show the lock screen so you can unlock from another computer.
Until you unlock, those apps see only the lock screen.

## Forgot what it's called?

Tap <kbd>Super</kbd> twice to see all your apps under your workspaces. If the name comes back to you, just start typing.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/images/welcome-light.webp">
    <img src="docs/images/welcome-dark.webp" width="860" alt="The top bar opens over Loom as you log in, then the overview opens to a grid of apps">
  </picture>
</p>

## Let search do the maths

Press <kbd>Super</kbd> and start typing to find an app or a setting. Try `1920/16` and watch the answer change as
you put in the last digit. Press <kbd>Enter</kbd> to copy it.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/images/search-light.webp">
    <img src="docs/images/search-dark.webp" width="860" alt="Search works out 1920 divided by 16 as you type. A search for Trove brings the window with your photos to the front">
  </picture>
</p>

## Drag anything anywhere

Pick up a few photos, hold them over a folder until it opens, and drop them in. Or drop them straight into a chat.
Pull a tab out and it follows your pointer as a window of its own.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/images/drag-light.webp">
    <img src="docs/images/drag-dark.webp" width="860" alt="Three photos are picked up in Trove, held over a folder until it opens, and dropped inside, where each one flies to its place">
  </picture>
</p>

## Your music, one click away

Whatever you're playing sits in the top bar, cover and all. Click it to find that one part again, or to give the song
a star.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/images/music-light.webp">
    <img src="docs/images/music-dark.webp" width="860" alt="The song in the top bar opens into a player with its cover, gets a star, and folds back into the bar">
  </picture>
</p>

## One chatty app can't bury a friend

A notification drops in, says what it came for and leaves. Each app keeps its own pile, so ten finished copies take up no
more room than one message. Click the clock to find them all next to your calendar.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/images/notifications-light.webp">
    <img src="docs/images/notifications-dark.webp" width="860" alt="A message from a friend drops in and shows its buttons. The clock opens the list, where three finished copies fan out of one pile">
  </picture>
</p>

## Right where you need it

<table>
  <tr>
    <td width="50%" align="center">
      <picture>
        <source media="(prefers-color-scheme: light)" srcset="docs/images/headphones-light.webp">
        <img src="docs/images/headphones-dark.webp" width="400" alt="The headphone panel: AirPods Pro with the battery of each bud and the case, and a switch for noise control">
      </picture>
    </td>
    <td width="50%" align="center">
      <picture>
        <source media="(prefers-color-scheme: light)" srcset="docs/images/emoji-light.webp">
        <img src="docs/images/emoji-dark.webp" width="400" alt="The emoji picker open under the text cursor in a chat">
      </picture>
    </td>
  </tr>
  <tr>
    <td>Check the charge of each AirPod and the case, or switch from Transparency to Noise Cancelling in the Bluetooth menu.</td>
    <td>Press <kbd>Super</kbd> <kbd>.</kbd> and search for an emoji right where you're typing.</td>
  </tr>
</table>

## Get to know your machine

Open **Settings → About** to see what's inside, from the processor and graphics cards to the Linux kernel.
On a laptop, **Battery** shows how long you have left, how much power you're drawing and how the battery
has held up over time.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/images/about-light.webp">
    <img src="docs/images/about-dark.webp" width="860" alt="About in Settings, with the Dwerg and Arch Linux logos, two graphics cards, memory and disk space">
  </picture>
</p>

## Make it yours

Change the theme, switch icon sets or try a new layout while your apps stay open.
Open **Settings → Screensaver** and give it a word or two. Each time the screensaver starts,
it picks a different ASCII font. Omarchy’s [ttfx](https://github.com/omacom/ttfx) makes the letters rain down, scatter or slide into place.
Turn on Reduce Motion to skip the effects.

Put a few words of your own in the menu bar. Open **Settings → Apps → Plugins**, choose the
[example folder](plugins/greeting) and switch on Greeting. Edit the [installed JavaScript](plugins/README.md)
and save it to see the label change while you work. The [Balanced layout plugin](plugins/balanced)
shares space evenly between your windows in Split, alternating columns and rows.

## What it's made of

The compositor is built on [Smithay](https://github.com/Smithay/smithay) and the shell on [GPUI](https://www.gpui.rs).
The apps are [NativeDesktop](https://github.com/FormalStudio/NativeDesktop) apps, starting with
[Trove](https://github.com/FormalStudio/trove), the file manager.
[Store](https://github.com/FormalStudio/store) lets you compare versions of an app from different sources before you install it.

Curious where it's going? Read the [vision](docs/VISION.md), the [architecture](docs/ARCHITECTURE.md) or the
[roadmap](docs/ROADMAP.md).

## Build it

You need Docker and [just](https://just.systems). Everything else is in the build container.

```sh
git clone https://github.com/FormalStudio/dwerg.git
cd dwerg
just build
just ci
```

`just ci` runs the lints and every test, on a virtual desktop that needs no screen.

## Licence

[MIT](LICENSE)
