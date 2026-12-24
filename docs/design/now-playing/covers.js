// Stand-ins for album covers, drawn so that the mockup carries nobody's artwork.
'use strict';

const Covers = {
  harbour(c, w, h, t) {
    const sky = c.createLinearGradient(0, 0, 0, h * 0.62);
    sky.addColorStop(0, '#14213f'); sky.addColorStop(0.55, '#7b3f61'); sky.addColorStop(1, '#f0925b');
    c.fillStyle = sky; c.fillRect(0, 0, w, h);
    c.fillStyle = '#ffd9a0'; c.beginPath(); c.arc(w * 0.62, h * 0.47, w * 0.13, 0, 7); c.fill();
    c.fillStyle = '#2a2140'; c.beginPath(); c.moveTo(0, h * 0.62);
    for (const [x, y] of [[0, .5], [.12, .44], [.24, .5], [.36, .4], [.5, .53], [.62, .57], [.8, .52], [1, .58]]) c.lineTo(w * x, h * y);
    c.lineTo(w, h * 0.62); c.fill();
    const sea = c.createLinearGradient(0, h * 0.6, 0, h);
    sea.addColorStop(0, '#8a4a5f'); sea.addColorStop(0.35, '#3a2f55'); sea.addColorStop(1, '#10182f');
    c.fillStyle = sea; c.fillRect(0, h * 0.6, w, h * 0.4);
    c.fillStyle = '#ffcf95';
    for (let i = 0; i < 15; i++) {
      const y = h * (0.615 + i * 0.026), spread = w * (0.12 + 0.012 * i);
      const x = w * 0.62 + Math.sin(t * 1.3 + i * 1.7) * w * 0.02 * (1 + i / 6);
      c.globalAlpha = 0.85 - i * 0.052;
      c.fillRect(x - spread * (0.55 + 0.45 * Math.sin(i * 2.3 + t)), y, spread * (1.1 + 0.5 * Math.sin(i * 1.9 + t * 0.8)), h * 0.009);
    }
    c.globalAlpha = 1;
  },
  dunes(c, w, h, t) {
    c.fillStyle = '#f3e3c8'; c.fillRect(0, 0, w, h);
    c.fillStyle = '#e4572e'; c.beginPath(); c.arc(w * 0.3, h * 0.3, w * 0.16, 0, 7); c.fill();
    ['#e9b872', '#cf8a55', '#8f4e3f', '#4b2b34'].forEach((colour, i) => {
      c.fillStyle = colour; c.beginPath(); c.moveTo(0, h);
      for (let x = 0; x <= w; x += w / 60)
        c.lineTo(x, h * (0.5 + i * 0.13) + Math.sin(x / w * (3 + i) + i * 2 + t * 0.25) * h * 0.06);
      c.lineTo(w, h); c.fill();
    });
  },
  rings(c, w, h, t) {
    c.fillStyle = '#0f4c4a'; c.fillRect(0, 0, w, h);
    for (let i = 7; i > 0; i--) {
      c.fillStyle = i % 2 ? '#f2e9d8' : '#1b7f79';
      c.beginPath(); c.arc(w * (0.5 + 0.03 * Math.sin(t * 0.7 + i)), h * (0.52 + 0.03 * Math.cos(t * 0.6 + i)), w * 0.062 * i, 0, 7); c.fill();
    }
    c.fillStyle = '#e8b04a'; c.beginPath(); c.arc(w * 0.5, h * 0.52, w * 0.03, 0, 7); c.fill();
  },
  road(c, w, h) {
    const sky = c.createLinearGradient(0, 0, 0, h);
    sky.addColorStop(0, '#5c8fb8'); sky.addColorStop(0.6, '#e7d9c3');
    c.fillStyle = sky; c.fillRect(0, 0, w, h);
    c.fillStyle = '#5b6b70'; c.beginPath(); c.moveTo(0, h * .6); c.lineTo(w * .2, h * .3); c.lineTo(w * .42, h * .55); c.lineTo(w * .7, h * .22); c.lineTo(w, h * .6); c.fill();
    c.fillStyle = '#8a6d4b'; c.fillRect(0, h * 0.58, w, h);
    c.fillStyle = '#33363b'; c.beginPath(); c.moveTo(w * .48, h * .58); c.lineTo(w * .52, h * .58); c.lineTo(w * .85, h); c.lineTo(w * .15, h); c.fill();
    c.fillStyle = '#f3e7c4'; [[.62, .008], [.7, .013], [.82, .022]].forEach(([y, s]) => c.fillRect(w * (0.5 - s / 2), h * y, w * s, h * .07));
  },
};
// What fs-media takes from a cover today: its most colourful tone, light enough for a black bar.
const Tones = { harbour: '#f5a26f', dunes: '#f0764f', rings: '#5cc4bc', road: '#8fc0e6' };

function cover(kind, width, height, scale = 2) {
  const canvas = document.createElement('canvas');
  canvas.width = width * scale; canvas.height = height * scale;
  const ctx = canvas.getContext('2d');
  canvas.draw = t => { ctx.save(); Covers[kind](ctx, canvas.width, canvas.height, t); ctx.restore(); };
  canvas.draw(1.2);
  return canvas;
}
