// Automation script for gnome-shell: the Now Playing extension in every state it has, with the players of
// player.py. Writes geometry.json as scenes.js does, and values.json with the computed colours and timings.
import Clutter from 'gi://Clutter';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import St from 'gi://St';

import {command, measure, play, scaleMonitor, shot, wait} from './stage.js';

const Main = await import('resource:///org/gnome/shell/ui/main.js');

const UUID = 'now-playing@formalsnake.dev';
const TOPBAR = 'aurora-topbar@aurorasilicon.org';
const COVER = 'file:///tmp/cover.png';
const SOUND = '/tmp/sound.wav';
const SONG = {
    title: 'Lanterns on the Water', artist: 'Marisol Vega', album: 'Harbour Lights', art: COVER, length: 227,
    position: 83, status: 'Playing', track: 1, liked: true, shuffle: true, repeat: 2, locked: false, seek: true,
};
const values = {};

let extension;

function start(name, state) {
    Gio.Subprocess.new(['python3', '/shots/player.py', name, JSON.stringify(state)], Gio.SubprocessFlags.NONE);
}

async function until(what, ready) {
    for (let i = 0; i < 100; i++) {
        if (ready())
            return;
        await wait(100);
    }
    throw new Error(`waited in vain for ${what}`);
}

const set = (name, state) => command('gdbus', 'call', '--session', '--dest', `org.mpris.MediaPlayer2.${name}`,
    '--object-path', '/org/mpris/MediaPlayer2', '--method', 'org.example.Mock.Set', JSON.stringify(state));

async function change(state) {
    await set('cider', state);
    const {title, artist, album, status} = {...SONG, ...state};
    await until(title, () => {
        const {current} = extension.players;
        return current?.title === title && current.artist === artist && current.album === album &&
            current.playing === (status === 'Playing');
    });
    await wait(700);
}

async function open() {
    extension.button.menu.open();
    await wait(600);
}

async function close() {
    extension.button.menu.close();
    await wait(500);
}

const rgba = colour => colour && [colour.red, colour.green, colour.blue, Math.round(colour.alpha / 255 * 1000) / 1000];

function look(actor) {
    const node = actor.get_theme_node();
    const shadow = node.get_box_shadow();
    return {
        color: rgba(node.get_foreground_color()), background: rgba(node.get_background_color()),
        border: [node.get_border_width(St.Side.TOP), rgba(node.get_border_color(St.Side.TOP))],
        radius: node.get_border_radius(St.Corner.TOPLEFT),
        padding: [St.Side.TOP, St.Side.RIGHT, St.Side.BOTTOM, St.Side.LEFT].map(side => node.get_padding(side)),
        shadow: shadow && {
            x: shadow.xoffset, y: shadow.yoffset, blur: shadow.blur, spread: shadow.spread, inset: shadow.inset,
            color: rgba(shadow.color),
        },
        transition: node.get_transition_duration(),
        font: node.get_font().to_string(),
    };
}

function looks(actor) {
    const all = {rest: look(actor)};
    for (const state of ['hover', 'focus', 'checked', 'active']) {
        const had = actor.has_style_pseudo_class(state);
        actor.add_style_pseudo_class(state);
        all[state] = look(actor);
        if (!had)
            actor.remove_style_pseudo_class(state);
    }
    return all;
}

function colours() {
    const {panel, artwork, button, visualizer, cover, title} = extension;
    const icon = actor => rgba(actor.child.get_theme_node().get_foreground_color());
    return {
        accent: artwork.accent, barStyle: visualizer.actor.style, slider: panel.slider.style, toggle: panel.toggle.style,
        likeIcon: panel.like.child.style, content: [panel._box.style_class, panel._box.style],
        popup: look(button.menu.box), panel: look(Main.panel), bar: looks(button), thumb: look(cover.actor),
        trackLabel: look(title), coverBack: look(panel.cover.actor), open: looks(panel.open),
        controls: looks(panel.previous), playButton: looks(panel.toggle), playIcon: icon(panel.toggle),
        checkedShuffle: looks(panel.shuffle), seekRow: looks(panel._seekRow), source: looks(panel.sources.button),
        title: look(panel.title), artist: look(panel.artist), album: look(panel.album), times: look(panel._elapsed),
    };
}

async function capture(scene, picture = true) {
    await measure(`${scene}`, Main.panel);
    if (extension.button.menu.isOpen)
        await measure(scene, extension.button.menu.actor, 24);
    if (extension.hint.actor.visible)
        await measure(scene, extension.hint.actor);
    if (picture)
        await shot(scene);
}

async function motion() {
    await song();
    const {spectrum, artwork, visualizer} = extension;
    const heights = [];
    const paints = [];
    const id = visualizer.actor.connect('repaint', () => {
        paints.push(GLib.get_monotonic_time() / 1000);
        heights.push([...spectrum.levels].map(level => Math.round(level * 100) / 100));
    });
    await wait(3000);
    visualizer.actor.disconnect(id);
    const steps = paints.slice(1).map((at, i) => at - paints[i]).sort((a, b) => a - b);
    values.spectrum = {paints: paints.length, medianMs: steps[steps.length >> 1], sample: heights.slice(-5)};

    // Its mp4 is in the cache already, so the lookup needs no network.
    await change({...SONG, album: 'Moving Tide', track: 9});
    await until('the moving cover', () => artwork.animated);
    const frames = async () => {
        let count = 0;
        const show = artwork._show;
        artwork._show = function (...args) {
            count++;
            show.apply(this, args);
        };
        await wait(4000);
        delete artwork._show;
        return {perSecond: count / 4, size: artwork._frameSize};
    };
    values.movingCover = {bar: await frames()};
    await open();
    values.movingCover.panel = await frames();
    await close();
}

// The names a MacBook Pro 14 gives its panel. notch/ stands in for its /sys/class/drm.
function builtin() {
    const [monitor] = global.backend.get_monitor_manager().get_monitors();
    Object.assign(Object.getPrototypeOf(monitor), {is_builtin: () => true, get_connector: () => 'eDP-1'});
}

let pointer = null;

async function hover(on) {
    const {button} = extension;
    pointer ??= global.stage.context.get_backend().get_default_seat()
        .create_virtual_device(Clutter.InputDeviceType.POINTER_DEVICE);
    const [x, y] = button.get_transformed_position();
    const [toX, toY] = on ? [x + 20, y + button.height / 2] : [300, 700];
    // The first motion only makes the shell notice that there is a pointer.
    for (const offset of [0, 1, 2]) {
        pointer.notify_absolute_motion(GLib.get_monotonic_time(), toX + offset, toY);
        await wait(100);
    }
    await until('the pointer', () => button.hover === on);
    await wait(400);
}

async function panel() {
    start('films', {
        title: 'Night Ferry', artist: '', length: 5400, status: 'Paused', identity: 'Videos', desktop: 'org.example.Videos',
    });
    start('web', {
        title: 'Coastal Radio, live from the pier', status: 'Playing', identity: 'Web', desktop: 'org.example.Web',
    });
    await until('two players', () => extension.players.sources.length === 2);
    values.automatic = [extension.players.current.busName];
    await song();
    values.automatic.push(extension.players.current.busName);

    await capture('bar', false);
    await open();
    values.playing = colours();
    await capture('panel');
    extension.panel.sources.expand(true);
    await capture('sources');
    values.sourceRow = looks(extension.panel.sources._rows.get_first_child());
    extension.panel.sources.expand(false);

    // Automatic would go on to whoever else plays.
    await set('web', {status: 'Paused'});
    await change({status: 'Paused'});
    const {spectrum} = extension;
    await wait(1500);
    if (Math.max(...spectrum._target) > 0) {
        // A block of sound that was read just before the pause sets the bars again, and they stay up.
        console.warn(`gnome-shots: paused with a target of ${[...spectrum._target]} and player ${spectrum._player}`);
        spectrum._target.fill(0);
        extension.visualizer.sync(false, true);
        spectrum.levels.fill(0);
        extension.visualizer.actor.queue_repaint();
        await wait(300);
    }
    await capture('paused');
    values.pausedLevels = [...extension.spectrum.levels];
}

async function states() {
    await song();
    await open();
    await change({...SONG, art: '', track: 2});
    values.noCover = colours();
    await capture('no-cover');
    await change({...SONG, title: 'Coastal Radio, live', artist: 'Harbour FM', album: '', length: 0, seek: false, track: 3});
    await capture('live');
    await change({...SONG, locked: true, track: 4});
    await until('the refusal', () => extension.players.current.service.locked);
    values.connect = looks(extension.panel.connect);
    await capture('connect');
    await change({
        ...SONG, locked: false, track: 5,
        title: 'The Long Way Home from the Lighthouse, Past the Boatyard and the Old Salt Road (Live at the Harbour Hall)',
    });
    await wait(1800);
    await capture('long-title');
    await close();
    extension.settings.set_boolean('show-title', false);
    await capture('bar-without-title', false);
}

async function notch() {
    builtin();
    Main.extensionManager.enableExtension(TOPBAR);
    await until('the notch', () => extension.gap.visible);
    await capture('notch-no-player', false);
    await song();
    values.cutout = extension.notch._cutout;
    await capture('notch');
    await hover(true);
    values.hint = look(extension.hint.actor);
    await capture('notch-hint');
    await change({...SONG, track: 8, title: 'The Long Way Home from the Lighthouse, Past the Boatyard and the Old Salt Road'});
    await capture('notch-hint-long', false);
    await change({...SONG, track: 7});
    await hover(false);
    await open();
    await capture('notch-panel');
    await close();
    const topbar = Main.extensionManager.lookup(TOPBAR).stateObj;
    topbar._settings.set_string('layout', 'right');
    await wait(500);
    await capture('notch-clock-right');
    extension.settings.set_boolean('wrap-notch', false);
    await wait(500);
    await capture('notch-not-wrapped', false);
}

async function keys() {
    start('web', {
        title: 'Coastal Radio, live from the pier', status: 'Paused', identity: 'Web', desktop: 'org.example.Web',
    });
    await until('the other player', () => extension.players.sources.length === 1);
    await song();
    const keyboard = global.stage.context.get_backend().get_default_seat()
        .create_virtual_device(Clutter.InputDeviceType.KEYBOARD_DEVICE);
    // Keys sent before the shell knows the device are lost.
    await wait(1500);
    const press = async key => {
        for (const state of [Clutter.KeyState.PRESSED, Clutter.KeyState.RELEASED])
            keyboard.notify_keyval(GLib.get_monotonic_time(), key, state);
        await wait(300);
    };
    const {button, panel: {slider}, players} = extension;
    const focus = () => global.stage.key_focus?.accessible_name ?? `${global.stage.key_focus}`;
    const menus = () => Object.entries(Main.panel.statusArea).filter(([, item]) => item?.menu?.isOpen).map(([name]) => name);
    const walk = async (key, count) => {
        const names = [];
        for (let i = 0; i < count; i++) {
            await press(key);
            names.push(focus());
        }
        return names;
    };
    const report = values.keys = {};
    button.grab_key_focus();
    report.space = (await press(Clutter.KEY_space), [button.menu.isOpen, focus()]);
    report.spaceAgain = (await press(Clutter.KEY_space), button.menu.isOpen);
    button.grab_key_focus();
    report.enter = (await press(Clutter.KEY_Return), [button.menu.isOpen, focus()]);
    button.menu.close();
    await wait(400);
    button.grab_key_focus();
    report.down = (await press(Clutter.KEY_Down), [button.menu.isOpen, focus()]);
    report.tab = await walk(Clutter.KEY_Tab, 10);
    extension.panel.open.grab_key_focus();
    report.arrowDown = await walk(Clutter.KEY_Down, 6);
    slider.grab_key_focus();
    const before = players.current.position;
    await press(Clutter.KEY_Right);
    report.sliderRight = [before, players.current.position];
    extension.panel.sources.button.grab_key_focus();
    report.sourcesEnter = (await press(Clutter.KEY_Return), focus());
    report.sourcesDown = await walk(Clutter.KEY_Down, 1);
    report.sourcePick = (await press(Clutter.KEY_Return), [players.selected, focus(), extension.panel.sources.list.visible]);
    players.select('');
    extension.panel.next.grab_key_focus();
    report.right = (await press(Clutter.KEY_Right), await wait(700), [focus(), menus()]);
    Object.values(Main.panel.statusArea).forEach(item => item?.menu?.close());
    await wait(400);
    button.grab_key_focus();
    await press(Clutter.KEY_Down);
    report.escape = (await press(Clutter.KEY_Escape), await wait(400), [button.menu.isOpen, focus()]);
}

async function song() {
    start('cider', {...SONG, sound: SOUND, identity: 'Cider', desktop: 'org.example.Cider'});
    await until('the player', () => extension.players.current?.title === SONG.title && extension.artwork.hasCover &&
        extension.players.current.shuffle);
    await until('the sound', () => Math.max(...extension.spectrum.levels) > 0.3);
}

async function scenes() {
    // A new pointer starts in the corner that opens the overview.
    new Gio.Settings({schema_id: 'org.gnome.desktop.interface'}).set_boolean('enable-hot-corners', false);
    await scaleMonitor();
    if (Main.overview.visible) {
        Main.overview.hide();
        await wait(800);
    }
    await until('the extension', () => Main.extensionManager.lookup(UUID)?.stateObj?.button);
    extension = Main.extensionManager.lookup(UUID).stateObj;
    values.noPlayer = {visible: extension.button.visible};
    await {panel, states, notch, motion, keys}[GLib.getenv('PART')]();
    GLib.file_set_contents('/out/values.json', `${JSON.stringify(values, null, 1)}\n`);
}

export const run = () => play(scenes);
