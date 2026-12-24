// Automation script for gnome-shell: the overview with more and more windows, and with the workspace strip.
// `<scene>-desktop` in geometry.json has the frames of the windows before the overview opened, `<scene>` where
// their previews ended up. Both name a window #window-<n>, counted from 1 in the order they were opened.
import Gio from 'gi://Gio';

import {DARK, SCALE, geometry, measure, play, scaleMonitor, shot, wait} from './stage.js';

const Main = await import('resource:///org/gnome/shell/ui/main.js');

// x, y, width, height. The panel is 32 high, the monitor 1920 x 1080.
const FRAMES = [
    [410, 160, 1100, 720], [60, 60, 760, 480], [1240, 520, 620, 520], [900, 60, 960, 600], [80, 600, 480, 420],
    [620, 700, 1200, 340], [1500, 80, 380, 700], [300, 300, 640, 640], [0, 32, 1920, 1048], [1100, 300, 420, 260],
    [40, 100, 1400, 860], [700, 500, 520, 380], [1300, 700, 560, 340], [200, 40, 360, 900], [980, 420, 800, 600],
    [500, 90, 700, 440], [20, 760, 900, 300], [1560, 400, 340, 240], [760, 240, 1000, 760], [420, 560, 460, 460],
];
// Which workspace of nine each of the first eight windows is on.
const WORKSPACES = [0, 0, 0, 4, 4, 4, 8, 8];

const number = window => Number(window.title.split(' ')[1]);
const windows = () => global.get_window_actors().map(actor => actor.meta_window).sort((a, b) => number(a) - number(b));

async function until(what, ready) {
    for (let i = 0; i < 100; i++) {
        if (ready())
            return;
        await wait(100);
    }
    throw new Error(`waited in vain for ${what}`);
}

async function openWindows(count) {
    const first = windows().length;
    const launcher = new Gio.SubprocessLauncher({flags: Gio.SubprocessFlags.NONE});
    launcher.setenv('WAYLAND_DISPLAY', 'shots-0', true);
    launcher.setenv('GSK_RENDERER', 'cairo', true);
    launcher.setenv('GTK_THEME', DARK ? 'Adwaita:dark' : 'Adwaita', true);
    // One after the other, as clients map in any order and the shell breaks ties by age.
    for (let i = first; i < count; i++) {
        const [x, y, width, height] = FRAMES[i];
        launcher.spawnv(['python3', '/shots/window.py', 'org.example.Notes', `Window ${i + 1}`, `${width}`, `${height}`]);
        await until(`window ${i + 1}`, () => windows().length === i + 1 && windows()[i].get_frame_rect().width > 0);
        windows()[i].move_frame(true, x, y);
    }
    await until('the frames', () => windows().every((window, i) => {
        const {x, y, width, height} = window.get_frame_rect();
        return `${[x, y, width, height]}` === `${FRAMES[i]}`;
    }));
}

async function overview(scene) {
    const suffix = SCALE === 1 ? '' : `-scale-${SCALE}`;
    geometry[`${scene}-desktop${suffix}`] = windows().map(window => {
        const {x, y, width: w, height: h} = window.get_frame_rect();
        return {level: 0, id: `#window-${number(window)}`, x, y, w, h, workspace: window.get_workspace().index()};
    });
    Main.overview.show();
    await until('the overview', () => Main.overview.visible && !Main.overview.animationInProgress);
    const name = actor => {
        // The picker's previews have a caption, the clones in the strip do not.
        if (actor.metaWindow && actor.showOverlay)
            actor.name = `window-${number(actor.metaWindow)}`;
        for (const child of actor)
            name(child);
    };
    name(Main.layoutManager.overviewGroup);
    await measure(`${scene}${suffix}`, Main.layoutManager.overviewGroup, 24);
    await shot(scene);
    Main.overview.hide();
    await until('the desktop', () => !Main.overview.visible);
    await wait(300);
}

async function scenes() {
    await scaleMonitor();
    if (Main.overview.visible) {
        Main.overview.hide();
        await until('the desktop', () => !Main.overview.visible);
    }
    for (const count of [1, 3, 8, 20]) {
        await openWindows(count);
        await overview(`overview-${count}`);
    }

    windows().slice(WORKSPACES.length).forEach(window => window.delete(global.get_current_time()));
    await until('the closed windows', () => windows().length === WORKSPACES.length);
    new Gio.Settings({schema_id: 'org.gnome.mutter'}).set_boolean('dynamic-workspaces', false);
    new Gio.Settings({schema_id: 'org.gnome.desktop.wm.preferences'}).set_int('num-workspaces', 9);
    const manager = global.workspace_manager;
    await until('nine workspaces', () => manager.n_workspaces === 9);
    windows().forEach((window, i) => window.change_workspace_by_index(WORKSPACES[i], false));
    manager.get_workspace_by_index(4).activate(global.get_current_time());
    await wait(800);
    await overview('overview-workspaces');
}

export const run = () => play(scenes);
