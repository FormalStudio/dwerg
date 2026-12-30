# The first login

From an installed package to a session of Dwerg and back to GNOME. It needs Arch Linux or Arch Linux ARM with GNOME and GDM.
`dev/vm/session --large-pages --package <package> a_first_login` does what is written here, with these commands.

Keep GDM enabled for the first login. You can choose Dwerg in GDM without installing greetd.

Dwerg's own login screen is optional. It uses greetd and relies on GDM as a fallback. With stock greetd 0.10.3,
canceling a login while PAM is still answering can restart the login screen. Wait for the fresh prompt before trying
again. Stock greetd cannot change an expired password here, and a stalled PAM module can block another attempt.
The [greeter patches](../packaging/greetd) address these cases. Installing Dwerg alone does not apply them.

## Install it

The [releases](https://github.com/FormalStudio/dwerg/releases) have a package of each of the last states of main, for `aarch64` and `x86_64`.
In GNOME, in the folder with the one for your machine:

```sh
sudo pacman -U ./dwerg-*.pkg.tar.zst
```

The app store is a package of its own, `dwerg-store`, from the [releases of the Store](https://github.com/FormalStudio/store/releases).
Settings updates packages with it.

Nothing has to be enabled or started again, and GNOME goes on. Its settings, its default apps and its login stay as they are.

## Log in

1. Save your work and log out of GNOME.
2. Choose your name.
3. Click the gear at the bottom right and choose **Dwerg**.
4. Type your password.

The first login takes over what you have set in GNOME and Dwerg has too: style, wallpaper, fonts, clock, dock, shortcuts and more. Later ones do
not, and GNOME's settings stay as they are. `dwerg-import` prints what it would take over now and names what has no equal in Dwerg, and
`dwerg-import --write` adds what you have not set in Dwerg yet.

## In the session

Super opens the overview, whose dash has the apps that GNOME has there at first. A click starts one. Everything else is found by typing in
the overview: `console` and Enter for GNOME's terminal, `settings` for those of Dwerg.

Press **Super+ñ** (Cmd+ñ on a Mac keyboard) to revisit copied text, files and images. Type to search, move with
the arrows and press Enter to paste. Click once to preview an item or twice to paste it.
Shift+Enter puts the item back on the clipboard without pasting.
Ctrl+P pins or unpins the selection. Delete removes it. **Clear recent** keeps your pins.

Dwerg keeps up to 50 recent copies in memory. Only pins survive a restart. Copies marked sensitive by a password
manager are skipped. To use a different key, change **Clipboard History** in keyboard shortcuts.

To log out, click the status icons at the right end of the bar, then the power button, and choose **Log Out…**. This does it from a
terminal, and closes every app without a question:

```sh
systemctl --user stop graphical-session.target
```

Before you do, this says how the displays did. It names no app, no file and no user, so it can be sent to somebody:

```sh
dwerg-session report
```

## Go back to GNOME

GDM keeps what was chosen last. Choose your name, click the gear, choose **GNOME** and type your password. You need the gear only this once.

What Dwerg writes is in `~/.config/dwerg`, `~/.local/state/dwerg` and, from its settings app, `~/.local/share/dwerg-settings-app`. If you
set a font or a theme there, GNOME's apps get it for as long as the session lasts, and GNOME has its own again at the end.

## When something is wrong

* **The screen stays black or nothing answers.** Press Ctrl+Alt+F3, log in there, and end the session with the command above. GDM comes
  back by itself. If it does not, press Ctrl+Alt+F1.
* **GDM is back at once.** The session has ended by itself. Log in to GNOME, and this says why:

  ```sh
  journalctl --user --boot --unit 'dwerg*'
  ```

* **After a power cut** GNOME gets its own fonts and themes back at its next login.

## Remove it

In GNOME, and not in a session of Dwerg:

```sh
sudo pacman -R dwerg
```

GDM then has GNOME alone, and the two folders above can go.
