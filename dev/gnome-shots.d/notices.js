// Automation script for gnome-shell: notifications that come over the bus, as banners and in the message list. senders.js
// has what becomes of them when their sender leaves the bus.
import Clutter from 'gi://Clutter';
import GLib from 'gi://GLib';

import {gone, kept, send, serve, until} from './notices-bus.js';
import {geometry, measure, play, scaleMonitor, settle, shot, wait} from './stage.js';

const Main = await import('resource:///org/gnome/shell/ui/main.js');
const {messageTray: tray, panel} = Main;
const {dateMenu} = panel.statusArea;
const LONG = 'The harbour photos are ready, and so are the ones of the lighthouse and of the regatta. ' +
    'Shall I send them tonight, or would you rather look at them together tomorrow after lunch?';

async function scenes() {
    await scaleMonitor();
    await serve();
    if (Main.overview.visible) {
        Main.overview.hide();
        await wait(800);
        await settle();
    }
    const seat = global.stage.context.get_backend().get_default_seat();
    const pointer = seat.create_virtual_device(Clutter.InputDeviceType.POINTER_DEVICE);
    const point = (x, y) => pointer.notify_absolute_motion(GLib.get_monotonic_time(), x, y);
    point(900, 900);

    const photos = {'desktop-entry': 'org.example.Mail', name: 'Mail', title: 'Ana Prieto', body: LONG,
        actions: ['Reply', 'Archive']};
    send(photos);
    await until('a banner', () => tray._banner);
    await wait(700);
    await measure('banner', tray);
    await shot('banner');
    for (const y of [100, 90, 80]) {
        point(960, y);
        await wait(50);
    }
    await wait(700);
    await measure('banner-expanded', tray);
    await shot('banner-expanded');
    point(900, 900);
    await gone();

    send({...photos, body: 'See you there!', 'image-path': 'org.example.Contacts', actions: []});
    await until('a banner', () => tray._banner);
    await wait(700);
    await measure('banner-picture', tray);
    await shot('banner-picture');
    await gone();

    dateMenu.menu.open();
    await wait(900);
    await measure('calendar-empty', dateMenu.menu.actor, 24);
    await shot('calendar-empty');
    dateMenu.menu.close();
    await wait(500);

    tray.bannerBlocked = true;
    const files = {'desktop-entry': 'org.example.Files', name: 'Files'};
    send({...files, title: 'Copied 3 files', body: 'To Harbour'});
    await wait(700);
    send({...files, title: 'Copied 12 files', body: 'To Lighthouse'});
    await wait(700);
    send({...files, title: 'Copied 48 files', body: 'To Regatta'});
    await wait(700);
    send({...photos, 'image-path': 'org.example.Contacts'});
    await until('all of them', () => kept().length === 4);
    await wait(700);
    await measure('clock-dot', panel, 8);
    await shot('clock-dot');
    dateMenu.menu.open();
    await wait(900);
    await measure('calendar-groups', dateMenu.menu.actor, 24);
    await shot('calendar-groups');
    const groups = geometry['calendar-groups'].filter(({id}) => id.includes('message-notification-group'));
    const group = groups.reduce((a, b) => (a.y > b.y ? a : b));
    point(group.x + 100, group.y + 60);
    await wait(100);
    for (const state of [Clutter.ButtonState.PRESSED, Clutter.ButtonState.RELEASED]) {
        pointer.notify_button(GLib.get_monotonic_time(), Clutter.BUTTON_PRIMARY, state);
        await wait(80);
    }
    await wait(900);
    await measure('calendar-expanded', dateMenu.menu.actor, 24);
    await shot('calendar-expanded');
    dateMenu.menu.close();
}

export const run = () => play(scenes);
