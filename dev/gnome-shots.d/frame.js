// Automation script for gnome-shell: a libadwaita window over a flat background, focused and not, with the pointer on its
// close button, tiled and maximised. frame.py says what each looks like.
import Clutter from 'gi://Clutter';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';

import {DARK, geometry, play, scaleMonitor, shot, wait} from './stage.js';

const Main = await import('resource:///org/gnome/shell/ui/main.js');
const FLAT = '#808080';

async function until(what, ready) {
    for (let i = 0; i < 100; i++) {
        if (ready())
            return;
        await wait(100);
    }
    throw new Error(`waited in vain for ${what}`);
}

const find = title => global.get_window_actors().map(actor => actor.meta_window).find(window => window.title === title);

function launch(id, title) {
    const launcher = new Gio.SubprocessLauncher({flags: Gio.SubprocessFlags.NONE});
    launcher.setenv('WAYLAND_DISPLAY', 'shots-0', true);
    launcher.setenv('GSK_RENDERER', 'cairo', true);
    launcher.setenv('ADW_DISABLE_PORTAL', '1', true);
    launcher.spawnv(['python3', '/shots/frame.py', id, title]);
}

async function dump(id, title, scene) {
    const file = `/out/${scene}.json`;
    const ask = async () => {
        GLib.unlink(file);
        await wait(300);
        Gio.DBus.session.call(id, `/${id.replaceAll('.', '/')}`, 'org.gtk.Actions', 'Activate',
            new GLib.Variant('(sava{sv})', ['dump', [new GLib.Variant('s', scene)], {}]), null, Gio.DBusCallFlags.NONE, -1, null, null);
        await until(scene, () => GLib.file_test(file, GLib.FileTest.EXISTS));
        return new TextDecoder().decode(GLib.file_get_contents(file)[1]);
    };
    // A change of focus and a hover fade. The end is where nothing changes any more.
    let text = await ask();
    for (let i = 0, same = 0; i < 20 && same < 3; i++) {
        const next = await ask();
        same = next === text ? same + 1 : 0;
        text = next;
    }
    const frame = find(title).get_frame_rect();
    geometry[scene] = JSON.parse(text).map(row => ({...row, x: row.x + frame.x, y: row.y + frame.y}));
}

async function scenes() {
    const background = new Gio.Settings({schema_id: 'org.gnome.desktop.background'});
    background.set_string('picture-options', 'none');
    background.set_string('primary-color', FLAT);
    // A new pointer starts in the corner that opens the overview.
    new Gio.Settings({schema_id: 'org.gnome.desktop.interface'}).set_boolean('enable-hot-corners', false);
    await scaleMonitor();
    // The shell opens the overview at the end of its start.
    await until('the start', () => !Main.layoutManager._startingUp);
    await until('the desktop', () => {
        Main.overview.hide();
        return !Main.overview.visible;
    });
    const [one, two] = ['org.example.Behind', 'org.example.Front'];
    launch(one, 'Unfocused');
    await until('a window', () => find('Unfocused'));
    launch(two, 'Focused');
    await until('the other window', () => find('Focused'));
    const [behind, front] = [find('Unfocused'), find('Focused')];
    // The shell centres a new window, which can come after a move.
    for (const [window, x] of [[behind, 400], [front, 1000]]) {
        await until('the place', () => {
            const frame = window.get_frame_rect();
            if (frame.x === x && frame.y === 300 && frame.width === 460)
                return true;
            window.move_frame(true, x, 300);
            return false;
        });
    }
    await wait(500);
    front.activate(global.get_current_time());
    const suffix = DARK ? '' : '-light';
    await dump(one, 'Unfocused', `window-frame-unfocused${suffix}`);
    await dump(two, 'Focused', `window-frame-focused${suffix}`);
    await shot('window-frame');

    const seat = global.stage.context.get_backend().get_default_seat();
    const pointer = seat.create_virtual_device(Clutter.InputDeviceType.POINTER_DEVICE);
    const close = geometry[`window-frame-focused${suffix}`].find(({id}) => id.startsWith('button') && id.includes('close'));
    for (const offset of [0, 1, 2]) {
        pointer.notify_absolute_motion(GLib.get_monotonic_time(), close.x + close.w / 2 + offset, close.y + close.h / 2);
        await wait(100);
    }
    await dump(two, 'Focused', `window-frame-close-hover${suffix}`);
    await shot('raw-hover');

    // Dragged by its header bar to the left edge.
    const now = () => GLib.get_monotonic_time();
    const {x, y} = front.get_frame_rect();
    pointer.notify_absolute_motion(now(), x + 60, y + 20);
    await wait(200);
    pointer.notify_button(now(), Clutter.BUTTON_PRIMARY, Clutter.ButtonState.PRESSED);
    for (let step = 1; step <= 20; step++) {
        pointer.notify_absolute_motion(now(), (x + 60) * (1 - step / 20), y + 20 + step * 5);
        await wait(40);
    }
    await wait(500);
    pointer.notify_button(now(), Clutter.BUTTON_PRIMARY, Clutter.ButtonState.RELEASED);
    await until('the tiled window', () => front.get_frame_rect().x === 0 && front.get_frame_rect().height > 900);
    pointer.notify_absolute_motion(now(), 1500, 900);
    await dump(two, 'Focused', `window-frame-tiled-left${suffix}`);
    await shot('raw-tiled');
    front.maximize();
    await until('the maximised window', () => front.is_maximized());
    await dump(two, 'Focused', `window-frame-maximized${suffix}`);
    await shot('raw-maximized');
}

export const run = () => play(scenes);
