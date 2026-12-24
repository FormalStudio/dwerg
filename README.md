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
    <img src="docs/images/hero-dark.webp" width="860" alt="Three photos are picked up in Trove, held over a folder until it opens, and dropped inside, where each one flies to its place">
  </picture>
</p>

Press <kbd>Super</kbd> and your windows, workspaces and apps are all in front of you. Swipe up slowly and they follow your
fingers. Change your mind halfway and they turn around with you. If you've used GNOME, you'll know your way around from the
first minute. The rest is Dwerg's own.

## Fast all the way down

Dwerg is written in Rust and drawn on the GPU, down to the clock in the top bar.

- Each frame starts as late as it safely can, so what you see is the newest thing you did.
- Animations run at your screen's full refresh rate, and you can catch one or turn it around at any moment.
- When nothing on the screen changes, the desktop sleeps. Your battery and your memory are for your apps.

Memory and wakeups have [hard limits](budgets) in this repo, and the tests fail when a change goes over them.

## Everything moves together

Pick up three photos and they gather under your pointer. Hold them over a folder and it opens. Let go, and each one flies
to its own spot. The desktop and its apps share the same motion, so things you move always come from somewhere and end up
somewhere.

## As much power as you want

Leave it alone and it stays out of your way. Dig in and there's a lot to find:

- Tile windows side by side or in layouts of your own, with separate workspaces for every screen.
- Every setting is in one Settings app and in one plain text file.
- Plugins in JavaScript or TypeScript can add to the desktop or replace whole parts of it. Each runs in its own sandbox,
  so a bad one can't take the desktop down.
- If the top bar ever crashes, your windows stay open and it comes back.

## Games get the machine

A fullscreen game goes straight to the screen, with no desktop drawing in between. Steam, Proton and older X11 apps are
part of the design from the start, and so are laptops with two graphics cards.

## The little things are already in it

<table>
  <tr>
    <td width="33%">
      <picture>
        <source media="(prefers-color-scheme: light)" srcset="docs/images/now-playing-light.webp">
        <img src="docs/images/now-playing-dark.webp" width="280" alt="The music player under the top bar, with the album cover, a seek bar and the playback buttons">
      </picture>
    </td>
    <td width="33%">
      <picture>
        <source media="(prefers-color-scheme: light)" srcset="docs/images/headphones-light.webp">
        <img src="docs/images/headphones-dark.webp" width="280" alt="The headphone panel: AirPods Pro with the battery of each bud and the case, and a switch for noise control">
      </picture>
    </td>
    <td width="33%">
      <picture>
        <source media="(prefers-color-scheme: light)" srcset="docs/images/emoji-light.webp">
        <img src="docs/images/emoji-dark.webp" width="280" alt="The emoji picker open under the text cursor in a chat">
      </picture>
    </td>
  </tr>
  <tr>
    <td>Your music, in the top bar.</td>
    <td>Your headphones, with battery and noise control.</td>
    <td>Emoji, right where you type.</td>
  </tr>
</table>

## What it's made of

The compositor is built on [Smithay](https://github.com/Smithay/smithay) and the shell on [GPUI](https://www.gpui.rs).
The apps are [NativeDesktop](https://github.com/FormalStudio/NativeDesktop) apps, starting with
[Trove](https://github.com/FormalStudio/trove), the file manager.

Read the [vision](docs/VISION.md) for where it's going, the [architecture](docs/ARCHITECTURE.md) for how it fits together
and the [roadmap](docs/ROADMAP.md) for what's being built now.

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
