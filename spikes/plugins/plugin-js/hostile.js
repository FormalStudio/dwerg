import {button, column, dbus, label, settings} from "dwerg";

let result = "idle";
let rows = 0;

const attacks = {
  loop: () => { for (;;); },
  microtasks: () => { const again = () => Promise.resolve().then(again); again(); },
  native: () => { Array.prototype.reverse.call({length: 2 ** 53 - 1}); },
  regex: () => { result = String(/^(a+)+$/.test("a".repeat(40) + "b")); },
  memory: () => { const hoard = []; for (;;) hoard.push(new Uint8Array(64 * 1024 * 1024).fill(1)); },
  gigabyte: () => { result = String(new Uint8Array(1024 ** 3).fill(1).length); },
  panic: () => { throw new Error("plugin bug"); },
  recursion: () => { const down = () => down() + 1; down(); },
  tree: () => { rows = 5000; },
  calls: () => { for (let i = 0; i < 1000; i++) dbus("org.freedesktop.DBus", "/", "ListNames"); },
  denied: () => { dbus("org.freedesktop.secrets", "/org/freedesktop/secrets", "OpenSession").catch(e => (result = e.message)); },
};

if (settings.mode === "start") attacks.loop();

export const panel = () => button(attacks[settings.mode], label(result));
export const popup = () => column(Array.from({length: rows}, (_, i) => label(i)));
