// What every set of scenes needs: pictures of the stage, the measured actors in it, and an end.
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Meta from 'gi://Meta';
import Shell from 'gi://Shell';
import St from 'gi://St';

const Scripting = await import('resource:///org/gnome/shell/ui/scripting.js');

export const SCALE = Number(GLib.getenv('SHOTS_SCALE'));
export const DARK = GLib.getenv('SHOTS_SCHEME') === 'dark';
export const geometry = {};

Gio._promisify(Shell.Screenshot.prototype, 'screenshot');
Gio._promisify(Gio.Subprocess.prototype, 'wait_check_async');

// Waits until nothing on the stage moves, scales or fades. On a busy host the animations of a
// software-rendered shell end long after their nominal time.
export async function settle() {
    const state = () => {
        const values = [];
        const walk = actor => {
            if (!actor.mapped)
                return;
            values.push(actor.x, actor.y, actor.width, actor.height, actor.opacity,
                actor.translation_x, actor.translation_y, actor.scale_x, actor.scale_y);
            for (const child of actor)
                walk(child);
        };
        walk(global.stage);
        return values.join();
    };
    let last = null;
    for (let i = 0, still = 0; i < 30 && still < 2; i++) {
        const now = state();
        still = now === last ? still + 1 : 0;
        last = now;
        await Scripting.sleep(200);
    }
}

export async function shot(name) {
    const file = Gio.File.new_for_path(`/out/${name}.png`);
    const stream = file.replace(null, false, Gio.FileCreateFlags.NONE, null);
    await new Shell.Screenshot().screenshot(false, stream);
    stream.close(null);
}

// Every mapped St widget below `root` that carries a name or a style class.
export async function measure(scene, root, depth = 14) {
    await settle();
    const rows = geometry[scene] ??= [];
    const walk = (actor, level) => {
        if (!actor.mapped || level > depth)
            return;
        const id = [actor.name && `#${actor.name}`, actor instanceof St.Widget &&
            actor.style_class && `.${actor.style_class.trim().replace(/\s+/g, '.')}`].filter(Boolean).join('');
        if (id) {
            const [x, y] = actor.get_transformed_position();
            const [w, h] = actor.get_transformed_size();
            const round = v => Math.round(v * 100) / 100;
            const row = {level, id, x: round(x), y: round(y), w: round(w), h: round(h)};
            if (actor instanceof St.Label)
                row.text = actor.text;
            if (actor instanceof St.Label || actor instanceof St.Entry)
                row.font = actor.get_theme_node().get_font().to_string();
            rows.push(row);
        }
        for (const child of actor)
            walk(child, level + 1);
    };
    walk(root, 0);
}

export const wait = ms => Scripting.sleep(ms);

export async function command(...argv) {
    await Gio.Subprocess.new(argv, Gio.SubprocessFlags.NONE).wait_check_async(null);
}

// A virtual monitor always starts at scale 1.
export async function scaleMonitor() {
    if (SCALE !== 1) {
        const connector = global.backend.get_monitor_manager().get_monitors()[0].get_connector();
        await command('gdctl', 'set', '--logical-monitor', '--primary', '--scale', `${SCALE}`, '--monitor', connector);
        await wait(1000);
    }
    const scale = global.display.get_monitor_scale(0);
    if (scale !== SCALE)
        throw new Error(`monitor scale is ${scale}, not ${SCALE}`);
}

/** Plays the scenes, writes what they measured and ends the shell. */
export async function play(scenes) {
    try {
        await scenes();
    } catch (e) {
        logError(e, 'gnome-shots');
        Meta.exit(Meta.ExitCode.ERROR);
        return;
    }
    const save = (name, text) => GLib.file_set_contents(`/out/${name}`, text);
    const lines = Object.entries(geometry).map(([scene, rows]) =>
        `${JSON.stringify(scene)}: [\n${rows.map(r => JSON.stringify(r)).join(',\n')}\n]`);
    save('geometry.json', `{\n${lines.join(',\n')}\n}\n`);
    save('done', '');
    global.context.terminate();
}
