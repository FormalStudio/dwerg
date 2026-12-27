<p align="center"><img src="docs/images/dwerg.png" width="104" alt=""></p>

<h1 align="center">Dwerg</h1>

<p align="center">A Linux desktop that looks calm and moves fast.</p>

<p align="center">
  <img src="https://img.shields.io/badge/Wayland-3584e4?style=for-the-badge&labelColor=161616&logo=wayland&logoColor=white" alt="Wayland">
  <img src="https://img.shields.io/badge/Rust-3584e4?style=for-the-badge&labelColor=161616&logo=rust&logoColor=white" alt="Rust">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-cccccc?style=for-the-badge&labelColor=161616" alt="MIT licence"></a>
</p>

> [!WARNING]
> Dwerg is a work in progress and doesn't work yet.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/images/hero-light.webp">
    <img src="docs/images/hero-dark.webp" width="860" alt="Three windows shrink into the overview, turn back halfway as the fingers do, open fully, and one of them is picked">
  </picture>
</p>

Dwerg is inspired by GNOME, so you'll know your way around.

## Change your mind halfway

Swipe up for the overview, think better of it, and it follows your fingers back down. Every animation works like that. You
can catch one, turn it around or throw it on, at whatever refresh rate your screen has.

It's written in Rust and drawn on the GPU, down to the clock. When nothing moves, the desktop sleeps and leaves your
battery and memory to your apps.

## Everything comes back to its place

Unlock, and your windows glide in from the edges to exactly where you left them, while the bar opens above them. Lock it, and
they slip away again.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/images/unlock-light.webp">
    <img src="docs/images/unlock-dark.webp" width="860" alt="Three windows slip away to the edges as the screen locks, and glide back to their places when it unlocks">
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

## Share your screen, not your secrets

Your password manager and your messages are covered for everyone who's watching, and still there for you. A small live
picture shows you exactly what the others see.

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

## Press Space

A photo, a film or a document grows out of its icon so you can have a look. Press <kbd>Space</kbd> again and it shrinks back
in. It works in the file manager, in search and when an app asks you to pick a file.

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

Downloads, timers and calls get a place in the bar too, so you can see how far along they are without looking for the window.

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
    <td>AirPods, Nothing and CMF headphones show their battery and switch their noise control.</td>
    <td>Press <kbd>Super</kbd> <kbd>.</kbd> and search for an emoji right where you're typing.</td>
  </tr>
</table>

## Play

A fullscreen game goes straight to the screen, with no desktop in between. Press <kbd>Super</kbd> <kbd>G</kbd> to see how
smoothly it runs and to give that game its own settings. Notifications wait until you're done.

## Give it fifteen seconds

Open Displays in Settings and try a bigger scale on your laptop alone. Can't see the button to keep the change?
Wait fifteen seconds and the old scale comes back.

## Make it yours

Take your colours from your wallpaper or from a theme like Flexoki, and your apps and terminal change along. Dwerg's
own wallpaper, Loom, goes dark when you do.

Everything you can set is in one Settings app and in one text file you can put in your dotfiles.

Put a few words of your own in the menu bar. Open **Settings → Apps → Plugins**, choose the
[example folder](plugins/greeting) and switch on Greeting. Edit the [installed JavaScript](plugins/README.md)
and save it to see the label change while you work. The [Balanced layout plugin](plugins/balanced)
shares space evenly between your windows in Split, alternating columns and rows.

## What it's made of

The compositor is built on [Smithay](https://github.com/Smithay/smithay) and the shell on [GPUI](https://www.gpui.rs).
The apps are [NativeDesktop](https://github.com/FormalStudio/NativeDesktop) apps, starting with
[Trove](https://github.com/FormalStudio/trove), the file manager.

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
