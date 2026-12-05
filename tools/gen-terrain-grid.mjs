// 生成 rust-server/data/terrain-grid.json —— 供 Rust 端一次性计算小镇坐标（树、瀑布、可选建房点）
// 数据来源：web/data/gentle.js（瓦片地图） + web/data/terrain.js（草地/水域白名单）
// 用法：node tools/gen-terrain-grid.mjs
import fs from 'node:fs';
import path from 'node:path';

const root = path.resolve(import.meta.dirname, '..');
global.window = {};
eval(fs.readFileSync(path.join(root, 'web/data/terrain.js'), 'utf8'));
eval(fs.readFileSync(path.join(root, 'web/data/gentle.js'), 'utf8'));

const G = global.window.GENTLE;
const T = global.window.TERRAIN;
const grass = new Set(T.grass);
const water = new Set(T.water);
const W = G.mapwidth, H = G.mapheight;

// 0 = 草地（可建/可走）, 1 = 其他地面（可走但不可建）, 2 = 水域（不可走）, 3 = 瀑布带（不可走）
const cells = [];
for (let y = 0; y < H; y++) {
  const row = [];
  for (let x = 0; x < W; x++) {
    const layers = G.bgtiles.map(l => l[x]?.[y]).filter(v => v != null);
    const isWater = layers.some(v => water.has(v));
    const base = G.bgtiles[0][x]?.[y];
    row.push(isWater ? 2 : grass.has(base) ? 0 : 1);
  }
  cells.push(row);
}

// 瀑布/水花：动画精灵覆盖的瓦片 + 其上方整条竖带（水从上游流下）
const fallCells = new Set();
let fx0 = Infinity, fx1 = -Infinity, fy1 = -Infinity;
for (const a of G.animatedsprites || []) {
  if (!/waterfall|splash/.test(a.sheet)) continue;
  const x0 = Math.floor(a.x / 32), y0 = Math.floor(a.y / 32);
  const tw = Math.max(1, Math.round(a.w / 32)), th = Math.max(1, Math.round(a.h / 32));
  fx0 = Math.min(fx0, x0); fx1 = Math.max(fx1, x0 + tw - 1); fy1 = Math.max(fy1, y0 + th - 1);
  for (let x = x0; x < x0 + tw; x++) for (let y = y0; y < y0 + th; y++) fallCells.add(x + ',' + y);
}
// 竖带补齐：同一列从最顶端到瀑布底部
if (Number.isFinite(fx0)) {
  for (let x = fx0 - 1; x <= fx1 + 1; x++)
    for (let y = 0; y <= fy1 + 2; y++) {
      if (x < 0 || x >= W || y < 0 || y >= H) continue;
      if (cells[y][x] === 2 || fallCells.has(x + ',' + y)) fallCells.add(x + ',' + y);
    }
}
for (const key of fallCells) {
  const [x, y] = key.split(',').map(Number);
  cells[y][x] = 3;
}

// 统计，便于人工核对
const count = [0, 0, 0, 0];
for (const row of cells) for (const c of row) count[c]++;

const out = {
  width: W, height: H, tile: 32,
  generatedFrom: ['web/data/gentle.js', 'web/data/terrain.js'],
  grassTiles: T.grass.length,
  waterTiles: T.water.length,
  counts: { grass: count[0], ground: count[1], water: count[2], waterfall: count[3] },
  cells,
};
fs.mkdirSync(path.join(root, 'rust-server/data'), { recursive: true });
fs.writeFileSync(path.join(root, 'rust-server/data/terrain-grid.json'), JSON.stringify(out));
console.log('已生成 rust-server/data/terrain-grid.json', out.counts);
