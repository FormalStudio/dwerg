// Automation script for gnome-shell: opens each surface, saves the stage as a PNG, and writes the
// position and size of the named actors in that surface to geometry.json (logical pixels).
import Clutter from 'gi://Clutter';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Meta from 'gi://Meta';
import Shell from 'gi://Shell';
import St from 'gi://St';

const shell = name => import(`resource:///org/gnome/shell/ui/${name}.js`);
const Main = await shell('main');
const MessageTray = await shell('messageTray');
const AltTab = await shell('altTab');
const Scripting = await shell('scripting');

const SCALE = Number(GLib.getenv('SHOTS_SCALE'));
const DARK = GLib.getenv('SHOTS_SCHEME') === 'dark';
const EXTRAS = SCALE === 1 && DARK;
const geometry = {};

Gio._promisify(Shell.Screenshot.prototype, 'screenshot');
Gio._promisify(Gio.Subprocess.prototype, 'wait_check_async');

// Waits until nothing on the stage moves, scales or fades. On a busy host the animations of a
// software-rendered shell end long after their nominal time.
async function settle() {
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

async function shot(name) {
    const file = Gio.File.new_for_path(`/out/${name}.png`);
    const stream = file.replace(null, false, Gio.FileCreateFlags.NONE, null);
    await new Shell.Screenshot().screenshot(false, stream);
    stream.close(null);
}

// Every mapped St widget below `root` that carries a name or a style class.
async function measure(scene, root, depth = 14) {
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

const wait = ms => Scripting.sleep(ms);

function launch(name, title, ...size) {
    const launcher = new Gio.SubprocessLauncher({flags: Gio.SubprocessFlags.NONE});
    launcher.setenv('WAYLAND_DISPLAY', 'shots-0', true);
    launcher.setenv('GSK_RENDERER', 'cairo', true);
    launcher.setenv('GTK_THEME', DARK ? 'Adwaita:dark' : 'Adwaita', true);
    launcher.spawnv(['python3', '/shots/window.py', `org.example.${name}`, title, ...size.map(String)]);
}

async function command(...argv) {
    await Gio.Subprocess.new(argv, Gio.SubprocessFlags.NONE).wait_check_async(null);
}

// A virtual monitor always starts at scale 1.
async function scaleMonitor() {
    if (SCALE !== 1) {
        const connector = global.backend.get_monitor_manager().get_monitors()[0].get_connector();
        await command('gdctl', 'set', '--logical-monitor', '--primary', '--scale', `${SCALE}`, '--monitor', connector);
        await wait(1000);
    }
    const scale = global.display.get_monitor_scale(0);
    if (scale !== SCALE)
        throw new Error(`monitor scale is ${scale}, not ${SCALE}`);
}

async function windows() {
    launch('Files', 'Files', 900, 600);
    launch('Web', 'Web', 1100, 720);
    launch('Terminal', 'Terminal', 760, 480);
    for (let i = 0; i < 60 && global.get_window_actors().length < 3; i++)
        await wait(250);
    await wait(500);
    const place = {Web: [90, 90], Files: [900, 380], Terminal: [1060, 70]};
    for (const actor of global.get_window_actors()) {
        const [x, y] = place[actor.meta_window.title] ?? [0, 0];
        actor.meta_window.move_frame(true, x, y);
    }
    // The clients map in any order; the switcher and the stacking need a fixed one.
    for (const title of ['Files', 'Web', 'Terminal']) {
        global.get_window_actors().find(a => a.meta_window.title === title).meta_window.activate(global.get_current_time());
        await wait(100);
    }
    await wait(500);
}

function notify() {
    const source = new MessageTray.Source({title: 'Mail', iconName: 'mail-unread-symbolic'});
    Main.messageTray.add(source);
    const notification = new MessageTray.Notification({
        source, title: 'Ana Prieto', body: 'The harbour photos are ready. Shall I send them tonight?',
        urgency: MessageTray.Urgency.CRITICAL,
    });
    notification.addAction('Reply', () => {});
    notification.addAction('Archive', () => {});
    source.addNotification(notification);
}

async function scenes() {
    await scaleMonitor();
    // Set late: wireplumber resets the volume of a sink it has just met.
    await command('pactl', 'set-sink-volume', 'speakers', '60%');
    if (Main.overview.visible) {
        Main.overview.hide();
        await wait(800);
    }
    await windows();

    notify();
    await wait(900);
    await measure('notification', Main.panel);
    await measure('notification', Main.messageTray);
    await shot('topbar-notification');
    Main.messageTray.getSources().forEach(s => s.notifications.forEach(n => (n.urgency = MessageTray.Urgency.NORMAL)));
    Main.messageTray._hideNotification(true);
    await wait(500);

    const {dateMenu, quickSettings} = Main.panel.statusArea;
    dateMenu.menu.open();
    await wait(900);
    await measure('calendar', dateMenu.menu.actor, 24);
    await shot('calendar');
    dateMenu.menu.close();
    await wait(500);

    // Headless monitors have no backlight and no gamma table, so the shell hides these two.
    const [brightness] = quickSettings._brightness.quickSettingsItems;
    brightness.slider.value = 0.8;
    brightness.visible = true;
    quickSettings._nightLight.quickSettingsItems[0].visible = true;
    quickSettings.menu.open();
    await wait(900);
    await measure('quick-settings', quickSettings.menu.actor, 24);
    await shot('quick-settings');
    if (EXTRAS) {
        const wifi = quickSettings._network._wirelessToggle ?? quickSettings._powerProfiles.quickSettingsItems[0];
        wifi.menu.open();
        await wait(1200);
        await measure('quick-settings-menu', quickSettings.menu.actor, 24);
        await shot('quick-settings-menu');
        wifi.menu.close();
        await wait(900);
    }
    quickSettings.menu.close();
    await wait(500);

    const icon = Gio.ThemedIcon.new('audio-volume-medium-symbolic');
    Main.osdWindowManager.showAll(icon, 'Speakers', 0.6, 1);
    await wait(500);
    await measure('osd', Main.osdWindowManager._osdWindows[0]);
    await shot('osd');
    await wait(1800);

    const popup = new AltTab.AppSwitcherPopup();
    popup.show(false, 'switch-applications', 0);
    popup._showImmediately();
    await wait(700);
    await measure('alt-tab', popup, 24);
    await shot('alt-tab');
    popup.fadeAndDestroy();
    await wait(500);

    Main.overview.show();
    await wait(1200);
    await measure('overview', Main.layoutManager.overviewGroup, 24);
    await shot('overview');

    Main.overview.searchEntry.text = 'ca';
    await wait(1500);
    await measure('search', Main.layoutManager.overviewGroup, 24);
    await shot('search');
    Main.overview.searchEntry.text = '';
    await wait(700);

    Main.overview.dash.showAppsButton.checked = true;
    await wait(1200);
    await measure('app-grid', Main.layoutManager.overviewGroup, 24);
    await shot('app-grid');
    if (EXTRAS) {
        const folder = Main.overview._overview.controls.appDisplay._folderIcons[0];
        folder.open();
        await wait(900);
        await measure('app-folder', folder._dialog, 24);
        await shot('app-folder');
        folder._dialog.popdown();
        await wait(700);
    }
    Main.overview.hide();
    await wait(900);

    if (EXTRAS) {
        await Main.screenshotUI.open();
        await wait(1200);
        await measure('screenshot-ui', Main.screenshotUI, 24);
        await shot('screenshot-ui');
        Main.screenshotUI.close(true);
        await wait(500);

        const dialog = Main.endSessionDialog;
        await dialog.OpenAsync([1, 0, 60, []], {return_value() {}, return_dbus_error() {}, return_gerror() {}});
        await wait(800);
        await measure('end-session', dialog, 24);
        await shot('end-session');
        dialog.close();
        await wait(700);
    }

    // Locking also blanks the screen; waking it is what a key press does.
    Main.screenShield.lock(false);
    await wait(600);
    Main.screenShield._wakeUpScreen();
    await wait(1500);
    await measure('lock', Main.screenShield._dialog, 24);
    await shot('lock');
}

export async function run() {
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
