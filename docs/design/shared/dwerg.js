// Shared by the HTML mockups: icons, the springs of spec.md, and a stand-in for the compositor.
'use strict';

const el = (tag, cls = '', props = {}, ...kids) => {
  const node = document.createElement(tag);
  if (cls) node.className = cls;
  for (const [key, value] of Object.entries(props)) {
    if (key === 'style') Object.assign(node.style, value);
    else if (key.startsWith('on')) node.addEventListener(key.slice(2), value);
    else if (key in node && key !== 'role') node[key] = value;
    else node.setAttribute(key, value);
  }
  node.append(...kids.flat().filter(kid => kid != null && kid !== false));
  return node;
};

function icon(name, size = 16) {
  const box = document.createElement('span');
  box.innerHTML = `<svg class="i" width="${size}" height="${size}" viewBox="0 0 16 16" aria-hidden="true">${ICONS[name] ?? ''}</svg>`;
  return box.firstChild;
}

const SPRINGS = { quick: 3600, open: 1960, close: 3600, move: 900, settle: 1600 };
const Motion = { reduced: false, speed: 1 };
const running = new Set();
let last = 0;
function frame(now) {
  const dt = Math.min(0.05, (now - last) / 1000) * Motion.speed;
  last = now;
  for (const spring of [...running]) spring.step(dt);
  if (running.size) requestAnimationFrame(frame);
}

// Critically damped, in closed form. A new target starts from the value and speed of the moment.
class Spring {
  constructor(value, apply) {
    Object.assign(this, { value, speed: 0, target: value, k: SPRINGS.move, apply });
    apply(value);
  }
  to(target, name = 'move') {
    this.target = target;
    this.k = SPRINGS[name];
    this.near = Math.max(1, Math.abs(target - this.value)) * 0.0005;
    if (Motion.reduced || Shot) return this.jump(target);
    if (!running.size) { last = performance.now(); requestAnimationFrame(frame); }
    running.add(this);
  }
  jump(target) {
    Object.assign(this, { value: target, speed: 0, target });
    running.delete(this);
    this.apply(target);
    this.done?.(target);
  }
  step(dt) {
    const w = Math.sqrt(this.k);
    const x = this.value - this.target;
    const b = this.speed + w * x;
    const e = Math.exp(-w * dt);
    this.value = this.target + (x + b * dt) * e;
    this.speed = (this.speed - w * b * dt) * e;
    if (Math.abs(this.value - this.target) < this.near && Math.abs(this.speed) < this.near * 20) this.jump(this.target);
    else this.apply(this.value);
  }
}

// What the compositor does to a panel: opacity, and scale from the middle of its top edge.
class Popup {
  constructor(node, origin = '50% 0') {
    this.node = node;
    node.style.transformOrigin = origin;
    this.isOpen = false;
    this.spring = new Spring(0, p => {
      node.style.opacity = p;
      node.style.transform = Motion.reduced || p === 1 ? '' : `scale(${0.96 + 0.04 * p})`;
      node.style.visibility = p > 0.002 || this.isOpen ? 'visible' : 'hidden';
    });
  }
  set(open, now = false) {
    this.isOpen = open;
    if (now) this.spring.jump(open ? 1 : 0);
    else this.spring.to(open ? 1 : 0, open ? 'open' : 'close');
    this.node.inert = !open;
  }
}

const Params = new URLSearchParams(location.hash.slice(1));
const Shot = Params.has('shot');
if (Shot) document.documentElement.classList.add('shot');

const measure = (() => {
  const ctx = document.createElement('canvas').getContext('2d');
  return (text, font) => { ctx.font = `${font} "Adwaita Sans"`; return ctx.measureText(text).width; };
})();

const clock = seconds => {
  const s = Math.max(0, Math.floor(seconds));
  const two = n => String(n).padStart(2, '0');
  return s >= 3600 ? `${Math.floor(s / 3600)}:${two(Math.floor(s / 60) % 60)}:${two(s % 60)}` : `${Math.floor(s / 60)}:${two(s % 60)}`;
};

// The ring shows once a key was used.
addEventListener('keydown', () => document.body.classList.add('keys'), true);
addEventListener('pointerdown', () => document.body.classList.remove('keys'), true);

const Tip = {
  node: null, timer: 0, until: 0,
  bind(target, text) {
    target.setAttribute('aria-label', text);
    target.onpointerenter = () => {
      clearTimeout(this.timer);
      this.timer = setTimeout(() => this.show(target, text), performance.now() < this.until ? 0 : 500);
    };
    target.onpointerleave = target.onpointerdown = () => this.hide();
    return target;
  },
  show(target, text) {
    this.hide();
    const box = target.getBoundingClientRect();
    if (!box.width) return;
    this.node = el('div', 'tip', { textContent: text, style: { position: 'fixed' } });
    document.body.append(this.node);
    const { width, height } = this.node.getBoundingClientRect();
    this.node.style.left = Math.max(6, Math.min(innerWidth - width - 6, box.x + box.width / 2 - width / 2)) + 'px';
    this.node.style.top = (box.bottom + 6 + height > innerHeight ? box.y - height - 6 : box.bottom + 6) + 'px';
  },
  hide() {
    clearTimeout(this.timer);
    if (this.node) this.until = performance.now() + 500;
    this.node?.remove();
    this.node = null;
  },
};

const iconButton = (name, label, action, cls = '', size = 16) =>
  Tip.bind(el('button', `ib ${cls}`, { onclick: action }, icon(name, size)), label);

function control(label, options, value, change) {
  const pick = el('select', '', { onchange: () => change(pick.value) },
    options.map(([id, text]) => el('option', '', { value: id, textContent: text, selected: id === value })));
  return el('label', '', {}, label, pick);
}
