// Automation script for gnome-shell: what becomes of a notification when its sender leaves the bus, in senders.json.
import GLib from 'gi://GLib';

import {gone, kept, send, serve, until} from './notices-bus.js';
import {play, wait} from './stage.js';

const {messageTray: tray, overview} = await import('resource:///org/gnome/shell/ui/main.js');
const facts = {};

async function scenes() {
    await serve();
    overview.hide();
    await wait(800);
    // What is left when the sender goes, right after it has sent and later.
    for (const [name, said] of Object.entries({
        'of an app': {'desktop-entry': 'org.example.Mail'},
        'of an app, transient': {'desktop-entry': 'org.example.Mail', transient: true},
        'of an app, resident': {'desktop-entry': 'org.example.Mail', resident: true},
        'of an app, with actions': {'desktop-entry': 'org.example.Mail', actions: ['Reply']},
        'of an app by its name': {name: 'Mail'},
        'of nobody known': {name: 'script'},
        'of nobody known, with actions': {name: 'script', actions: ['Reply']},
        'of nobody known, transient': {name: 'script', transient: true},
    })) {
        const sender = send({title: name, stays: 2, ...said});
        await until('it', () => kept().includes(name));
        await wait(800);
        const before = kept().includes(name);
        await sender.wait_check_async(null);
        await wait(300);
        const after = kept().includes(name);
        if (tray._banner)
            tray._hideNotification(true);
        await until('no banner', () => !tray._banner);
        await wait(300);
        facts[name] = {'while the sender is there': before, 'when it has gone': after, 'after the banner': kept().includes(name)};
        await gone();
    }
    GLib.file_set_contents('/out/senders.json', JSON.stringify(facts, null, 1));
}

export const run = () => play(scenes);
