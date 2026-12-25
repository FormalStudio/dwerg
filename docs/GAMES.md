# Games

For whoever sets up a machine to play on. Dwerg does its part by itself: a fullscreen game goes straight to the screen, keeps the focus and gets the stronger GPU.
What is below belongs to the machine or to the game. **Dwerg changes no setting of the kernel.** The numbers are from [gaming-x11.md](research/gaming-x11.md), measured on a laptop with an Intel Arrow Lake processor and an RTX 5070.

## Stutter: look at the idle governor first

Between two pieces of work the kernel puts a processor core to sleep, and the *idle governor* chooses how deeply. If it chooses too deeply in the middle of a frame, the game waits for the core to wake up. In Cyberpunk 2077 that was the whole
difference between Linux and Windows:

| Governor | Frames a second | Slowest 1% | Hitches in 65 s |
| --- | --- | --- | --- |
| `menu` | 89 | 21 ms | 29 to 52 |
| `teo` | 111 to 114 | 11 ms | 0 or 1 |

Both took the same power at rest there, on the charger. On battery it was not measured.

**What the machine uses,** and how long it takes to leave each state of sleep, in µs:

```sh
cat /sys/devices/system/cpu/cpuidle/current_governor
cat /sys/devices/system/cpu/cpuidle/available_governors
cat /sys/devices/system/cpu/cpu0/cpuidle/state*/latency
```

A machine with a state over 100 µs and the governor `menu` is one to try it on. `dwerg-session report` names it as well.

**Try the other one,** until the next start:

```sh
echo teo | sudo tee /sys/devices/system/cpu/cpuidle/current_governor
```

Play the same scene with each, a few times in turns, since one run says little. If it helps, add `cpuidle.governor=teo` to the kernel's command line. If `teo` is not among the available ones, the kernel was built without it.

A sign that something of this kind is wrong: the game is slow and the GPU is less than 95% busy, without a limit on the frame rate.

## In the game

* **VSync off, and a limit on the frame rate** below the screen's. VSync inside a game cost 10 ms between a click and the picture. With variable refresh and a limit of 200 on a 240 Hz screen every frame took the same 5.0 ms.
* **Tearing** answers fastest, 0.8 ms from the click, with a line across the picture now and then. On NVIDIA the game's own switch is not enough for it. `apps."<id>".tearing = "always"` turns it on for one.

## Voice chat over a game

* **Push to talk** works in every app that asks for its key with `xx-hotkey-v1`: a combination, a function or media key, or a side button of the mouse. A plain letter is refused, since the app would hear what is written elsewhere. With Ctrl or Shift and a letter, as in ``Shift+` ``, the game gets the key too, and an app can have four of those.
* **An overlay from a sandbox is asked about.** The first time a Flatpak such as Discord sets such a key, Dwerg asks "Allow Overlay Over Games?" and names the app. With a yes the app can draw over other windows and see which game runs, on which screen and whether it is in front, without a restart. The key works whatever the answer is.
* **It is asked once for each app,** also for a voice app that has no overlay. Escape puts it off until the app starts again, and the second time it counts as a no. `apps."<id>".overlays` says yes or no beforehand and changes it later. An app outside a sandbox is not asked, and has both.

## NVIDIA

* **Explicit sync** needs a driver that has it. Without it a third of the frame rate is gone and nothing looks wrong. Dwerg writes a line into its log for each program that goes without, and the report has it too.
* **Beside a game Dwerg takes at most 120 MiB** of the card's memory with a 2560x1440 screen on it.