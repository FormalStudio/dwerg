// The wallpaper alone, each picture with each way to place it, on two displays of different size and scale.
import Gio from 'gi://Gio';
import Shell from 'gi://Shell';

import {command, play, wait} from './stage.js';

const Main = await import('resource:///org/gnome/shell/ui/main.js');

Gio._promisify(Shell.Screenshot.prototype, 'screenshot_area');

async function scenes() {
    const [one, two] = global.backend.get_monitor_manager().get_monitors().map(monitor => monitor.get_connector());
    await command('gdctl', 'set', '--logical-monitor', '--primary', '--scale', '1', '--monitor', one,
        '--logical-monitor', '--scale', '2', '--right-of', one, '--monitor', two);
    await wait(2000);
    Main.overview.hide();
    await wait(1500);
    Main.layoutManager.panelBox.hide();
    const settings = new Gio.Settings({schema_id: 'org.gnome.desktop.background'});
    settings.set_string('primary-color', '#204060');
    for (const picture of ['wide', 'tall']) {
        for (const option of ['zoom', 'scaled', 'centered', 'wallpaper', 'spanned']) {
            settings.set_string('picture-options', option);
            settings.set_string('picture-uri', `file:///pictures/${picture}.png`);
            settings.set_string('picture-uri-dark', `file:///pictures/${picture}.png`);
            await wait(3500);
            for (let i = 0; i < 2; i++) {
                const {x, y, width, height} = global.display.get_monitor_geometry(i);
                const file = Gio.File.new_for_path(`/out/${picture}-${option}-${i + 1}.png`);
                const stream = file.replace(null, false, Gio.FileCreateFlags.NONE, null);
                await new Shell.Screenshot().screenshot_area(x, y, width, height, stream);
                stream.close(null);
                console.log(`display ${i + 1}: ${x},${y} ${width}x${height}`);
            }
        }
    }
}

export const METRICS = {};
export async function run() { await play(scenes); }
