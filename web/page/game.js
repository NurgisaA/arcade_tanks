// Страница игры: связь, экраны и управление. Сервер решает всё сам —
// отсюда уходят только намерения игрока.
import { Field, playerColor, tankPicture, pickupPicture, mapPicture, TILE } from './draw.js';

const $ = (id) => document.getElementById(id);
const seconds = () => performance.now() / 1000;

function el(tag, props = {}, ...kids) {
  const e = Object.assign(document.createElement(tag), props);
  e.append(...kids.filter((k) => k != null));
  return e;
}
const span = (text, className = '') => el('span', { className, textContent: text });

const store = {
  get(key, or) {
    try { return JSON.parse(localStorage.getItem('tanks.' + key)) ?? or; } catch { return or; }
  },
  set(key, v) {
    try { localStorage.setItem('tanks.' + key, JSON.stringify(v)); } catch { /* приватное окно */ }
  },
};

// ---------------------------------------------------------------- ядро

const core = {
  queue: [],
  async load() {
    const text = new TextDecoder();
    const bytes = (ptr, len) => new Uint8Array(this.x.memory.buffer, ptr, len);
    const env = {
      js_send: (ptr, len) => { if (net.ws?.readyState === 1) net.ws.send(bytes(ptr, len).slice()); },
      // Ядро сейчас занято: разбираем события, когда оно закончит.
      js_event: (ptr, len) => this.queue.push(JSON.parse(text.decode(bytes(ptr, len)))),
      js_random: (ptr, len) => crypto.getRandomValues(bytes(ptr, len)),
    };
    const file = await fetch('/core.wasm');
    if (!file.ok) throw new Error('core.wasm: ' + file.status);
    this.x = (await WebAssembly.instantiate(await file.arrayBuffer(), { env })).instance.exports;
    this.bytes = bytes;
    this.x.about();
    return this.queue.shift().About;
  },
  put(data) {
    this.bytes(this.x.reserve(data.length), data.length).set(data);
  },
  receive(data) {
    this.put(data);
    const ok = this.x.receive(seconds());
    for (const e of this.queue.splice(0)) onEvent(e);
    return ok;
  },
  frame() {
    if (!this.x.frame(seconds())) return null;
    return this.queue.splice(0).pop().Frame;
  },
  // Разбор своей карты: { Ok: карта } или { Err: причина }.
  file(data) {
    this.put(data);
    this.x.file();
    return this.queue.splice(0).pop().File;
  },
  light(n) { return this.bytes(this.x.light(), n); },
  tile(x, y, side, time) {
    return new Uint8ClampedArray(this.bytes(this.x.tile(x, y, side, time), side * side * 4));
  },
};

function send(msg) {
  core.put(new TextEncoder().encode(JSON.stringify(msg)));
  core.x.command();
}

// ---------------------------------------------------------------- состояние

let about;
const app = {
  screen: 'login', id: 0, name: '', rooms: [], maps: [], previews: new Map(), report: null,
  cls: store.get('class', 'Medium'), team: store.get('team', 'Solo'), zoom: store.get('zoom', 1),
};
let match = null; // идущий бой
let field;

const title = (list, id) => about[list].find((x) => x.id === id).title;
const teamsIn = (mode) => about.modes.find((m) => m.id === mode).teams;

function show(name) {
  app.screen = name;
  for (const s of ['login', 'lobby', 'battle']) $(s).hidden = s !== name;
  if (name !== 'battle') { match = null; closeMenu(); closeChat(); }
}

let toastTimer;
function toast(text) {
  $('toast').textContent = text;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => { $('toast').textContent = ''; }, 4500);
}

// ---------------------------------------------------------------- связь

const REJOIN = 55; // столько секунд сервер держит место
const net = { ws: null, room: null, lostAt: 0, retry: 0, pinged: null, ping: null };

function connect() {
  clearTimeout(net.retry);
  const old = net.ws;
  net.ws = null;
  old?.close();
  const ws = new WebSocket(`${location.protocol === 'https:' ? 'wss' : 'ws'}://${location.host}/play`);
  ws.binaryType = 'arraybuffer';
  net.ws = ws;
  const slow = setTimeout(() => ws.close(), 8000);
  ws.onopen = () => { clearTimeout(slow); if (ws === net.ws) core.x.open(); };
  ws.onmessage = (e) => {
    if (ws === net.ws && !core.receive(new Uint8Array(e.data))) ws.close();
  };
  ws.onclose = () => { clearTimeout(slow); if (ws === net.ws) lost(); };
}

function hangUp(note = '') {
  clearTimeout(net.retry);
  const ws = net.ws;
  Object.assign(net, { ws: null, room: null, lostAt: 0, ping: null, pinged: null });
  ws?.close();
  app.id = 0;
  show('login');
  $('login-note').textContent = note;
}

// Связь пропала. Экран не трогаем: пробуем вернуться туда же.
function lost() {
  net.ws = null;
  stopControls();
  if (!app.id && !net.lostAt) return hangUp('Сервер не отвечает. Попробуйте ещё раз.');
  net.lostAt ||= seconds();
  if (seconds() - net.lostAt > REJOIN) return hangUp('Вернуться не удалось: сервер не отвечает.');
  toast('Связь потеряна, подключаемся снова…');
  net.retry = setTimeout(connect, 1200);
}

setInterval(() => {
  if (!app.id || net.ws?.readyState !== 1) return;
  if (net.pinged && seconds() - net.pinged.at > 8) return net.ws.close();
  if (!net.pinged) {
    net.pinged = { at: seconds() };
    send({ Ping: 1 });
  }
  if (app.screen === 'lobby') { send('ListRooms'); send('Leaderboard'); }
}, 2000);

document.addEventListener('visibilitychange', () => {
  stopControls();
  if (!document.hidden && net.lostAt && !net.ws) connect();
});
addEventListener('pagehide', (e) => { if (!e.persisted && net.room && net.ws) send('LeaveRoom'); });

// ---------------------------------------------------------------- сообщения сервера

function onEvent(e) {
  const [kind, body] = typeof e === 'string' ? [e] : Object.entries(e)[0];
  handlers[kind]?.(body);
}

const handlers = {
  Secure() {
    const tokens = store.get('tokens', {});
    send({ Hello: { version: 0, name: app.name, token: tokens[app.name] ?? null } });
  },
  Welcome(m) {
    app.id = m.id;
    app.name = m.name;
    if (m.token) store.set('tokens', { ...store.get('tokens', {}), [m.name]: m.token });
    store.set('name', m.name);
    $('server').textContent = m.server;
    $('hello').textContent = m.name;
    net.pinged = null;
    send({ SetClass: app.cls });
    send({ SetTeam: app.team });
    net.back = Boolean(net.lostAt && net.room);
    net.lostAt = 0;
    if (net.back) return send(net.watch ? { WatchRoom: net.room } : { JoinRoom: net.room });
    net.room = null;
    show('lobby');
    for (const m of ['ListRooms', 'Leaderboard', 'ListMaps']) send(m);
  },
  Fatal(text) { hangUp(text); },
  Notice(text) {
    toast(text);
    // Вернуться в бой не вышло.
    if (net.back) toLobby();
  },
  Pong() {
    if (net.pinged) net.ping = Math.round((seconds() - net.pinged.at) * 1000);
    net.pinged = null;
  },
  Rooms(rooms) { app.rooms = rooms; drawRooms(); },
  Maps(maps) { app.maps = maps; },
  Preview({ of, map }) { app.previews.set(JSON.stringify(of), map); drawRooms(); },
  Leaderboard({ top, you }) { drawLeaders(top, you); },
  Online({ players, total }) {
    $('online-title').textContent = `На сервере: ${total}`;
    $('online').textContent = players.map((p) => p.name + (p.room ? ' (в бою)' : '')).join(', ');
  },
  Joined({ room, name, mode }) {
    net.back = false;
    net.room = room;
    match = {
      name, mode, map: null, roster: new Map(), rows: [], calls: new Map(), reactions: new Map(),
      feed: [], homes: {}, frame: null, last: seconds(), hud: '', watch: net.watch, watchCam: null,
    };
    field.reset(null);
    $('feed').replaceChildren();
    $('log').replaceChildren();
    $('b-call').hidden = !teamsIn(mode);
    $('calls-keys').hidden = !teamsIn(mode);
    $('b-start').hidden = $('b-pause').hidden = true;
    document.body.classList.toggle('watching', match.watch);
    $('watch').hidden = !match.watch;
    show('battle');
    stopControls();
    if (!match.watch) core.x.input(9, false, seconds());
  },
  LeftRoom() { toLobby(); },
  Lobby(m) { if (match) { match.lobby = m; match.hud = ''; } },
  Map(map) { if (match) { match.map = map; field.reset(map); } },
  Tiles(list) { if (match?.map) for (const [i, t] of list) field.setTile(i, t); },
  Roster(rows) {
    if (!match) return;
    match.rows = rows;
    match.roster = new Map(rows.map((r) => [r.id, r]));
    if ($('dialog').open && $('dialog').dataset.kind === 'roster') openRoster();
    if (!$('scores').hidden) showScores(true);
  },
  Feed(e) {
    if (match) feed(e);
    if (e === 'RoundStart' && $('dialog').dataset.kind === 'report') $('dialog').close();
  },
  Chat(m) {
    const line = el('p', {},
      m.scope === 'Team' ? span('[своим] ', 'dim') : null, span(m.from + ': ', m.team), m.text);
    const box = app.screen === 'battle' && m.scope !== 'Lobby' ? $('log') : $('lobby-log');
    box.append(line);
    while (box.children.length > (box.id === 'log' ? 5 : 60)) box.firstChild.remove();
    if (box.id === 'log') setTimeout(() => line.remove(), 12000);
    else box.scrollTop = box.scrollHeight;
  },
  React({ id, reaction }) {
    const emoji = about.reactions.find((r) => r.id === reaction).emoji;
    match?.reactions.set(id, { emoji, at: seconds() });
  },
  Call({ id, call, x, y }) {
    match?.calls.set(id, { call, x, y, title: title('calls', call), at: seconds() });
  },
  Report({ report }) { app.report = report; openReport(); },
};

function toLobby() {
  net.room = null;
  net.back = false;
  net.watch = false;
  document.body.classList.remove('watching');
  $('dialog').close();
  show('lobby');
  send('ListRooms');
  send('Leaderboard');
}

// ---------------------------------------------------------------- лента боя

const FLAG = { Red: 'красный флаг', Blue: 'синий флаг' };
const point = (i) => 'точку ' + 'ABCDE'[i];

function feed(e) {
  const [kind, b] = typeof e === 'string' ? [e] : Object.entries(e)[0];
  const who = (name) => {
    const r = match.rows.find((r) => r.name === name);
    const s = span(name);
    if (r) s.style.color = playerColor(r.id, r.team, app.id);
    return s;
  };
  const parts = {
    RoundStart: () => [span('Бой начался!')],
    Kill: () => (b.killer ? [who(b.killer), ' подбил ', who(b.victim)] : [who(b.victim), ' остался вне зоны']),
    FlagTaken: () => [who(b.by), ' взял ', span(FLAG[b.flag], b.flag)],
    FlagDropped: () => [span(FLAG[b.flag], b.flag), ' брошен'],
    FlagReturned: () => [span(FLAG[b.flag], b.flag), ' на базе'],
    FlagCaptured: () => [who(b.by), ' захватил ', span(FLAG[b.flag], b.flag)],
    PointTaken: () => [who(b.by), ' взял ', span(point(b.point), b.team)],
    PointLost: () => [span(b.team === 'Red' ? 'Красные' : 'Синие', b.team), ' потеряли ', point(b.point)],
    Joined: () => [who(b), ' теперь в бою'],
    Left: () => [who(b), ' вышел'],
    PauseVote: () => [who(b.by), b.on ? ' просит паузу' : ' просит продолжить', `: ${b.have} из ${b.need}`],
    Paused: () => [who(b), ' ставит паузу'],
    Resumed: () => [who(b), ' снимает паузу'],
    Lost: () => [who(b), ': нет связи'],
    Back: () => [who(b), ' снова в бою'],
  }[kind];
  if (!parts) return;
  const line = el('p', {}, ...parts());
  $('feed').append(line);
  while ($('feed').children.length > 5) $('feed').firstChild.remove();
  setTimeout(() => line.remove(), 9000);
}

// ---------------------------------------------------------------- лобби

function drawLogo() {
  const font = [[31, 31, 4, 4, 4, 4], [14, 27, 17, 31, 17, 17], [17, 17, 31, 31, 17, 17], [17, 17, 17, 15, 1, 1],
    [17, 19, 21, 21, 25, 17], [17, 18, 28, 28, 18, 17], [17, 19, 21, 21, 25, 17]];
  const g = $('logo').getContext('2d');
  font.forEach((rows, n) => rows.forEach((bits, y) => {
    for (let x = 0; x < 5; x++) {
      if (!(bits >> (4 - x) & 1)) continue;
      g.fillStyle = y < 2 ? '#ffc86e' : y < 4 ? '#e8884e' : '#cc6038';
      g.fillRect(n * 6 + x, y, 1, 1);
    }
  }));
}

function drawRooms() {
  const box = $('rooms');
  const focused = document.activeElement?.dataset?.room;
  box.replaceChildren(...app.rooms.map((r) => {
    const of = { Room: { room: r.id, version: r.map_version } };
    const key = JSON.stringify(of);
    const pic = el('canvas');
    const map = app.previews.get(key);
    if (map) mapPicture(pic, map);
    else if (map === undefined) { app.previews.set(key, null); send({ Preview: of }); }
    const bots = r.bots ? `, ботов ${r.bots}` + (r.skill ? ` (${title('skills', r.skill)})` : '') : '';
    const b = el('button', { className: 'room', onclick: () => join(r.id) },
      pic, el('b', { textContent: title('modes', r.mode) }),
      span(`${r.name}, карта «${r.map}»`),
      span(`Игроков ${r.humans} из ${r.max}${bots}${r.rated ? '' : ', без рейтинга'}`),
      span(r.mode === 'Royale' ? '' : `${r.rules.minutes} мин${r.rules.goal ? `, до ${r.rules.goal}` : ''}${r.rules.manual ? ', ручной старт' : ''}`));
    b.dataset.room = r.id;
    return el('div', { className: 'room-wrap' }, b,
      r.rules.watch ? el('button', { className: 'watch', textContent: 'Смотреть бой', onclick: () => watch(r.id) }) : '');
  }));
  if (focused) box.querySelector(`[data-room="${Number(focused)}"]`)?.focus();
  // Старые версии карт больше не понадобятся.
  const live = new Set(app.rooms.map((r) => JSON.stringify({ Room: { room: r.id, version: r.map_version } })));
  for (const k of app.previews.keys()) if (k.includes('"Room"') && !live.has(k)) app.previews.delete(k);
}

function drawLeaders(top, you) {
  const row = (p) => el('tr', { className: p.name === app.name ? 'own' : '' },
    ...[p.rank, p.name, p.points, p.wins].map((v) => el('td', { textContent: v })));
  const rows = top.slice(0, 10).map(row);
  if (you && !top.slice(0, 10).some((p) => p.name === you.name)) rows.push(row(you));
  const head = el('tr', {}, ...['', 'Игрок', 'Очки', 'Победы'].map((t) => el('th', { textContent: t })));
  $('leaders').replaceChildren(head, ...rows);
}

function drawChoices() {
  $('classes').replaceChildren(...about.classes.map((c) => {
    const pic = el('canvas');
    tankPicture(pic, c.id, '#5adc6e');
    const b = el('button', { className: 'tank', onclick: () => setClass(c.id) },
      pic, el('b', { textContent: c.title }), span(`${c.about}, прочность ${c.hp}, урон ${c.damage}`));
    b.setAttribute('aria-pressed', c.id === app.cls);
    return b;
  }));
  $('teams').replaceChildren(...[['Solo', 'Любая'], ['Red', 'Красные'], ['Blue', 'Синие']].map(([id, text]) => {
    const b = el('button', { className: id, textContent: text, onclick: () => {
      app.team = id;
      store.set('team', id);
      send({ SetTeam: id });
      drawChoices();
    } });
    b.setAttribute('aria-pressed', id === app.team);
    return b;
  }));
}

function setClass(id) {
  app.cls = id;
  store.set('class', id);
  send({ SetClass: id });
  drawChoices();
}

function fullscreen() {
  if (!document.body.classList.contains('touch') || document.fullscreenElement) return;
  document.documentElement.requestFullscreen?.({ navigationUI: 'hide' }).catch(() => {});
}

function join(id) {
  fullscreen();
  net.watch = false;
  send({ JoinRoom: id });
}

function watch(id) {
  fullscreen();
  net.watch = true;
  send({ WatchRoom: id });
}

// ---------------------------------------------------------------- окна

function dialog(kind, ...kids) {
  const d = $('dialog');
  d.dataset.kind = kind;
  $('dialog-body').replaceChildren(...kids);
  if (!d.open) {
    stopControls();
    d.showModal();
    // Иначе пробел, который ещё держит игрок, нажмёт кнопку в окне.
    if (kind === 'report' || kind === 'roster') d.focus();
  }
}
const closing = (text = 'Закрыть', className = 'main') =>
  el('button', { type: 'button', className, textContent: text, onclick: () => $('dialog').close() });
const foot = (...kids) => el('div', { className: 'foot' }, ...kids);

// Что выбрали в прошлый раз, то и предлагаем.
function openCreate() {
  const old = store.get('room', {});
  const pick = (list, value) => {
    const s = el('select', {}, ...list.map(([id, text]) => el('option', { value: id, textContent: text })));
    if (list.some(([id]) => id === value)) s.value = value;
    return s;
  };
  const label = (text, input) => el('label', {}, text, input);
  const slider = (text, min, max, value) => {
    const say = span('');
    const input = el('input', { type: 'range', min, max, value });
    input.oninput = () => { say.textContent = text(Number(input.value)); };
    input.oninput();
    return { box: el('label', {}, say, input), input, get value() { return Number(input.value); }, set value(v) { input.value = v; input.oninput(); } };
  };
  const check = (text, checked) => {
    const input = el('input', { type: 'checkbox', checked });
    return { box: el('label', { className: 'check' }, input, text), input };
  };
  const named = (list) => list.map((x) => [x.id, x.title]);
  const info = () => about.modes.find((m) => m.id === mode.value);

  // Бой
  const mode = pick(named(about.modes), old.mode ?? 'Teams');
  const name = el('input', { maxLength: about.max_room, placeholder: `Бой ${app.name}` });
  const map = el('select');
  let file = null; // карта с компьютера игрока
  const drawMaps = (want) => {
    const sizes = about.sizes.map((s) => [JSON.stringify({ Random: s.id }), `Случайная, ${s.title}`]);
    const fits = (flags) => mode.value !== 'Ctf' || flags;
    const own = app.maps.filter((m) => fits(m.flags))
      .map((m) => [JSON.stringify({ Server: m.name }), `${m.name}, ${m.w}×${m.h}`]);
    if (file && fits(file.bases)) own.push(['file', `${file.name}, ${file.w}×${file.h} (из файла)`]);
    const list = [...sizes, ...own];
    map.replaceChildren(...list.map(([id, text]) => el('option', { value: id, textContent: text })));
    const usual = JSON.stringify({ Random: mode.value === 'Royale' ? 'Large' : 'Medium' });
    map.value = list.some(([id]) => id === want) ? want : usual;
  };
  const upload = el('input', { type: 'file', accept: '.txt,text/plain' });
  upload.onchange = async () => {
    const f = upload.files[0];
    if (!f) return;
    if (f.size > 100000) return toast('Это не похоже на карту: файл слишком большой');
    const got = core.file(new Uint8Array(await f.arrayBuffer()));
    if (got.Err) return toast(`Карта не подошла: ${got.Err}`);
    file = got.Ok;
    drawMaps('file');
    toast(map.value === 'file' ? `Карта «${file.name}» загружена` : 'На этой карте нет баз, для захвата флага она не подойдёт');
  };

  // Боты: дополнять до числа или точный состав
  const kind = pick([['Fill', 'Дополнять до нужного числа'], ['Exact', 'Точный состав'], ['None', 'Без ботов']], old.kind ?? 'Fill');
  const count = slider((n) => `Дополнять ботами до ${n}`, 2, about.max_fill, old.count ?? 8);
  const skill = pick(named(about.skills), old.skill ?? 'Normal');
  const fill = el('div', { className: 'group' }, count.box, label('Сложность ботов', skill));
  let crew = old.crew ?? [];
  if (!crew.length) crew = ['Red', 'Red', 'Red', 'Blue', 'Blue', 'Blue'].map((team) => ({ team, skill: 'Normal', class: null }));
  const crewBox = el('div', { className: 'group' });
  const drawCrew = () => {
    const teams = info().teams;
    const line = (bot) => {
      const level = pick(named(about.skills), bot.skill);
      level.ariaLabel = 'Сложность бота';
      level.onchange = () => { bot.skill = level.value; };
      const cls = pick([['', 'любой танк'], ...named(about.classes)], bot.class ?? '');
      cls.ariaLabel = 'Танк бота';
      cls.onchange = () => { bot.class = cls.value || null; };
      const drop = el('button', { type: 'button', textContent: '✕', onclick: () => { crew.splice(crew.indexOf(bot), 1); drawCrew(); } });
      drop.ariaLabel = 'Убрать бота';
      return el('div', { className: 'bot' }, level, cls, drop);
    };
    const column = (text, team) => {
      const list = crew.filter((b) => !team || b.team === team);
      const add = () => {
        crew.push({ ...(list.at(-1) ?? { skill: 'Normal', class: null }), team: team ?? (crew.length % 2 ? 'Blue' : 'Red') });
        drawCrew();
      };
      return el('div', { className: 'group' }, el('b', { className: team ?? '', textContent: `${text}: ${list.length}` }), ...list.map(line),
        el('button', { type: 'button', textContent: '+ бот', disabled: crew.length >= about.max_fill, onclick: add }));
    };
    crewBox.replaceChildren(...(teams ? [column('Красные', 'Red'), column('Синие', 'Blue')] : [column('Боты', null)]));
  };
  kind.onchange = () => { fill.hidden = kind.value !== 'Fill'; crewBox.hidden = kind.value !== 'Exact'; };

  // Условия
  const usual = old.rules ?? info().rules;
  const GOAL = { Ffa: 'подбить', Teams: 'подбить командой', Ctf: 'принести флагов', Control: 'набрать очков' };
  const seats = slider((n) => `Мест для людей: ${n}`, 1, about.max_seats, usual.seats);
  const warmup = slider((n) => `Разминка перед боем: ${n} с`, 5, 120, usual.warmup);
  warmup.input.step = 5;
  const minutes = slider((n) => `Длительность боя: ${n} мин`, 1, 60, usual.minutes);
  const goal = el('input', { type: 'number', min: 1, max: 1000 });
  const goalText = span('');
  const goalBox = el('label', {}, goalText, goal);
  const respawn = slider((n) => `Возвращение подбитого: через ${n} с`, 1, 30, usual.respawn);
  const loot = pick(named(about.loot), usual.loot);
  const vision = pick([['', 'как в карте (обычно общий)'], ['Team', 'общий с командой'], ['Own', 'у каждого свой']], usual.vision ?? '');
  const visionBox = label('Обзор', vision);
  const manual = check('Начинаю бой сам: кнопкой или командой /start', usual.manual);
  const pauses = check('Можно ставить паузу: кнопкой или командой /pause', usual.pauses);
  const watching = check('Пускать наблюдателей', usual.watch);
  const slow = check('Танк поворачивается не мгновенно, как настоящий', usual.slow_turn);
  const note = span('', 'dim');
  const rules = () => ({
    seats: seats.value, warmup: warmup.value, minutes: minutes.value, respawn: respawn.value, loot: loot.value,
    goal: goal.value && mode.value !== 'Royale' ? Math.min(1000, Math.max(1, Math.round(Number(goal.value)))) : null,
    manual: manual.input.checked, pauses: pauses.input.checked, watch: watching.input.checked,
    vision: vision.value || null, slow_turn: slow.input.checked,
  });
  const redraw = () => {
    const royale = mode.value === 'Royale';
    for (const box of [minutes.box, goalBox, respawn.box]) box.hidden = royale;
    warmup.box.hidden = manual.input.checked;
    visionBox.hidden = !teamsIn(mode.value);
    goalText.textContent = `Для победы ${GOAL[mode.value] ?? ''}`;
    goal.placeholder = info().goal ? `обычно ${info().goal}` : 'обычно зависит от числа точек';
    const short = !royale && (goal.value || minutes.value < info().rules.minutes);
    note.textContent = map.value === 'file' || short ? 'Бой со своей картой, своим счётом для победы или короче обычного не идёт в рейтинг.' : '';
  };
  mode.onchange = () => {
    minutes.value = info().rules.minutes;
    goal.value = '';
    drawMaps(map.value);
    drawCrew();
    redraw();
  };
  drawMaps(old.map);
  drawCrew();
  kind.onchange();
  goal.value = usual.goal ?? '';
  redraw();

  const section = (text, open, ...kids) =>
    el('details', { open }, el('summary', { textContent: text }), el('div', { className: 'group' }, ...kids));
  const form = el('form', { oninput: redraw, onsubmit: (e) => {
    e.preventDefault();
    const chosen = { mode: mode.value, map: map.value, kind: kind.value, count: count.value, skill: skill.value, crew, rules: rules() };
    store.set('room', { ...chosen, map: map.value === 'file' ? null : map.value });
    const bots = { Exact: { Exact: crew }, None: { Exact: [] }, Fill: { Fill: { count: count.value, skill: skill.value } } }[kind.value];
    $('dialog').close();
    fullscreen();
    net.watch = false;
    send({ CreateRoom: {
      name: name.value, mode: mode.value, bots, rules: chosen.rules,
      map: map.value === 'file' ? { Custom: file } : JSON.parse(map.value),
    } });
  } }, el('h2', { textContent: 'Новый бой' }),
  label('Режим', mode), label('Карта', map), label('Своя карта из файла', upload), label('Название', name),
  section('Боты', true, label('Состав', kind), fill, crewBox),
  section('Условия победы', true, goalBox, minutes.box, respawn.box, label('Бафы на карте', loot), visionBox, slow.box),
  section('Лобби', true, seats.box, manual.box, warmup.box, pauses.box, watching.box),
  note, foot(closing('Отмена', ''), el('button', { className: 'main', textContent: 'Создать и играть' })));
  dialog('create', form);
}

function openReport() {
  const r = app.report;
  if (!r || $('dialog').open && $('dialog').dataset.kind !== 'report') return;
  const teams = teamsIn(r.mode);
  const w = r.winner;
  const text = w === 'Draw' ? 'Ничья' : w.Team ? (w.Team === 'Red' ? 'Победили красные' : 'Победили синие') : `Победитель: ${w.Player}`;
  const head = ['', 'Игрок', 'Убил', 'Погиб', 'Точность', 'Урон', ...(teams ? ['Захваты'] : [])];
  const rows = r.rows.map((p, i) => {
    const aim = p.shots ? Math.min(100, Math.floor(p.hits * 100 / p.shots)) + '%' : 'нет';
    const cells = [i + 1, p.name, p.kills, p.deaths, aim, p.dealt, ...(teams ? [p.captures] : [])];
    const tr = el('tr', { className: p.name === app.name ? 'own' : '' }, ...cells.map((v) => el('td', { textContent: v })));
    tr.children[1].className = p.team;
    return tr;
  });
  dialog('report', el('h2', { textContent: text + (teams ? `, ${r.score[0]}:${r.score[1]}` : '') }),
    el('div', { className: 'scroll' }, el('table', {}, el('tr', {}, ...head.map((t) => el('th', { textContent: t }))), ...rows)),
    foot(closing('Дальше')));
}

function rosterTable() {
  const teams = teamsIn(match.mode);
  const rows = [...match.rows].sort((a, b) => b.kills - a.kills || a.deaths - b.deaths).map((r, i) => {
    const note = r.away ? ' (нет связи)' : r.alive ? '' : ' (подбит)';
    const cells = [i + 1, r.name + note, r.kills, r.deaths, ...(teams ? [r.captures] : [])];
    const tr = el('tr', { className: r.id === app.id ? 'own' : '' }, ...cells.map((v) => el('td', { textContent: v })));
    tr.children[1].style.color = playerColor(r.id, r.team, app.id);
    return tr;
  });
  const head = ['', 'Игрок', 'Убил', 'Погиб', ...(teams ? ['Захваты'] : [])];
  return [el('h2', { textContent: title('modes', match.mode) }),
    el('table', {}, el('tr', {}, ...head.map((t) => el('th', { textContent: t }))), ...rows)];
}

// С клавиатуры таблица видна, пока держат Tab, и управлять танком не мешает.
function showScores(on) {
  $('scores').hidden = !on;
  if (on) $('scores').replaceChildren(...rosterTable());
  $('scores').classList.toggle('dense', match?.rows.length > 16);
}

// На телефоне держать нечего: там это обычное окно.
function openRoster() {
  dialog('roster', ...rosterTable(),
    foot(app.report ? el('button', { textContent: 'Итоги прошлого боя', onclick: () => { $('dialog').close(); openReport(); } }) : null, closing()));
}

function openHelp() {
  const touch = document.body.classList.contains('touch');
  const keys = match?.watch
    ? [['Тяните по полю', 'двигать камеру'], ['Касание по танку', 'следить за ним'], ['WASD, стрелки', 'двигать камеру'],
      ['Колесо, Z', 'масштаб'], ['M', 'мини-карта'], ['Tab, держать', 'таблица игроков'], ['Esc', 'выйти из просмотра']]
    : touch
    ? [['Левая половина', 'ведите палец туда, куда ехать'], ['Огонь', 'держите, чтобы стрелять'], ['Блок', 'кирпич перед танком'],
      ['Метка', 'зовёт свою команду, приедут и боты'], ['Класс', 'новый танк со следующего появления'], ['Счёт', 'таблица игроков'], ['Два пальца', 'масштаб']]
    : [['WASD, стрелки', 'ехать'], ['Пробел', 'огонь'], ['F', 'кирпичный блок перед танком'], ['G, затем 1–3', 'метка своей команде'],
      ['R, затем 1–6', 'реакция'], ['Q', 'сменить класс со следующего появления'], ['Enter, T', 'чат всем, чат команде'],
      ['/start, /pause', 'в чате: начать бой, поставить или снять паузу'],
      ['Z, M', 'масштаб, мини-карта'], ['Tab, держать', 'таблица игроков'], ['Esc', 'выйти из боя']];
  const legend = about.pickups.map((p) => {
    const c = el('canvas');
    pickupPicture(c, p.id);
    return el('div', {}, c, p.title);
  });
  dialog('help', el('h2', { textContent: 'Управление' }),
    el('div', { className: 'keys' }, ...keys.flatMap(([k, t]) => [el('b', { textContent: k }), span(t)])),
    el('h2', { textContent: 'Ящики' }), el('div', { className: 'legend' }, ...legend), foot(closing()));
}

// Всё, что на телефоне не поместилось у пальцев: класс, счёт, помощь, выход.
function openGameMenu() {
  const classes = match.watch ? [] : about.classes.map((c) => {
    const b = el('button', {
      textContent: c.title,
      onclick: () => { setClass(c.id); $('dialog').close(); toast(`${c.title}: со следующего появления`); },
    });
    b.setAttribute('aria-pressed', c.id === app.cls);
    return b;
  });
  dialog('menu', el('h2', { textContent: 'Меню' }),
    ...(match.watch ? [] : [el('h2', { textContent: 'Класс танка' }), el('div', { className: 'chips' }, ...classes)]),
    el('div', { className: 'chips menu-list' },
      el('button', { textContent: 'Счёт', onclick: openRoster }),
      el('button', { textContent: 'Помощь', onclick: openHelp }),
      el('button', { textContent: 'Масштаб', onclick: () => { $('dialog').close(); nextZoom(); } }),
      el('button', { textContent: 'Выйти из боя', onclick: askExit })),
    foot(closing()));
}

function askExit() {
  dialog('exit', el('h2', { textContent: match?.watch ? 'Выйти из просмотра?' : 'Выйти из боя?' }),
    foot(closing('Остаться', ''), el('button', { className: 'main', textContent: 'Выйти', onclick: () => { $('dialog').close(); send('LeaveRoom'); } })));
}

// ---------------------------------------------------------------- метки и реакции

let menuTimer;
let menuKind = null;
function closeMenu() {
  clearTimeout(menuTimer);
  menuKind = null;
  $('menu').hidden = true;
}
function openMenu(kind) {
  if (menuKind === kind) return closeMenu();
  if (kind === 'calls' && !teamsIn(match.mode)) return toast('Метки работают только в командных режимах');
  closeMenu();
  menuKind = kind;
  $('menu').replaceChildren(...about[kind].map((x, i) => el('button', { onclick: () => choose(i) },
    el('kbd', { textContent: i + 1 }), x.emoji ? span(x.emoji, 'emoji') : x.title)));
  $('menu').hidden = false;
  menuTimer = setTimeout(closeMenu, 4000);
}
function choose(i) {
  const item = about[menuKind]?.[i];
  if (!item) return;
  send(menuKind === 'calls' ? { Call: item.id } : { React: item.id });
  closeMenu();
}

// ---------------------------------------------------------------- чат в бою

let chatTeam = false;
function openChat(team) {
  chatTeam = team && teamsIn(match.mode);
  stopControls();
  $('chat').hidden = false;
  $('chat-to').textContent = chatTeam ? 'Своим' : 'Всем';
  $('chat').querySelector('input').focus();
}
function closeChat() {
  $('chat').hidden = true;
  const input = $('chat').querySelector('input');
  input.value = '';
  input.blur();
}
const sendChat = (input, team_only) => {
  if (input.value.trim()) send({ Chat: { team_only, text: input.value } });
  input.value = '';
};

// ---------------------------------------------------------------- управление

// Порядок как в `Dir::ALL`.
const KEYS = { KeyW: 0, ArrowUp: 0, KeyS: 1, ArrowDown: 1, KeyA: 2, ArrowLeft: 2, KeyD: 3, ArrowRight: 3 };
const pad = { keys: [], stick: null, space: false, button: false, fireUntil: 0 };

function steer() {
  if (!match || match.watch) return;
  const dir = pad.stick ?? (pad.keys.length ? KEYS[pad.keys.at(-1)] : 9);
  core.x.input(dir, pad.space || pad.button || seconds() < pad.fireUntil, seconds());
}
function shoot(which, on) {
  // Короткое касание сервер должен успеть заметить.
  if (on && !pad[which]) { pad.fireUntil = seconds() + 0.12; setTimeout(steer, 130); }
  pad[which] = on;
  $('fire').classList.toggle('on', pad.button);
  steer();
}
function stopControls() {
  showScores(false);
  Object.assign(pad, { keys: [], stick: null, space: false, button: false, fireUntil: 0 });
  stick.drop?.();
  $('fire').classList.remove('on');
  if (net.ws?.readyState === 1) steer();
}

addEventListener('keydown', (e) => {
  if (app.screen !== 'battle' || $('dialog').open || e.ctrlKey || e.metaKey || e.altKey) return;
  if (!$('chat').hidden) {
    if (e.code === 'Escape') closeChat();
    return;
  }
  document.body.classList.remove('touch');
  if (e.code in KEYS) {
    e.preventDefault();
    if (!e.repeat) { pad.keys = pad.keys.filter((k) => k !== e.code).concat(e.code); steer(); }
    return;
  }
  // Наблюдатель камерой управляет клавишами движения; остальное ему не нужно.
  if (match?.watch && ['Space', 'KeyF', 'KeyQ', 'KeyG', 'KeyR'].includes(e.code)) return;
  const digit = /^(?:Digit|Numpad)([1-9])$/.exec(e.code);
  if (digit && menuKind) return choose(digit[1] - 1);
  const act = {
    Space: () => shoot('space', true),
    KeyF: () => send('Build'), KeyG: () => openMenu('calls'), KeyR: () => openMenu('reactions'),
    KeyQ: nextClass, KeyZ: nextZoom, KeyM: () => { $('minimap').hidden = !$('minimap').hidden; },
    KeyT: () => openChat(true), Enter: () => openChat(false), NumpadEnter: () => openChat(false),
    Tab: () => showScores(true), KeyI: openReport, F1: openHelp, Slash: openHelp,
    Escape: () => (menuKind ? closeMenu() : askExit()),
  }[e.code];
  if (!act) return;
  e.preventDefault();
  if (!e.repeat) act();
});
addEventListener('keyup', (e) => {
  if (e.code in KEYS) { pad.keys = pad.keys.filter((k) => k !== e.code); steer(); }
  if (e.code === 'Space') shoot('space', false);
  if (e.code === 'Tab') showScores(false);
});
addEventListener('blur', stopControls);

function nextClass() {
  const i = about.classes.findIndex((c) => c.id === app.cls);
  const next = about.classes[(i + 1) % about.classes.length];
  setClass(next.id);
  toast(`${next.title}: со следующего появления`);
}
function setZoom(z) {
  app.zoom = field.zoom = Math.min(1.8, Math.max(0.65, z));
  store.set('zoom', app.zoom);
}
const nextZoom = () => setZoom(app.zoom < 0.9 ? 1 : app.zoom < 1.3 ? 1.5 : 0.7);

// Джойстик появляется под пальцем и тянется за ним, если палец ушёл далеко.
const stick = {};
function setupTouch() {
  const [zone, pic] = [$('stick-zone'), $('stick')];
  const knob = pic.firstElementChild;
  const rem = parseFloat(getComputedStyle(document.documentElement).fontSize);
  let id = null;
  let base = [0, 0];
  const place = () => {
    const box = zone.getBoundingClientRect();
    pic.style.left = base[0] - box.left + 'px';
    pic.style.top = base[1] - box.top + 'px';
  };
  stick.drop = () => {
    id = null;
    pic.classList.remove('on');
    pic.style.left = pic.style.top = knob.style.transform = '';
  };
  zone.addEventListener('pointerdown', (e) => {
    if (id !== null) return;
    e.preventDefault();
    id = e.pointerId;
    zone.setPointerCapture(id);
    base = [e.clientX, e.clientY];
    pic.classList.add('on');
    place();
  });
  zone.addEventListener('pointermove', (e) => {
    if (e.pointerId !== id) return;
    let [dx, dy] = [e.clientX - base[0], e.clientY - base[1]];
    const far = Math.hypot(dx, dy);
    const reach = 3.4 * rem;
    if (far > reach) {
      const k = 1 - reach / far;
      base = [base[0] + dx * k, base[1] + dy * k];
      [dx, dy] = [e.clientX - base[0], e.clientY - base[1]];
      place();
    }
    knob.style.transform = `translate(${dx}px, ${dy}px)`;
    if (far < 0.75 * rem) return;
    // На диагонали держим прежнюю ось, иначе танк дёргался бы.
    const sideways = pad.stick === null ? 1 : pad.stick >= 2 ? 1.3 : 0.77;
    const next = Math.abs(dx) * sideways > Math.abs(dy) ? (dx < 0 ? 2 : 3) : (dy < 0 ? 0 : 1);
    if (next !== pad.stick) { pad.stick = next; steer(); }
  });
  for (const type of ['pointerup', 'pointercancel']) {
    zone.addEventListener(type, (e) => {
      if (e.pointerId !== id) return;
      pad.stick = null;
      stick.drop();
      steer();
    });
  }

  const fire = $('fire');
  fire.addEventListener('pointerdown', (e) => { e.preventDefault(); fire.setPointerCapture(e.pointerId); shoot('button', true); });
  for (const type of ['pointerup', 'pointercancel']) fire.addEventListener(type, () => shoot('button', false));
  $('build').addEventListener('pointerdown', (e) => { e.preventDefault(); send('Build'); });

  // Два пальца по полю — масштаб.
  const fingers = new Map();
  let start = null;
  const gap = () => { const [a, b] = [...fingers.values()]; return Math.hypot(a[0] - b[0], a[1] - b[1]); };
  const f = $('field');
  f.addEventListener('pointerdown', (e) => {
    fingers.set(e.pointerId, [e.clientX, e.clientY]);
    if (fingers.size === 2) start = [gap(), app.zoom];
  });
  f.addEventListener('pointermove', (e) => {
    if (!fingers.has(e.pointerId)) return;
    fingers.set(e.pointerId, [e.clientX, e.clientY]);
    if (fingers.size === 2 && start) setZoom(start[1] * gap() / start[0]);
  });
  for (const type of ['pointerup', 'pointercancel', 'pointerleave']) {
    f.addEventListener(type, (e) => { fingers.delete(e.pointerId); start = null; });
  }
  f.addEventListener('wheel', (e) => { e.preventDefault(); setZoom(app.zoom * (e.deltaY < 0 ? 1.1 : 0.9)); }, { passive: false });

  // Наблюдатель: перетаскивание двигает камеру, короткое касание выбирает танк.
  const cssPerUnit = () => {
    const r = f.getBoundingClientRect();
    return (field.size / TILE) * r.width / f.width;
  };
  let drag = null;
  f.addEventListener('pointerdown', (e) => {
    if (match?.watch && fingers.size === 1) drag = { id: e.pointerId, x: e.clientX, y: e.clientY, moved: false };
  });
  f.addEventListener('pointermove', (e) => {
    if (!drag || e.pointerId !== drag.id || !match?.watchCam) return;
    const [dx, dy] = [e.clientX - drag.x, e.clientY - drag.y];
    if (!drag.moved && Math.hypot(dx, dy) < 8) return;
    drag.moved = true;
    const w = match.watchCam;
    w.follow = null;
    w.x -= dx / cssPerUnit();
    w.y -= dy / cssPerUnit();
    clampCam(w);
    [drag.x, drag.y] = [e.clientX, e.clientY];
  });
  f.addEventListener('pointerup', (e) => {
    if (!drag || e.pointerId !== drag.id) return;
    const moved = drag.moved;
    drag = null;
    if (moved || !match?.watchCam || !match.lastFrame) return;
    // Касание: ближайший танк становится целью камеры.
    const r = f.getBoundingClientRect();
    const w = match.watchCam;
    const [vx, vy] = field.view;
    const ux = vx + (e.clientX - r.left - r.width / 2) / cssPerUnit();
    const uy = vy + (e.clientY - r.top - r.height / 2) / cssPerUnit();
    let best = null;
    for (const [id, [x, y]] of Object.entries(match.lastFrame.tanks)) {
      const d = Math.hypot(x + TILE / 2 - ux, y + TILE / 2 - uy);
      if (d < 6 && (best === null || d < best.d)) best = { id: Number(id), d };
    }
    if (best) w.follow = best.id;
  });
  f.addEventListener('pointercancel', () => { drag = null; });

  const touch = (on) => document.body.classList.toggle('touch', on);
  touch(matchMedia('(pointer: coarse)').matches);
  addEventListener('pointerdown', (e) => { if (e.pointerType === 'touch') touch(true); }, true);
  $('battle').addEventListener('contextmenu', (e) => e.preventDefault());
  // Safari иначе увеличивает страницу щипком.
  document.addEventListener('gesturestart', (e) => e.preventDefault());
}

// ---------------------------------------------------------------- панели боя

const clock = (s) => `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;

function hud(s) {
  const { you } = s;
  const cls = about.classes.find((c) => c.id === you.class);
  const now = [s.phase, s.time_left, s.paused, s.score, s.alive, { ...you, cam_x: 0, cam_y: 0, acc: 0 }, net.ping];
  const key = JSON.stringify(now);
  if (key === match.hud) return;
  match.hud = key;

  const pips = (n, on) => Array.from({ length: n }, (_, i) => el('i', { className: i < on ? 'on' : '' }));
  const gauge = (full, kind) => {
    const box = el('div', { className: `gauge ${kind}` }, el('i'));
    box.firstChild.style.setProperty('--full', `${Math.round(100 * full)}%`);
    return box;
  };
  const armor = Array.from({ length: cls.hp / about.unit }, (_, n) => {
    const i = el('i');
    i.style.setProperty('--full', `${100 * Math.min(1, Math.max(0, you.hp / about.unit - n))}%`);
    return i;
  });
  $('hp').classList.toggle('low', you.hp <= about.unit);
  $('hp').replaceChildren(...armor, you.shield ? el('b', { textContent: 'щит' }) : '');
  const wait = `${(you.gun.wait / 10).toFixed(1)} с`;
  $('gun').replaceChildren(...{
    // Пулемёт: жар ствола. Рельсотрон: заряд. Гаубица: снаряды в обойме.
    Assault: () => (you.gun.wait ? [gauge(1, 'hot'), span(`перегрев ${wait}`)] : [gauge(1 - you.gun.left / cls.burst, '')]),
    Mechanic: () => [gauge(you.gun.wait ? 0 : you.gun.left / cls.burst, 'charge'), you.gun.wait ? span(`зарядка ${wait}`) : ''],
    Sniper: () => [gauge(1 - Math.min(1, you.gun.wait / 10 / cls.reload), 'charge'), you.gun.wait ? span(wait) : ''],
    Medium: () => (you.gun.wait ? [span(`перезарядка ${wait}`)] : pips(cls.burst, you.gun.left)),
  }[you.class]());
  $('stock').textContent = `${cls.title}, блоков ${you.blocks}`;
  $('effects').replaceChildren(...you.effects.map(([kind, left]) => span(`${title('pickups', kind)} ${left} с`)));

  const teams = teamsIn(match.mode);
  $('top').replaceChildren(...[
    span(title('modes', match.mode), 'mode'),
    teams ? el('b', { className: 'Red', textContent: s.score[0] }) : null,
    teams ? el('b', { className: 'Blue', textContent: s.score[1] }) : null,
    match.mode === 'Royale' ? span(`в живых ${s.alive}`) : null,
    span(s.phase === 'Waiting' ? 'разминка' : clock(s.time_left)),
    net.ping === null ? null : span(`${net.ping} мс`, 'ping dim'),
  ].filter(Boolean));

  const { host, rules } = match.lobby ?? {};
  const mine = host === app.name && !match.watch;
  const goal = rules?.goal ?? about.modes.find((m) => m.id === match.mode).goal;
  if (goal) $('top').append(span(`до ${goal}`, 'dim'));
  $('b-start').hidden = !(mine && (s.phase === 'Waiting' || s.phase === 'Countdown' && s.time_left > 5));
  $('b-pause').hidden = !(rules?.pauses && !match.watch && s.phase === 'Playing');
  $('b-pause').textContent = s.paused ? 'Продолжить' : 'Пауза';

  let text = '';
  const win = s.phase.Finished;
  if (win) text = win === 'Draw' ? 'Ничья' : win.Team ? (win.Team === 'Red' ? 'Победили красные' : 'Победили синие') : `Победитель: ${win.Player}`;
  else if (s.paused) text = s.paused > 3 ? `Пауза\nЕщё до ${clock(s.paused)}` : `Продолжаем через ${s.paused}`;
  else if (s.phase === 'Countdown') text = `Разминка\nБой начнётся через ${s.time_left}`;
  else if (s.phase === 'Waiting') text = !rules?.manual ? 'Разминка\nЖдём второго участника' : mine ? 'Разминка\nНачните бой, когда все соберутся' : `Разминка\nБой начнёт ${host ?? 'создатель'}`;
  else if (match.watch) text = '';
  else if (!you.alive) text = you.respawn_s != null ? `Танк подбит\nНовый через ${you.respawn_s} с` : 'Вы выбыли. Следующий бой скоро';
  else if (s.flags.some((f) => f.carrier === app.id)) text = 'Флаг у вас! Везите его на свою базу';
  $('middle').textContent = text;
}

const CHARGE = () => about.classes.find((c) => c.id === 'Sniper').reload * 30;
// Насколько раскалён свой пулемёт, 0–1.
const heat = (you) => (you.class !== 'Assault' ? 0
  : you.gun.wait ? 1 : 1 - you.gun.left / about.classes.find((c) => c.id === 'Assault').burst);

// Что лежит поверх поля: там стрелок к дальним целям не видно.
const OVER = ['me', 'top', 'feed', 'b-start', 'b-pause', 't-menu', 'minimap', 'watch', 'calls-keys', 'bar', 'stick', 'fire', 'build'];
const covers = () => OVER.map((id) => $(id).getBoundingClientRect()).filter((r) => r.width && r.height)
  .map((r) => [r.left, r.top, r.right, r.bottom].map((v) => v * field.dpr));

function tick() {
  requestAnimationFrame(tick);
  if (!match?.map) return;
  const now = seconds();
  const dt = Math.min(0.1, now - match.last);
  match.last = now;
  const frame = core.frame();
  if (!frame) return;
  if (match.watch) watchCamera(frame, dt);
  for (const [id, c] of match.calls) if (now - c.at > 6) match.calls.delete(id);
  for (const [id, r] of match.reactions) if (now - r.at > 3) match.reactions.delete(id);
  const state = { me: app.id, now, dt, slow: frame.snap.you.slow_turn, roster: match.roster, calls: match.calls, reactions: match.reactions, hp, unit: about.unit, charge: CHARGE(), heat: heat(frame.snap.you), watch: match.watch, free: match.watch && match.watchCam?.follow === null };
  if (now - (match.measured ?? 0) > 0.5) {
    match.measured = now;
    field.covers = covers();
  }
  field.draw(frame, state, dt);
  if (!$('minimap').hidden) field.minimap($('minimap'), frame, state);
  hud(frame.snap);
}

// ---------------------------------------------------------------- наблюдатель

const PAN = [[0, -1], [0, 1], [-1, 0], [1, 0]]; // порядок как в KEYS
const firstTank = () => match.lastFrame?.snap.tanks[0]?.id ?? null;
const clampCam = (w) => {
  if (!match.map) return;
  w.x = Math.min(Math.max(w.x, 0), match.map.w * TILE);
  w.y = Math.min(Math.max(w.y, 0), match.map.h * TILE);
};

// Камера наблюдателя: клавиши или перетаскивание уводят её со танка, касание по танку — следить.
function watchCamera(frame, dt) {
  match.lastFrame = frame;
  if (!match.map) return;
  const w = match.watchCam ??= { x: match.map.w * TILE / 2, y: match.map.h * TILE / 2, follow: firstTank() };
  const dir = pad.stick ?? (pad.keys.length ? KEYS[pad.keys.at(-1)] : null);
  if (dir !== null) {
    w.follow = null;
    const [dx, dy] = PAN[dir];
    w.x += dx * 40 * dt;
    w.y += dy * 40 * dt;
  }
  if (w.follow !== null) {
    const p = frame.tanks[w.follow];
    if (p) [w.x, w.y] = [p[0] + TILE / 2, p[1] + TILE / 2];
    else w.follow = null;
  }
  clampCam(w);
  frame.cam = [w.x - TILE / 2, w.y - TILE / 2];
  $('watch-follow').textContent = w.follow === null ? 'Следить за танком' : 'Свободная камера';
}

// ---------------------------------------------------------------- начало

let hp;
async function main() {
  drawLogo();
  try {
    about = await core.load();
  } catch (e) {
    console.error(e);
    $('login-note').textContent = 'Игра не загрузилась. Обновите страницу или откройте её в свежем браузере.';
    return;
  }
  hp = Object.fromEntries(about.classes.map((c) => [c.id, c.hp]));
  field = new Field($('field'), core);
  setZoom(app.zoom);
  $('name').maxLength = about.max_name;
  $('name').value = store.get('name', '');
  for (const i of document.querySelectorAll('#chat input, #lobby-chat input')) i.maxLength = about.max_chat;

  $('enter').onsubmit = (e) => {
    e.preventDefault();
    app.name = $('name').value.trim();
    $('login-note').textContent = 'Подключаемся…';
    connect();
  };
  $('logout').onclick = () => hangUp();
  $('new').onclick = openCreate;
  $('lobby-chat').onsubmit = (e) => { e.preventDefault(); sendChat(e.target.querySelector('input'), false); };
  $('chat').onsubmit = (e) => { e.preventDefault(); sendChat(e.target.querySelector('input'), chatTeam); closeChat(); };
  $('chat').querySelector('input').onblur = () => setTimeout(() => { if (document.activeElement?.form !== $('chat')) closeChat(); }, 150);
  const buttons = {
    exit: askExit, help: openHelp, zoom: nextZoom, class: nextClass,
    chat: () => openChat(teamsIn(match.mode)), react: () => openMenu('reactions'), call: () => openMenu('calls'),
  };
  for (const [id, act] of Object.entries(buttons)) $('b-' + id).onclick = (e) => { e.currentTarget.blur(); act(); };
  $('t-react').onclick = () => openMenu('reactions');
  $('t-chat').onclick = () => openChat(teamsIn(match.mode));
  $('t-menu').onclick = openGameMenu;
  $('calls-keys').replaceChildren(...about.calls.map((c) =>
    el('button', { textContent: c.title, onclick: () => send({ Call: c.id }) })));
  $('watch-follow').onclick = () => { const w = match.watchCam; if (w) w.follow = w.follow === null ? firstTank() : null; };
  $('watch-exit').onclick = askExit;
  // Кнопки шлют те же команды, что и чат.
  for (const [id, text] of [['b-start', '/start'], ['b-pause', '/pause']]) {
    $(id).onclick = (e) => { e.currentTarget.blur(); send({ Chat: { team_only: false, text } }); };
  }
  $('dialog').onclick = (e) => { if (e.target === $('dialog')) $('dialog').close(); };
  drawChoices();
  setupTouch();
  requestAnimationFrame(tick);
}
main();
