// Lets dwerg.js run inside a component, where requests go through the WIT import.
//
// componentize-qjs runs the module's top level at build time and stores the result, so requests made
// there wait for `flush`. The host numbers requests from 1 in order, which the waiting ones rely on.

import host from "dwerg:plugin/host@0.1.0";

const waiting = [];
let started = false;

const send = ({type, ...call}) => host.call(type === "every" ? {tag: "every", val: call.ms} : {tag: "dbus", val: call});

globalThis.__call = json => (started ? send(JSON.parse(json)) : waiting.push(JSON.parse(json)));

export const flush = () => {
  started = true;
  waiting.forEach(send);
};
