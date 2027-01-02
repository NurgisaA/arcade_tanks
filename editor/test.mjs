// Редактор и игра должны одинаково понимать карты.
// Запуск: cargo build --release && node editor/test.mjs
import { readFileSync, readdirSync, writeFileSync, mkdtempSync, rmSync } from "node:fs";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { tmpdir } from "node:os";
import { join } from "node:path";
import assert from "node:assert";

const root = fileURLToPath(new URL("..", import.meta.url));
const html = readFileSync(join(root, "editor/index.html"), "utf8");
const core = html.match(/<script id="core">([\s\S]*?)<\/script>/)[1];
const { parse, format, validate, apply, blank, resized, twin } = new Function(core + "; return { parse, format, validate, apply, blank, resized, twin }")();
const dir = mkdtempSync(join(tmpdir(), "tanks-editor-")), file = join(dir, "map.txt");
const game = text => {
  writeFileSync(file, text);
  const r = spawnSync(join(root, "target/release/tanks-server"), ["--check-map", file], { encoding:"utf8" });
  if (r.error) throw r.error;
  return r.status === 0 ? null : r.stderr.trim();
};

// Готовые карты переживают открытие и сохранение без изменений.
const strip = s => s.split("\n").filter(l => !l.startsWith(";")).join("\n").trim();
let maps = 0;
for (const f of readdirSync(join(root, "maps")).filter(f => f.endsWith(".txt"))) {
  const text = readFileSync(join(root, "maps", f), "utf8"), m = parse(text), out = format(m);
  assert.equal(validate(m), null, f);
  assert.equal(game(out), null, f);
  assert.deepEqual(parse(out), m, f);
  // Пробелы и точки — один и тот же пол.
  const plain = s => strip(s).split("\n").slice(1).map(l => l.trimEnd().replaceAll(" ", ".").replace(/\.+$/, "")).join("\n").trimEnd();
  assert.equal(plain(out), plain(text), f);
  maps++;
}

// Случайные карты, нарисованные инструментами редактора: приговор одинаков.
let seed = 7;
const rnd = n => (seed = (seed * 48271) % 2147483647) % n;
const tools = [..."#@~*=,/o+xyzrbsRB.%&%&/", "up", "up", "down", "point", "point", "erase", "@", "~"];
const verdicts = { ok:0, bad:0 }, reasons = new Set();
for (let k = 0; k < 400; k++) {
  let m = blank(16 + rnd(30), 12 + rnd(24), "Проба");
  const sym = ["rot", "h", "v", ""][rnd(4)];
  for (let n = rnd(26); n > 0; n--) {
    const [x, y, a, b] = [rnd(m.w), rnd(m.h), 1 + rnd(7), 1 + rnd(7)], tool = tools[rnd(tools.length)];
    const one = "RBxyz".includes(tool) || tool === "point";
    const cells = one ? [[x, y]] : Array.from({ length:a * b }, (_, i) => [x + i % a, y + ((i / a) | 0)]);
    apply(m, tool, cells, sym);
  }
  if (rnd(5) === 0) m = resized(m, 16 + rnd(30), 12 + rnd(24));
  const text = format(m), ours = validate(m), theirs = game(text);
  assert.equal(!ours, !theirs, `редактор: ${ours?.text}; игра: ${theirs}\n${text}`);
  if (!ours) assert.deepEqual(parse(text), m);
  ours ? (verdicts.bad++, reasons.add(ours.text.replace(/\d+/g, "N"))) : verdicts.ok++;
}
assert(verdicts.ok > 40 && verdicts.bad > 40 && reasons.size > 5, JSON.stringify([verdicts, [...reasons]]));

// Симметрия меняет команды местами.
const m = blank(30, 20);
apply(m, "r", [[2, 3]], "rot"); apply(m, "R", [[4, 9]], "rot"); apply(m, "x", [[1, 1]], "rot");
assert.deepEqual([m.B, m.zone[16 * 30 + 27], m.t[18 * 30 + 28]], [[25, 10], "b", "x"]);
for (const c of [[8, 4], [15, 10]]) apply(m, "point", [c], "rot");
assert.deepEqual(m.points, [[16, 8], [29, 19], [42, 30]]);
assert.deepEqual(twin(m, "h", [0, 0]), [29, 0]);
rmSync(dir, { recursive:true });
console.log(`карт: ${maps}, случайных: годных ${verdicts.ok}, с ошибками ${verdicts.bad}, видов ошибок ${reasons.size}`);
