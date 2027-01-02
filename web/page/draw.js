// Рисование поля боя. Клетки, свет и движение считает ядро (core.wasm),
// здесь только перенос на экран: танки, снаряды, эффекты, подписи.

export const COLORS = {
  Red: '#f05050', Blue: '#5096ff', mine: '#5adc6e',
  foes: ['#f05a50', '#ffa03c', '#be6efa', '#46bef0', '#fa6eb4', '#dcd250', '#5a82fa', '#3cc8b4'],
  calls: { Attack: '#ff823c', Help: '#ff5aa0', Defend: '#5ae6ff' },
  pickups: {
    Repair: '#5af078', Shield: '#5ae6ff', Rapid: '#ff8c3c', Speed: '#ffe650', Power: '#ff4646',
    Pierce: '#d7def0', Ghost: '#b478ff', Radar: '#ff78c8', Supplies: '#e1874b',
  },
};

// Значки ящиков 7×7: строка — семь точек.
const ICONS = {
  Repair: ['0011100', '0011100', '1111111', '1111111', '1111111', '0011100', '0011100'],
  Shield: ['1111111', '1111111', '1111111', '1111111', '0111110', '0011100', '0001000'],
  Rapid: ['1001001', '1001001', '1001001', '0000000', '1001001', '1001001', '1001001'],
  Speed: ['1100110', '0110011', '0011001', '0001100', '0011001', '0110011', '1100110'],
  Power: ['0001000', '1001001', '0111110', '0110110', '0111110', '1001001', '0001000'],
  Pierce: ['0001000', '0011100', '0011100', '0111110', '0111110', '0111110', '0111110'],
  Ghost: ['0111110', '1111111', '1001001', '1111111', '1111111', '1111111', '1010101'],
  Radar: ['0011100', '0100010', '1001001', '1011101', '1001001', '0100010', '0011100'],
  Supplies: ['1110111', '1110111', '0000000', '0111110', '0000000', '1110111', '1110111'],
};

const MOVING = new Set(['Water', 'Repair', 'PortalA', 'PortalB', 'PortalC']);
const SPANS = new Set(['Bridge', 'Tunnel']);
const MINI = {
  Floor: '#26272f', Brick: '#a85533', CrackedBrick: '#7a4330', Steel: '#98a0b2', Heavy: '#b98a5a', Water: '#2a62b8',
  Bush: '#2f6b35', Road: '#55514f', Mud: '#4c3825', Ramp: '#8a7f69', Barrel: '#d8402e', Repair: '#3f9c62',
  PortalA: '#e15af5', PortalB: '#50dceb', PortalC: '#fabe46', Bridge: '#9e7346', Tunnel: '#524d67',
};
const TURN = { Up: 0, Right: 1, Down: 2, Left: 3 };
const STEP = { Up: [0, -1], Right: [1, 0], Down: [0, 1], Left: [-1, 0] };
export const TILE = 5;
const SPLASH = 7; // как в protocol

const calm = matchMedia('(prefers-reduced-motion: reduce)');
const canvas = (w, h) => Object.assign(document.createElement('canvas'), { width: w, height: h });

export function playerColor(id, team, me) {
  if (team !== 'Solo') return COLORS[team];
  return id === me ? COLORS.mine : COLORS.foes[id % COLORS.foes.length];
}

function shade(hex, k) {
  const part = (i) => Math.min(255, Math.round(parseInt(hex.slice(i, i + 2), 16) * k));
  return `rgb(${part(1)},${part(3)},${part(5)})`;
}

// Танк носом вверх на сетке 16×26: корпус — нижние 16 строк, ствол выступает.
// turn — поворот стволов пулемёта.
const NOSE = 10;
const sprites = new Map();
function tankSprite(cls, color, step, turn = 0) {
  const key = cls + color + step + turn;
  if (sprites.has(key)) return sprites.get(key);
  const c = canvas(16, 16 + NOSE);
  const g = c.getContext('2d');
  g.translate(0, NOSE);
  const box = (x, y, w, h, col) => { g.fillStyle = col; g.fillRect(x, y, w, h); };
  const [dark, mid, lit] = [shade(color, 0.42), color, shade(color, 1.35)];
  const [steel, pale, black] = ['#aab0c0', '#e4e8f2', '#22242c'];
  const track = { Assault: 3, Medium: 4, Sniper: 3, Mechanic: 3 }[cls];
  for (const x of [0, 16 - track]) {
    box(x, 0, track, 16, '#353843');
    for (let y = step; y < 16; y += 3) box(x, y, track, 1, '#6d7283');
  }
  const top = { Assault: 2, Medium: 1, Sniper: 4, Mechanic: 2 }[cls];
  box(track, top, 16 - 2 * track, 15 - top, dark);
  box(track, top, 16 - 2 * track, 14 - top, mid);
  box(track, top, 16 - 2 * track, 1, lit);
  box(track + 1, 13, 14 - 2 * track, 1, dark);
  if (cls === 'Assault') {
    // Пулемёт: связка вращающихся стволов и короб с лентой.
    box(3, 5, 10, 7, dark); box(4, 5, 8, 6, lit);
    box(11, 7, 3, 5, '#8a7a3c'); box(11, 8, 3, 1, '#e8c860'); box(11, 10, 3, 1, '#e8c860');
    box(5, -5, 6, 11, black);
    for (let n = 0; n < 3; n++) box(5 + (n * 2 + turn) % 6, -5, 1, 11, n ? steel : pale);
    box(4, -3, 8, 1, steel); box(4, 2, 8, 2, steel);
  } else if (cls === 'Sniper') {
    // Рельсотрон: две длинные рельсы, между ними катушки.
    box(4, 6, 8, 8, dark); box(5, 6, 6, 7, lit); box(6, 9, 4, 3, black);
    box(7, -10, 2, 17, black);
    box(5, -10, 2, 17, steel); box(9, -10, 2, 17, steel);
    box(5, -10, 1, 17, pale); box(4, -10, 2, 2, pale); box(10, -10, 2, 2, pale);
  } else if (cls === 'Mechanic') {
    // Механик: катушка Теслы вместо пушки и жёлтый крест на корме.
    box(4, 1, 8, 8, black); box(5, 2, 6, 6, '#8c5a32'); box(5, 3, 6, 1, '#d08a4a'); box(5, 6, 6, 1, '#d08a4a');
    box(6, 3, 4, 4, '#5ae6ff'); box(7, 4, 2, 2, '#ffffff');
    box(3, -1, 2, 3, steel); box(11, -1, 2, 3, steel);
    box(7, 9, 2, 5, '#ffe650'); box(5, 10, 6, 2, '#ffe650');
  } else {
    // Гаубица: большая круглая башня и толстый короткий ствол.
    box(4, 4, 8, 10, dark); box(3, 5, 10, 8, dark);
    box(4, 5, 8, 7, lit); box(5, 4, 6, 9, lit); box(6, 7, 4, 4, mid);
    box(6, -3, 4, 9, steel); box(6, -3, 1, 9, pale);
    box(5, -6, 6, 4, '#5c6272'); box(5, -6, 6, 1, pale); box(7, -6, 2, 1, black);
  }
  sprites.set(key, c);
  return c;
}

// Камера мягко догоняет танк и смотрит по среднему направлению: при езде
// лесенкой (WDWD) вид плывёт по диагонали, а не повторяет каждую ступеньку.
export class Camera {
  constructor() { this.at = null; }

  // at — середина танка, way — куда он едет, ahead — насколько заглядывать.
  follow(at, way, ahead, dt) {
    // Появление на новом месте: не едем через всю карту.
    if (!this.at || Math.hypot(at[0] - this.at[0], at[1] - this.at[1]) > 8 * TILE) {
      [this.at, this.mid, this.way] = [[...at], [0, 0], [0, 0]];
    }
    const [near, turn] = [1 - Math.exp(-dt / 0.25), 1 - Math.exp(-dt / 0.8)];
    for (const i of [0, 1]) {
      this.at[i] += (at[i] - this.at[i]) * near;
      this.mid[i] += (way[i] - this.mid[i]) * turn;
      this.way[i] += (this.mid[i] - this.way[i]) * turn;
    }
    return [this.at[0] + this.way[0] * ahead, this.at[1] + this.way[1] * ahead];
  }
}

export class Field {
  constructor(el, core) {
    this.covers = []; // панели поверх поля, в пикселях холста
    this.el = el;
    this.g = el.getContext('2d', { alpha: false });
    this.core = core;
    this.zoom = 1;
    this.reset(null);
  }

  reset(map) {
    this.map = map;
    this.side = 0;
    this.camera = new Camera();
    this.sparks = [];
    this.beams = [];
    this.arcs = [];
    this.taken = [];
    this.blasts = [];
    this.shake = 0;
    this.trails = new Map();
    this.fog = map && canvas(map.w, map.h);
    this.mini = map && canvas(map.w, map.h);
    if (!map) return;
    this.fogData = this.fog.getContext('2d').createImageData(map.w, map.h);
    for (let i = 0; i < map.tiles.length; i++) this.miniTile(i);
  }

  miniTile(i) {
    const { w, tiles, high } = this.map;
    const g = this.mini.getContext('2d');
    g.fillStyle = MINI[tiles[i]];
    g.fillRect(i % w, Math.floor(i / w), 1, 1);
    if (high[i] && tiles[i] === 'Floor') {
      g.fillStyle = '#4a465a';
      g.fillRect(i % w, Math.floor(i / w), 1, 1);
    }
  }

  // Клетка изменилась; у соседей могли поменяться тени и края.
  setTile(i, tile) {
    const { w, h } = this.map;
    this.map.tiles[i] = tile;
    this.miniTile(i);
    const [x, y] = [i % w, Math.floor(i / w)];
    for (let dy = -1; dy <= 1; dy++) {
      for (let dx = -1; dx <= 1; dx++) {
        const [a, b] = [x + dx, y + dy];
        if (a >= 0 && b >= 0 && a < w && b < h && this.ready) this.ready[b * w + a] = -1;
      }
    }
  }

  resize() {
    const dpr = Math.min(devicePixelRatio || 1, 2.5);
    const box = this.el.getBoundingClientRect();
    const [w, h] = [Math.round(box.width * dpr), Math.round(box.height * dpr)];
    if (this.el.width !== w || this.el.height !== h) [this.el.width, this.el.height] = [w, h];
    this.dpr = dpr;
    // Сторона клетки — целое число ровных точек рисунка.
    const css = Math.min(58, Math.max(25, Math.min(box.width, box.height) / 14)) * this.zoom;
    const dot = Math.max(1, Math.round(css * dpr / 16));
    const side = Math.max(8, Math.round(css * dpr / dot));
    this.size = side * dot;
    if (this.map && this.side !== side) {
      this.side = side;
      this.ground = canvas(this.map.w * side, this.map.h * side);
      this.pen = this.ground.getContext('2d');
      this.ready = new Int32Array(this.map.w * this.map.h).fill(-1);
    }
  }

  tile(x, y, beat) {
    const i = y * this.map.w + x;
    const want = MOVING.has(this.map.tiles[i]) ? beat : 0;
    if (this.ready[i] === want) return;
    this.ready[i] = want;
    const s = this.side;
    this.pen.putImageData(new ImageData(this.core.tile(x, y, s, want * 0.4), s, s), x * s, y * s);
  }

  spark(x, y, color, n, speed, life) {
    if (this.sparks.length > 400) return;
    for (let i = 0; i < n; i++) {
      const a = Math.random() * Math.PI * 2;
      const v = speed * (0.3 + Math.random());
      this.sparks.push({ x, y, vx: Math.cos(a) * v, vy: Math.sin(a) * v, t: 0, life: life * (0.5 + Math.random()), color });
    }
  }

  effects(list, cam) {
    for (const f of list) {
      if (f.kind.Arc) {
        const [dx, dy, heal] = f.kind.Arc;
        this.arcs.push({ x: f.x, y: f.y, dx, dy, heal, t: 0 });
        this.spark(f.x + dx, f.y + dy, heal ? '#78ffa0' : '#a0f0ff', 3, 14, 0.25);
      } else if (f.kind.Beam) {
        const [dir, len] = f.kind.Beam;
        const [dx, dy] = STEP[dir];
        this.beams.push({ x: f.x - dx * len, y: f.y - dy * len, x1: f.x, y1: f.y, t: 0 });
      } else if (f.kind === 'Blast') {
        this.blasts.push({ x: f.x, y: f.y, t: 0 });
        this.spark(f.x, f.y, '#ffb040', 8, 22, 0.35);
        this.spark(f.x, f.y, '#6a6068', 5, 9, 0.6);
      } else if (f.kind === 'Explosion') {
        this.spark(f.x, f.y, '#ffd25a', 14, 26, 0.5);
        this.spark(f.x, f.y, '#ff6a32', 16, 18, 0.7);
        this.spark(f.x, f.y, '#5a5560', 8, 10, 0.9);
        const far = Math.hypot(f.x - cam[0], f.y - cam[1]);
        if (!calm.matches && far < 30) this.shake = Math.max(this.shake, 1 - far / 30);
      } else if (f.kind === 'Hit') this.spark(f.x, f.y, '#ffe6a0', 6, 16, 0.25);
      else this.spark(f.x, f.y, '#96ffc8', 12, 14, 0.45);
    }
  }

  // state: me, names, roster, calls, reactions, now (секунды)
  draw(frame, state, dt) {
    this.resize();
    const { g, map, size, el } = this;
    const snap = frame.snap;
    const k = size / TILE;
    const beat = Math.floor(state.now * 7.5);

    // Камера чуть заглядывает вперёд.
    const ahead = Math.min(snap.you.view * 0.35, Math.min(el.width, el.height) / k * 0.22);
    const center = [frame.cam[0] + TILE / 2, frame.cam[1] + TILE / 2];
    this.effects(frame.fx, center);
    // Свободную камеру наблюдатель ведёт сам, сглаживать нечего.
    if (state.free) this.camera.at = null;
    const view = state.free ? center : this.camera.follow(center, STEP[frame.dir], state.watch ? 0 : ahead, dt);
    this.view = view;
    this.shake = Math.max(0, this.shake - dt * 3);
    const jolt = () => (Math.random() - 0.5) * this.shake * size * 0.18;
    const ox = Math.round(el.width / 2 - view[0] * k + jolt());
    const oy = Math.round(el.height / 2 - view[1] * k + jolt());
    const X = (x) => x * k + ox;
    const Y = (y) => y * k + oy;

    g.fillStyle = '#08080e';
    g.fillRect(0, 0, el.width, el.height);
    g.imageSmoothingEnabled = false;
    const x0 = Math.max(0, Math.floor(-ox / size));
    const y0 = Math.max(0, Math.floor(-oy / size));
    const x1 = Math.min(map.w, Math.ceil((el.width - ox) / size));
    const y1 = Math.min(map.h, Math.ceil((el.height - oy) / size));
    if (x1 > x0 && y1 > y0) {
      for (let y = y0; y < y1; y++) for (let x = x0; x < x1; x++) this.tile(x, y, beat);
      const s = this.side;
      g.drawImage(this.ground, x0 * s, y0 * s, (x1 - x0) * s, (y1 - y0) * s,
        x0 * size + ox, y0 * size + oy, (x1 - x0) * size, (y1 - y0) * size);
    }

    if (!state.watch) this.fogOver(X, Y);
    snap.points.forEach((p, i) => this.point(p, i, X, Y, k));
    if (snap.flags.length) map.bases?.forEach((b, i) => this.base(b, COLORS[i ? 'Blue' : 'Red'], ox, oy));
    if (snap.you.site) {
      const [[tx, ty], done] = snap.you.site;
      g.strokeStyle = '#ffc86e';
      g.lineWidth = Math.max(2, size / 14);
      g.strokeRect(tx * size + ox + 2, ty * size + oy + 2, size - 4, size - 4);
      g.fillStyle = 'rgba(204,96,56,.75)';
      g.fillRect(tx * size + ox + 4, (ty + 1) * size + oy - 4 - (size - 8) * done / 100, size - 8, (size - 8) * done / 100);
    }
    for (const p of snap.pickups) this.pickup(p, X, Y, state.now);
    for (const f of snap.flags) if (!f.carrier) this.flag(f, X(f.x), Y(f.y), state.now);
    for (const t of snap.tanks) this.tank(t, frame.tanks[t.id] || [t.x, t.y], X, Y, state);
    for (const f of snap.flags) if (f.carrier) this.flag(f, X(f.x), Y(f.y) - size * 0.4, state.now);
    for (const b of snap.bullets) this.bullet(b, X, Y, k);

    this.rails(X, Y, k, dt);
    for (const s of this.sparks) {
      s.t += dt;
      s.x += s.vx * dt; s.y += s.vy * dt;
      s.vx *= 1 - 3 * dt; s.vy *= 1 - 3 * dt;
      const left = 1 - s.t / s.life;
      if (left <= 0) continue;
      const r = Math.max(1, Math.round(size / 9 * (0.4 + left)));
      g.globalAlpha = Math.min(1, left * 1.6);
      g.fillStyle = s.color;
      g.fillRect(X(s.x) - r / 2, Y(s.y) - r / 2, r, r);
    }
    g.globalAlpha = 1;
    this.sparks = this.sparks.filter((s) => s.t < s.life);

    if (snap.zone) this.zone(snap.zone, X, Y);
    for (const t of snap.tanks) this.label(t, frame.tanks[t.id] || [t.x, t.y], X, Y, state);
    this.taken = [];
    for (const c of state.calls.values()) this.call(c, X, Y, state.now);
    if (!state.free) this.beyond(frame, state, X, Y);
  }

  // Стрелки у края: флаги, точки и танки, о которых известно, но на экране их нет.
  beyond({ snap, tanks }, state, X, Y) {
    const { dpr } = this;
    const [mx, my] = [snap.you.cam_x, snap.you.cam_y];
    const far = (x, y) => String(Math.trunc((Math.abs(x - mx) + Math.abs(y - my)) / TILE));
    for (const f of snap.flags) {
      if (f.carrier !== state.me) this.pointer(X(f.x), Y(f.y), COLORS[f.team], 11 * dpr, `⚑ ${far(f.x, f.y)}`);
    }
    snap.points.forEach((p, i) => {
      const [x, y] = [p.x2 / 2, p.y2 / 2];
      const col = p.contested ? '#ffe650' : COLORS[p.owner] || '#c8ccd8';
      this.pointer(X(x), Y(y), col, 11 * dpr, `${'ABCDE'[i]} ${far(x, y)}`);
    });
    for (const t of snap.tanks) {
      if (t.id === state.me) continue;
      const [x, y] = tanks[t.id] || [t.x, t.y];
      this.pointer(X(x + TILE / 2), Y(y + TILE / 2), playerColor(t.id, t.team, state.me), 8 * dpr);
    }
  }

  // Стрелка на краю экрана в сторону (x, y); `false` — место и так видно.
  // Из-под панелей и других стрелок она сдвигается к середине.
  pointer(x, y, col, r, text) {
    const { g, el, dpr } = this;
    if (x >= 0 && x < el.width && y >= 0 && y < el.height) return false;
    const [mx, my] = [el.width / 2, el.height / 2];
    const [dx, dy] = [x - mx, y - my];
    const pad = r + 8 * dpr;
    const box = { w: Math.max(r, text ? text.length * 4 * dpr : 0), up: r, down: r + (text ? 17 * dpr : 0) };
    let k = Math.min((mx - pad - (text ? box.w : 0)) / Math.abs(dx || 1e-6), (my - pad - (text ? 17 * dpr : 0)) / Math.abs(dy || 1e-6));
    const len = Math.hypot(dx, dy);
    const spot = () => {
      const [cx, cy] = [mx + dx * k, my + dy * k];
      return [cx - box.w, cy - box.up, cx + box.w, cy + box.down];
    };
    const clash = ([a, b, c, d]) => [...this.covers, ...this.taken].some((o) => a < o[2] && c > o[0] && b < o[3] && d > o[1]);
    for (let n = 0; n < 40 && clash(spot()) && k * len > 60 * dpr; n++) k -= 8 * dpr / len;
    this.taken.push(spot());
    const [cx, cy] = [mx + dx * k, my + dy * k];
    g.save(); g.translate(cx, cy); g.rotate(Math.atan2(dy, dx));
    g.beginPath(); g.moveTo(r, 0); g.lineTo(-r * 0.6, -r * 0.8); g.lineTo(-r * 0.6, r * 0.8); g.closePath();
    g.lineJoin = 'round'; g.lineWidth = 3 * dpr; g.strokeStyle = 'rgba(8,8,14,.8)'; g.stroke();
    g.fillStyle = col; g.fill();
    g.restore();
    if (text) this.text(text, cx, cy + r + 13 * dpr, 12 * dpr, col);
    return true;
  }

  // Луч рельсотрона гаснет не сразу, взрыв гаубицы расходится кольцом.
  rails(X, Y, k, dt) {
    const { g } = this;
    for (const b of this.beams) {
      const left = 1 - (b.t += dt) / 0.4;
      if (left <= 0) continue;
      const [x, y, x1, y1] = [X(b.x + 0.5), Y(b.y + 0.5), X(b.x1 + 0.5), Y(b.y1 + 0.5)];
      for (const [w, col, a] of [[2.6, '#28b4ff', 0.3], [1.3, '#5ae6ff', 0.7], [0.5, '#ffffff', 1]]) {
        const r = w * k * (0.3 + 0.7 * left);
        g.globalAlpha = a * left;
        g.fillStyle = col;
        // Поперёк — толщина луча, вдоль — ровно отрезок: соседние не накладываются.
        if (b.y === b.y1) g.fillRect(Math.min(x, x1), y - r / 2, Math.abs(x1 - x), r);
        else g.fillRect(x - r / 2, Math.min(y, y1), r, Math.abs(y1 - y));
      }
    }
    this.beams = this.beams.filter((b) => b.t < 0.4);
    for (const b of this.blasts) {
      const age = (b.t += dt) / 0.3;
      if (age >= 1) continue;
      g.beginPath(); g.arc(X(b.x + 0.5), Y(b.y + 0.5), SPLASH * k * Math.sqrt(age), 0, 7);
      g.globalAlpha = 0.35 * (1 - age); g.fillStyle = '#ff9632'; g.fill();
      g.globalAlpha = 0.9 * (1 - age); g.strokeStyle = '#ffdc82'; g.lineWidth = k * 1.2 * (1 - age) + 1; g.stroke();
    }
    this.blasts = this.blasts.filter((b) => b.t < 0.3);
    // Ломаная молния каждый кадр новая, поэтому дрожит.
    for (const a of this.arcs) {
      const left = 1 - (a.t += dt) / 0.18;
      if (left <= 0) continue;
      const points = [[X(a.x + 0.5), Y(a.y + 0.5)]];
      for (let n = 1; n < 6; n++) {
        const far = () => (calm.matches ? 0 : (Math.random() - 0.5) * 2.6);
        points.push([X(a.x + 0.5 + a.dx * n / 6 + far()), Y(a.y + 0.5 + a.dy * n / 6 + far())]);
      }
      points.push([X(a.x + a.dx + 0.5), Y(a.y + a.dy + 0.5)]);
      for (const [w, col] of [[1.5, a.heal ? '#3cdc78' : '#3c96ff'], [0.5, '#ffffff']]) {
        g.globalAlpha = left * (w > 1 ? 0.55 : 1);
        g.strokeStyle = col; g.lineWidth = w * k; g.lineJoin = 'round';
        g.beginPath(); points.forEach(([x, y]) => g.lineTo(x, y)); g.stroke();
      }
    }
    this.arcs = this.arcs.filter((a) => a.t < 0.18);
    g.globalAlpha = 1;
  }

  fogOver(X, Y) {
    const { g, map, fog, fogData } = this;
    const light = this.core.light(map.w * map.h);
    for (let i = 0; i < light.length; i++) fogData.data[i * 4 + 3] = (255 - light[i]) * 0.58;
    fog.getContext('2d').putImageData(fogData, 0, 0);
    g.imageSmoothingEnabled = true;
    g.drawImage(fog, X(0), Y(0), map.w * this.size, map.h * this.size);
    g.imageSmoothingEnabled = false;
  }

  // Место флага: рамка 3×3 клетки цвета команды.
  base([tx, ty], col, ox, oy) {
    const { g, size } = this;
    const w = Math.max(2, size / 12);
    const [x, y, s] = [(tx - 1) * size + ox, (ty - 1) * size + oy, 3 * size];
    g.fillStyle = g.strokeStyle = col; g.lineWidth = w;
    g.globalAlpha = 0.16; g.fillRect(x, y, s, s);
    g.globalAlpha = 0.75; g.strokeRect(x + w / 2, y + w / 2, s - w, s - w);
    g.globalAlpha = 1;
  }

  point(p, i, X, Y, k) {
    const { g, size } = this;
    const [x, y, r] = [X(p.x2 / 2), Y(p.y2 / 2), 17 * k];
    const col = COLORS[p.owner] || '#c8ccd8';
    g.beginPath(); g.arc(x, y, r, 0, 7);
    g.globalAlpha = 0.12; g.fillStyle = col; g.fill();
    g.globalAlpha = 0.45; g.strokeStyle = col; g.lineWidth = size / 12; g.stroke();
    g.globalAlpha = 1;
    if (p.progress) {
      g.beginPath();
      g.arc(x, y, r, -Math.PI / 2, -Math.PI / 2 + Math.PI * 2 * Math.abs(p.progress) / 100);
      g.strokeStyle = p.progress < 0 ? COLORS.Red : COLORS.Blue;
      g.lineWidth = size / 7; g.stroke();
    }
    g.globalAlpha = 0.5;
    this.text('ABCDE'[i], x, y + size * 0.3, size * 0.9, p.contested ? '#ffe650' : col);
    g.globalAlpha = 1;
  }

  pickup(p, X, Y, now) {
    const { g, size } = this;
    const col = COLORS.pickups[p.kind];
    const d = Math.max(1, Math.round(size / 12));
    const s = 9 * d;
    const x = Math.round(X(p.x + 0.5) - s / 2);
    const y = Math.round(Y(p.y + 0.5) - s / 2 + Math.sin(now * 3 + p.x) * size * 0.05);
    g.globalAlpha = 0.22 + 0.1 * Math.sin(now * 4);
    g.fillStyle = col;
    g.fillRect(x - d, y - d, s + 2 * d, s + 2 * d);
    g.globalAlpha = 1;
    g.fillStyle = '#14151c';
    g.fillRect(x, y, s, s);
    this.icon(g, p.kind, x + d, y + d, d);
  }

  icon(g, kind, x, y, d) {
    g.fillStyle = COLORS.pickups[kind];
    ICONS[kind].forEach((row, j) => {
      for (let i = 0; i < 7; i++) if (row[i] === '1') g.fillRect(x + i * d, y + j * d, d, d);
    });
  }

  flag(f, x, y, now) {
    const { g, size } = this;
    const d = Math.max(1, Math.round(size / 14));
    g.fillStyle = '#f0f0f0';
    g.fillRect(Math.round(x) - 2 * d, Math.round(y) - 9 * d, d, 14 * d);
    g.fillStyle = COLORS[f.team];
    for (let i = 0; i < 8; i++) {
      const wave = Math.round(Math.sin(now * 6 + i * 0.8) * 0.8 * Math.min(1, i / 2));
      g.fillRect(Math.round(x) + (i - 1) * d, Math.round(y) + (wave - 9) * d, d, 6 * d);
    }
  }

  tank(t, [px, py], X, Y, state) {
    const { g, map, size } = this;
    const color = playerColor(t.id, t.team, state.me);
    const old = this.trails.get(t.id) || { x: px, y: py, way: 0, angle: TURN[t.dir] };
    const way = old.way + Math.min(4, Math.abs(px - old.x) + Math.abs(py - old.y));
    const near = (a, b) => ((b - a) % 4 + 6) % 4 - 2; // кратчайший поворот в четвертях круга
    let angle = t.pivot ? t.pivot[1] / 4 : TURN[t.dir];
    if (state.slow) {
      // Чуть быстрее, чем поворот в игре: рывков нет, и не отстаёт.
      const left = near(old.angle, angle);
      angle = old.angle + Math.sign(left) * Math.min(Math.abs(left), state.dt * 9);
    }
    this.trails.set(t.id, { x: px, y: py, way, angle });
    const spin = t.class === 'Assault' && t.idle < 10 ? Math.floor(state.now * 24) % 2 : 0;
    const img = tankSprite(t.class, color, Math.floor(way * 1.5) % 3, spin);
    const [x, y] = [X(px), Y(py)];
    const u = size / 16;
    if (t.protected && Math.floor(state.now * 8) % 2) g.globalAlpha = 0.45;
    if (t.ghost) g.globalAlpha = 0.4;
    g.save();
    g.translate(Math.round(x + size / 2), Math.round(y + size / 2));
    g.rotate(angle * Math.PI / 2);
    g.fillStyle = 'rgba(0,0,0,.35)';
    g.fillRect(-size / 2 - u, -size / 2 + u, size + 2 * u, size + u);
    // Отдача: гаубицу и рельсотрон выстрел толкает назад.
    const kick = t.class === 'Mechanic' ? 0 : t.class === 'Assault' ? (t.idle < 2 ? 0.5 : 0) : 2.5 * Math.max(0, 1 - t.idle / 6);
    g.translate(0, kick * u);
    g.drawImage(img, -size / 2, -size / 2 - NOSE * u, size, size * (16 + NOSE) / 16);
    this.muzzle(t, u, state);
    g.restore();
    g.globalAlpha = 1;
    // Куст прикрывает танк, мост или туннель — того, кто под ним.
    const s = this.side;
    for (let ty = Math.floor(py / TILE); ty <= Math.floor((py + TILE - 0.01) / TILE); ty++) {
      for (let tx = Math.floor(px / TILE); tx <= Math.floor((px + TILE - 0.01) / TILE); tx++) {
        const kind = map.tiles[ty * map.w + tx];
        const over = kind === 'Bush' ? 0.55 : SPANS.has(kind) && !t.up ? 0.8 : 0;
        if (!over || tx < 0 || ty < 0 || tx >= map.w || ty >= map.h) continue;
        g.globalAlpha = over;
        g.drawImage(this.ground, tx * s, ty * s, s, s, Math.round(X(tx * TILE)), Math.round(Y(ty * TILE)), size, size);
      }
    }
    g.globalAlpha = 1;
    if (t.shield) {
      g.beginPath(); g.arc(x + size / 2, y + size / 2, size * 0.78, 0, 7);
      g.strokeStyle = '#5ae6ff'; g.lineWidth = Math.max(2, size / 14); g.stroke();
      g.globalAlpha = 0.12; g.fillStyle = '#5ae6ff'; g.fill(); g.globalAlpha = 1;
    }
  }

  // Вспышка, заряд катушек и раскалённый ствол. Начало — середина танка, нос вверх.
  muzzle(t, u, state) {
    const { g } = this;
    const box = (x, y, w, h, col, a = 1) => { g.globalAlpha = a; g.fillStyle = col; g.fillRect(x * u, y * u, w * u, h * u); };
    if (t.class === 'Sniper') {
      // Катушки загораются к стволу: видно, скоро ли выстрел.
      const ready = Math.min(1, t.idle / state.charge);
      for (let n = 0; n < 5; n++) if (ready * 5 > n) box(-1, -3 - n * 3, 2, 2, ready === 1 ? '#c8f8ff' : '#3cc8ff');
      if (ready === 1) box(-2, -18, 4, 15, '#5ae6ff', 0.16 + 0.08 * Math.sin(state.now * 9));
      if (t.idle < 5) box(-4, -23, 8, 6, '#a0f0ff', 0.8 * (1 - t.idle / 5));
    } else if (t.class === 'Assault') {
      if (t.id === state.me && state.heat > 0) box(-3, -13, 6, 7, '#ff3c14', 0.75 * state.heat);
      if (t.idle < 3) {
        const r = 2 + Math.random() * 2;
        box(-r, -14 - r, 2 * r, r + 2, '#ffc83c', 0.9); box(-1, -16 - r, 2, r + 2, '#fff6d2');
      }
    } else if (t.class === 'Mechanic') {
      const on = t.idle < 10;
      box(-2, -5, 4, 4, on ? '#ffffff' : '#5ae6ff', on ? 0.9 : 0.25 + 0.2 * Math.sin(state.now * 5));
    } else if (t.idle < 5) {
      const k = 1 - t.idle / 5;
      box(-5 * k, -19, 10 * k, 5, '#ff9632', 0.8); box(-3 * k, -21, 6 * k, 6, '#fff0b4', k);
    }
    g.globalAlpha = 1;
  }

  bullet(b, X, Y, k) {
    const { g } = this;
    const [dx, dy] = STEP[b.dir];
    if (b.class === 'Sniper') return; // его рисует луч
    if (b.class === 'Assault') {
      // Трассер: тонкая короткая черта.
      const [x, y, w, n] = [X(b.x + 0.5), Y(b.y + 0.5), (b.heavy ? 1 : 0.6) * k, 3.2 * k];
      const line = (long, col, a) => {
        g.globalAlpha = a; g.fillStyle = col;
        g.fillRect(x - (dx > 0 ? long : dx ? 0 : w / 2), y - (dy > 0 ? long : dy ? 0 : w / 2), dx ? long : w, dy ? long : w);
      };
      line(n, b.heavy ? '#ff5a3c' : '#ffb43c', 0.7); line(n / 3, '#fff6d2', 1);
      g.globalAlpha = 1;
      return;
    }
    const r = b.heavy ? 2.3 : 1.8;
    const [x, y] = [X(b.x + 0.5), Y(b.y + 0.5)];
    for (let i = 5; i >= 0; i--) {
      g.globalAlpha = i ? 0.3 - i * 0.045 : 1;
      const w = r * k * (i ? 0.8 : 1);
      g.fillStyle = i ? (b.heavy ? '#ff5a3c' : '#ffb43c') : '#fff6d2';
      g.fillRect(x - dx * i * k * 0.8 - w / 2, y - dy * i * k * 0.8 - w / 2, w, w);
    }
    g.globalAlpha = 1;
  }

  zone(z, X, Y) {
    const { g, el } = this;
    const [a, b, c, d] = [X(z.x0), Y(z.y0), X(z.x1 + 1), Y(z.y1 + 1)];
    g.fillStyle = 'rgba(220,40,110,.26)';
    g.beginPath();
    g.rect(0, 0, el.width, el.height);
    g.rect(a, b, c - a, d - b);
    g.fill('evenodd');
    g.strokeStyle = '#ff5096'; g.lineWidth = 3;
    g.strokeRect(a, b, c - a, d - b);
  }

  text(s, x, y, px, color) {
    const { g } = this;
    g.font = `700 ${Math.round(px)}px system-ui, sans-serif`;
    g.textAlign = 'center';
    g.lineJoin = 'round';
    g.lineWidth = Math.max(2, px / 4);
    g.strokeStyle = 'rgba(8,8,14,.8)';
    g.strokeText(s, x, y);
    g.fillStyle = color;
    g.fillText(s, x, y);
  }

  label(t, [px, py], X, Y, state) {
    const { g, size, dpr } = this;
    const who = state.roster.get(t.id);
    const max = state.hp[t.class];
    const [x, y] = [X(px + TILE / 2), Y(py)];
    const w = size * 0.9;
    const h = Math.max(3, Math.round(size / 11));
    const top = Math.round(y - size * 0.42);
    g.fillStyle = 'rgba(8,8,14,.8)';
    g.fillRect(x - w / 2 - 1, top - 1, w + 2, h + 2);
    const part = t.hp / max;
    g.fillStyle = part > 0.6 ? '#5adc6e' : part > 0.3 ? '#ffc83c' : '#f05050';
    // Деление — одна крупная единица, последняя может быть неполной.
    for (let i = 0; i < t.hp; i += state.unit) {
      const n = Math.min(state.unit, t.hp - i);
      g.fillRect(x - w / 2 + i * w / max, top, n * w / max - (n === state.unit ? 1 : 0), h);
    }
    if (who && t.id !== state.me) this.text(who.name, x, top - 5 * dpr, 11 * dpr, playerColor(t.id, t.team, state.me));
    const r = state.reactions.get(t.id);
    if (r) {
      const age = state.now - r.at;
      this.text(r.emoji, x, top - 18 * dpr - Math.min(1, age * 4) * 8 * dpr, 24 * dpr, '#fff');
    }
  }

  call(c, X, Y, now) {
    const { g, size, dpr } = this;
    const col = COLORS.calls[c.call];
    const [x, y] = [X(c.x), Y(c.y)];
    if (this.pointer(x, y, col, 15 * dpr, c.title)) return;
    g.strokeStyle = col; g.lineWidth = Math.max(2, size / 12);
    const r = size * (0.9 + 0.25 * Math.sin(now * 6));
    g.beginPath(); g.arc(x, y, r, 0, 7); g.stroke();
    this.text(c.title, x, y + size * 1.7, 13 * dpr, col);
  }

  minimap(el, frame, state) {
    const { map } = this;
    const k = Math.max(2, Math.floor(el.clientWidth * (this.dpr || 1) / map.w));
    if (el.width !== map.w * k || el.height !== map.h * k) [el.width, el.height] = [map.w * k, map.h * k];
    const g = el.getContext('2d');
    g.imageSmoothingEnabled = false;
    g.drawImage(this.mini, 0, 0, el.width, el.height);
    const dot = (x, y, col, r) => {
      g.fillStyle = col;
      g.fillRect(x / TILE * k - r * k, y / TILE * k - r * k, 2 * r * k, 2 * r * k);
    };
    const { snap } = frame;
    for (const p of snap.points) {
      g.beginPath(); g.arc(p.x2 / 10 * k, p.y2 / 10 * k, 3.4 * k, 0, 7);
      g.strokeStyle = COLORS[p.owner] || '#e6e8f0'; g.lineWidth = k * 0.8; g.stroke();
    }
    for (const f of snap.flags) dot(f.x, f.y, COLORS[f.team], 1.6);
    for (const c of state.calls.values()) dot(c.x, c.y, COLORS.calls[c.call], 1.5);
    for (const t of snap.tanks) dot(t.x + 2.5, t.y + 2.5, t.id === state.me ? '#fff' : playerColor(t.id, t.team, state.me), 1.1);
    if (snap.zone) {
      const z = snap.zone;
      g.strokeStyle = '#ff5096'; g.lineWidth = k;
      g.strokeRect(z.x0 / TILE * k, z.y0 / TILE * k, (z.x1 - z.x0) / TILE * k, (z.y1 - z.y0) / TILE * k);
    }
  }
}

// Картинка танка или ящика для меню.
export function tankPicture(el, cls, color) {
  [el.width, el.height] = [16, 16 + NOSE];
  el.getContext('2d').drawImage(tankSprite(cls, color, 0), 0, 0);
}

export function pickupPicture(el, kind) {
  [el.width, el.height] = [7, 7];
  Field.prototype.icon(el.getContext('2d'), kind, 0, 0, 1);
}

// Карта целиком для списка боёв.
export function mapPicture(el, map) {
  [el.width, el.height] = [map.w, map.h];
  const g = el.getContext('2d');
  map.tiles.forEach((t, i) => {
    g.fillStyle = map.high[i] && t === 'Floor' ? '#4a465a' : MINI[t];
    g.fillRect(i % map.w, Math.floor(i / map.w), 1, 1);
  });
}
