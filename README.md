<h1 align="center">Dwerg</h1>

<p align="center">A Linux desktop with the look and feel of GNOME, and the extras you would add yourself already in it.</p>

<p align="center">
  <img src="https://img.shields.io/badge/Wayland-3584e4?style=for-the-badge&labelColor=161616&logo=wayland&logoColor=white" alt="Wayland">
  <img src="https://img.shields.io/badge/Rust-3584e4?style=for-the-badge&labelColor=161616&logo=rust&logoColor=white" alt="Rust">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-cccccc?style=for-the-badge&labelColor=161616" alt="MIT licence"></a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/images/hero-light.webp">
    <img src="docs/images/hero-dark.webp" width="860" alt="Three photos are picked up in Trove, held over a folder until it opens, and dropped inside, where each one flies to its place">
  </picture>
</p>

Pick up three photos and they gather under your pointer. Hold them over a folder and it opens. Let go, and each one flies
to its own spot. If a drop isn't allowed, they go back to where you found them.

Dwerg is in early development and you can't log in to it yet. The [roadmap](docs/ROADMAP.md) shows what is being built.

## Your music lives in the top bar

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/images/now-playing-light.webp">
    <img src="docs/images/now-playing-dark.webp" width="450" alt="The Now Playing panel under the top bar, with the album cover, a seek bar and the playback buttons">
  </picture>
</p>

[Now Playing](https://github.com/FormalSnake/gnome-now-playing) comes with the desktop. The cover, the title and a small
spectrum sit in the bar, and a click drops down the whole player.

## Headphones and emoji, one key or click away

<table>
  <tr>
    <td width="50%">
      <picture>
        <source media="(prefers-color-scheme: light)" srcset="docs/images/headphones-light.webp">
        <img src="docs/images/headphones-dark.webp" width="420" alt="The headphone panel: AirPods Pro with the battery of each bud and the case, and a switch for noise control">
      </picture>
    </td>
    <td width="50%">
      <picture>
        <source media="(prefers-color-scheme: light)" srcset="docs/images/emoji-light.webp">
        <img src="docs/images/emoji-dark.webp" width="420" alt="The emoji picker open under the text cursor in a chat">
      </picture>
    </td>
  </tr>
  <tr>
    <td>AirPods, Nothing and CMF headphones get their own panel, with the battery of each bud and noise control.</td>
    <td><kbd>Super</kbd> <kbd>.</kbd> opens the emoji picker right where you type. Search in English, Spanish or Dutch, hit <kbd>Enter</kbd>, keep typing.</td>
  </tr>
</table>

## Made to be changed

- One Settings app, with plugins, fonts, themes and startup apps in it.
- Colours that follow your wallpaper, in the shell and in GTK, Qt and your terminal.
- Plugins in JavaScript or TypeScript. Each runs in a sandboxed process of its own, so a bad one can't take the desktop
  down with it.

## Bring your games

Steam, Proton and older X11 apps are part of the plan from the start, and so are laptops with two graphics cards. In-game
overlays show up over a fullscreen game, and Steam's notifications appear in the corner you picked for them.

## What it's made of

The compositor is built on [Smithay](https://github.com/Smithay/smithay) and the shell on [GPUI](https://www.gpui.rs).
The apps are [NativeDesktop](https://github.com/FormalStudio/NativeDesktop) apps, starting with
[Trove](https://github.com/FormalStudio/trove), the file manager.

[Vision](docs/VISION.md) says what Dwerg wants to be, [Architecture](docs/ARCHITECTURE.md) how it fits together, and
[Lab](docs/LAB.md) how it is measured side by side with GNOME.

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
