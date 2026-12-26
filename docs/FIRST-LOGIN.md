# The first login

From an installed package to a session of Dwerg and back to GNOME. It needs Arch Linux or Arch Linux ARM with GNOME and GDM.
`dev/vm/session --large-pages --package <package> a_first_login` does what is written here, with these commands.

## Install it

The [releases](https://github.com/FormalStudio/dwerg/releases) have a package of each of the last states of main, for `aarch64` and `x86_64`.
In GNOME, in the folder with the one for your machine:

```sh
sudo pacman -U ./dwerg-*.pkg.tar.zst
```

Nothing has to be enabled or started again, and GNOME goes on. Its settings, its default apps and its login stay as they are.

## Give the terminal a key

Search and the app grid open nothing yet, so this is the way to a terminal. `kgx` is GNOME's; put yours in its place:

```sh
mkdir -p ~/.config/dwerg && cat >>~/.config/dwerg/settings.toml <<end
[[keys.command]]
name = "Terminal"
shortcut = "Super+Return"
command = "kgx"
end
```

## Log in

1. Save your work and log out of GNOME.
2. Choose your name.
3. Click the gear at the bottom right and choose **Dwerg**.
4. Type your password.

## In the session

Super+Enter opens the terminal, and Super the overview, whose dash has the apps that GNOME has there at first. A click
starts one. `dwerg-settings`, typed in the terminal, opens the settings of Dwerg.

There is no menu to log out with yet. This does it from the terminal, and closes every app without a question:

```sh
systemctl --user stop graphical-session.target
```

Before you do, this says how the displays did. It names no app, no file and no user, so it can be sent to somebody:

```sh
dwerg-session report
```

## Go back to GNOME

GDM keeps what was chosen last. Choose your name, click the gear, choose **GNOME** and type your password. You need the gear only this once.

What Dwerg writes is in `~/.config/dwerg` and `~/.local/state/dwerg`. If you set a font or a theme there, GNOME's apps get it for as long
as the session lasts, and GNOME has its own again at the end.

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
