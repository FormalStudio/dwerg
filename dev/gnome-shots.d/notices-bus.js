// Notifications as apps send them, for the scripts that show or count them.
import Gio from 'gi://Gio';

import {wait} from './stage.js';

const {messageTray: tray} = await import('resource:///org/gnome/shell/ui/main.js');

export async function until(what, ready) {
    for (let i = 0; i < 100; i++) {
        if (ready())
            return;
        await wait(100);
    }
    throw new Error(`waited in vain for ${what}`);
}

/** Starts the service that hands them on to the shell. The bus of the mocks starts nothing. */
export async function serve() {
    let there = false;
    Gio.bus_watch_name(Gio.BusType.SESSION, 'org.freedesktop.Notifications', Gio.BusNameWatcherFlags.NONE, () => (there = true), null);
    Gio.Subprocess.new(['gjs', '-m', '/usr/share/gnome-shell/org.gnome.Shell.Notifications'], Gio.SubprocessFlags.NONE);
    await until('the service', () => there);
}

/** Sends one from a program of its own. notice.py says what can be in it. */
export function send(said) {
    return Gio.Subprocess.new(['python3', '/shots/notice.py', JSON.stringify(said)], Gio.SubprocessFlags.NONE);
}

/** The titles of those in the list. */
export const kept = () => tray.getSources().flatMap(source => source.notifications.map(({title}) => title));

/** Takes all of them away. */
export async function gone() {
    tray.getSources().forEach(source => source.destroy());
    await until('no banner', () => !tray._banner);
    await wait(500);
}
