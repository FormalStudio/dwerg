// The "dwerg" module a plugin imports. Everything with two underscores is the runner's side of it.

let view = {};
let handlers = [];
const timers = new Map();
const replies = new Map();

export const settings = {};
const request = globalThis.__call;
delete globalThis.__call;

const flat = children => children.flat(Infinity).filter(child => child !== null && child !== undefined && child !== false);

const handler = callback => {
  if (!callback) return undefined;
  handlers.push(callback);
  return String(handlers.length - 1);
};

export const row = (...children) => ({kind: "row", children: flat(children)});
export const column = (...children) => ({kind: "column", children: flat(children)});
export const list = (items, item) => ({kind: "list", children: items.map(item)});
export const label = (text, key) => ({kind: "label", key, text: String(text)});
export const icon = name => ({kind: "icon", text: name});
export const button = (onClick, ...children) => ({kind: "button", action: handler(onClick), children: flat(children)});
export const toggle = (text, on, onChange) => ({kind: "toggle", text, on, action: handler(onChange)});

export const every = (ms, callback) => {
  timers.set(request(JSON.stringify({type: "every", ms})), callback);
};

export const dbus = (name, path, member) =>
  new Promise((resolve, reject) => {
    replies.set(request(JSON.stringify({type: "dbus", name, path, member})), {resolve, reject});
  });

export const __settings = json => {
  Object.assign(settings, JSON.parse(json || "{}"));
};

export const __view = exports => {
  view = exports;
};

export const __dispatch = json => {
  const event = JSON.parse(json);
  if (event.type === "timer") timers.get(event.id)?.();
  else if (event.type === "action") handlers[event.id]?.();
  else {
    const reply = replies.get(event.id);
    replies.delete(event.id);
    if (event.ok) reply?.resolve(JSON.parse(event.body));
    else reply?.reject(new Error(event.body));
  }
};

export const __render = () => {
  handlers = [];
  return JSON.stringify({kind: "root", children: flat([view.panel?.(), view.popup?.()])});
};
