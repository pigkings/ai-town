/* 期货小镇 · 原生 Web 前端：原项目像素资源 + Canvas 地图渲染，无构建步骤 */
const $ = (s) => document.querySelector(s);
const $$ = (s) => Array.from(document.querySelectorAll(s));
let state = null, summary = null, data = null, histCache = {}, events = [], chats = [], saves = [];
let economy = null;   // /api/economy：三向现金流分解（专项 I 经济脉搏面板）
let selectedTrader = null;

// ---------- 工具 ----------
// 数据防御：非有限数值（undefined/NaN/±Infinity）回退安全占位，避免渲染出 NaN/-NaN%
const fmt = (v) => (v == null || !Number.isFinite(v)) ? '-' : Math.abs(v) >= 10000 ? (v / 10000).toFixed(1) + '万' : Math.round(v).toLocaleString();
// 经济脉搏拉取（专项 I 三向分解）：失败静默置 null（面板隐藏，不影响主流程）
const loadEconomy = async () => { try { economy = await api('/api/economy'); } catch (e) { economy = null; } };
const pct = (v) => Number.isFinite(v) ? (v >= 0 ? '+' : '') + (v * 100).toFixed(2) + '%' : '—';
const cls = (v) => v > 0 ? 'up' : v < 0 ? 'down' : '';
const esc = (s) => String(s ?? '').replace(/[&<>"']/g, c => ({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]));
const safeColor = (c, fallback) => /^#[0-9a-fA-F]{3,8}$/.test(String(c || '')) ? c : fallback;
const withTimeout = (p, ms, msg) => new Promise((res, rej) => {
  const t = setTimeout(() => rej(new Error(msg)), ms);
  p.then(v => { clearTimeout(t); res(v); }, e => { clearTimeout(t); rej(e); });
});
const clamp = (v, a, b) => Math.max(a, Math.min(b, v));
const I = (name, cls) => window.ic ? window.ic(name, cls) : '';
async function api(path, opts) {
  const r = await fetch(path, opts);
  if (!r.ok) throw new Error(`请求失败（${r.status}）：${path}`);
  const j = await r.json();
  // 后端约定 {error} 即失败：统一抛出，完整响应挂 e.body 供缺失项清单等场景使用
  if (j && typeof j === 'object' && j.error) { const err = new Error(String(j.error)); err.body = j; throw err; }
  return j;
}
async function post(path, body, opts) {
  return api(path, {method:'POST', headers:{'Content-Type':'application/json'}, body: JSON.stringify(body || {}), ...opts});
}

// ============================================================
// 像素小镇：原项目 gentle-obj.png / 32x32folk.png 的 Canvas 复刻
// ============================================================
const SVG_NS = 'http://www.w3.org/2000/svg';
function el(tag, attrs = {}, parent = null) {
  const e = document.createElementNS(SVG_NS, tag);
  for (const [k, v] of Object.entries(attrs)) e.setAttribute(k, v);
  if (parent) parent.appendChild(e);
  return e;
}

const canvas = $('#town');
const ctx = canvas.getContext('2d');
// 防高度反馈循环：canvas 必须绝对定位于 .town-wrap 内（尺寸只由容器决定）。
// 内联样式优先级最高——即使浏览器缓存了旧版 style.css（无 .town-wrap canvas 规则），
// 也不会出现「canvas 属性高度 = 容器高度」逐帧互推的三面板等高无限拉长。
canvas.style.cssText = 'position:absolute;inset:0;display:block;width:100%;height:100%';
// town_json_scene：正常路径不加载 gentle.js（73KB 静态矩阵），实景由 /api/scene JSON 驱动绘制；
// G 仅在降级路径（场景接口失败）由 injectGentleFallback 动态注入，故用 let 以便注入后重新指向
let G = window.GENTLE;
const FOLK = window.FOLK_FRAMES || {};
const S = 32;   // tile 尺寸与后端 terrain-grid.json / SceneJson.tileSize 一致
let COLS = G ? Math.round(G.tilesetpxw / S) : 45;

// ---------- 小镇坐标（后端预计算 + 存档） ----------
// 树、水域、瀑布、道具、预计算建房点全部来自 /api/state 的 town 字段（Rust 端一次算好并写入存档），
// 前端不再自己推导布局：刷新、换端、回放都读同一份坐标，不会出现房子/树位置漂移。
const cam = { x: (16.5) * S, y: (12.5) * S, zoom: 1.7 };
let tilesetImg = null, folkImg = null, anims = {}, animImgs = {};
let W = 0, H = 0, dpr = 1, dragging = false, dragStart = null, dragCam = null;
let hitRegions = [];
let speechData = [];

// 建筑足迹按未来最高等级 Lv5 庄园预留（上排3 + 中排3 + 门前1，中心格作门口保留可走）
const RESERVE_FOOT = [
  [-1,-1],[0,-1],[1,-1],
  [-1, 0],[0, 0],[1, 0],
  [ 0, 1],
];

/** 小镇地图（town_json_scene：优先 /api/scene 加载器产物；降级/极端场景回退 state.town） */
function townMap() {
  const t = sceneTown || state?.town || null;
  return t && t.width > 0 ? t : null;
}

// ============================================================
// 场景加载器（town_json_scene）：/api/scene JSON → 坐标绘制
// 状态机：init → checking →(命中/全量) ready；失败 → degraded（动态注入 gentle.js 兜底
// + 指数退避重试 5s/10s/20s/40s 上限 60s）；SSE world 消息触发版本复验。
// ============================================================
const SCENE_KEY = 'town.scene';
const SCENE_CURSOR_CHATS = 'town.cursor.chats';
const SCENE_CURSOR_EVENTS = 'town.cursor.events';
let sceneTown = null;        // normalizeSceneToTown 产物（TownMap 前端形状）
let sceneVersion = '';
let sceneTerrain = null;     // { w, h, cells:Uint8Array } 解码后的地形网格（0草地/1其他地面/2水域/3瀑布）
let sceneReady = false;
let sceneRetryDelay = 5000;
let sceneRetryTimer = null;

function sceneCacheValid(c) {
  // 防旧版缓存残留：四项缺一整包丢弃（spec 5.4.3-1）
  return !!(c && c.sceneVersion && c.scene
    && c.scene.terrain?.encoding === 'rle'
    && Array.isArray(c.scene.props) && Array.isArray(c.scene.water));
}
function readSceneCache() {
  try {
    const c = JSON.parse(localStorage.getItem(SCENE_KEY) || 'null');
    return sceneCacheValid(c) ? c : null;
  } catch (e) { return null; }
}
/** terrain RLE 解码：行优先展开 width×height 格；覆盖数不符视为数据损坏返回 null */
function decodeTerrainRle(sc) {
  const runs = sc?.terrain?.runs;
  if (sc?.terrain?.encoding !== 'rle' || !Array.isArray(runs) || !sc.width || !sc.height) return null;
  const total = sc.width * sc.height;
  const cells = new Uint8Array(total);
  let i = 0;
  for (const run of runs) {
    const [c, len] = run;
    for (let k = 0; k < len && i < total; k++) cells[i++] = c;
  }
  return i === total ? cells : null;
}
/** SceneJson → TownMap 前端形状：water/waterfall 二元数组转 {x,y}、houseSlots→slots。
 *  字段与旧版 TownMap 一致，buildObstacleCells/drawMarkers 等既有函数零改动。 */
function normalizeSceneToTown(sc) {
  if (!sc) return null;
  const cells = decodeTerrainRle(sc);
  if (!cells) return null;
  sceneTerrain = { w: sc.width, h: sc.height, cells };
  const pair = (a) => (a || []).map(p => ({ x: p[0], y: p[1] }));
  return {
    version: 1, width: sc.width, height: sc.height, tile: sc.tileSize || 32,
    plaza: sc.plaza || { x: 16, y: 12 },
    trees: sc.trees || [], props: sc.props || [],
    waterfall: pair(sc.waterfall), water: pair(sc.water),
    slots: (sc.houseSlots || []).map(s => ({
      x: s.x, y: s.y, owner: s.owner || '', occupied: !!s.occupied, seed: !!s.seed, idx: s.idx,
    })),
  };
}
function applyScene(sc, ver) {
  const town = normalizeSceneToTown(sc);
  if (!town) throw new Error('场景数据校验失败');
  sceneTown = town;
  sceneVersion = ver;
  sceneReady = true;
  sceneRetryDelay = 5000;
  buildObstacleGrid();   // 场景就绪后重建障碍网格（树/水/道具改由 scene 坐标提供）
}
/** 降级兜底：动态注入本地静态矩阵（仅此路径加载），注入成功后走原 drawLayers 渲染 */
function injectScript(src) {
  return new Promise((res, rej) => {
    const s = document.createElement('script');
    s.src = src; s.onload = () => res(true); s.onerror = () => rej(new Error('加载失败：' + src));
    document.head.appendChild(s);
  });
}
async function injectGentleFallback() {
  if (window.GENTLE) { G = window.GENTLE; COLS = Math.round(G.tilesetpxw / S); return true; }
  try {
    await injectScript('/data/gentle.js');
    try { await injectScript('/data/terrain.js'); } catch (e) { /* terrain 白名单仅寻路参考，缺失可接受 */ }
    if (window.GENTLE) { G = window.GENTLE; COLS = Math.round(G.tilesetpxw / S); return true; }
  } catch (e) { /* 注入失败静默，退避重试 /api/scene */ }
  return false;
}
/** 场景加载：缓存版本校验 → 命中复用 / 未命中全量 → 失败降级 + 指数退避。
 *  内部消化全部异常（不向调用方抛出），localStorage 不可用时退化为仅内存缓存。 */
async function loadScene() {
  clearTimeout(sceneRetryTimer); sceneRetryTimer = null;
  const cached = readSceneCache();
  const q = cached ? ('?version=' + encodeURIComponent(cached.sceneVersion)) : '';
  try {
    const r = await api('/api/scene' + q);
    if (r && r.changed === false && cached) {
      // 版本命中：复用本地缓存（响应 ≤1KB，NFR-P3）
      const town = normalizeSceneToTown(cached.scene);
      if (!town) throw new Error('本地场景缓存校验失败');
      sceneTown = town; sceneVersion = cached.sceneVersion; sceneReady = true; sceneRetryDelay = 5000;
      buildObstacleGrid();
    } else if (r && r.scene) {
      applyScene(r.scene, r.sceneVersion);
      try { localStorage.setItem(SCENE_KEY, JSON.stringify({ sceneVersion: r.sceneVersion, scene: r.scene })); }
      catch (e) { /* 隐私模式/已满：仅内存缓存（R6） */ }
    } else throw new Error('场景响应格式异常');
    sceneReady = true;
  } catch (e) {
    // 降级：动态注入 gentle.js 兜底渲染 + 指数退避重试（5s/10s/20s/40s 上限 60s）
    sceneReady = false;
    console.warn('场景加载失败，进入降级渲染（将自动重试）：', e?.message || e);
    injectGentleFallback();
    sceneRetryTimer = setTimeout(() => { loadScene(); }, sceneRetryDelay);
    sceneRetryDelay = Math.min(sceneRetryDelay * 2, 60000);
  }
}

// ---------- 小镇实景风格（localStorage 偏好，即时生效，不随 setup 提交） ----------
// 'minimal' = JSON 驱动简约风（默认）/ 'pixel' = 经典 gentle.js 贴图风。
// 像素风只切换"地面/道具绘制层"的数据源（drawLayers+drawAnimated）；障碍网格、
// 房子与居民标记仍用 scene 坐标（townMap），两种风格共享同一份场景数据与移动逻辑。
const RENDER_STYLE_KEY = 'town.renderStyle';
let renderStyle = localStorage.getItem(RENDER_STYLE_KEY) === 'pixel' ? 'pixel' : 'minimal';
function setRenderStyle(v) {
  renderStyle = v === 'pixel' ? 'pixel' : 'minimal';
  try { localStorage.setItem(RENDER_STYLE_KEY, renderStyle); } catch (e) {}
  if (renderStyle === 'pixel') {
    // 像素风首次启用：动态注入 gentle.js 场景矩阵（~73KB，简约风页面不加载），
    // 并按需补载贴图（1.05MB，initMap 在简约风下已跳过）；注入完成由 renderLoop 下一帧自动生效
    if (!window.GENTLE) injectGentleFallback();
    if (!tilesetImg) loadImage('/assets/gentle-obj.png').then((im) => { if (im) tilesetImg = im; });
  }
}
/** 某位居民的住宅坐标：由后端按预计算建房点分配，缺失时退回存档里的 home */
function homeOf(t) {
  if (!t) return { x: 16, y: 12 };
  return t.home || { x: 16, y: 12 };
}

// ---------- 居民移动状态 ----------
// 每个交易员一个 agent：pos 为瓦片浮点坐标，path 为待走格点，dir 决定 sprite 朝向。
// 状态：idle 在家 / walking 赶路 / talking 交谈中（头顶气泡）。
const agents = new Map();
const WALK_SPEED = 3.4;        // 格/秒
const TALK_MS = 4200;          // 到达后气泡最短停留时长
const TYPE_CPS = 6;            // 气泡逐字显示速度：6 字/秒
const BUBBLE_TAIL_MS = 1600;   // 逐字播完后再停留的时长
// 气泡总时长随文本长度伸缩，保证慢速逐字也能播完
function bubbleDuration(text) { return (text || '').length / TYPE_CPS * 1000 + BUBBLE_TAIL_MS; }
let seenChatIds = new Set();   // 已处理过的对话 id，避免重复调度
let lastFrame = 0;

// ---------- 住宅占位（后端预计算） ----------
// 建房点的搜索、评分、可达性校验全部在 Rust 端完成（rust-server/src/townmap.rs），
// 结果随 WorldState 存档；前端只负责按坐标绘制与避障。
// 新居民进来时后端直接取评分最高的空位，不需要前端扫描整张地图。

// ---------- 自动寻路：显式避障坐标 + 障碍网格 + A* ----------
// 网格以瓦片为单位，与地图 32px 对齐。建筑 / 树 / 瀑布 / 水域 / 道具先收集成
// 明确的坐标列表 obstacleCells（可对外查看），再由它统一生成通行网格。
let obstacleGrid = null;       // Uint8Array，grid[y * cols + x]：1 = 不可通行
let obstacleCells = null;      // { buildings:[], trees:[], waterfall:[], water:[], props:[] }
let GRID_W = 0, GRID_H = 0;

function buildObstacleCells() {
  const town = townMap();
  GRID_W = town?.width || G?.mapwidth || 64;
  GRID_H = town?.height || G?.mapheight || 48;
  const ri = (v) => Math.round(v);

  // 1) 瀑布带 / 水域：直接来自存档里的坐标表
  const waterfall = (town?.waterfall || []).map(c => ({ x: c.x, y: c.y }));
  const water = (town?.water || []).map(c => ({ x: c.x, y: c.y }));

  // 2) 树：后端生成的环形树坐标（含对住宅的让位）
  const trees = (town?.trees || []).map(t => ({ x: ri(t.x), y: ri(t.y) }));

  // 3) 道具（风车/篝火等）：按矩形足迹标记
  const props = [];
  for (const p of (town?.props || [])) {
    if (!p.blocking) continue;
    for (let dx = 0; dx < (p.w || 1); dx++) for (let dy = 0; dy < (p.h || 1); dy++) {
      props.push({ x: p.x + dx, y: p.y + dy, kind: p.kind });
    }
  }

  // 4) 建筑：按 Lv5 预留足迹记录障碍，门口格保留可走，否则 agent 会被自家围死
  const buildings = [];
  (state.traders||[]).forEach(t => {
    const h = homeOf(t), cx = ri(h.x), cy = ri(h.y);
    const cells = [];
    for (const [dx, dy] of RESERVE_FOOT) {
      if (dx===0 && (dy===0 || dy===1)) continue;
      cells.push({x: cx+dx, y: cy+dy});
    }
    buildings.push({ id: t.id, name: t.name, door: {x:cx, y:cy}, cells });
  });

  obstacleCells = { buildings, trees, waterfall, water, props };
}

function buildObstacleGrid() {
  if (!state) return;
  buildObstacleCells();
  const grid = new Uint8Array(GRID_W * GRID_H);
  const mark = (x, y) => { if (x>=0 && y>=0 && x<GRID_W && y<GRID_H) grid[y*GRID_W+x] = 1; };
  const markCircle = (cx, cy, r) => {
    for (let x=Math.floor(cx-r); x<=Math.ceil(cx+r); x++)
      for (let y=Math.floor(cy-r); y<=Math.ceil(cy+r); y++)
        if (Math.hypot(x-cx, y-cy) <= r) mark(x, y);
  };
  obstacleCells.waterfall.forEach(c => mark(c.x, c.y));
  obstacleCells.water.forEach(c => mark(c.x, c.y));
  obstacleCells.props.forEach(c => mark(c.x, c.y));
  obstacleCells.trees.forEach(c => markCircle(c.x, c.y, 0.7));
  // 建筑按记录的 2×2 足迹避让；门口格不在 cells 里，仍可通行
  obstacleCells.buildings.forEach(b => b.cells.forEach(c => mark(c.x, c.y)));
  obstacleGrid = grid;
}
function isWalkable(x, y) {
  if (x<0 || y<0 || x>=GRID_W || y>=GRID_H) return false;
  return !obstacleGrid || obstacleGrid[y*GRID_W+x] === 0;
}
// 8 邻域 A*：对角代价 √2，octile 启发式，禁止贴角穿越两个障碍之间。
// start/goal 用瓦片坐标（可带小数），会取整到格；两者即使落在障碍上也强制放行。
function findPath(start, goal) {
  if (!obstacleGrid) buildObstacleGrid();
  const sx=Math.round(start.x), sy=Math.round(start.y);
  const gx=Math.round(goal.x), gy=Math.round(goal.y);
  if (sx===gx && sy===gy) return [{x:sx,y:sy}];
  if (gx<0||gy<0||gx>=GRID_W||gy>=GRID_H) return [];
  const idx=(x,y)=>y*GRID_W+x;
  const open=[{x:sx,y:sy,g:0,f:0}];
  const came=new Map(), gScore=new Map([[idx(sx,sy),0]]), closed=new Set();
  const h=(x,y)=>{ const dx=Math.abs(x-gx),dy=Math.abs(y-gy); return Math.max(dx,dy)+(Math.SQRT2-1)*Math.min(dx,dy); };
  open[0].f=h(sx,sy);
  const dirs=[[1,0,1],[-1,0,1],[0,1,1],[0,-1,1],[1,1,Math.SQRT2],[1,-1,Math.SQRT2],[-1,1,Math.SQRT2],[-1,-1,Math.SQRT2]];
  let guard=0;
  while (open.length && guard++ < 20000) {
    let bi=0; for (let i=1;i<open.length;i++) if (open[i].f<open[bi].f) bi=i;
    const cur=open.splice(bi,1)[0];
    const ck=idx(cur.x,cur.y);
    if (closed.has(ck)) continue;
    closed.add(ck);
    if (cur.x===gx && cur.y===gy) {
      const path=[]; let k=ck, node={x:cur.x,y:cur.y};
      path.push(node);
      while (came.has(k)) { node=came.get(k); path.push(node); k=idx(node.x,node.y); }
      return path.reverse();
    }
    for (const [dx,dy,cost] of dirs) {
      const nx=cur.x+dx, ny=cur.y+dy;
      const isEnd=(nx===gx&&ny===gy), isStart=(nx===sx&&ny===sy);
      if (!isEnd && !isStart && !isWalkable(nx,ny)) continue;
      // 对角线防穿角：两侧正交格都必须是空的
      if (dx && dy && !isEnd && !isStart) {
        if (!isWalkable(cur.x+dx,cur.y) || !isWalkable(cur.x,cur.y+dy)) continue;
      }
      const ng=cur.g+cost, nk=idx(nx,ny);
      if (ng >= (gScore.get(nk) ?? Infinity)) continue;
      gScore.set(nk,ng); came.set(nk,{x:cur.x,y:cur.y});
      open.push({x:nx,y:ny,g:ng,f:ng+h(nx,ny)});
    }
  }
  return [];
}

// ---------- 居民 agent 与对话调度 ----------
function ensureAgents() {
  if (!state?.traders) return;
  // 移除已不存在的居民（例如玩家离开小镇），避免留下幽灵 agent
  const ids = new Set(state.traders.map(t => t.id));
  for (const id of [...agents.keys()]) if (!ids.has(id)) agents.delete(id);
  for (const t of state.traders) {
    if (agents.has(t.id)) continue;
    const h = homeOf(t);
    agents.set(t.id, { id:t.id, x:h.x, y:h.y, dir:'down', path:[], status:'idle',
                       speech:'', speechStart:0, speechUntil:0, walkPhase:0 });
  }
}
// 住宅变更后把 idle 的居民同步回新家，正在赶路的不打断
function syncAgentHomes() {
  for (const [id,a] of agents) {
    if (a.status !== 'idle') continue;
    const t = state?.traders?.find(x => x.id === id);
    if (!t) continue;
    const h = homeOf(t); a.x = h.x; a.y = h.y;
  }
}
// 让 from 走向 to 附近的空位（停在 to 旁边一格，避免重叠）
function walkToSpeaker(fromId, toId) {
  const a = agents.get(fromId), b = agents.get(toId);
  if (!a || !b || a.status === 'walking') return false;
  // 目标点：b 周围 8 邻域里第一个可走且不在障碍上的格
  let dest = null;
  const offsets = [[0,1],[1,0],[-1,0],[0,-1],[1,1],[1,-1],[-1,1],[-1,-1]];
  for (const [dx,dy] of offsets) {
    const x = Math.round(b.x)+dx, y = Math.round(b.y)+dy;
    if (isWalkable(x,y)) { dest = {x,y}; break; }
  }
  if (!dest) dest = { x:Math.round(b.x), y:Math.round(b.y) };
  const path = findPath({x:a.x,y:a.y}, dest);
  // 空路径（起点即终点/不可达）不置 walking，就地开聊，避免永久卡 walking
  if (path.length <= 1) { a.path = []; a.status = 'idle'; return true; }
  a.path = path.slice(1);  // 第一格是当前位置
  a.status = 'walking';
  a.walkPhase = 0;
  return true;
}
// 居民自己回家（交谈结束后调用）
function walkHome(id) {
  const a = agents.get(id);
  if (!a) return;
  const t = state?.traders?.find(x => x.id === id);
  if (!t) return;
  const h = homeOf(t);
  const path = findPath({x:a.x,y:a.y}, h);
  // 空路径不置 walking，直接瞬移回家置 idle
  if (path.length <= 1) { a.x = h.x; a.y = h.y; a.status = 'idle'; a.path = []; }
  else { a.path = path.slice(1); a.status = 'walking'; a.walkPhase = 0; }
}
// 结算一次待播气泡：说话 + 听话者回应，随后进入短暂 talking 停留
function showAgentSpeech(a, now) {
  // town_json_scene：move 指令先于对话正文到达（≤200B 不携带文本）——
  // 到达时按 chatId 从本地对话列表回填文本；仍未到达（轮询窗口内）则显示占位
  let text = a.pendingSpeech.text;
  if (!text && a.pendingSpeech.chatId) {
    text = (chats.find(c => c.id === a.pendingSpeech.chatId) || {}).text || '……';
  }
  const target = agents.get(a.pendingSpeech.to);
  a.speech = text; a.speechStart = now;
  a.speechUntil = now + Math.max(TALK_MS, bubbleDuration(text));
  if (target) {
    // 听话者的简短回应，从预设里按人设挑，避免生硬
    const replies = ['嗯，有道理', '我再看看盘', '各有各的打法', '先管住仓位', '这波我同意'];
    const idx = (state.traders.findIndex(t=>t.id===target.id) + Math.floor(now/1000)) % replies.length;
    const reply = replies[idx];
    target.speech = reply; target.speechStart = now;
    target.speechUntil = now + bubbleDuration(reply);
  }
  a.pendingSpeech = null;
  a.status = 'talking';
  a.talkUntil = now + Math.max(TALK_MS, bubbleDuration(a.speech));
}
// 从聊天记录里找一条"我对某人说"的消息，调度一次寻路 + 到达后气泡
function scheduleChatWalk(msg) {
  if (!msg?.target_name || !state?.traders) return false;
  const speaker = state.traders.find(t => t.id===msg.speaker || t.name===msg.speaker_name || t.name===msg.speaker);
  const target  = state.traders.find(t => t.name===msg.target_name);
  if (!speaker || !target || speaker.id === target.id) return false;
  // 复查 A6：agents 尚未为该 trader 建模（换档/首帧窗口）时安全跳过，不调度走动
  //（气泡由调用方的既有兜底机制处理）
  const a = agents.get(speaker.id);
  const b = agents.get(target.id);
  if (!a || !b) return false;
  const ok = walkToSpeaker(speaker.id, target.id);
  if (!ok) return false;
  a.pendingSpeech = { text:msg.text, to:b.id };
  // 对方也走向说话者一点，形成"互相靠近"的效果（若对方空闲）
  if (b.status === 'idle') {
    const back = findPath({x:b.x,y:b.y}, {x:Math.round(a.x), y:Math.round(a.y)});
    if (back.length > 2) { b.path = back.slice(1, 3); b.status='walking'; b.walkPhase=0; }
  }
  return true;
}
// ---------- town_json_scene：SSE move 指令消费（Q1 方案 B + Q2 前端权威） ----------
// 后端下发 {"type":"move",roleId,targetId,target(home 兜底),seq,chatId}；
// 前端复用既有"听话者周围找空位 + 本地 A*"（walkToSpeaker），不新增寻路逻辑。
// 去重：chatId 与 loadChats 轮询共享 seenChatIds，同一对话不双触发（R2）。
function handleMoveCommand(m) {
  if (!m || m.type !== 'move' || !m.chatId || replay.active) return;
  if (seenChatIds.has(m.chatId)) return;
  seenChatIds.add(m.chatId);
  if (!state?.traders) return;
  const speaker = state.traders.find(t => t.id === m.roleId);
  const target = state.traders.find(t => t.id === m.targetId);
  if (!speaker || !target || speaker.id === target.id) return;
  ensureAgents();
  const b = agents.get(target.id);
  // agent 尚未建模时（换档/首帧窗口）用 move.target（听话者 home，后端权威兜底）补建模（Q2 定案）
  if (!b) {
    const h = m.target || target.home || { x: 16, y: 12 };
    agents.set(target.id, { id: target.id, x: h.x, y: h.y, dir: 'down', path: [], status: 'idle',
                            speech: '', speechStart: 0, speechUntil: 0, walkPhase: 0 });
  }
  const a = agents.get(speaker.id);
  if (!a) return;
  // walking 中的角色不生效（既有守卫 = 指令覆盖语义：后到指令不打断，避免往返抖动）；
  // seq 本期仅记录不比较（Q1/Q2 定案，为强覆盖策略预留判据）
  const seq = m.seq;
  const ok = walkToSpeaker(speaker.id, target.id);
  if (!ok) return;
  // 空路径（目标不可达）：walkToSpeaker 已就地置 idle，仍挂待播气泡，走到聊不了就开聊（NFR-R4）
  a.pendingSpeech = { text: (chats.find(c => c.id === m.chatId) || {}).text || '',
                      to: target.id, chatId: m.chatId, seq };
}
// 每帧推进所有 agent：沿路径移动、更新朝向、处理到达事件与气泡超时
function updateAgents(dtMs, now) {
  if (!state?.traders) return;
  const dt = Math.min(dtMs, 80) / 1000;
  for (const [id,a] of agents) {
    if (a.status === 'walking' && a.path.length) {
      const next = a.path[0];
      const dx = next.x-a.x, dy = next.y-a.y;
      const dist = Math.hypot(dx,dy);
      const step = WALK_SPEED * dt;
      a.walkPhase += dt * 9;
      if (dist <= step || dist < 1e-6) {
        a.x = next.x; a.y = next.y; a.path.shift();
        if (!a.path.length) {
          // 到达：显示对话气泡，停留后自动回家
          if (a.pendingSpeech) showAgentSpeech(a, now);
          else { a.status = 'talking'; a.talkUntil = now + Math.max(TALK_MS, bubbleDuration(a.speech)); }
        }
      } else {
        a.x += dx/dist*step; a.y += dy/dist*step;
        if (Math.abs(dx) > Math.abs(dy)) a.dir = dx>0 ? 'right' : 'left';
        else a.dir = dy>0 ? 'down' : 'up';
      }
    } else if (a.status === 'walking') {
      // 兜底：walking 但路径为空，直接结算气泡并回 idle，避免永久卡 walking
      if (a.pendingSpeech) showAgentSpeech(a, now); else a.status = 'idle';
    } else if (a.status === 'idle' && a.pendingSpeech) {
      // 空路径时 walkToSpeaker 不再置 walking：就地触发待播气泡
      showAgentSpeech(a, now);
    } else if (a.status === 'talking' && now >= (a.talkUntil||0)) {
      a.status = 'idle'; walkHome(id);
    }
    if (a.speech && now >= a.speechUntil) a.speech = '';
  }
}

function loadImage(src) {
  return new Promise((res) => {
    const im = new Image();
    im.onload = () => res(im);
    im.onerror = () => { console.warn('图片加载失败：' + src); res(null); };
    im.src = src;
  });
}

async function initMap() {
  // tileset（1.05MB）按需加载：仅像素风需要（简约风为程序化着色，不读贴图层）；
  // 切换像素风时由 setRenderStyle 补载。folk 头像帧两种风格都用，照常预载
  const [folk] = await Promise.all([loadImage('/assets/32x32folk.png')]);
  folkImg = folk;
  if (renderStyle === 'pixel') {
    tilesetImg = await loadImage('/assets/gentle-obj.png');
    // 像素风页面启动：主动注入 gentle.js 场景矩阵（简约风页面不加载；
    // 场景加载失败路径的注入兜底与此互不影响，重复调用幂等）
    injectGentleFallback();
  }
  const names = ['campfire', 'gentlesparkle', 'gentlesplash', 'gentlewaterfall', 'windmill'];
  for (const n of names) {
    try {
      const sheet = await api('/data/animations/' + n + '.json');
      anims[n] = sheet;
      const imgName = (sheet.meta?.image || (n + '.png')).split('/').pop();
      if (!animImgs[imgName]) animImgs[imgName] = await loadImage('/assets/spritesheets/' + imgName);
    } catch (e) { /* 动画缺失不影响主地图 */ }
  }
  requestAnimationFrame(renderLoop);
}

function resizeIfNeeded() {
  const wrap = canvas.parentElement;
  const nw = wrap.clientWidth, nh = wrap.clientHeight;
  const nd = Math.min(window.devicePixelRatio || 1, 2);
  if (canvas.width !== Math.round(nw * nd) || canvas.height !== Math.round(nh * nd)) {
    canvas.width = Math.round(nw * nd); canvas.height = Math.round(nh * nd);
    W = nw; H = nh; dpr = nd;
    // 关键：像素风必须关闭平滑，否则放大后糊成一片
    ctx.imageSmoothingEnabled = false;
  }
}

function drawTile(idx, x, y) {
  if (idx < 0 || !tilesetImg) return;
  const sx = (idx % COLS) * S, sy = Math.floor(idx / COLS) * S;
  ctx.drawImage(tilesetImg, sx, sy, S, S, x * S, y * S, S, S);
}

function drawLayers() {
  if (!G) return;
  // gentle.js 的层结构是 [x][y]，不是 [y][x]。原版误当行优先，导致整张地图转置错位。
  for (const layer of [...(G.bgtiles || []), ...(G.objmap || [])]) {
    for (let x = 0; x < layer.length; x++) {
      const col = layer[x];
      for (let y = 0; y < col.length; y++) drawTile(col[y], x, y);
    }
  }
}

function drawAnimated(now) {
  if (!G || !G.animatedsprites) return;
  for (const a of G.animatedsprites) {
    const key = (a.sheet || '').replace('.json', '');
    const sheet = anims[key];
    if (!sheet) continue;
    const img = animImgs[(sheet.meta?.image || '').split('/').pop()];
    if (!img) continue;
    const frames = sheet.animations?.[a.animation] || [];
    if (!frames.length) continue;
    const fr = sheet.frames[frames[Math.floor(now / 166) % frames.length]];
    if (!fr) continue;
    const f = fr.frame;
    // 动画精灵用数据里的绝对像素坐标与原尺寸绘制，左上角锚点，无偏移
    ctx.drawImage(img, f.x, f.y, f.w, f.h, a.x, a.y, a.w, a.h);
  }
}

// ---------- town_json_scene：JSON 驱动实景绘制（正常路径） ----------
// tile 级伪随机微色差：让程序化着色贴近原贴图观感（R1 缓解）
function tileShade(x, y) { return ((x * 73856093) ^ (y * 19349663)) & 3; }
const GROUND_SHADES = ['#c9b78a', '#c2af80', '#cbb896', '#c6b284'];
const WATER_SHADES = ['#3f9ad0', '#3b94c8', '#46a3d8', '#3d99cd'];
const FALL_SHADES = ['#7dd3fc', '#67c8f0', '#8adcf9', '#74ccf5'];
/** 地面程序化着色：按 SceneJson.terrain（RLE 解码网格）逐格绘制。
 *  草地（0）由 renderLoop 底色直接覆盖；其他地面/水面/瀑布带按 class 分层着色。 */
function drawGroundFromScene() {
  if (!sceneTerrain) return;
  const { w, h, cells } = sceneTerrain;
  for (let y = 0; y < h; y++) {
    for (let x = 0; x < w; x++) {
      const c = cells[y * w + x];
      if (c === 0) continue;                     // 草地 = 画布底色
      if (c === 1) ctx.fillStyle = GROUND_SHADES[tileShade(x, y)];
      else if (c === 2) ctx.fillStyle = WATER_SHADES[tileShade(x, y)];
      else ctx.fillStyle = FALL_SHADES[tileShade(x, y)];
      ctx.fillRect(x * S, y * S, S, S);
    }
  }
}
/** 动画精灵通用绘制：按 SceneJson 的 tile 坐标（×32px 换算像素）定位，动画帧表沿用 initMap 加载的精灵表 */
function drawAnimSprite(key, px, py, dw, dh, now) {
  const sheet = anims[key];
  if (!sheet) return false;
  const img = animImgs[(sheet.meta?.image || '').split('/').pop()];
  if (!img) return false;
  const frames = sheet.animations?.pixels_large || [];
  if (!frames.length) return false;
  const fr = sheet.frames[frames[Math.floor(now / 166) % frames.length]];
  if (!fr) return false;
  const f = fr.frame;
  ctx.drawImage(img, f.x, f.y, f.w, f.h, px, py, dw || f.w, dh || f.h);
  return true;
}
/** 场景道具绘制：风车/篝火/瀑布按 props 的 tile 坐标绘制（禁止前端硬编码坐标，spec 5.1.1.2）。
 *  瀑布带按 1×3 瓦片的瀑布精灵逐段平铺；风车/篝火按精灵原尺寸锚定道具瓦片左上角。 */
function drawSceneProps(now) {
  const town = townMap();
  if (!town) return;
  for (const p of (town.props || [])) {
    const px = p.x * S, py = p.y * S;
    if (p.kind === 'windmill') {
      drawAnimSprite('windmill', px, py, 208, 208, now);
    } else if (p.kind === 'campfire') {
      drawAnimSprite('campfire', px, py, S, S, now);
    } else if (p.kind === 'waterfall') {
      const wTiles = Math.max(1, p.w || 1), hTiles = Math.max(1, p.h || 1);
      const segs = Math.max(1, Math.round(hTiles / 3));   // 精灵原生 1×3 瓦片
      const segH = hTiles * S / segs;
      for (let x = 0; x < wTiles; x++)
        for (let k = 0; k < segs; k++)
          drawAnimSprite('gentlewaterfall', px + x * S, py + k * segH, S, segH, now);
    }
  }
}

// ---------- WorldMarkers：摊位、树、房子（Canvas 版）----------
// 五级住宅配置：材质 / 屋顶 / 门窗配色，逐级升级。
// Lv1 茅草棚 → Lv2 木屋 → Lv3 砖房 → Lv4 大宅 → Lv5 庄园
const HOUSE_STYLES = [
  { wall:'#c9ab7c', wallDark:'#8a6f48', roof:'#a58149', roofDark:'#7a5c30', door:'#6b4423' },
  { wall:'#b98a58', wallDark:'#6b4a28', roof:'#2f855a', roofDark:'#225e40', door:'#7a4a24' },
  { wall:'#c0563a', wallDark:'#8a3a26', roof:'#2563a8', roofDark:'#1a4580', door:'#7a4a24' },
  { wall:'#e8e0d0', wallDark:'#b8ad96', roof:'#6b4bb5', roofDark:'#4a3285', door:'#5a3a20' },
  { wall:'#f5ead6', wallDark:'#c9b896', roof:'#c8901f', roofDark:'#8a6210', door:'#4a2f18' },
];
function sentimentColor(s) {
  if (s >= 70) return '#ef4444';
  if (s >= 55) return '#f97316';
  if (s >= 45) return '#eab308';
  if (s >= 30) return '#38bdf8';
  return '#22d3ee';
}

// 精细绘制一级住宅，返回建筑最高点的 y（供标牌定位）。
// 统一控制在约 2×2 瓦片内，避免与相邻建筑叠加。
function drawHouse(cx, base, lv, t) {
  const s = S, px = Math.round;
  const st = HOUSE_STYLES[lv - 1];
  const ink = '#2b1f14';
  const mood = sentimentColor(t.sentiment || 50);
  let topY = base;

  // 通用：地面阴影（约 2×2 足迹）
  ctx.fillStyle = 'rgba(0,0,0,0.22)';
  ctx.beginPath(); ctx.ellipse(cx, base + 2, s * 0.95, s * 0.24, 0, 0, Math.PI * 2); ctx.fill();
  ctx.lineWidth = 1.5; ctx.strokeStyle = ink;

  // 门 / 窗小工具（像素风：硬边 + 十字窗棂）
  const door = (x, w, hh, y) => {
    ctx.fillStyle = st.door;
    ctx.fillRect(px(x), px(y), px(w), px(hh)); ctx.strokeRect(px(x), px(y), px(w), px(hh));
    ctx.fillStyle = '#e8c060'; ctx.fillRect(px(x + w - 4), px(y + hh * 0.55), 2, 2);
  };
  const win = (x, y, w, hh) => {
    ctx.fillStyle = '#93c5fd';
    ctx.fillRect(px(x), px(y), px(w), px(hh)); ctx.strokeRect(px(x), px(y), px(w), px(hh));
    ctx.strokeStyle = '#f8fbff'; ctx.lineWidth = 1;
    ctx.beginPath(); ctx.moveTo(px(x + w/2), px(y)); ctx.lineTo(px(x + w/2), px(y + hh)); ctx.stroke();
    ctx.beginPath(); ctx.moveTo(px(x), px(y + hh/2)); ctx.lineTo(px(x + w), px(y + hh/2)); ctx.stroke();
    ctx.strokeStyle = ink; ctx.lineWidth = 1.5;
  };

  if (lv === 1) {
    // Lv1 茅草棚：矮土坯屋 + 茅草三角顶，无窗
    const w = s * 1.24, h = s * 0.56, left = px(cx - w/2), top = px(base - h);
    ctx.fillStyle = st.wall; ctx.fillRect(left, top, px(w), px(h)); ctx.strokeRect(left, top, px(w), px(h));
    ctx.fillStyle = 'rgba(110,80,45,0.3)';
    ctx.fillRect(left + 3, top + 6, 5, 3); ctx.fillRect(left + px(w) - 12, top + px(h) - 9, 7, 3);
    const rh = s * 0.58;
    ctx.fillStyle = st.roof; ctx.beginPath();
    ctx.moveTo(px(cx - w*0.60), top); ctx.lineTo(px(cx + w*0.60), top);
    ctx.lineTo(px(cx), px(top - rh)); ctx.closePath(); ctx.fill(); ctx.stroke();
    ctx.strokeStyle = st.roofDark; ctx.lineWidth = 1;
    for (let i = 1; i <= 3; i++) {
      const yy = px(top - rh * i/4), half = w * 0.52 * (1 - i/4);
      ctx.beginPath(); ctx.moveTo(px(cx - half), yy); ctx.lineTo(px(cx + half), yy); ctx.stroke();
    }
    ctx.strokeStyle = ink; ctx.lineWidth = 1.5;
    door(cx - s*0.13, s*0.26, h*0.82, base - h*0.82);
    topY = px(top - rh);

  } else if (lv === 2) {
    // Lv2 木屋：原木横纹墙 + 绿瓦顶 + 烟囱 + 一扇窗
    const w = s * 1.48, h = s * 0.70, left = px(cx - w/2), top = px(base - h);
    ctx.fillStyle = st.wall; ctx.fillRect(left, top, px(w), px(h)); ctx.strokeRect(left, top, px(w), px(h));
    ctx.strokeStyle = st.wallDark; ctx.lineWidth = 1;
    for (let i = 1; i <= 3; i++) { const yy = px(top + h*i/4); ctx.beginPath(); ctx.moveTo(left+1, yy); ctx.lineTo(left+px(w)-1, yy); ctx.stroke(); }
    ctx.strokeStyle = ink; ctx.lineWidth = 1.5;
    const rh = s * 0.56;
    ctx.fillStyle = st.roof; ctx.beginPath();
    ctx.moveTo(px(cx - w*0.56), top); ctx.lineTo(px(cx + w*0.56), top);
    ctx.lineTo(px(cx), px(top - rh)); ctx.closePath(); ctx.fill(); ctx.stroke();
    ctx.fillStyle = st.roofDark; ctx.fillRect(px(cx - w*0.56), top, px(w*1.12), 3);
    ctx.fillStyle = '#7a6a58'; ctx.fillRect(px(cx + w*0.20), px(top - rh + 2), px(s*0.17), px(s*0.28));
    ctx.strokeRect(px(cx + w*0.20), px(top - rh + 2), px(s*0.17), px(s*0.28));
    door(cx - s*0.13, s*0.26, h*0.78, base - h*0.78);
    win(cx + s*0.16, base - h*0.66, s*0.24, h*0.32);
    topY = px(top - rh);

  } else if (lv === 3) {
    // Lv3 砖房：红砖墙 + 蓝瓦顶（放射瓦纹）+ 烟囱炊烟 + 双窗 + 门廊
    const w = s * 1.68, h = s * 0.86, left = px(cx - w/2), top = px(base - h);
    ctx.fillStyle = st.wall; ctx.fillRect(left, top, px(w), px(h)); ctx.strokeRect(left, top, px(w), px(h));
    ctx.strokeStyle = st.wallDark; ctx.lineWidth = 1;
    for (let row = 1; row < 4; row++) {
      const yy = px(top + h*row/4); ctx.beginPath(); ctx.moveTo(left+1, yy); ctx.lineTo(left+px(w)-1, yy); ctx.stroke();
      const off = (row % 2) * 8;
      for (let xx = left + 6 + off; xx < left + px(w) - 4; xx += 14) { ctx.beginPath(); ctx.moveTo(xx, yy-1); ctx.lineTo(xx, yy-6); ctx.stroke(); }
    }
    ctx.strokeStyle = ink; ctx.lineWidth = 1.5;
    const rh = s * 0.62;
    ctx.fillStyle = st.roof; ctx.beginPath();
    ctx.moveTo(px(cx - w*0.57), top); ctx.lineTo(px(cx + w*0.57), top);
    ctx.lineTo(px(cx), px(top - rh)); ctx.closePath(); ctx.fill(); ctx.stroke();
    ctx.strokeStyle = st.roofDark; ctx.lineWidth = 1;
    for (let i = -2; i <= 2; i++) { ctx.beginPath(); ctx.moveTo(px(cx), px(top - rh)); ctx.lineTo(px(cx + i*w*0.22), top); ctx.stroke(); }
    const chX = px(cx + w*0.20), chY = px(top - rh + 4);
    ctx.strokeStyle = ink; ctx.lineWidth = 1.5;
    ctx.fillStyle = '#8a6a52'; ctx.fillRect(chX, chY, px(s*0.18), px(s*0.30)); ctx.strokeRect(chX, chY, px(s*0.18), px(s*0.30));
    ctx.fillStyle = 'rgba(225,225,225,0.5)';
    ctx.beginPath(); ctx.arc(chX + s*0.09, chY - 4, 3, 0, Math.PI*2); ctx.fill();
    ctx.beginPath(); ctx.arc(chX + s*0.14, chY - 9, 4, 0, Math.PI*2); ctx.fill();
    ctx.fillStyle = '#b8a888'; ctx.fillRect(px(cx - s*0.24), px(base - 2), px(s*0.48), 4);
    door(cx - s*0.13, s*0.26, h*0.74, base - h*0.74);
    win(cx - w*0.32, base - h*0.66, s*0.22, h*0.30);
    win(cx + w*0.10, base - h*0.66, s*0.22, h*0.30);
    topY = px(top - rh);

  } else if (lv === 4) {
    // Lv4 大宅：两层米白墙（腰线）+ 紫瓦顶 + 中央老虎窗 + 双烟囱 + 四窗 + 台阶
    const w = s * 1.86, h = s * 1.02, left = px(cx - w/2), top = px(base - h);
    ctx.fillStyle = st.wall; ctx.fillRect(left, top, px(w), px(h)); ctx.strokeRect(left, top, px(w), px(h));
    ctx.strokeStyle = st.wallDark; ctx.lineWidth = 2;
    ctx.beginPath(); ctx.moveTo(left, px(top + h*0.5)); ctx.lineTo(left + px(w), px(top + h*0.5)); ctx.stroke();
    ctx.strokeStyle = ink; ctx.lineWidth = 1.5;
    const rh = s * 0.56;
    ctx.fillStyle = st.roof; ctx.beginPath();
    ctx.moveTo(px(cx - w*0.56), top); ctx.lineTo(px(cx + w*0.56), top);
    ctx.lineTo(px(cx), px(top - rh)); ctx.closePath(); ctx.fill(); ctx.stroke();
    // 老虎窗
    const dw = s * 0.42;
    ctx.fillStyle = st.wall; ctx.fillRect(px(cx - dw/2), px(top - rh*0.72), px(dw), px(rh*0.6));
    ctx.strokeRect(px(cx - dw/2), px(top - rh*0.72), px(dw), px(rh*0.6));
    ctx.fillStyle = st.roofDark; ctx.beginPath();
    ctx.moveTo(px(cx - dw*0.7), px(top - rh*0.72)); ctx.lineTo(px(cx + dw*0.7), px(top - rh*0.72));
    ctx.lineTo(px(cx), px(top - rh*1.25)); ctx.closePath(); ctx.fill(); ctx.stroke();
    win(cx - dw*0.22, top - rh*0.62, dw*0.44, rh*0.34);
    // 双烟囱
    ctx.fillStyle = '#7a6a58';
    [cx - w*0.30, cx + w*0.26].forEach(chx => {
      ctx.fillRect(px(chx), px(top - rh + 3), px(s*0.15), px(s*0.26)); ctx.strokeRect(px(chx), px(top - rh + 3), px(s*0.15), px(s*0.26));
    });
    win(cx - w*0.30, top + h*0.12, s*0.24, h*0.24);
    win(cx + w*0.06, top + h*0.12, s*0.24, h*0.24);
    win(cx - w*0.32, base - h*0.42, s*0.22, h*0.26);
    win(cx + w*0.10, base - h*0.42, s*0.22, h*0.26);
    ctx.fillStyle = '#c4b494'; ctx.fillRect(px(cx - s*0.26), px(base - 3), px(s*0.52), 5);
    door(cx - s*0.12, s*0.24, h*0.40, base - h*0.40);
    topY = px(top - rh*1.25);

  } else {
    // Lv5 庄园：三层象牙墙 + 金瓦重檐 + 左右塔楼尖顶 + 旗杆 + 多窗 + 宽台阶 + 花园
    const w = s * 2.0, h = s * 1.12, left = px(cx - w/2), top = px(base - h);
    ctx.fillStyle = st.wall; ctx.fillRect(left, top, px(w), px(h)); ctx.strokeRect(left, top, px(w), px(h));
    ctx.strokeStyle = st.wallDark; ctx.lineWidth = 1.5;
    [h*0.34, h*0.67].forEach(f => { ctx.beginPath(); ctx.moveTo(left, px(top + h*f)); ctx.lineTo(left + px(w), px(top + h*f)); ctx.stroke(); });
    ctx.strokeStyle = ink; ctx.lineWidth = 1.5;
    const rh = s * 0.54;
    ctx.fillStyle = st.roof; ctx.beginPath();
    ctx.moveTo(px(cx - w*0.55), top); ctx.lineTo(px(cx + w*0.55), top);
    ctx.lineTo(px(cx), px(top - rh)); ctx.closePath(); ctx.fill(); ctx.stroke();
    // 左右塔楼（高于主屋顶）
    const tw = s * 0.42;
    [-1, 1].forEach(side => {
      const tx = cx + side * w * 0.34;
      ctx.fillStyle = st.wall; ctx.fillRect(px(tx - tw/2), px(top - h*0.22), px(tw), px(h*0.30));
      ctx.strokeRect(px(tx - tw/2), px(top - h*0.22), px(tw), px(h*0.30));
      ctx.fillStyle = st.roofDark; ctx.beginPath();
      ctx.moveTo(px(tx - tw*0.7), px(top - h*0.22)); ctx.lineTo(px(tx + tw*0.7), px(top - h*0.22));
      ctx.lineTo(px(tx), px(top - h*0.22 - rh*0.8)); ctx.closePath(); ctx.fill(); ctx.stroke();
      win(tx - tw*0.16, top - h*0.14, tw*0.32, h*0.16);
    });
    // 旗杆 + 红旗
    ctx.strokeStyle = '#8a7350'; ctx.lineWidth = 1.5;
    ctx.beginPath(); ctx.moveTo(px(cx), px(top - rh)); ctx.lineTo(px(cx), px(top - rh - s*0.42)); ctx.stroke();
    ctx.fillStyle = '#dc2626'; ctx.beginPath();
    ctx.moveTo(px(cx), px(top - rh - s*0.42)); ctx.lineTo(px(cx + s*0.28), px(top - rh - s*0.34));
    ctx.lineTo(px(cx), px(top - rh - s*0.26)); ctx.closePath(); ctx.fill();
    for (let r = 0; r < 2; r++) {
      const yy = top + h*(0.06 + r*0.34);
      win(cx - w*0.34, yy, s*0.20, h*0.20);
      win(cx + w*0.14, yy, s*0.20, h*0.20);
    }
    win(cx - w*0.40, base - h*0.28, s*0.18, h*0.20);
    win(cx + w*0.22, base - h*0.28, s*0.18, h*0.20);
    ctx.fillStyle = '#d8c8a8'; ctx.fillRect(px(cx - s*0.30), px(base - 4), px(s*0.60), 6);
    door(cx - s*0.14, s*0.28, h*0.30, base - h*0.30);
    // 花园绿篱
    ctx.fillStyle = '#4d7c3a';
    [-1, 1].forEach(side => { ctx.fillRect(px(cx + side*w*0.44 - s*0.10), px(base - s*0.16), px(s*0.20), px(s*0.16)); });
    topY = px(top - rh - s*0.42);
  }

  // 情绪指示灯（屋顶右上方）
  ctx.fillStyle = mood; ctx.beginPath(); ctx.arc(cx + s*0.30, topY + s*0.14, 4, 0, Math.PI*2); ctx.fill();
  ctx.strokeStyle = ink; ctx.lineWidth = 1; ctx.stroke();
  return topY;
}
function drawMarkers() {
  if (!state || !state.market) return;
  const town = townMap();
  const plaza = town?.plaza || state.market.plaza || { x: 16, y: 12 };
  const plazaX = plaza.x * S + S / 2, plazaY = plaza.y * S + S / 2;
  const traders = state.traders || [];
  const homes = traders.map(t => {
    const h = homeOf(t);
    return { t, x: h.x * S + S / 2, y: h.y * S + S / 2 };
  });

  // 不画道路、中央广场与摊位：镇中心只有树，其余保留草地
  // 树坐标由后端生成并随存档持久化（含对住宅的让位），与寻路障碍完全同一份数据
  const drawTree = (x, y, scale) => {
    ctx.fillStyle = '#5b3a1a'; ctx.fillRect(x - 1.5 * scale, y, 3 * scale, 7 * scale);
    ctx.fillStyle = '#166534'; ctx.beginPath(); ctx.arc(x, y - 2 * scale, 7 * scale, 0, Math.PI * 2); ctx.fill();
    ctx.fillStyle = 'rgba(34,197,94,0.85)';
    ctx.beginPath(); ctx.arc(x - 2.5 * scale, y - 5 * scale, 4.5 * scale, 0, Math.PI * 2); ctx.fill();
  };
  for (const t of (town?.trees || [])) {
    drawTree(t.x * S + S / 2, t.y * S + S / 2, 0.9);
  }

  // 房子 / 帐篷：按 house_level 动态绘制，五级造型/材质/配色/门窗各不相同。
  // 建筑占 2×2 瓦片（人物只有 1 格）。
  for (const { t, x, y } of homes) {
    const homeless = t.house_level <= 0;
    const s = S, cx = x, base = y + s * 0.6;
    let topY;
    if (homeless) {
      // 流浪：破帐篷（约 2 格）+ 一堆篝火
      ctx.fillStyle = 'rgba(0,0,0,0.22)';
      ctx.beginPath(); ctx.ellipse(cx, base + 2, s * 0.95, s * 0.24, 0, 0, Math.PI * 2); ctx.fill();
      ctx.strokeStyle = '#1c1917'; ctx.lineWidth = 2; ctx.fillStyle = '#78716c';
      ctx.beginPath();
      ctx.moveTo(Math.round(cx - s * 1.0), base); ctx.lineTo(Math.round(cx + s * 1.0), base);
      ctx.lineTo(Math.round(cx), Math.round(base - s * 1.05)); ctx.closePath(); ctx.fill(); ctx.stroke();
      ctx.fillStyle = '#1c1917'; ctx.fillRect(Math.round(cx - s*0.16), Math.round(base - s*0.44), Math.round(s*0.32), Math.round(s*0.44));
      ctx.fillStyle = '#f97316'; ctx.beginPath(); ctx.arc(Math.round(cx + s*1.0), base - 4, 4, 0, Math.PI * 2); ctx.fill();
      topY = Math.round(base - s * 1.05);
    } else {
      topY = drawHouse(cx, base, Math.max(1, Math.min(5, t.house_level || 1)), t);
    }
    // 住宅标牌（跟随建筑最高点，避免被屋顶/塔楼遮挡）
    const label = t.nanny_of ? `${t.name} 保姆` : homeless
      ? `${t.name} 露宿${t.homeless_days || 0}天` : `${t.name} Lv${t.house_level}`;
    const labelY = homeless ? topY - 4 : topY - 6;
    ctx.font = '11px sans-serif'; ctx.textAlign = 'center';
    ctx.lineWidth = 3; ctx.strokeStyle = '#1c1917'; ctx.fillStyle = '#ffffff';
    ctx.strokeText(label, x, labelY); ctx.fillText(label, x, labelY);
  }

  // 镇名标牌
  ctx.font = 'bold 15px sans-serif'; ctx.textAlign = 'center';
  ctx.lineWidth = 4; ctx.fillStyle = '#fcd34d';
  ctx.strokeText('穿越牛熊镇', plazaX, plazaY + S * 2.4); ctx.fillText('穿越牛熊镇', plazaX, plazaY + S * 2.4);
}

function drawPeople(now) {
  hitRegions = [];
  if (!state || !folkImg) return;
  const traders = state.traders || [];
  // 按 y 排序，保证前后遮挡
  const sorted = traders.map((t, i) => {
    const a = agents.get(t.id) || { x:homeOf(t).x, y:homeOf(t).y, dir:'down', status:'idle' };
    return {t, i, x:a.x, y:a.y, a};
  }).sort((a, b) => a.y - b.y);
  const dirs = ['down', 'left', 'right', 'up'];
  for (const {t, i, x, y, a} of sorted) {
    const frames = FOLK[i + 1] || FOLK[1];
    const px = x * S + S / 2;
    const py = y * S + S / 2;
    if (frames) {
      const dir = a.dir || dirs[(Math.round(x + y) + i) % 4];
      const seq = frames.animations?.[dir] || [];
      if (seq.length) {
        const fr = frames.frames[seq[Math.floor(now / (a.status==='walking'?130:320) + i) % seq.length]];
        if (fr) ctx.drawImage(folkImg, fr.frame.x, fr.frame.y, fr.frame.w, fr.frame.h,
          px - fr.frame.w / 2, py - fr.frame.h / 2, fr.frame.w, fr.frame.h);
      }
    }
    hitRegions.push({ i, x: px, y: py, r: S * 0.75 });
    // 名字（原像素字体仅覆盖英文数字，中文用系统字体）
    ctx.font = '10px sans-serif'; ctx.textAlign = 'center';
    const label = t.isPlayer ? `★${t.name}` : t.name;
    const tw = ctx.measureText(label).width + 6;
    ctx.fillStyle = 'rgba(255,250,240,0.92)';
    ctx.fillRect(px - tw / 2, py + S / 2 - 2, tw, 13);
    ctx.strokeStyle = '#6b4f2a'; ctx.lineWidth = 1;
    ctx.strokeRect(px - tw / 2, py + S / 2 - 2, tw, 13);
    ctx.fillStyle = '#3b2b1a'; ctx.fillText(label, px, py + S / 2 + 8);
  }
}

function drawBubbles(now) {
  // 只在对话过程中显示气泡；买卖等状态提示不再显示（点人物看详情即可）。
  // 逐字显示：6 字/秒，按经过时间截取文本；支持换行展示完整对话。
  const bubbles = [];
  for (const t of (state?.traders || [])) {
    const a = agents.get(t.id);
    if (!a?.speech) continue;
    const elapsed = Math.max(0, now - (a.speechStart || now)) / 1000;
    const count = Math.min(a.speech.length, Math.floor(elapsed * TYPE_CPS));
    if (count <= 0) continue;
    bubbles.push({ x:a.x, y:a.y, text:a.speech.slice(0, count) });
  }
  ctx.font = '10px sans-serif'; ctx.textAlign = 'center';
  const maxW = 150;
  for (const s of bubbles.slice(0, 8)) {
    if (!s.text) continue;
    // 按像素宽度折行，算出全部可见文本的行数组
    const lines = [];
    let line = '';
    for (const ch of s.text) {
      if (ctx.measureText(line + ch).width > maxW && line) { lines.push(line); line = ch; }
      else line += ch;
    }
    if (line) lines.push(line);
    const px = s.x * S + S / 2;
    const tw = Math.min(maxW, Math.max(...lines.map(l => ctx.measureText(l).width))) + 10;
    const lh = 13, boxH = lines.length * lh + 5;
    const py = s.y * S - S / 2 - 18 - (lines.length - 1) * lh; // 多行时整体上移，脚底仍贴人物
    ctx.fillStyle = '#fffdf5'; ctx.fillRect(px - tw / 2, py - lh, tw, boxH);
    ctx.strokeStyle = '#6b4f2a'; ctx.lineWidth = 1.2; ctx.strokeRect(px - tw / 2, py - lh, tw, boxH);
    ctx.fillStyle = '#3b2b1a';
    lines.forEach((ln, i) => ctx.fillText(ln, px, py - (lines.length - 1 - i) * lh - 3));
  }
}

// 寻路虚线：给正在行走的 agent 画一条灰色细虚线，标出剩余路径；到达即消失。
function drawPaths() {
  if (!agents.size) return;
  ctx.save();
  ctx.setLineDash([4, 4]);
  ctx.strokeStyle = 'rgba(90,90,90,0.78)';
  ctx.lineWidth = 1.2 / Math.max(cam.zoom, 0.55);  // 缩放时保持视觉上的细线
  for (const a of agents.values()) {
    if (a.status !== 'walking' || !a.path.length) continue;
    ctx.beginPath();
    ctx.moveTo(a.x * S + S / 2, a.y * S + S / 2);
    for (const p of a.path) ctx.lineTo(p.x * S + S / 2, p.y * S + S / 2);
    ctx.stroke();
  }
  ctx.restore();
}

function renderLoop(now) {
  const dtMs = lastFrame ? now - lastFrame : 16;
  lastFrame = now;
  updateAgents(dtMs, now);
  resizeIfNeeded();
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  ctx.imageSmoothingEnabled = false;
  ctx.fillStyle = '#9dc96a'; ctx.fillRect(0, 0, W, H);
  ctx.setTransform(dpr * cam.zoom, 0, 0, dpr * cam.zoom,
    W / 2 - cam.x * cam.zoom, H / 2 - cam.y * cam.zoom);
  ctx.imageSmoothingEnabled = false;
  // 渲染风格分支（设置可选）：像素 = 经典 gentle.js 贴图层（drawLayers 内部 G 判空短路，
  // 注入完成前贴图未就绪时不画底图，保持草地底色不闪白）；简约（默认）= JSON 驱动绘制；
  // 简约但 scene 未就绪时同样降级到 gentle.js 层（既有降级路径）
  if (renderStyle === 'pixel') { drawLayers(); drawAnimated(now); }
  else if (sceneReady && sceneTerrain) { drawGroundFromScene(); drawSceneProps(now); }
  else { drawLayers(); drawAnimated(now); }
  drawMarkers();
  drawPaths();
  drawPeople(now);
  drawBubbles(now);
  requestAnimationFrame(renderLoop);
}

// 相机交互
(function bindCamera() {
  const wrap = $('.town-wrap');
  wrap.addEventListener('mousedown', (e) => {
    dragging = true; dragStart = {x: e.clientX, y: e.clientY}; dragCam = {...cam};
    wrap.classList.add('dragging');
  });
  window.addEventListener('mousemove', (e) => {
    if (!dragging) return;
    cam.x = dragCam.x - (e.clientX - dragStart.x) / cam.zoom;
    cam.y = dragCam.y - (e.clientY - dragStart.y) / cam.zoom;
  });
  window.addEventListener('mouseup', () => { dragging = false; wrap.classList.remove('dragging'); });
  canvas.addEventListener('wheel', (e) => {
    e.preventDefault();
    cam.zoom = clamp(cam.zoom * (e.deltaY < 0 ? 1.12 : 0.89), 0.55, 4);
  }, {passive: false});
  canvas.addEventListener('click', (e) => {
    if (dragging || Math.abs(e.clientX - dragStart?.x) > 3) return;
    const rect = canvas.getBoundingClientRect();
    const wx = (e.clientX - rect.left - W / 2) / cam.zoom + cam.x;
    const wy = (e.clientY - rect.top - H / 2) / cam.zoom + cam.y;
    for (const h of hitRegions) {
      if (Math.hypot(wx - h.x, wy - h.y) < h.r) { openTrader(h.i); break; }
    }
  });
})();

// ---------- 小镇实景全屏模式 ----------
// 用 CSS 覆盖层占满视口（不依赖浏览器 Fullscreen API，预览面板内同样可用）。
// Canvas 尺寸由 .town-wrap 的 clientWidth/Height 驱动，全屏后 resizeIfNeeded 自动适配，
// 相机按 W/2、H/2 自动居中；z-index 低于详情弹窗，点击居民仍可查看。
(function bindFullscreen() {
  const panel = $('.town-panel');
  const btn = $('#btnFullscreen');
  if (!panel || !btn) return;
  const refreshBtn = () => {
    const on = panel.classList.contains('fullscreen');
    btn.innerHTML = I(on ? 'exitFullscreen' : 'fullscreen');
    btn.removeAttribute('data-ic');
    btn.title = on ? '退出全屏' : '全屏展示小镇实景';
    btn.setAttribute('aria-label', btn.title);
  };
  const setOn = (on) => {
    panel.classList.toggle('fullscreen', on);
    document.body.classList.toggle('town-fullscreen', on);
    refreshBtn();
    resizeIfNeeded();
  };
  btn.onclick = () => setOn(!panel.classList.contains('fullscreen'));
  document.addEventListener('keydown', (e) => {
    if (e.key === 'Escape' && panel.classList.contains('fullscreen')) setOn(false);
  });
  refreshBtn();
  window.toggleTownFullscreen = () => setOn(!panel.classList.contains('fullscreen'));
})();

function drawTown() {
  // 气泡由 agent 实时驱动（见 drawBubbles），此处无需再生成静态 speechData
}

// ---------- 指数走势图（综合指数 / 商品指数可切换）----------
let selectedIndex = -1; // -1 = 综合指数，0~9 = 商品索引
function indexTabs() {
  const tabs = [{i:-1, name:'综合指数', short:'综指'}];
  (data?.commodities || []).forEach((c, i) => tabs.push({i, name:c.name, short:c.short || c.name}));
  return tabs;
}
// ---------- 历史行情按需拉取（增量传输增强版） ----------
// 点击切换序列标签后再拉取对应行情（不再 3-tick 全量推送全部品种）：
// 后端 /api/history?series=idx|<品种id>&limit=200 返回紧凑 [{d,v}]（~4KB，对比旧全量 ~140KB）；
// 切换即拉、缓存按序列键隔离，3-tick 只刷新当前显示序列。
function currentIndexKey() {
  return selectedIndex < 0 ? 'idx' : (data?.commodities?.[selectedIndex]?.id || 'idx');
}
// ---------- 行情图表双模式（分时/日K线，localStorage 偏好） ----------
let chartMode = localStorage.getItem('town.chartMode') === 'daily' ? 'daily' : 'tick';
function setChartMode(m) {
  chartMode = m === 'daily' ? 'daily' : 'tick';
  try { localStorage.setItem('town.chartMode', chartMode); } catch (e) {}
  const btn = $('#btnChartMode');
  if (btn) btn.textContent = chartMode === 'tick' ? '日K' : '分时';   // 显示可切换到的目标
  loadHistoryFor(currentIndexKey());
}
// 日K线聚合（前端版）：回放路径用——replay.frames 截至回放位按 day 聚合 OHLC
function aggregateDaily(frames, pick) {
  const bars = [];
  for (const fr of frames) {
    const v = pick(fr);
    if (!Number.isFinite(v)) continue;
    const last = bars[bars.length - 1];
    if (last && last.d === fr.day) { last.h = Math.max(last.h, v); last.l = Math.min(last.l, v); last.c = v; }
    else bars.push({ d: fr.day, o: v, h: v, l: v, c: v });
  }
  return bars;
}
async function loadHistoryFor(key, signal) {
  try {
    // 分时：200 个 tick 点（≈3.3 天）；日K：5000 条快照聚合 ≈83 根日K（后端 clamp 上限）
    const limit = chartMode === 'daily' ? 5000 : 200;
    const r = await api(`/api/history?limit=${limit}&series=${encodeURIComponent(key)}&mode=${chartMode}`, { signal });
    if (replay.active) return;                    // 回放期间不覆盖（drawIndexChart 走回放分支）
    histCache[`${key}:${chartMode}`] = Array.isArray(r) ? r : [];
    if (key === currentIndexKey()) drawIndexChart();
  } catch (e) { console.warn('历史行情加载失败（' + key + '）', e); }
}

function drawIndexTabs() {
  const box = $('#indexTabs');
  if (!box) return;
  if (selectedIndex < -1 || selectedIndex >= (data?.commodities || []).length) selectedIndex = -1;
  box.innerHTML = indexTabs().map(t =>
    `<button class="idx-tab ${t.i===selectedIndex?'active':''}" data-idx="${t.i}" title="${esc(t.name)}">${esc(t.short)}</button>`
  ).join('');
  box.querySelectorAll('.idx-tab').forEach(b => {
    b.onclick = () => { selectedIndex = parseInt(b.dataset.idx, 10); drawIndexTabs(); drawIndexChart(); loadHistoryFor(currentIndexKey()); };
  });
}
function drawIndexChart() {
  const svg = $('#indexChart svg');
  if (!svg) return;
  svg.innerHTML = '';
  // 行情图表双模式（分时/日K线）：live 读 histCache 双键缓存（key:mode）；
  // 回放直接从 replay.frames 构造（分时逐 tick / 日K按 day 聚合截至回放位），无需网络
  const key = currentIndexKey();
  const Hh = 120, Ww = 600;
  const pickSnap = h => selectedIndex < 0 ? h.index : (h.prices?.[selectedIndex] ?? NaN);
  let pts = null, bars = null, min = Infinity, max = -Infinity;
  if (replay.active) {
    const frames = replay.frames.slice(Math.max(0, replay.pos - (chartMode === 'daily' ? 5000 : 200)), replay.pos + 1);
    if (chartMode === 'daily') bars = aggregateDaily(frames, pickSnap);
    else pts = frames.map(pickSnap).filter(v => Number.isFinite(v));
  } else if (chartMode === 'daily') {
    bars = histCache[`${key}:daily`] || [];
  } else {
    pts = (histCache[`${key}:tick`] || []).map(h => h.v).filter(v => Number.isFinite(v));
  }
  if (bars) {
    for (const b of bars) {
      if (!Number.isFinite(b.l) || !Number.isFinite(b.h)) continue;
      min = Math.min(min, b.l); max = Math.max(max, b.h);
    }
  } else {
    for (const v of pts) { min = Math.min(min, v); max = Math.max(max, v); }
  }
  const empty = (chartMode === 'daily') ? bars.length < 1 : pts.length < 2;
  if (empty || !Number.isFinite(min) || !Number.isFinite(max)) {
    el('text', {x:300, y:60, 'text-anchor':'middle', 'font-size':'12', fill:'#8a7355'}, svg).textContent = '等待行情数据…';
    return;
  }
  const span = (max - min) || 1;
  const yOf = v => Hh - 8 - (v - min) / span * (Hh - 16);
  for (let i = 1; i < 4; i++) el('line', {x1:0, y1:Hh*i/4, x2:Ww, y2:Hh*i/4, stroke:'#e8dcc2'}, svg);
  const tab = indexTabs().find(t => t.i === selectedIndex);
  const label = tab ? tab.name : '综合指数';
  if (chartMode === 'daily') {
    // 日K蜡烛：红涨（收≥开）#c2620a / 绿跌 #1a9850；影线（高→低）+ 实体（开→收）
    const step = Ww / bars.length;
    const bodyW = Math.max(1.5, Math.min(step * 0.55, 14));
    bars.forEach((b, i) => {
      if (!Number.isFinite(b.l) || !Number.isFinite(b.h)) return;
      const xc = (i + 0.5) * step;
      const color = b.c >= b.o ? '#c2620a' : '#1a9850';
      el('line', {x1:xc, y1:yOf(b.h), x2:xc, y2:yOf(b.l), stroke:color, 'stroke-width':1}, svg);
      const yTop = yOf(Math.max(b.o, b.c)), yBot = yOf(Math.min(b.o, b.c));
      el('rect', {x:xc - bodyW/2, y:yTop, width:bodyW, height:Math.max(1, yBot - yTop), fill:color}, svg);
    });
  } else {
    const color = selectedIndex < 0 ? '#a14806' : '#1d6fa8';
    const fill = selectedIndex < 0 ? '#c2620a' : '#2f8fc4';
    const path = pts.map((p, i) => `${i?'L':'M'}${(i/(pts.length-1)*Ww).toFixed(1)},${yOf(p).toFixed(1)}`).join(' ');
    const area = path + ` L${Ww},${Hh} L0,${Hh} Z`;
    const grad = el('linearGradient', {id:'ich', x1:'0', y1:'0', x2:'0', y2:'1'}, el('defs', {}, svg));
    el('stop', {offset:'0%', 'stop-color':fill, 'stop-opacity':'0.3'}, grad);
    el('stop', {offset:'100%', 'stop-color':fill, 'stop-opacity':'0'}, grad);
    el('path', {d:area, fill:'url(#ich)'}, svg);
    el('path', {d:path, fill:'none', stroke:color, 'stroke-width':'2'}, svg);
  }
  const lastVal = chartMode === 'daily' ? (bars[bars.length-1]?.c ?? min) : (pts[pts.length-1] ?? min);
  el('text', {x:8, y:16, 'font-size':'12', fill:'#6b4f2a', 'font-weight':'bold'}, svg).textContent =
    `${label}${chartMode === 'daily' ? '（日K）' : ''}  ${Math.round(lastVal).toLocaleString()}`;
}

// ---------- 价格表 ----------
function drawPrices() {
  const box = $('#priceTable');
  if (!box || !summary) return;
  const ccs = data?.commodities || [];
  const prices = summary.prices || [], basis = summary.basis || [], hist = summary.priceHistory || [];
  box.innerHTML = ccs.map((c, i) => {
    const h = hist[i] || [];
    const prev = h.length > 1 ? h[h.length-2] : c.base_price;
    const chg = (prices[i] - prev) / prev;
    const b = basis[i] || 0;
    const spot = prices[i] * (1 + b);
    // 基差可为负（丰收/抛储 → 现货贴水），旧写法固定 "+" 前缀会显示成 "+-5.0%"
    const bTitle = b >= 0 ? '基差：现货升水（现货贵于期货）' : '基差：现货贴水（现货便宜于期货）';
    return `<div class="price-row ${i===selectedIndex?'active':''}" data-idx="${i}" title="点击切换上方行情"><span class="ico">${I(c.id)}</span><span class="name" title="现货 ¥${Math.round(spot)}">${c.short}</span>
      <span class="px">${Math.round(prices[i]).toLocaleString()}</span>
      <span class="chg ${cls(chg)}">${pct(chg)}</span>
      <span class="chg ${cls(b)}" title="${bTitle}">${pct(b)}</span></div>`;
  }).join('');
  box.querySelectorAll('.price-row').forEach(row => {
    row.onclick = () => { selectedIndex = parseInt(row.dataset.idx, 10); drawIndexTabs(); drawIndexChart(); drawPrices(); loadHistoryFor(currentIndexKey()); };
  });
}

// ---------- 机制状态条 ----------
function drawMechanics() {
  const box = $('#mechanicsBar');
  if (!box || !summary) return;
  const st = summary.stability;
  const stName = st === 'tight' ? '收紧' : st === 'loose' ? '宽松' : '常规';
  const stCls = st === 'tight' ? 'tight' : st === 'loose' ? 'loose' : '';
  const mi = summary.makerInventory || [];
  const inv = mi.reduce((a, b) => a + Math.abs(b || 0), 0);
  // 优先用后端合成值（含事件 + 稳定档位）；回放帧没有该字段时才退回按事件累加
  const feeDelta = Number.isFinite(summary.feeAdjustment)
    ? summary.feeAdjustment
    : (summary.activeEvents || []).reduce((a, e) => a + (e.fee_delta || 0), 0);
  const risk = summary.riskAppetite, margin = summary.marginFactor;
  const riskChip = Number.isFinite(risk)
    ? `<span class="mech">${I('card')} 风险偏好 <b>${risk.toFixed(2)}</b> · 抵押系数 <b>${(margin || 1).toFixed(2)}</b></span>`
    : '';
  // 节奏：只有真人玩家加入游戏才按实时 60 秒/tick；否则 1 秒/tick 快进
  const live = summary.playerJoined === true;
  const tickSec = Math.max(1, Math.round((summary.tickMs || 60000) / 1000));
  const rhythm = live
    ? `玩家在局 · 实时 <b>${tickSec} 秒/tick</b> · 约 ${tickSec} 分钟/交易日`
    : `无玩家 · ${aiCount()} 位 AI 自动交易 · <b>${tickSec} 秒/tick</b> · 约 ${Math.max(1, Math.round(tickSec))} 分钟/交易日`;
  // 5.16-7：双补贴窗口各自独立展示（发放期剩余 X 天 / 已结束），派生值由后端计算
  const subLeft = summary.subsidyDaysLeft, hSubLeft = summary.housingSubsidyDaysLeft;
  const subChip = Number.isFinite(subLeft)
    ? `<span class="mech">${I('coin')} 固定补贴发放期 <b>${subLeft > 0 ? `剩余 ${subLeft} 天` : '已结束'}</b></span>` : '';
  const hSubChip = Number.isFinite(hSubLeft)
    ? `<span class="mech">${I('home')} 住房补贴发放期 <b>${hSubLeft > 0 ? `剩余 ${hSubLeft} 天` : '已结束'}</b></span>` : '';
  // 5.18-10a：事件偏置档位与稳定档位同区展示（只展示档位/乘数，不展示种子与单次抽取预判）
  const biasStage = summary.eventBiasStage || '';
  const biasName = biasStage === 'double' ? '双发期' : biasStage === 'single_stop' ? '单停期'
    : biasStage === 'half' ? '双停期' : biasStage === 'gated' ? '校准中' : '';
  const bias = Number(summary.eventBias);
  const biasChip = biasName
    ? `<span class="mech">${I('event')} 事件倾向 <b>${biasName} ×${bias.toFixed(2)}</b></span>` : '';
  // 经济脉搏（专项 I 三向分解）：当期累计 交易净流/消费/转移 + 经济净流；再平衡降费档位
  const eco = economy && economy.current ? economy.current : null;
  const ecoChip = eco ? `<span class="mech">${I('chart')} 经济脉搏 交易<b class="${eco.trading >= 0 ? 'up' : 'down'}">¥${fmt(eco.trading)}</b> · 消费 <b>¥${fmt(eco.consumption)}</b> · 补贴 <b>¥${fmt(eco.subsidy)}</b> · 净流<b class="${eco.net >= 0 ? 'up' : 'down'}">¥${fmt(eco.net)}</b></span>` : '';
  const reb = economy ? Number(economy.rebalanceFeeDelta) : NaN;
  const rebChip = Number.isFinite(reb) && reb !== 0
    ? `<span class="mech">${I('scale')} 再平衡降费 <b>${(reb * 100).toFixed(2)}pp</b></span>` : '';
  box.innerHTML = `
    <span class="mech ${live ? 'live' : 'idle'}">${I('normal')} 节奏 ${rhythm}</span>
    <span class="mech ${stCls}">${I(st)} 稳定档位 <b>${stName}</b> · ${summary.stabilityDays || 0} 天</span>
    ${biasChip}
    ${subChip}
    ${hSubChip}
    <span class="mech">${I('chart')} 今日成交 <b>¥${fmt(summary.volume || 0)}</b></span>
    <span class="mech">${I('traders')} 挂单 <b>${summary.orderCount || 0}</b> · 做市库存 <b>¥${fmt(inv)}</b></span>
    <span class="mech">${I('coin')} 基准利率 <b>${(summary.rate || 0).toFixed(2)}%</b></span>
    <span class="mech">${I('scale')} 费率调节 <b>${feeDelta >= 0 ? '+' : ''}${(feeDelta * 100).toFixed(2)}pp</b></span>
    ${riskChip}
    ${ecoChip}
    ${rebChip}
    <span class="mech">${I('event')} 活跃事件 <b>${(summary.activeEvents || []).length}</b></span>`;
}

// ---------- 交易员列表 ----------
function drawTraders() {
  const box = $('#traderList');
  if (!box || !summary) return;
  box.innerHTML = (summary.traders || []).map((t, i) => {
    const p = personaOf(t);
    const moodIc = t.sentiment >= 70 ? 'moodUp' : t.sentiment >= 40 ? 'moodMid' : 'moodDown';
    const flags = [];
    if (t.homeless) flags.push(I('tent', 'flag'));
    if (t.renting) flags.push(I('key', 'flag'));
    if (t.isNanny) flags.push(I('broom', 'flag'));
    if ((t.peerDebt || 0) > 0) flags.push(I('handshake', 'flag'));
    if ((t.debt || 0) > 0) flags.push(I('card', 'flag'));
    if (t.pauseUntilDay > summary.day) flags.push(I('pause', 'flag'));
    const talks = `${t.talkCount ?? 0}/${t.maxTalks ?? 30}`;
    return `<div class="trader-card" onclick="openTrader(${i})">
      <div class="avatar" style="background:${safeColor(p.color, '#e0e7ff')}33">${I(t.isPlayer ? 'player' : t.persona)}</div>
      <div class="info"><div class="nm">${esc(t.name)}${t.isPlayer ? '<span class="player-tag">你</span>' : ''} <span class="flags">${flags.join('')}</span></div>
      <div class="nw">¥${fmt(t.netWorth)} <span class="${cls(t.dayReturn)}">${pct(t.dayReturn)}</span> · ${I('talk')}${talks}</div></div>
      <span class="mood">${I(moodIc)}</span></div>`;
  }).join('');
}

// ---------- 公告 / 对话 ----------
function drawEvents() {
  const box = $('#eventFeed');
  box.innerHTML = events.slice(-40).reverse().map(e => `<div class="event-item" style="border-color:${safeColor(e.color, '#9b7b4f')}">
    <span class="day">D${e.day}</span><div class="t">${I('event')} ${esc(e.title)}</div>
    <div class="d">${esc(e.description)}</div></div>`).join('') || '<div style="color:#8a7355;font-size:11px">暂无公告</div>';
}
// 点击聊天消息：重播说话者走向听话者的寻路动画
function replayChat(id) {
  const msg = chats.find(c => c.id === id);
  if (!msg) return;
  if (!scheduleChatWalk(msg)) {
    // 说话者正在赶路时，把镜头对准双方
    const sp = state?.traders?.find(t => t.id===msg.speaker || t.name===msg.speaker_name);
    const a = sp && agents.get(sp.id);
    if (a) { cam.x = a.x*S + S/2; cam.y = a.y*S + S/2; }
  } else {
    const sp = state?.traders?.find(t => t.id===msg.speaker || t.name===msg.speaker_name);
    const a = sp && agents.get(sp.id);
    if (a) { cam.x = a.x*S + S/2; cam.y = a.y*S + S/2; }
  }
}

function drawChats() {
  const box = $('#chatFeed');
  box.innerHTML = chats.slice(-30).map(c => {
    // 有 target 的消息显示"说话人 → 对象"，回复串缩进
    const arrow = c.target_name ? `<span class="arrow"> ${I('right')} ${esc(c.target_name)}</span>` : '';
    const replyCls = c.reply_to ? ' reply' : '';
    const replay = c.target_name ? ` class="chat-item${replyCls} replayable" data-chat="${esc(c.id)}" title="点击观看寻路对话"` : ` class="chat-item${replyCls}"`;
    return `<div${replay}><span class="who">${esc(c.speaker_name)}</span>${arrow}<span class="txt">${esc(c.text)}</span></div>`;
  }).join('') || '<div style="color:#8a7355;font-size:11px">小镇居民正在交谈…</div>';
}

// ---------- 排行榜 ----------
function drawRank() {
  const box = $('#rankChart');
  if (!summary) return;
  // 数据防御：单个 netWorth 缺失回退 0，避免 NaN 污染排序与 Math.max 使整条榜宽变 NaN
  const nwOf = (t) => Number.isFinite(t?.netWorth) ? t.netWorth : 0;
  const cashOf = (t) => Number.isFinite(t?.cash) ? Math.max(0, t.cash) : 0;
  const ts = [...(summary.traders||[])].sort((a,b)=>nwOf(b)-nwOf(a));
  const max = Math.max(...ts.map(nwOf), 1);
  box.innerHTML = ts.map((t, i) => {
    const p = personaOf(t);
    return `<div class="rank-card"><div class="top"><span class="rk">#${i+1}</span><span class="nm">${I(t.isPlayer ? 'player' : t.persona)} ${esc(t.name)}${t.isPlayer ? '<span class="player-tag">你</span>' : ''}</span></div>
      <div class="val">¥${fmt(t.netWorth)}</div><div class="chg ${cls(t.dayReturn)}">${pct(t.dayReturn)} 今日</div>
      <div class="spark"><svg viewBox="0 0 120 26" preserveAspectRatio="none" width="100%" height="26">
        <rect x="0" y="24" width="${(nwOf(t)/max*120).toFixed(1)}" height="2" fill="${safeColor(p.color, '#c2620a')}" opacity="0.6"/>
        <rect x="0" y="20" width="${(cashOf(t)/max*120).toFixed(1)}" height="3" fill="#3f7d3f" opacity="0.75"/>
      </svg></div></div>`;
  }).join('');
}

// ---------- 详情弹窗：完整暴露生活系统 + 历史日记 ----------
let diaryExpanded = false;
function toggleDiaries(open) {
  diaryExpanded = open;
  if (selectedTrader !== null) openTrader(selectedTrader);
}

// 今日对话折叠区：展示该角色今天与其他角色的对话（他说的 + 别人对他说的）
let talkExpanded = false;
function toggleTalks(open) {
  talkExpanded = open;
  if (selectedTrader !== null) openTrader(selectedTrader);
}
function todayTalks(t) {
  const day = summary?.day;
  return (chats || []).filter(c => c.day === day && (
    c.speaker === t.id || c.speaker_name === t.name ||
    c.target === t.id || c.target_name === t.name
  ));
}
// ---------- town_json_scene：居民详情按需拉取（Q4 定案） ----------
// summary 已不再内嵌 trades（60 条 × 16 人 ≈ 115KB/包的主导项）；
// 详情弹窗按需调 GET /api/traders/:id/detail（≈8KB 单次），404/失败显示占位（api() 会 throw 的既有约束）
let traderDetail = null;       // 最近一次拉取的详情 {id, trades, diaries, ...}
let traderDetailReq = 0;       // 请求代次：防陈旧响应覆盖新选择
let traderDetailFailUntil = 0; // 失败退避：30s 内不重试，防 404 循环请求
async function loadTraderDetail(id, req) {
  try {
    const d = await api('/api/traders/' + encodeURIComponent(id) + '/detail');
    if (req === traderDetailReq) { traderDetail = d; return d; }
    return null;
  } catch (e) {
    if (req === traderDetailReq) { traderDetailFailUntil = Date.now() + 30000; }
    console.warn('居民详情加载失败（30 秒内不重试）', e);
    return null;
  }
}
function openTrader(i) {
  const t = summary?.traders?.[i];
  if (!t) return;
  if (t.isPlayer) { if (!replay.active) openMe(); return; }
  selectedTrader = i;
  const p = personaOf(t);
  // town_json_scene：trades/diaries 优先用按需详情；state.town/diaries 已随 light 瘦身
  const detailHere = (!replay.active && traderDetail && traderDetail.id === t.id) ? traderDetail : null;
  const full = replay.active ? {} : (detailHere || state?.traders?.[i] || {});
  const cc = data?.commodities || [];
  const cname = (id) => cc.find(c=>c.id===id)?.short || id || '';
  const st = (v) => `<div class="detail-stat"><div class="l">${v[0]}</div><div class="v">${v[1]}</div></div>`;
  const status = t.homeless ? `流浪 ${t.homelessDays||0} 天` : t.renting ? `租房（月租 ¥${fmt(t.rentMonthly||0)}）` : t.isNanny ? `保姆（雇主 ${t.nannyOf||'-'}）` : `${t.houseLevel} 级自住房`;
  const talkBar = `${I('talk')} 今日对话 ${t.talkCount??0}/${t.maxTalks??30}`;
  const debtLine = `<div class="detail-grid">
      ${st(['银行借款','¥'+fmt(t.debt||0)])}
      ${st(['民间借款','¥'+fmt(t.peerDebt||0)])}
      ${st(['应收还款','¥'+fmt(t.peerReceivable||0)])}
    </div>`;
  const halt = t.pauseUntilDay > summary.day ? `${I('pause')} 停手至第 ${t.pauseUntilDay} 天` : '正常交易';

  // 历史日记：表层只显示最新一篇，点"查看全部"再展开（town_json_scene：日记来自按需详情）
  const diaries = [...(full.diaries || [])].reverse();
  const diaryCard = (d) => `<div class="diary-entry">
        <div class="dhead"><b>第 ${d.day} 交易日</b><span>净资产 ¥${fmt(d.net_worth)} · ${pct(d.day_return)} · 情绪 ${Math.round(d.sentiment)} · ${d.house_level > 0 ? d.house_level + ' 级住房' : '露宿'}</span></div>
        <div class="dtext">${esc(d.text)}</div>
        <div class="dfoot">成交 ${d.trades} 笔 · 消费 ¥${fmt(d.consumed)} · 负债 ¥${fmt(d.debt)}</div></div>`;
  const diaryHtml = diaries.length
    ? (diaryExpanded
        ? `<div class="diary-list">${diaries.map(diaryCard).join('')}</div>
           <button class="idx-tab" onclick="toggleDiaries(false)">收起历史日记</button>`
        : diaryCard(diaries[0]) + (diaries.length > 1
            ? `<button class="idx-tab" onclick="toggleDiaries(true)">查看全部日记（${diaries.length} 篇）</button>` : ''))
    // town_json_scene：详情未到达（加载中/失败退避）与"真的没有"区分占位（R4）
    : (!replay.active && !detailHere
        ? '<div style="color:#8a7355;font-size:11px">详情加载中…（加载失败 30 秒后自动重试）</div>'
        : '<div style="color:#8a7355;font-size:11px">暂无日记，日终结算后生成</div>');

  // 今日对话：只显示与该角色相关的今日消息（他说的话 + 别人对他说的话）
  const myTalks = todayTalks(t);
  const talkHtml = !myTalks.length
    ? '<div style="color:#8a7355;font-size:11px">今日还没有对话</div>'
    : !talkExpanded
      ? `<button class="idx-tab" onclick="toggleTalks(true)">${I('talk')} 查看今日对话（${myTalks.length} 条）</button>`
      : `<div class="detail-talk-list">${myTalks.map(c => {
          const mine = c.speaker === t.id || c.speaker_name === t.name;
          const arrow = c.target_name ? `<span class="arrow"> ${I('right')} ${esc(c.target_name)}</span>` : '';
          const replyCls = c.reply_to ? ' reply' : '';
          const whoCls = mine ? ' mine' : ' tome';
          const replay = c.target_name
            ? ` class="chat-item${replyCls}${whoCls} replayable" data-chat="${esc(c.id)}" title="点击观看寻路对话"`
            : ` class="chat-item${replyCls}${whoCls}"`;
          return `<div${replay}><span class="who">${esc(c.speaker_name)}</span>${arrow}<span class="txt">${esc(c.text)}</span></div>`;
        }).join('')}</div><button class="idx-tab" onclick="toggleTalks(false)">收起今日对话</button>`;

  // 历史持仓操作：平仓/交割条标注已实现盈亏；做空动作单独标注方向
  // town_json_scene：summary 已不含 trades——按需详情优先，字段存在则直读（R4 单行回退兼容）
  const trades = t.trades || detailHere?.trades || [];

  const qtyTextOf = (q, spot) => {
    const v = Math.abs(q || 0);
    return (v >= 10 ? v.toFixed(1) : v >= 0.1 ? v.toFixed(2) : v.toFixed(3)) + (spot ? ' 单位' : ' 手');
  };
  const actionName = {open:'开多', add:'加多', close:'平多', partial:'减多', deliver:'多交割',
                      openShort:'开空', addShort:'加空', closeShort:'平空', deliverShort:'空交割',
                      spotBuy:'现货入库', spotSell:'现货出库',
                      restock:'日常补库', restockSell:'去库存', hoard:'低价囤货'};
  const unitActions = ['spotBuy','spotSell','restock','restockSell','hoard'];
  const shortActions = ['openShort','addShort','closeShort','deliverShort'];
  const tradeHtml = trades.length
    ? `<div class="trade-list">${trades.map(x => {
        const isClose = ['close','partial','deliver','closeShort','deliverShort'].includes(x.action);
        const isShort = shortActions.includes(x.action);
        const pnlCls = x.pnl > 0 ? 'up' : x.pnl < 0 ? 'down' : '';
        const pnlTxt = isClose ? `<span class="${pnlCls}">盈亏 ${x.pnl>=0?'+':''}${fmt(x.pnl)}</span>` : '<span style="color:#8a7355">—</span>';
        const dirCls = isShort ? 'tshort' : '';
        const isSpot = unitActions.includes(x.action);
        const qtyText = isSpot ? qtyTextOf(x.qty, true) : x.qty.toFixed(2) + ' 手';
        return `<div class="trade-row"><span class="tday">D${x.day}</span>
          <span class="tact ${x.side==='buy'?'tbuy':'tsell'} ${dirCls}">${x.side==='buy'?'买':'卖'}·${actionName[x.action]||x.action}</span>
          <span class="tcom">${esc(cname(x.commodity))}</span>
          <span class="tqty">${qtyText} @${Math.round(x.price).toLocaleString()}</span>
          ${pnlTxt}</div>`;
      }).join('')}</div>`
    : (!replay.active && !detailHere
        ? '<div style="color:#8a7355;font-size:11px">详情加载中…（加载失败 30 秒后自动重试）</div>'
        : '<div style="color:#8a7355;font-size:11px">暂无成交记录</div>');

  // 持仓：多头/空头分组显示，空头用专门颜色
  const longs = (t.positions||[]).filter(x=>x.qty>0.001);
  const shorts = (t.positions||[]).filter(x=>x.qty<-0.001);
  const posLine = (longs.length||shorts.length)
    ? [ ...longs.map(x=>`多 ${x.commodity} ${x.qty.toFixed(2)}手 @${Math.round(x.avg_cost)}`),
        ...shorts.map(x=>`空 ${x.commodity} ${(-x.qty).toFixed(2)}手 @${Math.round(x.avg_cost)}`) ].join('\n')
    : '空仓';

  // 现货仓库：买了多少、还能放多少（库容由住房等级决定）
  const invLine = (t.inventory||[]).filter(x=>x.qty>0.001).map(x=>{
    const k = cc.findIndex(z=>z.id===x.commodity);
    const spot = summary?.spots?.[k] || 0;
    return `${cc[k]?.short || x.commodity} ${x.qty.toFixed(2)}（现货 ¥${Math.round(spot)}）`;
  }).join('、') || '无';
  const capText = `${(t.inventoryUsed||0).toFixed(1)} / ${(t.capacity||0)}`;
  const capPct = t.capacity > 0 ? Math.min(100, (t.inventoryUsed||0) / t.capacity * 100) : 0;

  // 次日策略：现货入库/出库 + 期货挂单，来源标记 AI 或规则
  const plan = t.nextPlan;
  const qtyText = (q, spot) => {
    const v = Math.abs(q || 0);
    const s = v >= 10 ? v.toFixed(1) : v >= 0.1 ? v.toFixed(2) : v.toFixed(3);
    return s + (spot ? ' 单位' : ' 手');
  };
  const legText = (leg, isSpot) => {
    if (!leg || !leg.action || leg.action === 'none') return '不动';
    const cmd = leg.action === 'buy' ? '买入' : '卖出';
    if (isSpot) return `${cmd} ${esc(cname(leg.commodity))} ${qtyText(leg.qty, true)}`;
    return `${cmd} ${esc(cname(leg.commodity))} ${qtyText(leg.qty, false)} @${Math.round(leg.limit||0)}`;
  };
  const planHtml = plan
    ? `<div class="plan-box">
        <div class="plan-leg"><span class="pl-tag spot">现货</span>${legText(plan.spot, true)}
          ${plan.spot?.reason ? `<span class="pl-note">${esc(plan.spot.reason)}</span>` : ''}</div>
        <div class="plan-leg"><span class="pl-tag fut">期货</span>${legText(plan.futures, false)}
          ${plan.futures?.reason ? `<span class="pl-note">${esc(plan.futures.reason)}</span>` : ''}</div>
        ${plan.note ? `<div class="pl-summary">${esc(plan.note)}</div>` : ''}
        <div class="dfoot">第 ${plan.day} 天计划 · ${plan.source === 'ai' ? '大模型' : '规则'}生成 · ${plan.applied ? '已执行' : '待执行'}</div>
      </div>`
    : '<div style="color:#8a7355;font-size:11px">日终收盘后会生成次日策略（现货采购/出库 + 期货挂单）</div>';

  $('#detailBody').innerHTML = `
    <h2>${I(t.persona)} ${esc(t.name)} <span style="font-size:11px;color:#8a7355">${esc(p.style||'')}</span></h2>
    ${replay.active ? `<div class="replay-note">${I('history')} 回放模式：仅显示该帧快照数据（净资产/现金/情绪/住房/负债）</div>` : ''}
    <div class="detail-grid">
      ${st(['净资产','¥'+fmt(t.netWorth)])}${st(['现金','¥'+fmt(t.cash)])}${st(['今日',pct(t.dayReturn)])}
      ${st(['情绪',Math.round(t.sentiment)])}${st(['住房',status])}${st(['状态',halt])}
      ${st(['成交',t.tradeCount||0])}${st(['破产',t.bankruptcies||0])}${st(['追保',t.marginCalls||0])}
      ${st(['连亏',t.lossStreak||0])}${st(['资不抵债',(t.insolventDays||0)+' 天'])}${st(['对话',talkBar])}
    </div>
    <div class="detail-section"><h3>${I('card')} 负债与信用</h3><div class="diary">${debtLine}</div></div>
    <div class="detail-section"><h3>${I('info')} 人设</h3><div class="diary">${esc(p.desc||'')}</div></div>
    <div class="detail-section"><h3>${I('chart')} 持仓 / 仓库</h3>
      <div class="diary">期货：${posLine}
仓库：${invLine}
库容占用：${capText}<div class="cap-bar"><i style="width:${capPct.toFixed(1)}%"></i></div></div>
    </div>
    <div class="detail-section"><h3>${I('target')} 次日交易策略</h3>${planHtml}</div>
    <div class="detail-section"><h3>${I('history')} 历史持仓操作（${trades.length} 笔）</h3>${tradeHtml}</div>
    <div class="detail-section"><h3>${I('diary')} 日记（${diaries.length} 篇）</h3>${diaryHtml}</div>
    <div class="detail-section"><h3>${I('talk')} 今日对话（第 ${summary.day} 交易日 · ${myTalks.length} 条）</h3>${talkHtml}</div>
    ${replay.active ? '' : `<button class="primary" data-act="ask" data-id="${esc(t.id)}">${I('chat')} 让 TA 点评市场</button>`}`;
  $('#detailModal').classList.remove('hidden');
  // town_json_scene：详情未就绪时按需拉取（≈8KB 单次），成功后代次校验后重渲染；
  // 失败退避 30s（loadTraderDetail 内部置位），期间展示"加载中/暂无"占位，不弹错误
  if (!replay.active && t.id && (!traderDetail || traderDetail.id !== t.id) && Date.now() > traderDetailFailUntil) {
    const req = ++traderDetailReq;
    loadTraderDetail(t.id, req).then(d => {
      if (d && req === traderDetailReq && selectedTrader === i) openTrader(i);
    });
  }
}
async function askTrader(id) {
  $('#detailModal').classList.add('hidden');
  try {
    await post('/api/chat', {speaker:id, prompt:'请用一句话谈谈今天的市场和你的操作。'});
    await loadChats();
  } catch (e) { alert(e.message || e); }
}

// ---------- 存档管理 ----------
async function loadSaves() { saves = await api('/api/saves'); drawSaves(); }
function drawSaves() {
  const box = $('#saveList');
  if (!box) return;
  // 存档名只进 data-* 属性（esc 转义），动作走容器事件委托读取原值，杜绝注入内联 JS
  box.innerHTML = (saves || []).map(s => {
    const when = s.updated_at ? new Date(s.updated_at * 1000).toLocaleString('zh-CN') : '-';
    return `<div class="save-item${s.current ? ' active' : ''}" data-name="${esc(s.name)}">
      <div class="save-info"><div class="save-name">${I('folder')} ${esc(s.name)} ${s.current ? '<span class="tag">当前</span>' : ''}</div>
      <div class="save-meta">第 ${s.day} 交易日 · 总净资产 ¥${fmt(s.net_worth)} · ${when} · ${(s.size/1024).toFixed(0)} KB</div></div>
      <div class="save-actions">
        <button class="ctl small" title="导出下载此存档（.db）" data-act="export">${I('download')} 导出</button>
        <button class="ctl small" title="回放此存档的历史行情与小镇变化" data-act="replay">${I('history')} 回放</button>
        ${s.current ? '' : `<button class="ctl small" title="切换到此存档" data-act="switch">${I('check')} 切换</button>`}
        <button class="ctl small" title="重命名" data-act="rename">${I('edit')}</button>
        <button class="ctl small danger" title="删除" data-act="delete">${I('trash')}</button>
      </div></div>`;
  }).join('') || '<div style="color:#8a7355;font-size:11px">暂无存档</div>';
  box.onclick = (e) => {
    const btn = e.target.closest('button[data-act]');
    if (!btn) return;
    const name = btn.closest('[data-name]')?.dataset.name;
    if (!name) return;
    if (btn.dataset.act === 'export') exportSave(name);
    else if (btn.dataset.act === 'replay') startReplay(name);
    else if (btn.dataset.act === 'switch') switchSave(name);
    else if (btn.dataset.act === 'rename') renameSave(name);
    else if (btn.dataset.act === 'delete') deleteSave(name);
  };
}
async function switchSave(name, silent) {
  if (!silent && !confirm(`切换到存档「${name}」？当前进度会先保存。`)) return;
  try {
    await post('/api/saves/switch', {name});
    await loadAll(); await loadSaves();
  } catch (e) { alert(e.message || e); }
}

// 导出：当前存档会先落盘，再以附件下载 .db（世界状态 + 地图坐标 + 快照 + 事件 + 对话）
async function exportSave(name) {
  try {
    const r = await fetch('/api/saves/export?name=' + encodeURIComponent(name));
    if (!r.ok) {
      let msg = '导出失败';
      try { msg = (await r.json()).error || msg; } catch (e) { /* 非 JSON 响应 */ }
      alert(msg); return;
    }
    const blob = await r.blob();
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = `${name}.db`;
    document.body.appendChild(a); a.click(); a.remove();
    setTimeout(() => URL.revokeObjectURL(url), 3000);
  } catch (e) {
    alert('导出失败：' + (e.message || e));
  }
}

// 导入：读取本地 .db 文件 → 上传校验 → 可选立即切换
async function importSaveFile(file, name, overwrite) {
  const buf = await file.arrayBuffer();
  const qs = new URLSearchParams({ name });
  if (overwrite) qs.set('overwrite', 'true');
  const r = await fetch('/api/saves/import?' + qs.toString(), {
    method: 'POST',
    headers: { 'Content-Type': 'application/octet-stream' },
    body: buf,
  });
  let j = {};
  try { j = await r.json(); } catch (e) { j = { error: '服务端返回异常' }; }
  if (!r.ok || j.error) {
    if (!overwrite && /已存在/.test(j.error || '')) {
      if (confirm(`存档「${name}」已存在，要覆盖它吗？`)) return importSaveFile(file, name, true);
      return;
    }
    alert(j.error || '导入失败');
    return;
  }
  await loadSaves();
  if (confirm(`已导入存档「${j.name || name}」，现在切换过去继续玩吗？`)) {
    await switchSave(j.name || name, true);
  }
}

async function deleteSave(name) {
  if (!confirm(`确定删除存档「${name}」？此操作不可恢复。`)) return;
  try {
    await post('/api/saves/delete', {name});
    await loadSaves();
  } catch (e) { alert(e.message || e); }
}
async function renameSave(oldName) {
  const name = prompt('输入新存档名：', oldName);
  if (!name || name === oldName) return;
  try {
    await post('/api/saves/rename', {old: oldName, new: name});
    await loadSaves(); if (summary) await loadAll();
  } catch (e) { alert(e.message || e); }
}

// ---------- StartupMenu 开场菜单 ----------
const STARTUP_ROUTE_KEY = 'futures_town_last_route';
const StartupMenu = { phase: 'active', view: 'home', savesCache: [], loadingTimer: null };
let startupNewGameFlow = false;
let menuSavesSeq = 0;

function menuStateLabel(state) {
  if (state === 'configuring') return '配置中';
  if (state === 'ready') return '就绪';
  if (state === 'running') return '进行中';
  return state;
}

function setStartupView(view) {
  StartupMenu.view = view;
  const menu = $('#startupMenu');
  if (!menu) return;
  $$('#startupMenu [data-view]').forEach(n => { n.hidden = n.getAttribute('data-view') !== view; });
}

function showStartupMenu() {
  const menu = $('#startupMenu');
  if (!menu) return;
  StartupMenu.phase = 'active';
  setStartupView('home');
  menu.classList.remove('hidden');
  const first = $('#smNewGame');
  if (first) first.focus();
}

function closeStartupMenu() {
  const menu = $('#startupMenu');
  if (!menu) return;
  menu.classList.add('hidden');
  StartupMenu.phase = 'closed';
  // 复核：opts.reroute 无任何调用方传 true，路由统一由 applySetupRouting/调用方负责，参数移除
  const modal = $('#setupModal');
  const target = modal && !modal.classList.contains('hidden')
    ? modal.querySelector('input, select, button, [tabindex]')
    : $('#liveControls')?.querySelector('button, select, input, [tabindex]');
  if (target) target.focus();
}

function hideStartupMenuDom() {
  const menu = $('#startupMenu');
  if (!menu) return;
  menu.classList.add('hidden');
}

function isStartupMenuActive() {
  return StartupMenu.phase === 'active';
}

function openMenuSaveList() {
  setStartupView('list');
  loadMenuSaves();
}

async function loadMenuSaves() {
  const seq = ++menuSavesSeq;
  setStartupView('loading');
  const loadingText = $('#smLoadingText');
  if (loadingText) loadingText.textContent = '正在加载存档列表…';
  if (StartupMenu.loadingTimer) { clearTimeout(StartupMenu.loadingTimer); StartupMenu.loadingTimer = null; }
  const ctrl = new AbortController();
  StartupMenu.loadingTimer = setTimeout(() => ctrl.abort(), 10000);
  try {
    const list = await api('/api/saves', { signal: ctrl.signal });
    if (seq !== menuSavesSeq) return;
    if (!Array.isArray(list)) throw new Error(list?.error || '存档列表数据异常');
    menuErrorContext = null;
    StartupMenu.savesCache = list;
    renderMenuSaves();
  } catch (e) {
    if (seq !== menuSavesSeq) return;
    setStartupView('error');
  } finally {
    if (seq === menuSavesSeq && StartupMenu.loadingTimer) { clearTimeout(StartupMenu.loadingTimer); StartupMenu.loadingTimer = null; }
  }
}

function renderMenuSaves() {
  const box = $('#menuSaveList');
  if (!box) return;
  const list = StartupMenu.savesCache || [];
  if (!list.length) { setStartupView('empty'); return; }
  setStartupView('list');
  box.innerHTML = list.map(s => `
    <div class="save-item${s.current ? ' active' : ''}" tabindex="0" data-save="${esc(s.name)}">
      <div class="save-info"><div class="save-name">${I('folder')} ${esc(s.name)} ${s.current ? '<span class="tag">当前</span>' : ''}</div>
      <div class="save-meta">${menuStateLabel(s.state)} · 第 ${s.day} 交易日 · ${s.updated_at ? new Date(s.updated_at * 1000).toLocaleString('zh-CN') : '—'}</div></div>
      <div class="save-actions"><button class="ctl small" title="打开此存档">${I('check')} 打开</button></div>
    </div>`).join('');
  box.onclick = (e) => {
    if (!e.target.closest('button')) return;
    const item = e.target.closest('[data-save]');
    if (item) openSaveFromMenu(item.dataset.save);
  };
  box.onkeydown = (e) => {
    if (e.key !== 'Enter' || e.target.tagName === 'BUTTON') return;
    const item = e.target.closest('[data-save]');
    if (item) { e.preventDefault(); openSaveFromMenu(item.dataset.save); }
  };
}

function trapStartupTab(e) {
  if (e.key !== 'Tab') return;
  const menu = $('#startupMenu');
  if (!menu || menu.classList.contains('hidden')) return;
  const focusables = $$('#startupMenu button, #startupMenu [tabindex], #startupMenu input, #startupMenu select')
    .filter(n => !n.hidden && n.offsetParent !== null);
  if (!focusables.length) return;
  const first = focusables[0], last = focusables[focusables.length - 1];
  if (!menu.contains(document.activeElement)) { e.preventDefault(); first.focus(); return; }
  if (e.shiftKey && document.activeElement === first) { e.preventDefault(); last.focus(); }
  else if (!e.shiftKey && document.activeElement === last) { e.preventDefault(); first.focus(); }
}

document.addEventListener('keydown', trapStartupTab);

function initStartupMenu() {
  $('#smOpenList').onclick = openMenuSaveList;
  $('#smNewGame').onclick = openNewGameFromMenu;
  $('#smEmptyNew').onclick = openNewGameFromMenu;
  $('#smEmptyBack').onclick = showStartupMenu;
  $('#smErrorRetry').onclick = () => {
    if (menuErrorContext?.name) { openSaveFromMenu(menuErrorContext.name); return; }
    const hint = $('#startupMenu [data-view="error"] .sm-hint');
    if (hint) hint.textContent = '存档列表加载失败，请稍后重试。';
    loadMenuSaves();
  };
  $('#smErrorBack').onclick = () => {
    const ctx = menuErrorContext;
    menuErrorContext = null;
    // 复查 C3：stage 'load' 与 'switch' 统一回存档列表（openMenuSaveList 重新拉取并复位视图，
    // menuErrorContext 已先清理，列表加载成功即置 null、失败会落回 error 视图），消除不对称
    if (ctx?.stage === 'switch' || ctx?.stage === 'load') { openMenuSaveList(); return; }
    showStartupMenu();
  };
  let evidence = null;
  try { evidence = sessionStorage.getItem(STARTUP_ROUTE_KEY); } catch (e) {}
  if (evidence === 'running') {
    setStartupView('loading');
    const loadingText = $('#smLoadingText');
    if (loadingText) loadingText.textContent = '正在打开…';
  } else {
    showStartupMenu();
  }
  const ctrl = new AbortController();
  const timer = setTimeout(() => ctrl.abort(), 5000);
  api('/api/summary', { signal: ctrl.signal })
    .finally(() => clearTimeout(timer))
    .then(decideStartupRoute)
    .catch(() => decideStartupRoute(null));
}

function decideStartupRoute(summaryData) {
  if (summaryData?.setupStatus === 'running') {
    StartupMenu.phase = 'handoff';
    applySetupRouting();
    hideStartupMenuDom();
    try { sessionStorage.setItem(STARTUP_ROUTE_KEY, 'running'); } catch (e) {}
    StartupMenu.phase = 'closed';
    return;
  }
  try { sessionStorage.removeItem(STARTUP_ROUTE_KEY); } catch (e) {}
  showStartupMenu();
}

function openNewGameFromMenu() {
  // closeStartupMenu 已隐藏菜单 DOM，不再重复调用 hideStartupMenuDom
  closeStartupMenu();
  Setup.open('newSave');
  startupNewGameFlow = true;
}

function returnToStartupMenu() {
  startupNewGameFlow = false;
  $('#setupModal').classList.add('hidden');
  // 清空向导正文：残留的表单 DOM 会让下一次打开读到上一档的输入
  $('#setupBody').innerHTML = '';
  closeSetupTeardown();
  showStartupMenu();
}

let menuErrorContext = null;

async function openSaveFromMenu(name) {
  const target = (StartupMenu.savesCache || []).find(s => s.name === name);
  const label = target ? menuStateLabel(target.state) : '';
  setStartupView('loading');
  const loadingText = $('#smLoadingText');
  if (loadingText) loadingText.textContent = `正在打开「${name}」${label ? '（' + label + '）' : ''}…`;
  // switch 与 loadAll 均加 10s 超时，超时/失败落 error 视图并记录重试上下文
  const ctrl = new AbortController();
  const timer = setTimeout(() => ctrl.abort(), 10000);
  let r;
  try { r = await post('/api/saves/switch', { name }, { signal: ctrl.signal }); }
  catch (e) { r = { error: e.name === 'AbortError' ? '请求超时' : (e.message || e) }; }
  finally { clearTimeout(timer); }
  if (r.error) {
    menuErrorContext = { name, stage: 'switch' };
    const hint = $('#startupMenu [data-view="error"] .sm-hint');
    if (hint) hint.textContent = `打开存档「${name}」失败：${r.error}`;
    setStartupView('error');
    return;
  }
  StartupMenu.phase = 'handoff';
  menuOpenSetupPending = true;
  // 复查 C4：loadAll 传入同一 AbortController——10s 超时后 abort 掉底层 fetch，
  // 迟到的请求被取消，不得继续写全局 summary/state 污染界面
  const loadCtrl = new AbortController();
  try {
    await withTimeout(loadAll(loadCtrl.signal), 10000, '加载超时');
  } catch (e) {
    loadCtrl.abort();
    StartupMenu.phase = 'active';
    menuOpenSetupPending = false;
    menuErrorContext = { name, stage: 'load' };
    const hint = $('#startupMenu [data-view="error"] .sm-hint');
    if (hint) hint.textContent = `打开存档「${name}」失败：${e.message || e}`;
    setStartupView('error');
    return;
  }
  menuErrorContext = null;
  // 与 closeStartupMenu 一致的焦点移交语义（归还 setupModal/liveControls），不重复触发路由
  closeStartupMenu();
}

// ---------- 数据加载 ----------
// ---------- 5.17 配置前置路由 ----------
// summary.setupStatus：configuring（配置中，引擎暂停）/ ready（就绪）/ running（游戏中）。
// · configuring → 强模态配置页（无关闭按钮，遮罩拦截全部交互，spec 5.17-2）
// · ready      → 就绪页（配置摘要 + 「开始游戏」按钮，调 POST /api/game/start，spec 5.17-1b）
// · running    → 现有主界面；后端 409 兜底保证无绕过路径（spec 5.17.3-4）
let setupRoutingStatus = '';
// 菜单打开存档触发的 locked 配置页需要「返回菜单」出口（openSaveFromMenu 置位、openSetupForStatus 消费）
let menuOpenSetupPending = false;
function applySetupRouting() {
  if (isStartupMenuActive()) return;
  if (replay.active) return;
  // setupGo/setupApply 在途（两段 POST 之间）：SSE 触发的 renderAll 不得重开 locked 配置页
  if (setupBusy) return;
  // 新建游戏向导打开期间，跳过 running/configuring 的强制 UI 操作，避免关掉/覆盖向导
  if (!$('#setupModal')?.classList.contains('hidden') && (startupNewGameFlow === true || Setup.mode === 'newSave')) return;
  const status = summary?.setupStatus || (summary?.setup?.done === false ? 'configuring' : 'running');
  const modalHidden = $('#setupModal')?.classList.contains('hidden');
  if (status === setupRoutingStatus) {
    // 状态未变但强模态被意外关闭：重新弹出（防绕过）
    if (status !== 'running' && modalHidden) openSetupForStatus(status);
    return;
  }
  setupRoutingStatus = status;
  if (status === 'running') {
    try { sessionStorage.setItem(STARTUP_ROUTE_KEY, 'running'); } catch (e) {}
    Setup.locked = false;
    if (!modalHidden) { $('#setupModal').classList.add('hidden'); closeSetupTeardown(); }
    return;
  }
  try { sessionStorage.removeItem(STARTUP_ROUTE_KEY); } catch (e) {}
  openSetupForStatus(status);
}
function openSetupForStatus(status) {
  // fromMenu：从启动菜单打开存档进来的 locked 页保留「返回菜单」出口；configuring 首开等路径无此按钮
  Setup.open('start', { locked: true, fromMenu: menuOpenSetupPending });
  menuOpenSetupPending = false;
  // 就绪页：直接落到第③步（配置摘要 + 开始按钮）
  if (status === 'ready') { Setup.step = 2; Setup.render(); }
  // 就绪页 LLM 摘要取最新配置：异步拉回后重渲染就绪页（双时限等输入已即时同步到内存，不丢数据）
  loadLlmConfig().then(() => {
    if (Setup.mode === 'start' && Setup.step === 2 && !$('#setupModal').classList.contains('hidden')) Setup.render();
  }).catch(() => {});
}

async function loadAll(signal) {
  // 复查 C4：可选 AbortSignal 透传给全部 api 调用——超时方 abort 后，迟到的请求
  // 直接以 AbortError 失败，不再写全局变量；未传 signal 的调用方行为不变
  [summary, data] = await Promise.all([api('/api/summary', { signal }), api('/api/data', { signal })]);
  // summary 缺 setupStatus/setup 时短路抛错，避免缺字段被误判 running 污染路由键
  if (!summary || (summary.setupStatus == null && summary.setup == null)) throw new Error('summary 数据异常（缺少 setupStatus）');
  // town_json_scene：稳态只拉 light 版（无 town/diaries/trades），场景由 loadScene 从 /api/scene 获取
  state = await api('/api/state?light=true', { signal });
  try { await loadScene(); } catch (e) { /* 场景失败已在 loadScene 内部降级 + 退避重试 */ }
  buildObstacleGrid();
  ensureAgents();
  syncAgentHomes();
  await loadHistoryFor(currentIndexKey(), signal);
  await loadEvents(signal);
  renderAll();
  // 自愈兜底：loadAll 完成（覆盖页面启动与 SSE world 刷新经 refreshWorld 的路径）后检查暂停残留
  selfHealSettingsPause();
}
// ---------- town_json_scene：渲染用 state 由 summary 派生 ----------
// 稳态不再周期拉取 /api/state（NFR：/api/state 拉取次数降 ≥95%），动态字段按 id
// 从 summary 同步进 state.traders，供 drawMarkers/drawPeople/updateAgents/homeOf 等既有函数零改动消费。
function syncStateFromSummary() {
  if (!state?.traders || !summary?.traders || replay.active) return;
  const byId = new Map(state.traders.map(t => [t.id, t]));
  for (const s of summary.traders) {
    const t = byId.get(s.id);
    if (!t) continue;
    t.cash = s.cash; t.net_worth = s.netWorth; t.day_return = s.dayReturn;
    t.sentiment = s.sentiment; t.house_level = s.houseLevel;
    if (s.home) t.home = s.home;                      // 移动指令兜底坐标（后端权威）
    t.shortage = !!s.shortage; t.debt = s.debt || 0;
    t.last_action = s.lastAction || '';
    t.positions = s.positions || []; t.inventory = s.inventory || [];
    t.next_plan = s.nextPlan || null;
    t.diaries = s.diaries ? [s.diaries] : (t.diaries || []);
    t.is_player = !!s.isPlayer;
    if (s.homelessDays != null) t.homeless_days = s.homelessDays;
    if (s.nannyOf !== undefined) t.nanny_of = s.nannyOf;
    if (s.renting !== undefined) t.renting = !!s.renting;
    if (s.rentMonthly !== undefined) t.rent_monthly = s.rentMonthly;
    if (s.talkCount != null) t.talk_count = s.talkCount;
    if (s.pauseUntilDay != null) t.pause_until_day = s.pauseUntilDay;
    if (s.tradeCount != null) t.trade_count = s.tradeCount;
    if (s.marginCalls != null) t.margin_calls = s.marginCalls;
    if (s.lossStreak != null) t.loss_streak = s.lossStreak;
    if (s.insolventDays != null) t.insolvent_days = s.insolventDays;
    if (s.bankruptcies != null) t.bankruptcies = s.bankruptcies;
    if (s.peerDebt !== undefined) t.peer_debt = s.peerDebt;
    if (s.peerReceivable !== undefined) t.peer_receivable = s.peerReceivable;
    if (s.nannyId !== undefined) t.nanny_id = s.nannyId;
    if (s.nannySalary !== undefined) t.nanny_salary = s.nannySalary;
    if (s.rentDueDay != null) t.rent_due_day = s.rentDueDay;
  }
}
// 公告增量刷新（town_json_scene 游标版）：内容有变化才重绘，避免每秒无谓 DOM 重建
let eventsSig = '';
let eventsCursor = null, eventsEverLoaded = false;
async function loadEvents(signal) {
  try {
    let items = [], reset = false;
    // 增量游标：首次（每页面会话）全量基线，此后 since 游标轮询；hasMore 连续拉取直至取尽
    for (let guard = 0; guard < 10; guard++) {
      const q = eventsEverLoaded && eventsCursor != null
        ? `?since=${eventsCursor}&limit=200` : '?limit=200';
      const r0 = await api('/api/events' + q, { signal });
      // 旧后端兼容：裸数组响应 = 无游标的全量模式（cursor 不落盘，下次仍走全量）
      const r = Array.isArray(r0) ? { items: r0, cursor: null, hasMore: false, reset: false } : r0;
      if (r.reset) { reset = true; items = r.items || []; }
      else items = items.concat(r.items || []);
      if (typeof r.cursor === 'number') {
        eventsCursor = r.cursor;
        try { localStorage.setItem(SCENE_CURSOR_EVENTS, String(eventsCursor)); } catch (e) {}
      }
      if (!r.hasMore) break;
    }
    if (reset) {
      // 基线失效（drain/清库/切档）：重建本地列表
      events = items;
    } else if (eventsEverLoaded && eventsCursor != null) {
      if (items.length) events = events.concat(items).slice(-400);
    } else {
      events = items;
    }
    eventsEverLoaded = true;
    const sig = reset + '|' + events.length + '|' + JSON.stringify(events[events.length - 1] || null);
    if (sig !== eventsSig) { eventsSig = sig; drawEvents(); }
  } catch (e) {
    // 游标异常回退全量 limit 轮询（R3）
    eventsCursor = null; eventsEverLoaded = false;
    console.warn('公告加载失败（游标已重置）', e);
  }
}
let chatsInitialized = false;
let chatsCursor = null, chatsEverLoaded = false;
async function loadChats() {
  try {
    let items = [], reset = false;
    // 增量游标（town_json_scene）：无新增时空响应 ≤2KB（NFR-P5）；hasMore 连续拉取
    for (let guard = 0; guard < 10; guard++) {
      const q = chatsEverLoaded && chatsCursor != null
        ? `?since=${chatsCursor}&limit=200` : '?limit=500';
      const r0 = await api('/api/chats' + q);
      // 旧后端兼容：裸数组响应 = 无游标的全量模式（cursor 不落盘，下次仍走全量）
      const r = Array.isArray(r0) ? { items: r0, cursor: null, hasMore: false, reset: false } : r0;
      if (r.reset) { reset = true; items = r.items || []; }
      else items = items.concat(r.items || []);
      if (typeof r.cursor === 'number') {
        chatsCursor = r.cursor;
        try { localStorage.setItem(SCENE_CURSOR_CHATS, String(chatsCursor)); } catch (e) {}
      }
      if (!r.hasMore) break;
    }
    if (reset) {
      // 基线失效：重建列表 + 重置 seenChatIds 基线（走既有 chatsInitialized 逻辑，本轮不调度）
      chats = items;
      seenChatIds = new Set(chats.filter(c => c.id).map(c => c.id));
      chatsInitialized = false;
      drawChats();
      chatsInitialized = true;
      chatsEverLoaded = true;
      return;
    }
    if (chatsEverLoaded && chatsCursor != null) chats = chats.concat(items).slice(-600);
    else chats = items;
    chatsEverLoaded = true;
    drawChats();
    if (!state?.traders) return;
    // 首次加载只建立基线，不把历史对话全部调度（否则多人同时赶路挤成一团）
    const fresh = items.filter(c => c.id && !seenChatIds.has(c.id));
    for (const c of items) if (c.id) seenChatIds.add(c.id);
    if (!chatsInitialized) { chatsInitialized = true; return; }
    // 之后只调度真正新增的对话；一次最多处理 2 场，避免多场并行互相穿插
    fresh.filter(c => c.target_name).slice(-2).forEach(c => scheduleChatWalk(c));
    if (seenChatIds.size > 2000) seenChatIds = new Set(chats.map(c => c.id));
  } catch (e) {
    // 游标异常回退全量 limit 轮询（R3）
    chatsCursor = null; chatsEverLoaded = false;
    console.warn('对话加载失败（游标已重置）', e);
  }
}
// ---------- 增量传输增强版：SSE 对话/公告增量消费 ----------
// 后端在落库点直发 {"type":"chat"/"event","data":...}；前端实时追加本地列表，
// 轮询降为对账兜底（10s 一次，走 since 游标幂等补发缺口）。回放期间不消费（onmessage 入口已拦）。
function consumeSseChat(msg) {
  if (!msg || !msg.id) return;
  if (chats.some(c => c.id === msg.id)) return;   // 幂等：与游标对账返回的重复条目共存
  chats.push(msg);
  if (chats.length > 600) chats = chats.slice(-600);
  drawChats();
  const fresh = !seenChatIds.has(msg.id);
  seenChatIds.add(msg.id);
  // 新对话（带对象）实时调度走动动画；与 move 指令的调度天然去重（同一 seenChatIds）
  if (fresh && chatsInitialized && msg.target_name && state?.traders) scheduleChatWalk(msg);
}
function consumeSseEvent(e) {
  if (!e || e.day == null) return;
  // EventLog 无稳定 id：按 (day,seq,title) 尾窗去重（对账拉回的重复条目不重复渲染）
  const key = e.day + '|' + e.seq + '|' + (e.title || '');
  if (events.some(x => (x.day + '|' + x.seq + '|' + (x.title || '')) === key)) return;
  events.push(e);
  if (events.length > 400) events = events.slice(-400);
  drawEvents();
}
function renderAll() {
  if (!summary) return;
  // town_json_scene：稳态不再周期拉 /api/state，渲染用动态字段由 summary 派生（先于任何绘制）
  syncStateFromSummary();
  // 5.17 状态路由：configuring → 强模态配置页、ready → 就绪页、running → 主界面。
  // 每次 summary 更新都重新评估，后端 409 兜底保证无绕过路径。
  applySetupRouting();
  const phase = data?.phases?.[summary.phase] || {};
  $('#marketStatus').textContent = `第 ${summary.day} 交易日 · ${phase.name||''} · 指数 ${Math.round(summary.index)} (${pct(summary.indexChange/100)}) · 利率 ${(summary.rate||0).toFixed(2)}%`;
  $('#weatherBadge').innerHTML = `${I(summary.weather)} ${summary.weatherName}`;
  $('#cycleBadge').textContent = `第 ${summary.month} 月合约 · ${summary.daysToDelivery} 天后交割`;
  const joined = summary.playerJoined === true;
  $('#dayBadge').innerHTML = replay.active
    ? `${I('history')} 回放中 · 第 ${summary.day} 交易日 · ${summary.tick}/60`
    : `第 ${summary.day} 交易日 · ${I(summary.paused ? 'pause' : 'play')} ${summary.paused ? '已暂停' : summary.waitingAi ? '等 AI 回复' : '运行中'} ${joined ? summary.speed + '×' : '· 快进'}`;

  // 顶栏：加入/离开 + 我的账户（只有玩家在局才出现）
  if ($('#btnJoin')) {
    $('#btnJoin').innerHTML = joined ? `${I('close')} 离开游戏` : `${I('plus')} 加入游戏`;
    $('#btnJoin').title = joined ? '离开游戏（平仓清仓后退出）' : `加入游戏，成为第 ${aiCount() + 1} 位交易员`;
  }
  if ($('#btnMe')) $('#btnMe').classList.toggle('hidden', !joined);
  // 大模型停摆横幅：模型不可用 → 游戏已被后端自动暂停，提示换模型/充值
  if ($('#llmBanner')) {
    const banner = $('#llmBanner');
    if (summary.llmStalled) {
      banner.innerHTML = `${I('info')} 大模型不可用，游戏已自动暂停 —— 请尽快更换新模型或充值额度（右上角「设置 → 模型配置」可修改并测试连接）`;
      banner.classList.remove('hidden');
    } else {
      banner.classList.add('hidden');
    }
  }
  drawTown(); drawMechanics(); drawIndexTabs(); drawIndexChart(); drawPrices(); drawTraders(); drawEvents(); drawRank();
  if (selectedTrader !== null && !replay.active) openTrader(selectedTrader);
  // SSE 刷新 summary 后即时同步设置面板暂停徽标（modal 不可见/元素缺失时函数内部静默跳过）
  updateSetupPauseBadge();
}

// ============================================================
// 回档重放
// 数据全部来自存档 DB：snapshots（每 tick 一帧）+ events + chats。
// 正常进程只显示存档/设置/重置；回放时才出现 播放/暂停、速度、单步、一步到末尾。
// 回放结束会询问是否继续该存档，避免"看着看着把进度接错"。
// ============================================================
const replay = {
  active: false, name: '', frames: [], pos: 0, playing: false, timer: null, speed: 4,
  events: [], chats: [],
  baseState: null, baseSummary: null, baseEvents: [], baseChats: [],
  baseSeenChatIds: null,
};

function replaySummaryOf(f, i) {
  const baseTraders = replay.baseState?.traders || [];
  const prev = replay.frames[Math.max(0, i - 1)];
  const traders = (f.traders || []).map((s, k) => {
    const b = baseTraders[k] || {};
    const pnw = prev?.traders?.[k]?.net_worth;
    const dayReturn = pnw ? s.net_worth / pnw - 1 : 0;
    return {
      id: b.id || s.player_id, name: s.name, persona: s.player_id,
      isPlayer: b.isPlayer !== undefined ? !!b.isPlayer : s.player_id === 'player',
      cash: s.cash, netWorth: s.net_worth, dayReturn, sentiment: s.sentiment,
      houseLevel: s.house_level, homeless: s.homeless, shortage: s.shortage, debt: s.debt,
      renting: !!b.renting, isNanny: !!b.nannyOf, peerDebt: b.peerDebt || 0,
      peerReceivable: 0, nannyOf: b.nannyOf || null, rentMonthly: 0,
      positions: [], inventory: [], trades: [], diaries: [],
      talkCount: 0, maxTalks: 30, capacity: b.capacity || 0, inventoryUsed: 0,
      nextPlan: null, bankruptcies: b.bankruptcies || 0, marginCalls: b.marginCalls || 0,
      lossStreak: 0, insolventDays: 0, homelessDays: 0, tradeCount: 0, pauseUntilDay: 0,
    };
  });
  const prices = f.prices || [];
  const basis = f.basis || [];
  const spots = prices.map((p, j) => p * (1 + (basis[j] || 0)));
  const idxPrev = prev?.index || f.index;
  const month = Math.floor((f.day - 1) / 30) + 1;
  // 行情面板要的是"按品种"的价格序列（priceHistory[j] = 第 j 个品种的历史），
  // 而 frames 是"按帧"，这里必须转置，否则涨跌幅会拿隔壁品种的价格来算。
  const winFrames = replay.frames.slice(Math.max(0, i - 59), i + 1);
  const priceHistory = prices.map((p, j) =>
    winFrames.map(fr => (fr.prices && Number.isFinite(fr.prices[j]) ? fr.prices[j] : p))
  );
  return {
    day: f.day, tick: f.tick, index: f.index,
    indexChange: idxPrev ? (f.index / idxPrev - 1) * 100 : 0,
    prices, basis, spots, priceHistory,
    phase: f.phase || 'range',
    phaseName: (data?.phases?.[f.phase] || {}).name || '震荡',
    weather: f.weather || 'sunny',
    weatherName: (data?.weathers || []).find(w => w.id === f.weather)?.name || '晴天',
    rate: f.rate || 0, month,
    daysToDelivery: Math.max(0, month * 30 - f.day),
    stability: 'normal', stabilityDays: 0, volume: 0, orderCount: 0,
    makerInventory: [], activeEvents: [],
    traders, paused: false, speed: replay.speed, playerJoined: true, tickMs: 60000,
  };
}

function updateReplayBar() {
  if (!replay.active || !summary) return;
  $('#rpName').textContent = replay.name || '回放';
  $('#rpPos').textContent = `第 ${summary.day} 天 · tick ${summary.tick}/60 · 帧 ${replay.pos + 1}/${replay.frames.length}`;
  $('#rpPlay').innerHTML = I(replay.playing ? 'pause' : 'play');
  $('#rpPlay').title = replay.playing ? '暂停回放' : '继续回放';
  $('#rpSpeed').value = String(replay.speed);
  const fill = $('#rpBarFill');
  if (fill) fill.style.width = ((replay.pos + 1) / replay.frames.length * 100).toFixed(2) + '%';
}

function applyReplayFrame(i) {
  if (!replay.frames.length) return;
  replay.pos = Math.max(0, Math.min(replay.frames.length - 1, i));
  const f = replay.frames[replay.pos];
  summary = replaySummaryOf(f, replay.pos);
  // 镇上的住宅等级/情绪跟随快照（state 是回放用的副本，退出时整体丢弃）
  if (state?.traders) {
    (summary.traders || []).forEach((st, k) => {
      const t = state.traders[k];
      if (t) { t.house_level = st.houseLevel; t.sentiment = st.sentiment; }
    });
  }
  // 历史行情（增量传输增强版）：回放曲线由 drawIndexChart 直接从 replay.frames 构造，
  // 不再借道 history 全局变量；live 缓存 histCache 在回放期间不受影响
  events = replay.events.filter(e => e.day <= f.day).slice(-60);
  chats = replay.chats.filter(c => c.day <= f.day).slice(-60);
  // 新出现的一对对话触发"走过去聊"的动画（回放时也能看到居民走动）
  const fresh = chats.filter(c => c.id && !seenChatIds.has(c.id) && c.target_name);
  chats.forEach(c => c.id && seenChatIds.add(c.id));
  if (fresh.length) scheduleChatWalk(fresh[fresh.length - 1]);
  renderAll();
  updateReplayBar();
}

function replayIntervalMs() { return Math.max(24, Math.round(700 / (replay.speed || 1))); }

function startReplayTimer() {
  if (replay.timer) clearInterval(replay.timer);
  replay.timer = setInterval(() => {
    if (!replay.active || !replay.playing) return;
    if (replay.pos >= replay.frames.length - 1) { finishReplay(); return; }
    applyReplayFrame(replay.pos + 1);
  }, replayIntervalMs());
}

async function startReplay(name) {
  if (!name) return;
  if (replay.active) await exitReplay(false);
  const q = encodeURIComponent(name);
  let idx;
  try { idx = await api('/api/replay/index?save=' + q); }
  catch (e) { alert('回放加载失败：' + (e.message || e)); return; }
  if (!idx.frames) { alert('该存档还没有历史快照，暂时无法回放。'); return; }
  let frames = [], after = 0;
  for (let guard = 0; guard < 30; guard++) {
    let r;
    try { r = await api(`/api/replay/frames?save=${q}&after=${after}&limit=2000`); }
    catch (e) { alert('回放加载失败：' + (e.message || e)); return; }
    const got = r.frames || [];
    frames = frames.concat(got);
    if (got.length < 2000) break;
    after = r.lastSeq;
  }
  if (!frames.length) { alert('该存档没有可回放的帧。'); return; }
  let logs;
  try { logs = await api('/api/replay/logs?save=' + q); }
  catch (e) { alert('回放加载失败：' + (e.message || e)); return; }
  replay.baseState = state;
  replay.baseSummary = summary;
  replay.baseEvents = events;
  replay.baseChats = chats;

  replay.frames = frames;
  replay.events = logs.events || [];
  replay.chats = logs.chats || [];
  replay.name = name;
  replay.pos = 0;
  replay.speed = 4;
  replay.playing = true;
  replay.active = true;
  // 回放用 state 的副本，避免把历史数据写进实时对象
  state = JSON.parse(JSON.stringify(replay.baseState || {}));
  // 快照进入回放前的已见对话集合：回放期间重置为空以驱动回放走动，退出时恢复，避免把回放期间的对话当新消息重播走动
  replay.baseSeenChatIds = seenChatIds;
  seenChatIds = new Set();
  chatsInitialized = true;
  document.body.classList.add('replaying');
  lockSetupButtonsInReplay();
  $('#replayBar').classList.remove('hidden');
  $('#saveModal').classList.add('hidden');
  buildObstacleGrid();
  applyReplayFrame(0);
  startReplayTimer();
}

function replayPause() { replay.playing = false; updateReplayBar(); }
function replayResume() {
  if (!replay.active) return;
  if (replay.pos >= replay.frames.length - 1) { applyReplayFrame(0); }
  replay.playing = true;
  startReplayTimer();
  updateReplayBar();
}
function replayToggle() { replay.playing ? replayPause() : replayResume(); }

function replayStep(n) {
  if (!replay.active) return;
  replayPause();
  applyReplayFrame(replay.pos + n);
}

function replayJumpEnd() {
  if (!replay.active) return;
  replayPause();
  applyReplayFrame(replay.frames.length - 1);
  finishReplay();
}

function finishReplay() {
  replay.playing = false;
  if (replay.timer) { clearInterval(replay.timer); replay.timer = null; }
  updateReplayBar();
  $('#replayEndText').innerHTML =
    `存档「<b>${esc(replay.name)}</b>」已回放到最后一帧（第 <b>${summary?.day ?? '?'}</b> 交易日）。<br>是否从这个存档继续往下玩？`;
  $('#replayEndModal').classList.remove('hidden');
}

/** 回放期间禁用「设置/重置」入口：回放是只读历史视图，配置与重置只对实时存档有意义 */
function lockSetupButtonsInReplay() {
  [['#btnSettings', '设置：交易员性格 / AI 大模型'], ['#btnReset', '重置世界']].forEach(([id, tip]) => {
    const b = $(id); if (!b) return;
    b.disabled = replay.active;
    b.title = replay.active ? '回放中不可操作，请先退出回放' : tip;
  });
}

async function exitReplay(reload) {
  replay.playing = false;
  if (replay.timer) { clearInterval(replay.timer); replay.timer = null; }
  document.body.classList.remove('replaying');
  $('#replayBar').classList.add('hidden');
  $('#replayEndModal').classList.add('hidden');
  replay.active = false;
  lockSetupButtonsInReplay();
  replay.frames = [];
  replay.pos = 0;
  state = replay.baseState;
  summary = replay.baseSummary;
  events = replay.baseEvents;
  chats = replay.baseChats;
  // 退出回放：live 历史曲线缓存（histCache）未被回放污染，直接重绘；
  // 回放期间引擎新增的行情点由恢复后的 3-tick 按需刷新补齐
  loadHistoryFor(currentIndexKey());
  // 恢复进入回放前的已见对话快照：回放期间引擎新产生的对话不作为 fresh 调度走动动画
  if (replay.baseSeenChatIds) seenChatIds = replay.baseSeenChatIds;
  replay.baseSeenChatIds = null;
  selectedTrader = null;
  if (reload) {
    await loadAll();
    await loadChats();
  } else {
    buildObstacleGrid();
    renderAll();
  }
}

async function replayContinueSave() {
  const name = replay.name;
  try {
    await post('/api/saves/switch', { name });
    await exitReplay(false);
    await loadAll();
    await loadChats();
    await loadSaves();
  } catch (e) { alert(e.message || e); }
}

// ---------- AI 大模型设置（表单由 Setup 向导/设置面板渲染，这里只负责读写值） ----------
let llmCfg = null;
// 向导第 2 步填过但尚未保存的值：进入第 3 步后表单已卸载，提交时要用它而不是服务器旧配置
function llmForm() {
  const base = Setup.llmDraft || llmCfg || {};
  const val = (id, fb) => { const n = $(`#${id}`); return n ? n.value : fb; };
  const feat = (id, key) => { const n = $(`#${id}`); return n ? n.checked : ((base.features || {})[key] !== false); };
  return {
    base_url: (val('llmBaseUrl', base.base_url) || '').trim(),
    api_key: val('llmApiKey', base.api_key) || '',
    model: (val('llmModel', base.model) || '').trim(),
    // 四类任务开关：关掉后走引擎里的规则/模板兜底
    features: {
      dialog: feat('featDialog', 'dialog'),
      diary: feat('featDiary', 'diary'),
      strategy: feat('featStrategy', 'strategy'),
      event: feat('featEvent', 'event'),
    },
    // 推理强度：空 = 不发送该字段（非推理模型）
    reasoning_effort: val('llmReasoning', base.reasoning_effort) || '',
  };
}
async function loadLlmConfig() {
  try {
    llmCfg = await api('/api/llm/config');
    // 回填协同（高2/中10）：存在第②步草稿时一律尊重草稿不覆盖；否则只填空输入框（用户在途输入不被覆盖）
    const hasDraft = !!Setup.llmDraft;
    const set = (id, v) => { const n = $(`#${id}`); if (n && !hasDraft && !n.value) n.value = v; };
    const chk = (id, v) => { const n = $(`#${id}`); if (n && !hasDraft) n.checked = v; };
    set('llmBaseUrl', llmCfg.base_url || '');
    set('llmApiKey', llmCfg.api_key || '');
    set('llmModel', llmCfg.model || '');
    set('llmReasoning', llmCfg.reasoning_effort || '');
    const f = llmCfg.features || {};
    chk('featDialog', f.dialog !== false);
    chk('featDiary', f.diary !== false);
    chk('featStrategy', f.strategy !== false);
    chk('featEvent', f.event !== false);
    if ($('#liveSpeed') && summary) $('#liveSpeed').value = String(summary.speed || 1);
    const badge = $('#llmStatus');
    if (badge) {
      badge.innerHTML = `${I('settings')} ${esc(llmCfg.model || '未配置')}`;
      badge.title = `叙事 AI：${llmCfg.model} @ ${llmCfg.base_url}（点击修改）`;
    }
  } catch (e) {
    const badge = $('#llmStatus');
    if (badge) badge.textContent = 'AI 设置';
  }
}
async function refreshModels() {
  const hint = $('#modelHint');
  const btn = $('#btnRefreshModels');
  btn.disabled = true;
  hint.textContent = '正在拉取模型列表…';
  try {
    const c = llmForm();
    const qs = new URLSearchParams({ base_url: c.base_url, api_key: c.api_key });
    const r = await api('/api/llm/models?' + qs.toString());
    if (r.error) throw new Error(r.error);
    const models = r.models || [];
    $('#llmModelList').innerHTML = models.map(m => `<option value="${esc(m)}"></option>`).join('');
    hint.textContent = models.length
      ? `已拉取 ${models.length} 个模型，可从下拉列表选择或手动填写`
      : 'API 返回空列表，请检查地址是否正确，也可手动填写模型名';
  } catch (e) {
    hint.textContent = '拉取失败：' + (e.message || e) + '（可手动填写模型名）';
  } finally {
    btn.disabled = false;
  }
}
async function testLlm() {
  const out = $('#llmTestResult');
  const btn = $('#btnTestLlm');
  if (btn) btn.disabled = true; // 防重复点击：请求在途时禁用测试按钮
  Setup.llmDraft = llmForm();
  if (out) { out.className = 'field-note'; out.textContent = '正在测试连接…'; }
  try {
    const r = await post('/api/llm/test', { config: llmForm() });
    if (!r.ok && r.error) throw new Error(r.error);
    Setup.testState = 'ok';
    if (out) { out.className = 'field-note ok'; out.textContent = `连接正常（${r.model}）：${r.reply || '(空回复)'}`; }
  } catch (e) {
    Setup.testState = 'err';
    if (out) { out.className = 'field-note err'; out.textContent = '测试失败：' + (e.message || e); }
  } finally {
    if (btn) btn.disabled = false;
  }
}


// ============================================================
// 真人玩家：加入游戏 / 我的账户（现货 + 期货）
// 只有加入后引擎才切到 60 秒/tick，平时 AI 交易员自动交易、1 秒/tick 快进。
// ============================================================
let meData = null;
const shortName = (id) => (data?.commodities || []).find(c => c.id === id)?.short || id || '';
function houseCap(level) {
  const hs = data?.houseLevels || [];
  if (!level || level <= 0 || !hs.length) return 0;
  return hs[Math.min(level, hs.length) - 1].capacity || 0;
}
function renderMe() {
  if (!meData?.player) return;
  const p = meData.player;
  const cc = data?.commodities || [];
  $('#meName').textContent = `${p.name} · 第 ${meData.day} 交易日 · ${p.is_player ? `第 ${(summary?.traders||[]).length} 位交易员` : ''}`;
  const st = (l, v) => `<div class="detail-stat"><div class="l">${l}</div><div class="v">${v}</div></div>`;
  const used = (p.inventory || []).reduce((a, h) => a + h.qty, 0);
  const cap = houseCap(p.house_level);
  $('#meStats').innerHTML = [
    st('净资产', '¥' + fmt(p.net_worth)), st('现金', '¥' + fmt(p.cash)), st('今日', pct(p.day_return || 0)),
    st('仓库', `${used.toFixed(1)} / ${cap}`), st('负债', '¥' + fmt((p.debt || 0) + (p.peer_debt || 0))), st('情绪', Math.round(p.sentiment || 0)),
  ].join('');
  for (const sel of ['#meSpotCommodity', '#meFutCommodity']) {
    const el2 = $(sel);
    if (el2 && !el2.options.length) el2.innerHTML = cc.map(c => `<option value="${c.id}">${esc(c.name)}</option>`).join('');
  }
  const orders = meData.orders || [];
  $('#meOrders').innerHTML = orders.length
    ? orders.map(o => `<div class="me-order">
        <span class="side ${o.side}">${o.side === 'buy' ? '买' : '卖'}</span>
        <span>${esc(shortName(o.commodity))}</span>
        <span>${o.qty.toFixed(2)} 手</span>
        <span class="px">@${Math.round(o.price).toLocaleString()}</span>
        <button class="ctl small" data-cancel="${esc(o.id)}">撤单</button></div>`).join('')
    : '<div style="color:#8a7355;font-size:11px">暂无挂单</div>';
  const pos = (p.positions || []).filter(x => Math.abs(x.qty) > 1e-4)
    .map(x => `${x.qty > 0 ? '多' : '空'} ${shortName(x.commodity)} ${Math.abs(x.qty).toFixed(2)} 手 @${Math.round(x.avg_cost)}`)
    .join('、') || '空仓';
  const inv = (p.inventory || []).filter(h => h.qty > 1e-4)
    .map(h => `${shortName(h.commodity)} ${h.qty.toFixed(3)}`).join('、') || '空';
  $('#meHoldings').textContent = `期货：${pos}\n仓库：${inv}\n库容占用：${used.toFixed(2)} / ${cap}（现货买入会占库容，满了就买不进）`;
  // 破产流浪后给玩家自主安家入口（AI 的自动安置对玩家跳过）
  const homeBox = $('#meHome');
  if (homeBox) {
    const homeless = (p.house_level || 0) <= 0;
    homeBox.style.display = homeless ? '' : 'none';
    if (homeless) {
      const lv1 = (data?.houseLevels || [])[0] || {};
      const buy = (lv1.labor || 30000) + 15000;
      const rent = Math.round((lv1.labor || 30000) / 20);
      const note = $('#meHomeNote');
      if (note) note.textContent = `当前露宿街头，库容 0。买房约需现金 ¥${buy.toLocaleString()}（含周转缓冲），租房月租约 ¥${rent.toLocaleString()}（需备 3 个月租金）。当前现金 ¥${fmt(p.cash)}。`;
    }
  }
}
async function openMe() {
  meData = await api('/api/player');
  if (!meData?.joined) { alert('你还没有加入游戏，先点顶栏「加入游戏」。'); return; }
  renderMe();
  $('#meModal').classList.remove('hidden');
}
async function refreshMe() {
  meData = await api('/api/player');
  if (meData?.joined) renderMe();
  summary = await api('/api/summary');
  await loadEconomy();
  renderAll();
  if (!meData?.joined) $('#meModal').classList.add('hidden');
}
async function meSpot(action) {
  const commodity = $('#meSpotCommodity').value;
  const qty = parseFloat($('#meSpotQty').value);
  if (!(qty > 0)) { alert('请输入数量（单位）'); return; }
  try {
    await post('/api/player/spot', { action, commodity, qty });
    $('#meSpotQty').value = '';
    await refreshMe();
  } catch (e) { alert(e.message || e); }
}
async function meOrder() {
  const commodity = $('#meFutCommodity').value;
  const side = $('#meFutSide').value;
  const qty = parseFloat($('#meFutQty').value);
  const price = parseFloat($('#meFutPrice').value) || 0;
  if (!(qty > 0)) { alert('请输入手数'); return; }
  try {
    await post('/api/player/order', { commodity, side, qty, price });
    $('#meFutQty').value = ''; $('#meFutPrice').value = '';
    await refreshMe();
  } catch (e) { alert(e.message || e); }
}
async function meCancel(id) {
  try {
    await post('/api/player/cancel', { id });
    await refreshMe();
  } catch (e) { alert(e.message || e); }
}
async function meHouse(action) {
  try {
    await post('/api/player/house', { action });
    await refreshMe();
  } catch (e) { alert(e.message || e); }
}
async function doJoin() {
  const name = ($('#joinName').value || '').trim();
  if (!name) { alert('请输入昵称'); return; }
  try {
    await post('/api/player/join', { name });
    $('#joinModal').classList.add('hidden');
    await loadAll();
    await loadChats();
    await openMe();
  } catch (e) { alert(e.message || e); }
}
async function leaveGame() {
  if (!confirm('离开小镇会先平掉全部持仓、把仓库物资折现，然后退出。确定离开吗？')) return;
  try {
    await post('/api/player/leave', {});
    $('#meModal').classList.add('hidden');
    await loadAll();
    await loadChats();
  } catch (e) { alert(e.message || e); }
}

/** 小镇实景风格控件（设置页与向导第③步共用）：localStorage 偏好即时生效，不随 setup 提交 */
function renderStyleControlHtml() {
  return `<div class="live-speed">
    <label for="renderStyle">小镇实景风格</label>
    <select id="renderStyle" title="切换小镇实景的绘制风格（立即生效）">
      <option value="minimal"${renderStyle === 'minimal' ? ' selected' : ''}>简约（JSON 数据驱动 · 默认）</option>
      <option value="pixel"${renderStyle === 'pixel' ? ' selected' : ''}>像素（经典贴图）</option>
    </select>
    <span class="hint">简约：按场景 JSON 坐标绘制，流量最小；像素：经典贴图渲染，首次启用需加载场景矩阵与贴图（约 1.1MB）。选择后立即生效</span>
  </div>`;
}

// ============================================================
// 开局向导 / 设置弹窗（同一套面板，两种模式）
//  · start / reset / newSave：三步向导 —— ① 交易员 ② AI 大模型 ③ 开始游戏
//  · settings：两个标签页 —— 交易员 / AI 大模型，保存后就地生效（不重置世界）
// ============================================================
/** 交易员当前生效的人设：开局设置改写后随 summary.profile 下发；回放旧帧回退到规则人设表 */
function personaOf(t) {
  if (!t) return {};
  if (t.profile) return t.profile;
  if (t.isPlayer) return { color: '#c2620a', style: '自己的节奏', desc: '真人玩家：自己看盘、自己下单、自己承担盈亏。', voice: '' };
  return (data?.personas || []).find(x => x.id === t.persona) || {};
}
const aiCount = () => (summary?.traders || []).filter(t => !t.isPlayer).length;
const presetOf = (base) => (data?.personas || []).find(p => p.id === base) || (data?.personas || [])[0] || {};
/** 默认阵容人设：core:true 的经典八人（扩展人设只进随机池）；旧数据无 core 标记时回退前 8 个 */
const corePersonas = () => {
  const ps = data?.personas || [];
  const core = ps.filter(p => p.core);
  return core.length ? core : ps.slice(0, 8);
};
const presetSpec = (p) => ({ base: p.id, name: p.name || '', style: p.style || '', desc: p.desc || '', voice: p.voice || '' });
/** 角色名数据库：随机生成时抽人格文字（名字/风格/描述/语气），数值参数由 base 人设提供 */
const namePool = () => data?.personaNames || [];
/** 按风险档取人设模板：与后端 personas_by_risk_tier 同口径，用于名字+参数解耦组合 */
const personasForTier = (tier) => {
  const ps = data?.personas || [];
  const m = ps.filter(p => tier === 'high' ? p.risk >= 0.75 : tier === 'low' ? p.risk <= 0.45 : (p.risk > 0.45 && p.risk < 0.75));
  return m.length ? m : ps;
};
const randomOf = (arr) => arr[Math.floor(Math.random() * arr.length)];
const cleanSpec = (s) => ({ base: s.base, name: String(s.name || '').trim(), style: String(s.style || '').trim(), desc: String(s.desc || '').trim(), voice: String(s.voice || '').trim() });
const riskTag = (p) => p.risk >= 0.75 ? '高风险' : p.risk >= 0.55 ? '中风险' : '低风险';
const horizonTag = (p) => { const pl = p.plan || {}; return pl.intradayOnly ? '日内' : (pl.minHoldDays || 0) >= 10 ? '长期' : (pl.minHoldDays || 0) >= 3 ? '波段' : '灵活'; };
const favNames = (p) => (p.favorites || []).map(id => (data?.commodities || []).find(c => c.id === id)?.name || id).join('、') || '无';

const SETUP_STEPS = [
  { key: 'traders', label: '交易员', ic: 'traders' },
  { key: 'llm', label: 'AI 大模型', ic: 'settings' },
  { key: 'start', label: '开始游戏', ic: 'play' },
];
const SETUP_COPY = {
  start:    { title: '开局设置', intro: '先决定小镇里有谁、他们是什么脾气，再配置叙事 AI，然后开始游戏。' },
  reset:    { title: '重置世界 · 新的开局', intro: '当前存档会被重置为第 1 天：公告、对话与回放记录清空，世界按下面的阵容重新开始。' },
  newSave:  { title: '新建存档 · 新的开局', intro: '会创建一个新存档并切换过去，从第 1 天开始；当前存档的进度原样保留。' },
  settings: { title: '设置', intro: '调整交易员的性格、名字与人数，或修改大模型配置。保存后立即生效，不会重置世界。' },
};

// ---------- 设置界面屏蔽罩 + 后端暂停衔接 ----------
// 设置弹窗打开期间：背后画面用屏蔽罩遮蔽（z-45，低于 #setupModal 的 50）；
// settings/reset 模式在 running 档打开时通知后端暂停（POST /api/settings-pause），关闭时统一恢复。
let settingsPauseHeld = false;
function showSetupShield() {
  // fail-safe：元素缺失静默跳过，不阻断设置流程
  $('#setupShield')?.classList.remove('hidden');
}
function hideSetupShield() {
  $('#setupShield')?.classList.add('hidden');
}
/** settings/reset 打开且世界 running 时通知后端暂停（fire-and-forget，失败仅告警，可离线编辑） */
function requestSettingsPause() {
  if (settingsPauseHeld) return; // 已持有暂停（如 settings 内转 reset）不重复发送
  if (summary?.setupStatus !== 'running') return; // 非 running 档引擎本就暂停，无需请求
  settingsPauseHeld = true; // 乐观置位：close 早于响应到达时也能正确发送恢复请求
  post('/api/settings-pause', { open: true }).then((r) => {
    if (summary && r && typeof r === 'object' && 'settingsPaused' in r) summary.settingsPaused = r.settingsPaused === true;
    updateSetupPauseBadge();
  }).catch((e) => { settingsPauseHeld = false; console.warn('暂停游戏失败（设置界面仍可离线编辑）', e); });
}
/** 关闭恢复：仅当此前发送过 open:true 且档位仍 running 时发 open:false；幂等，重复调用不重复发送 */
function releaseSettingsPause() {
  if (!settingsPauseHeld) return;
  settingsPauseHeld = false;
  if (summary?.setupStatus !== 'running') return;
  post('/api/settings-pause', { open: false }).catch((e) => console.warn('恢复游戏失败（等待自愈兜底）', e));
}
/** 自愈兜底：后端仍暂停但设置界面并未打开（后端重启残留/刷新丢失）时自动恢复，防游戏永久停摆 */
function selfHealSettingsPause() {
  if (summary?.settingsPaused !== true) return; // 旧后端无该字段（undefined）静默降级
  if (!$('#setupModal')?.classList.contains('hidden')) return; // 设置界面确实开着，无需自愈
  if (settingsPauseHeld) return; // 关闭恢复在途，交给 releaseSettingsPause
  post('/api/settings-pause', { open: false }).catch((e) => console.warn('自愈恢复游戏失败', e));
}
/** settings 面板头部暂停徽标：数据源为 open 时 post 响应或 loadAll 后的 summary.settingsPaused */
function updateSetupPauseBadge() {
  const badge = $('#setupPauseBadge');
  if (!badge) return;
  const show = Setup.mode === 'settings' && summary?.settingsPaused === true
    && !$('#setupModal').classList.contains('hidden');
  badge.classList.toggle('hidden', !show);
}
/** 关闭设置界面统一收尾：隐藏屏蔽罩 + 释放后端暂停（幂等），全部关闭路径调用 */
function closeSetupTeardown() {
  hideSetupShield();
  releaseSettingsPause();
}

const Setup = {
  mode: 'start', step: 0, draft: [], llmDraft: null, testState: '', saveName: '',
  // 5.17 强模态：configuring/ready 态配置页不可关闭（遮罩/关闭按钮均不生效），完成配置才能离开
  locked: false,
  // locked 强模态是否从启动菜单进入：是则 foot 提供「返回菜单」出口（不改后端状态）
  fromMenu: false,
  // 双补贴发放时限（5.16）：各自独立、默认 1、范围 1~12 整数
  subMonths: 1, housingSubMonths: 1,
  // LLM 显式跳过标记（5.17-4②：必须显式决策——有效配置或明确跳过走规则版）
  llmSkipped: false,
  isWizard() { return this.mode !== 'settings'; },
  get limits() { return { min: summary?.traderLimits?.min ?? 2, max: summary?.traderLimits?.max ?? 16 }; },
  get steps() { return this.isWizard() ? SETUP_STEPS : SETUP_STEPS.slice(0, 2); },
  /** 当前世界是否已经在进行（重置会丢进度） */
  get inProgress() { return (summary?.day || 1) > 1 || (summary?.traders || []).some(t => t.isPlayer); },

  open(mode, opts = {}) {
    // 小镇基础数据（人设库）未加载时拒绝打开：否则会渲染出空阵容并可能存成空档
    if (!(data?.personas || []).length) { alert('小镇数据尚未加载，请稍后重试'); return; }
    this.mode = mode; this.step = 0; this.testState = ''; this.llmDraft = null; this.saveName = opts.saveName || '';
    this.fromMenu = !!opts.fromMenu;
    this.locked = !!opts.locked;
    // 草稿 key（问题5）：newSave 与 'current' 隔离——无显式存档名固定 'newSave'，崩溃刷新后
    // 重开 newSave 仍可恢复；settings 固定 current；start 沿用显式存档名或 'current'
    const draftKey = mode === 'newSave' ? (this.saveName || 'newSave')
      : mode === 'settings' ? 'current' : (this.saveName || undefined);
    // 双时限回填：就绪态用 summary 里的存档现值，新档用 localStorage 草稿，缺省 1
    const sm = Number(summary?.subsidyMonths), hm = Number(summary?.housingSubsidyMonths);
    const draftSaved = loadSetupDraft(draftKey);
    this.subMonths = clampMonth(Number.isFinite(sm) && sm > 0 ? sm : draftSaved?.subMonths) || 1;
    this.housingSubMonths = clampMonth(Number.isFinite(hm) && hm > 0 ? hm : draftSaved?.housingSubMonths) || 1;
    this.llmSkipped = draftSaved?.llmSkipped === true;
    const saved = summary?.setup?.traders || [];
    this.draft = saved.length
      ? saved.map(s => ({ base: s.base, name: s.name, style: s.style, desc: s.desc, voice: s.voice || '' }))
      : (summary?.traders || []).filter(t => !t.isPlayer).map(t => {
          const p = personaOf(t);
          return { base: t.persona || p.base || 'trend', name: t.name || p.name || '', style: p.style || '', desc: p.desc || '', voice: p.voice || '' };
        });
    // newSave 草稿最优先：崩溃前未提交的阵容必须生效，不能被服务器旧配置顶掉；其余模式维持现优先级
    if (mode === 'newSave' && draftSaved?.draft?.length) this.draft = draftSaved.draft;
    else if (!this.draft.length && draftSaved?.draft?.length) this.draft = draftSaved.draft;
    if (!this.draft.length) {
      // 默认阵容只取 core 经典八人；108 个扩展人设仅进「随机性格」池（poolOf）
      this.draft = corePersonas().map(presetSpec);
    }
    $('#setupModal').classList.remove('hidden');
    showSetupShield();
    // settings/reset 打开即通知后端暂停游戏（running 档），关闭时统一恢复
    if (mode === 'settings' || mode === 'reset') requestSettingsPause();
    // 强模态：隐藏关闭按钮，遮罩点击由 close() 拦截
    const closer = $('#closeSetupModal');
    if (closer) closer.style.display = this.locked ? 'none' : '';
    this.render();
    updateSetupPauseBadge();
  },
  async close() {
    if (this.locked) return;  // 5.17-2：配置页强模态，完成配置前不得关闭（后端 409 兜底）
    if (startupNewGameFlow) { returnToStartupMenu(); return; }
    $('#setupModal').classList.add('hidden');
    // 清空向导正文：残留的表单 DOM 会让下一次打开读到上一档的输入
    $('#setupBody').innerHTML = '';
    closeSetupTeardown();
  },

  render() {
    const wiz = this.isWizard();
    const copy = SETUP_COPY[this.mode];
    this.step = clamp(this.step, 0, this.steps.length - 1);
    const title = $('#setupTitle'), intro = $('#setupIntro'), steps = $('#setupSteps'), body = $('#setupBody');
    title.innerHTML = `${I('settings')} ${copy.title}`;
    intro.textContent = copy.intro;
    steps.innerHTML = this.steps.map((s, i) => {
      const cls = ['setup-step'];
      if (i === this.step) cls.push('active'); else if (wiz && i < this.step) cls.push('done');
      if (!wiz || i < this.step) cls.push('clickable');
      return `<div class="${cls.join(' ')}" data-step="${i}"><span class="num">${wiz && i < this.step ? I('check') : i + 1}</span>${I(s.ic)} ${s.label}</div>`;
    }).join('');
    const key = this.steps[this.step].key;
    const prevList = body.querySelector('.trader-edit-list');
    const keepScroll = key === 'traders' && prevList ? prevList.scrollTop : 0;
    body.innerHTML = key === 'traders' ? this.renderTraders() : key === 'llm' ? this.renderLlm() : this.renderStart();
    const list = body.querySelector('.trader-edit-list');
    if (list) list.scrollTop = keepScroll;
    if (key === 'llm') loadLlmConfig().catch(() => {});
    // 第③步输入绑定：双时限即时校验（钳位 1~12）与草稿写入；LLM 跳过复选框落草稿
    if (key === 'start') {
      const bind = (id, fn) => { const el = $(id); if (el) el.onchange = fn; };
      bind('#setupSubMonths', () => { Setup.subMonths = clampMonth($('#setupSubMonths').value); saveSetupDraft(); Setup.render(); });
      bind('#setupHousingSubMonths', () => { Setup.housingSubMonths = clampMonth($('#setupHousingSubMonths').value); saveSetupDraft(); Setup.render(); });
      bind('#setupSaveName', () => saveSetupDraft());
      const skipEl = $('#llmSkip');
      if (skipEl) skipEl.onchange = () => { Setup.llmSkipped = skipEl.checked; saveSetupDraft(); };
    }
    this.renderFoot(key);
    [title, steps, body, $('#setupFoot')].forEach(n => window.mountIcons && mountIcons(n));
    // 小镇实景风格：localStorage 偏好即时生效（不随 setup 提交）；llm/start 步共用控件，traders 步无此控件
    const rs = $('#renderStyle');
    if (rs) {
      rs.value = renderStyle;
      rs.onchange = () => setRenderStyle(rs.value);
    }
  },

  renderTraders() {
    const { min, max } = this.limits;
    const ps = data?.personas || [];
    const rows = this.draft.map((s, i) => {
      const p = presetOf(s.base);
      return `<div class="trader-edit" data-i="${i}">
        <div class="te-avatar" style="color:${safeColor(p.color, '#6b4f2a')}" title="${esc(p.name || s.base)}">${I(s.base)}</div>
        <div class="te-main">
          <div class="te-row">
            <input class="te-name" data-f="name" maxlength="12" value="${esc(s.name)}" placeholder="名字">
            <select data-f="base" title="基础人设：决定风控参数、偏好品种与图标">${ps.map(x => `<option value="${esc(x.id)}"${x.id === s.base ? ' selected' : ''}>${esc(x.name)} · ${esc(x.style)}</option>`).join('')}</select>
          </div>
          <input data-f="style" maxlength="24" value="${esc(s.style)}" placeholder="交易风格，例如：主线龙头，趋势主升">
          <textarea data-f="desc" maxlength="160" rows="2" placeholder="性格与人设：交易习惯、脾气、原则……">${esc(s.desc)}</textarea>
          <input data-f="voice" maxlength="160" value="${esc(s.voice)}" placeholder="说话语气 / 口头禅（影响对话与日记）">
          <div class="te-tags"><span>${I('alert')} ${riskTag(p)}</span><span>${I('normal')} ${horizonTag(p)}</span><span>${I('chart')} 偏好 ${esc(favNames(p))}</span>
            <button class="idx-tab" data-act="restore" data-i="${i}">还原为「${esc(p.name)}」预设</button></div>
        </div>
        <button class="ctl small danger" data-act="remove" data-i="${i}" title="移除这位交易员"${this.draft.length <= min ? ' disabled' : ''}>${I('trash')}</button>
      </div>`;
    }).join('');
    return `<div class="setup-toolbar">
        <div class="count-step"><button class="ctl small" data-act="dec" title="减少一位"${this.draft.length <= min ? ' disabled' : ''}>${I('minus')}</button><b>${this.draft.length}</b> 位交易员<button class="ctl small" data-act="inc" title="增加一位"${this.draft.length >= max ? ' disabled' : ''}>${I('plus')}</button></div>
        <span class="hint">${min}~${max} 位。基础人设决定风控参数与偏好品种；名字、风格、性格、语气会进入大模型提示词。人设池 ${ps.length} 种 + 角色名库 ${namePool().length} 条，「随机性格」按风险档组合（名字与参数解耦）</span>
        <span class="spacer"></span>
        <button class="ctl small" data-act="shuffle">${I('shuffle')} 随机性格</button>
        <button class="ctl small" data-act="defaults">恢复默认阵容</button>
      </div>
      <div class="trader-edit-list">${rows}</div>`;
  },

  renderLlm() {
    const full = !this.isWizard();
    // 往返不丢输入：第②步草稿（地址/密钥/模型/开关/推理强度）直接作为初始 value 回填
    const d = this.llmDraft || {};
    const f = d.features || {};
    const featChk = (k) => f[k] !== false ? ' checked' : '';
    // settings 模式没有「暂不使用」开关：替换为提示文案（模型开关仅开局可定）
    const skipRow = this.isWizard()
      ? `<label class="llm-skip-row"><input type="checkbox" id="llmSkip"${this.llmSkipped ? ' checked' : ''}> 暂不使用大模型（对话/日记/策略/事件全部走规则版）</label>`
      : `<p class="hint">模型开关仅开局可定，运行中可修改地址/模型/密钥。</p>`;
    return `
  <p class="hint">大模型负责四件事：角色间对话、每日投资日记、次日交易策略、小镇随机事件。采用标准 OpenAI 协议，可对接 Ollama / vLLM / OpenAI 兼容服务；修改后立即生效并自动保存。${full ? '关掉某一项时由引擎内置规则兜底。' : '功能开关与运行速度可在游戏内「设置」里调整。'}</p>
  ${skipRow}
  <div class="form-row"><label>API 地址</label><div class="field">
    <input id="llmBaseUrl" value="${esc(d.base_url || '')}" placeholder="例如：http://127.0.0.1:11434/v1">
    <div class="field-note">OpenAI 兼容端点根地址，不含 /chat/completions</div>
  </div></div>
  <div class="form-row"><label>API Key</label><div class="field">
    <input id="llmApiKey" type="password" value="${esc(d.api_key || '')}" placeholder="本地 Ollama 可随意填写，如 ollama">
    <div class="field-note">以 Bearer 方式发送；本地服务通常不校验</div>
  </div></div>
  <div class="form-row"><label>模型名称</label><div class="field">
    <div class="model-picker">
      <input id="llmModel" list="llmModelList" value="${esc(d.model || '')}" placeholder="例如：qwen3:8b、gpt-4o-mini">
      <datalist id="llmModelList"></datalist>
      <button id="btnRefreshModels" class="ctl small" title="拉取可用模型列表">${I('refresh')}</button>
    </div>
    <div class="field-note" id="modelHint">点击刷新按钮从 API 地址拉取模型列表，也可直接手动填写</div>
  </div></div>
  ${full ? `
  <div class="form-row"><label>推理强度</label><div class="field">
    <select id="llmReasoning" title="仅对推理型模型生效">
      <option value=""${d.reasoning_effort ? '' : ' selected'}>不发送（非推理模型）</option>
      ${['minimal', 'low', 'medium', 'high'].map(v => `<option value="${v}"${d.reasoning_effort === v ? ' selected' : ''}>${v}</option>`).join('')}
    </select>
    <div class="field-note">仅对推理型模型生效：调低可显著减少思考 token 与延迟</div>
  </div></div>
  <div class="ai-features">
    <label><input type="checkbox" id="featDialog"${featChk('dialog')}>${I('talk')}角色间对话 / 选择对话对象</label>
    <label><input type="checkbox" id="featDiary"${featChk('diary')}>${I('diary')}每日投资日记</label>
    <label><input type="checkbox" id="featStrategy"${featChk('strategy')}>${I('target')}次日交易策略（现货 / 期货）</label>
    <label><input type="checkbox" id="featEvent"${featChk('event')}>${I('event')}小镇随机事件</label>
  </div>
  <div class="live-speed">
    <label for="liveSpeed">运行速度</label>
    <select id="liveSpeed" title="玩家在局时的推进速度（暂停/单步只在回放时提供）">
      <option value="1">1×（60 秒一 tick）</option>
      <option value="4">4×</option><option value="16">16×</option><option value="60">60×（约 1 分钟一天）</option>
    </select>
     <span class="hint">玩家在局时按此倍速推进；无玩家时自动 1 秒/tick 快进。选择后点「保存设置」统一提交生效</span>
  </div>` : ''}
  ${renderStyleControlHtml()}
  <div class="settings-actions">
    <button id="btnTestLlm" class="ctl">${I('chat')}测试连接</button>
  </div>
  <div id="llmTestResult" class="field-note" style="margin-top:8px"></div>`;
  },

  renderStart() {
    const llm = llmForm();
    const chips = this.draft.map(s => { const p = presetOf(s.base); return `<span class="setup-chip">${I(s.base)} ${esc(s.name || p.name)}</span>`; }).join('');
    const day = summary?.day || 1;
    const hasPlayer = (summary?.traders || []).some(t => t.isPlayer);
    const testBadge = this.testState === 'ok' ? '<span class="field-note ok">已测试连接</span>'
      : this.testState === 'err' ? '<span class="field-note err">连接测试失败，游戏会回落规则版并自动暂停等待模型恢复</span>'
      : '<span class="hint">尚未测试</span>';
    const warn = this.mode !== 'newSave' && this.inProgress
      ? `<div class="setup-warn">${I('alert')} 当前存档已进行到第 ${day} 天${hasPlayer ? '，且有玩家在局' : ''}。「开始游戏」会用新阵容把世界重置为第 1 天，公告、对话、回放记录一并清空；只想改设置请用「保留进度，仅应用设置」。</div>` : '';
    return `<div class="setup-summary">
      <div class="setup-card"><h4>${I('traders')} 交易员 · ${this.draft.length} 位</h4><div class="setup-chips">${chips}</div></div>
      <div class="setup-card"><h4>${I('settings')} AI 大模型</h4>
        <div>${this.llmSkipped ? '暂不使用（走规则版）' : esc(llm.model || '未配置')} <span class="hint">${this.llmSkipped ? '' : '@ ' + esc(llm.base_url || '-')}</span> ${this.llmSkipped ? '' : testBadge}</div>
        <div class="field-note">对话必须由大模型生成；日记 / 策略 / 事件在模型不可用时回落规则版</div></div>
      <div class="setup-card"><h4>${I('coin')} 补贴发放时限（5.16 双时限，各自独立）</h4>
        <div class="form-row"><label>固定补贴时限（月）</label><div class="field">
          <input id="setupSubMonths" type="number" min="1" max="12" step="1" value="${this.subMonths}">
          <div class="field-note">系统固定补贴（每天 210 元）发放月数，1~12，到期自动停发并公告</div>
        </div></div>
        <div class="form-row"><label>住房补贴时限（月）</label><div class="field">
          <input id="setupHousingSubMonths" type="number" min="1" max="12" step="1" value="${this.housingSubMonths}">
          <div class="field-note">房级住房补贴发放月数，1~12，与固定补贴互不联动；游戏中不可修改</div>
        </div></div>
      </div>
      <div class="setup-card"><h4>${I('town')} 小镇实景风格</h4>${renderStyleControlHtml()}</div>
      ${this.mode === 'newSave' ? `<div class="form-row"><label>存档名称</label><div class="field">
        <input id="setupSaveName" maxlength="32" placeholder="例如：牛市场景" value="${esc(this.saveName)}">
        <div class="field-note">新存档从第 1 天开始，使用上面的阵容；仅限字母/数字/下划线/连字符/中文，最长 32 字</div></div></div>` : ''}
      ${warn}
    </div>`;
  },

  renderFoot(key) {
    const wiz = this.isWizard();
    const foot = $('#setupFoot');
    const inProgress = this.inProgress;
    // locked + fromMenu：从启动菜单打开存档进来的强模态，保留「返回菜单」出口（不改后端状态）
    const backMenu = this.locked && this.fromMenu ? `<button class="ctl" id="setupBackMenu">${I('left')} 返回菜单</button>` : '';
    if (!wiz) {
      foot.innerHTML = `<div class="left"><button class="link-btn" id="setupRestart">${I('reset')} 重置世界，按新阵容重新开局…</button></div>
        <div class="right"><button class="ctl" id="setupCancel">取消</button><button class="primary" id="setupSave">${I('check')}保存设置</button></div>`;
    } else if (key === 'traders') {
      foot.innerHTML = `<div class="left">${this.mode === 'start' ? '<button class="link-btn" id="setupSkip">暂不设置，直接进入默认小镇</button>' : ''}</div>
        <div class="right">${backMenu}<button class="primary" id="setupNext">下一步：AI 大模型 ${I('right')}</button></div>`;
    } else if (key === 'llm') {
      foot.innerHTML = `<div class="left"><button class="ctl" id="setupPrev">${I('left')} 上一步</button></div>
        <div class="right">${backMenu}<button class="primary" id="setupNext">下一步：开始游戏 ${I('right')}</button></div>`;
    } else {
      foot.innerHTML = `<div class="left"><button class="ctl" id="setupPrev">${I('left')} 上一步</button></div>
        <div class="right">${backMenu}${this.mode !== 'newSave' && inProgress ? '<button class="ctl" id="setupApplyOnly">保留进度，仅应用设置</button>' : ''}
          <button class="primary" id="setupGo">${I('play')} ${this.mode === 'newSave' ? '创建存档并开始' : '开始游戏'}</button></div>`;
    }
  },
};

/** 组装提交给后端的阵容 + 大模型配置 + 双补贴时限；名字重复时提示并返回 null */
function setupPayload() {
  // 空名归一化为基础人设预设名再查重：避免多个空名输入绕过重名检测
  const names = Setup.draft.map(s => String(s.name || '').trim() || presetOf(s.base).name || '');
  const dup = names.find((n, i) => n && names.indexOf(n) !== i);
  if (dup) { alert(`交易员名字重复：「${dup}」，请区分一下`); return null; }
  // LLM 显式跳过标记从第②步复选框读取；阵容/双时限每次变更写入 localStorage 草稿（防崩溃弹性）
  const skipEl = $('#llmSkip');
  if (skipEl) Setup.llmSkipped = skipEl.checked;
  // settings 模式没有跳过开关：总是提交地址/模型（留空时后端不动原配置，不会误清）
  else if (Setup.mode === 'settings') Setup.llmSkipped = false;
  saveSetupDraft();
  return {
    setup: { done: true, traders: Setup.draft.map(cleanSpec),
      subsidyMonths: Setup.subMonths, housingSubsidyMonths: Setup.housingSubMonths },
    llm: Setup.llmSkipped ? null : llmForm(),
    llmSkipped: Setup.llmSkipped,
  };
}
/** 后端校验失败（400 + missing 清单）→ 逐项展示，前端高亮缺失项（spec 5.17.3-1） */
function formatMissing(r) {
  if (r && Array.isArray(r.missing) && r.missing.length) {
    return '开局配置不完整：\n· ' + r.missing.join('\n· ');
  }
  return r?.error || '未知错误';
}
// ---------- localStorage 配置草稿（key 含目标存档名，刷新/崩溃后回填） ----------
const SETUP_DRAFT_PREFIX = 'futures-town-setup-draft:';
function setupDraftKey(name) {
  // 问题5归因：newSave 无显式存档名时旧实现兜底 'current'，会读到上一个 start/settings
  // 会话遗留草稿（3 人阵容被回填进新建向导）——newSave 用固定键 'newSave' 隔离
  if (Setup.mode === 'newSave') return SETUP_DRAFT_PREFIX + (name || Setup.saveName || 'newSave');
  // 只认显式参数 || Setup.saveName || 'current'：不回读 #setupSaveName，避免残留 DOM 导致跨档错位
  return SETUP_DRAFT_PREFIX + (name || Setup.saveName || 'current');
}
function saveSetupDraft() {
  try {
    localStorage.setItem(setupDraftKey(), JSON.stringify({
      draft: Setup.draft, subMonths: Setup.subMonths,
      housingSubMonths: Setup.housingSubMonths, llmSkipped: Setup.llmSkipped,
    }));
  } catch (e) { /* 隐私模式等场景下静默降级 */ }
}
function loadSetupDraft(name) {
  try { return JSON.parse(localStorage.getItem(setupDraftKey(name)) || 'null'); } catch (e) { return null; }
}
/** 双补贴时限即时校验：钳位到 [1,12] 整数（后端权威校验兜底） */
function clampMonth(v) {
  let n = parseInt(v, 10);
  if (!Number.isFinite(n)) n = 1;
  return Math.min(12, Math.max(1, n));
}
/** 与后端 persistence::sanitize 同口径：Unicode 字母数字/下划线/连字符（含中文），trim 后最长 32 */
function sanitizeSaveName(name) {
  return String(name || '').trim().replace(/[^\p{L}\p{N}_-]/gu, '').slice(0, 32);
}
/** 世界被重置 / 阵容变更后整体刷新：对话基线、公告缓存、agents 全部重来 */
async function refreshWorld() {
  chatsInitialized = false; seenChatIds = new Set(); eventsSig = '';
  // town_json_scene：切档/重置后游标与场景版本、详情缓存全部作废，强制重建基线
  chatsCursor = null; eventsCursor = null; chatsEverLoaded = false; eventsEverLoaded = false;
  traderDetail = null; traderDetailReq++;
  try { localStorage.removeItem(SCENE_CURSOR_CHATS); localStorage.removeItem(SCENE_CURSOR_EVENTS); } catch (e) {}
  sceneTown = null; sceneReady = false;   // 丢弃场景缓存：loadAll→loadScene 会按新版本重新拉取
  await loadAll(); await loadChats(); await loadSaves();
}
// setupGo/setupApply 两段 POST 在途标志：期间 SSE 触发的 renderAll 不得重开 locked 配置页
let setupBusy = false;
async function setupGo() {
  const payload = setupPayload(); if (!payload) return;
  const btn = $('#setupGo'); btn.disabled = true;
  setupBusy = true;
  let finalName = '';
  // 问题6：catch 分流已路由（就绪页）时置位，finally 跳过重复路由
  let routedInCatch = false;
  try {
    if (Setup.mode === 'newSave') {
      const raw = ($('#setupSaveName')?.value || '').trim();
      if (!raw) { alert('请输入存档名'); return; }
      // 前端与后端 sanitize 同口径前置校验：非法字符即时剥离，剥完为空直接拒绝（不发请求）
      finalName = sanitizeSaveName(raw);
      if (!finalName) { alert('存档名只能包含字母、数字、下划线、连字符或中文'); return; }
      if (finalName !== raw) $('#setupSaveName').value = finalName;
      // 5.17-5：配置完整才能建档（校验失败 400 + 完整缺失项清单，不建档不落盘）；
      // 后端建档成功即切换至新档（run_state=ready），响应含 sanitize 后的最终名（缺失时回退前端同口径名）
      const r = await post('/api/saves/create', { name: finalName, setup: payload.setup, llm: payload.llm, llmSkipped: payload.llmSkipped });
      finalName = r?.name || finalName;
      // 就绪 → 开始游戏（ready → running）
      await post('/api/game/start', {});
      $('#saveName').value = '';
      // 问题5归因：建档成功后清理草稿——newSave 模式清隔离键（显式名或固定 'newSave'），
      // 不再误清 start/settings 会话的 'current' 草稿
      clearSetupDraft(Setup.mode === 'newSave' ? (Setup.saveName || 'newSave') : (Setup.saveName || 'current'));
      clearSetupDraft(finalName);
    } else if (Setup.mode === 'reset') {
      // reset 单开路径：/api/reset 清零回 configuring → /api/setup 应用向导阵容与双时限 → /api/game/start 开局
      // （旧实现直接 /api/setup + /api/game/start，running 态 game/start 409 → 阵容被改但「清零第 1 天」从未发生）
      await post('/api/reset', {});
      await post('/api/setup', payload);
      await post('/api/game/start', {});
    } else {
      // start 模式：先写配置（configuring/ready → ready），再开始（ready → running）
      await post('/api/setup', payload);
      await post('/api/game/start', {});
    }
    Setup.locked = false;
    startupNewGameFlow = false;
    $('#setupModal').classList.add('hidden');
    $('#setupBody').innerHTML = '';
    closeSetupTeardown();
    await loadLlmConfig();
    await refreshWorld();
  } catch (e) {
    // 多段 POST 非原子：先 loadAll 同步真实状态，按「哪一步已生效」决定去向，防孤儿档与上下文陈旧。
    // 问题6归因：loadAll 失败不再静默——状态同步失败时 summary/saves 可能陈旧，不做就绪页分流，走通用错误提示
    let stateSynced = true;
    try { await loadAll(); await loadSaves(); } catch (e2) { stateSynced = false; console.warn('setupGo 失败后状态拉取失败，按原始错误提示处理', e2); }
    const msg = e.body ? formatMissing(e.body) : (e.message || e);
    const status = stateSynced ? summary?.setupStatus : null;
    if (stateSynced && (status === 'ready' || (Setup.mode === 'newSave' && (saves || []).some(s => s.name === finalName)))) {
      // 前一段已生效、仅 game/start 失败：转就绪页（step 3），用户可直接点「开始游戏」重试
      alert('配置已应用，但开始游戏失败（' + msg + '）。已回到就绪页，可直接点「开始游戏」重试。');
      Setup.open('start', { locked: true, fromMenu: false });
      Setup.step = 2; Setup.render();
      routedInCatch = true;
    } else if (stateSynced && Setup.mode === 'reset' && status === 'configuring') {
      // reset 已完成、应用配置失败：世界已回 configuring，由 finally 路由打开强配置页
      alert('重置已完成，但应用配置失败（' + msg + '），请重新完成配置。');
    } else {
      alert('开始游戏失败：' + msg);
    }
  } finally {
    btn.disabled = false; setupBusy = false;
    // 成功/失败都显式路由一次：不再依赖 SSE 补路由（SSE 可能丢失或乱序）；
    // 问题6：catch 分流已路由时跳过，避免重复 openSetupForStatus 一次
    if (!routedInCatch) applySetupRouting();
  }
}
function clearSetupDraft(name) {
  try { localStorage.removeItem(SETUP_DRAFT_PREFIX + name); } catch (e) {}
}
/** settings 模式「保存设置」或向导第 3 步「保留进度，仅应用设置」：就地生效，不重置 */
async function setupApply(settingsMode) {
  const payload = setupPayload(); if (!payload) return;
  const btn = $(settingsMode ? '#setupSave' : '#setupApplyOnly'); btn.disabled = true;
  setupBusy = true;
  try {
    const r = await post('/api/setup', payload);

    if (settingsMode && $('#liveSpeed')) await post('/api/speed', { speed: parseFloat($('#liveSpeed').value) || 1 });
    $('#setupModal').classList.add('hidden');
    closeSetupTeardown();
    // 判断与展示都用过滤后的 notes：旧逻辑用未过滤数组判断，「改名为」提示存在时会误判为无操作
    const notes = (r.notes || []).filter(n => !n.includes('改名为'));
    if (notes.length) alert('已应用：\n' + notes.join('\n'));
    else if (settingsMode) alert('设置已保存，立即生效');
    await loadLlmConfig();
    await refreshWorld();
  } catch (e) { alert('保存失败：' + (e.body ? formatMissing(e.body) : (e.message || e))); }
  finally { btn.disabled = false; setupBusy = false; }
}

// ---------- 事件绑定 ----------
// 正常进程只保留：存档管理 / 回放 / 设置 / 重置。
// 暂停、速度、单步推进只在回放模式出现（见 #replayBar），避免误把实盘进程按停。
$('#btnJoin').onclick = () => {
  if (summary?.playerJoined) { leaveGame(); return; }
  if (!$('#joinName').value) $('#joinName').value = '';
  $('#joinModal').classList.remove('hidden');
};
$('#btnMe').onclick = openMe;
$('#closeJoinModal').onclick = () => $('#joinModal').classList.add('hidden');
$('#joinModal').onclick = (e) => { if (e.target.id === 'joinModal') $('#joinModal').classList.add('hidden'); };
$('#btnDoJoin').onclick = doJoin;
$('#joinName').onkeydown = (e) => { if (e.key === 'Enter') doJoin(); };
$('#closeMeModal').onclick = () => $('#meModal').classList.add('hidden');
$('#meModal').onclick = (e) => { if (e.target.id === 'meModal') $('#meModal').classList.add('hidden'); };
$('#meSpotBuy').onclick = () => meSpot('buy');
$('#meSpotSell').onclick = () => meSpot('sell');
$('#meFutOrder').onclick = meOrder;
if ($('#meHouseBuy')) $('#meHouseBuy').onclick = () => meHouse('buy');
if ($('#meHouseRent')) $('#meHouseRent').onclick = () => meHouse('rent');
$('#btnReset').onclick = () => { if (replay.active) return; Setup.open('reset'); };
$('#btnSaves').onclick = async () => { await loadSaves().catch(e => alert('存档加载失败：' + (e.message || e))); $('#saveModal').classList.remove('hidden'); };
$('#btnReplay').onclick = async () => {
  await loadSaves().catch(e => alert('存档加载失败：' + (e.message || e)));
  const cur = (saves || []).find(s => s.current);
  if (!cur) { alert('还没有存档可以回放'); return; }
  await startReplay(cur.name);
};
$('#btnSettings').onclick = () => { if (replay.active) return; Setup.open('settings'); };
$('#llmStatus').onclick = () => { if (replay.active) return; Setup.open('settings'); };
$('#closeSetupModal').onclick = () => Setup.close();
$('#setupModal').onclick = (e) => { if (e.target.id === 'setupModal') Setup.close(); };
$('#setupSteps').onclick = (e) => {
  const s = e.target.closest('.setup-step.clickable');
  if (!s) return;
  // 跳步离开 llm 步前先落草稿，与 setupNext/setupPrev 同口径，防往返丢输入
  if (Setup.steps[Setup.step].key === 'llm') Setup.llmDraft = llmForm();
  Setup.step = +s.dataset.step;
  Setup.render();
};
$('#setupFoot').onclick = (e) => {
  const hit = (id) => e.target.closest('#' + id);
  const key = Setup.steps[Setup.step].key;
  if (hit('setupNext')) { if (key === 'llm') Setup.llmDraft = llmForm(); Setup.step++; Setup.render(); return; }
  if (hit('setupPrev')) { if (key === 'llm') Setup.llmDraft = llmForm(); Setup.step--; Setup.render(); return; }
  if (hit('setupBackMenu')) {
    if (setupBusy) return;
    // 仅隐藏模态并回启动菜单：不改后端状态、不清 phase，菜单回来后仍按存档原状态路由
    Setup.fromMenu = false;
    $('#setupModal').classList.add('hidden');
    $('#setupBody').innerHTML = '';
    closeSetupTeardown();
    showStartupMenu();
    return;
  }
  if (hit('setupCancel')) {
    // 统一提交方案下的取消回滚：还原速度选择（change 只暂存，未 POST）
    const sp = $('#liveSpeed'); if (sp && summary) sp.value = String(summary.speed || 1);
    if (startupNewGameFlow) { returnToStartupMenu(); return; }
    $('#setupModal').classList.add('hidden');
    $('#setupBody').innerHTML = '';
    closeSetupTeardown();
    return;
  }
  if (hit('setupSkip')) {
    // 5.17-6b：「使用默认配置开始」——ackOnly=true 由后端代填（默认阵容 + LLM 跳过 + 双时限各 1）
    // 迁移到 ready，随后一键进入游戏（ready → running）。RUNNING 态后端 409 兜底，无绕过路径。
    // 复查 C2：两段 POST 在途期间置 setupBusy（与 setupGo/setupApply 一致），
    // 防止 ackOnly 落库后 SSE 触发 applySetupRouting 重开 locked 配置页一瞬
    if (setupBusy) return;
    setupBusy = true;
    post('/api/setup', { ackOnly: true }).then(async () => {
      await post('/api/game/start', {});
      Setup.locked = false;
      $('#setupModal').classList.add('hidden');
      closeSetupTeardown();
      await refreshWorld();
    }).catch(e => alert(e.body ? '默认配置确认失败：' + formatMissing(e.body) : '开始失败：' + (e.message || e)))
      .finally(() => { setupBusy = false; });
    return;
  }
  if (hit('setupRestart')) { if (confirm('重置会把当前存档清零为第 1 天（公告、对话、回放记录一并清空）。继续？')) Setup.open('reset'); return; }
  if (hit('setupGo')) return setupGo();
  if (hit('setupApplyOnly')) return setupApply(false);
  if (hit('setupSave')) return setupApply(true);
};
// 向导正文：交易员行内编辑 / 人数增减 / 随机与还原 / 大模型表单按钮
$('#setupBody').addEventListener('input', (e) => {
  const f = e.target.dataset.f, row = e.target.closest('.trader-edit');
  if (!f || !row) return;
  Setup.draft[+row.dataset.i][f] = e.target.value;
});
$('#setupBody').addEventListener('change', (e) => {
  if (e.target.id === 'liveSpeed') {
    // settings 统一提交：change 只暂存选择，「保存设置」时才 POST /api/speed（取消由 setupCancel 还原）
    return;
  }
  const f = e.target.dataset.f, row = e.target.closest('.trader-edit');
  if (!f || !row) return;
  const i = +row.dataset.i;
  Setup.draft[i][f] = e.target.value;
  // 换基础人设：文字字段一起换成该预设（之后可继续改），风险/持仓标签同步
  if (f === 'base') { Setup.draft[i] = presetSpec(presetOf(e.target.value)); Setup.render(); }
});
$('#setupBody').addEventListener('click', (e) => {
  if (e.target.closest('#btnRefreshModels')) return refreshModels();
  if (e.target.closest('#btnTestLlm')) return testLlm();
  const btn = e.target.closest('[data-act]'); if (!btn) return;
  const { min, max } = Setup.limits; const ps = data?.personas || [];
  switch (btn.dataset.act) {
    case 'inc': if (Setup.draft.length < max) { Setup.draft.push(presetSpec(ps[Setup.draft.length % ps.length])); Setup.render(); } break;
    case 'dec': if (Setup.draft.length > min) { Setup.draft.pop(); Setup.render(); } break;
    case 'remove': { const i = +btn.dataset.i; if (Setup.draft.length > min) { Setup.draft.splice(i, 1); Setup.render(); } break; }
    case 'restore': { const i = +btn.dataset.i; Setup.draft[i] = presetSpec(presetOf(Setup.draft[i].base)); Setup.render(); break; }
    case 'shuffle': {
      // 随机性格：名字库抽人格文字 + 同风险档人设提供数值参数（名字与参数解耦，组合近乎无限）。
      // 名字库为空的旧数据回退到人设池循环取用；同名自动加序号避免重名。
      const pool = namePool();
      const seen = {}, usedBases = new Set();
      Setup.draft = Setup.draft.map((old, k) => {
        let s;
        if (pool.length) {
          const nm = pool[Math.floor(Math.random() * pool.length)];
          // 同档人设优先取未用过的，避免一批里数值参数完全撞车（用完才允许重复）
          let cands = personasForTier(nm.riskTier);
          const fresh = cands.filter(p => !usedBases.has(p.id));
          if (fresh.length) cands = fresh;
          const base = randomOf(cands);
          usedBases.add(base.id);
          s = { base: base.id, name: nm.name, style: nm.style, desc: nm.desc, voice: nm.voice };
        } else {
          const fb = [...ps].sort(() => Math.random() - 0.5);
          s = presetSpec(fb[k % fb.length]);
        }
        if (seen[s.name]) { seen[s.name]++; s.name = `${s.name}${seen[s.name]}`; } else { seen[s.name] = 1; }
        return s;
      });
      Setup.render();
      break;
    }
    case 'defaults': Setup.draft = corePersonas().map(presetSpec); Setup.render(); break;
  }
});
// 回放控制条
if ($('#rpPlay')) $('#rpPlay').onclick = replayToggle;
if ($('#rpStep')) $('#rpStep').onclick = () => replayStep(1);
if ($('#rpPrev')) $('#rpPrev').onclick = () => replayStep(-1);
if ($('#rpEnd')) $('#rpEnd').onclick = replayJumpEnd;
if ($('#rpExit')) $('#rpExit').onclick = () => exitReplay(true);
if ($('#rpSpeed')) $('#rpSpeed').onchange = (e) => {
  replay.speed = parseFloat(e.target.value) || 1;
  if (replay.playing) startReplayTimer();
  updateReplayBar();
};
if ($('#rpContinue')) $('#rpContinue').onclick = replayContinueSave;
if ($('#rpStay')) $('#rpStay').onclick = () => exitReplay(true);
if ($('#rpAgain')) $('#rpAgain').onclick = () => {
  $('#replayEndModal').classList.add('hidden');
  applyReplayFrame(0);
  replay.playing = true;
  startReplayTimer();
};
document.addEventListener('keydown', (e) => {
  if (!replay.active) return;
  if (e.key === ' ' && !/input|select|textarea/i.test(e.target.tagName)) { e.preventDefault(); replayToggle(); }
  if (e.key === 'ArrowRight') replayStep(1);
  if (e.key === 'ArrowLeft') replayStep(-1);
  if (e.key === 'Escape') exitReplay(true);
});
$('#closeModal').onclick = () => { $('#detailModal').classList.add('hidden'); selectedTrader = null; diaryExpanded = false; talkExpanded = false; };
$('#detailModal').onclick = (e) => { if (e.target.id === 'detailModal') { $('#detailModal').classList.add('hidden'); selectedTrader = null; diaryExpanded = false; talkExpanded = false; } };
// 动态 id 只进 data-* 属性，动作统一走容器事件委托，避免插值进内联 JS
$('#chatFeed').onclick = (e) => { const item = e.target.closest('.replayable'); if (item) replayChat(item.dataset.chat); };
$('#detailBody').onclick = (e) => {
  const item = e.target.closest('.replayable');
  if (item) { replayChat(item.dataset.chat); return; }
  const ask = e.target.closest('[data-act="ask"]');
  if (ask) askTrader(ask.dataset.id);
};
$('#meOrders').onclick = (e) => { const b = e.target.closest('[data-cancel]'); if (b) meCancel(b.dataset.cancel); };
$('#closeSaveModal').onclick = () => $('#saveModal').classList.add('hidden');
$('#saveModal').onclick = (e) => { if (e.target.id === 'saveModal') $('#saveModal').classList.add('hidden'); };
// 新建存档 = 新的开局：先走三步向导（交易员 → AI 大模型 → 创建并开始），输入框里的名字会带到最后一步
$('#btnSaveNew').onclick = () => {
  const name = $('#saveName').value.trim();
  $('#saveModal').classList.add('hidden');
  Setup.open('newSave', { saveName: name });
};
// 导入存档：选文件 → 输入存档名 → 上传校验（同名会询问是否覆盖）→ 可选立即切换
$('#btnImportSave').onclick = () => $('#importFile').click();
$('#importFile').onchange = async (e) => {
  const f = e.target.files && e.target.files[0];
  e.target.value = '';
  if (!f) return;
  if (f.size > 512 * 1024 * 1024) { alert('文件超过 512MB，无法导入'); return; }
  const base = (f.name.replace(/\.db$/i, '') || 'imported').trim();
  const name = prompt('导入为存档名（可用中文）：', base);
  if (!name) return;
  await importSaveFile(f, name.trim(), false);
};
$('#btnEvent').onclick = () => {
  const sel = $('#evCommodity');
  sel.innerHTML = (data?.commodities||[]).map(c=>`<option value="${c.id}">${c.name}</option>`).join('');
  $('#eventModal').classList.remove('hidden');
};
$('#closeEventModal').onclick = () => $('#eventModal').classList.add('hidden');
$('#btnInject').onclick = async () => {
  const impact = parseFloat($('#evImpact').value);
  const days = parseFloat($('#evDays').value);
  const sentiment = parseFloat($('#evSentiment').value);
  // 数值防御：NaN 直接拒绝且不发请求；有限值按表单提示范围钳位（impact ±0.25 / days 1~7 / sentiment ±8）
  if (!Number.isFinite(impact)) { alert('请输入有效的冲击数值（正数利多、负数利空，如 0.14）'); return; }
  if (!Number.isFinite(days)) { alert('请输入有效的持续天数（1~7 天）'); return; }
  if (!Number.isFinite(sentiment)) { alert('请输入有效的情绪数值（−8 ~ +8）'); return; }
  const commodity = $('#evCommodity').value;
  try {
    await post('/api/event', {
      kind:'policy', title:$('#evTitle').value, description:$('#evDesc').value,
      targets:[{commodity, impact: clamp(impact, -0.25, 0.25)}], sentiment: clamp(sentiment, -8, 8),
      scope:'target', duration_days: clamp(Math.round(days), 1, 7), color:'#c2620a', emoji:''
    });
    $('#eventModal').classList.add('hidden');
    await loadAll();
  } catch (e) { alert('事件注入失败：' + (e.message || e)); }
};
$('#btnChat').onclick = async () => {
  const txt = $('#chatText').value.trim(); if (!txt) return;
  $('#chatText').value = '';
  const me = (summary?.traders || []).find(x => x.isPlayer);
  const t = me || summary?.traders?.[Math.floor(Math.random()*(summary.traders.length||1))];
  if (t) {
    try { await post('/api/chat', {speaker:t.id, prompt:txt}); await loadChats(); }
    catch (e) { alert('发送失败：' + (e.message || e)); }
  }
};
$('#chatText').onkeydown = (e) => { if (e.key === 'Enter') $('#btnChat').click(); };

// ---------- 启动 ----------
// 全局兜底：未被 catch 的 Promise 拒绝统一提示（3 秒限频防风暴），详情仍留 console，与既有 alert 风格一致
let lastRejectionAlert = 0;
window.addEventListener('unhandledrejection', (e) => {
  const err = e.reason;
  console.error('未处理的 Promise 拒绝:', err);
  const now = Date.now();
  if (now - lastRejectionAlert < 3000) return;
  lastRejectionAlert = now;
  alert('操作失败：' + (err && err.message ? err.message : err));
});
window.mountIcons ? window.mountIcons(document) : ($$('[data-ic]').forEach(n => n.innerHTML = I(n.getAttribute('data-ic'))));
initMap();
initStartupMenu();
loadAll().then(async () => {
  // 配置前置路由由 renderAll() → applySetupRouting() 接管：
  // configuring → 强模态配置页、ready → 就绪页、running → 主界面（spec 5.17）
}).catch(e => { console.error(e); $('#marketStatus').textContent = '加载失败：' + e; });
loadChats().catch(e => console.warn('对话加载失败', e));
// 行情图表模式切换按钮（分时/日K，localStorage 偏好）：按钮文字显示可切换到的目标
const btnChartMode = $('#btnChartMode');
if (btnChartMode) {
  btnChartMode.textContent = chartMode === 'tick' ? '日K' : '分时';
  btnChartMode.onclick = () => setChartMode(chartMode === 'tick' ? 'daily' : 'tick');
}
// 对话/公告轮询降为「对账兜底」（增量传输增强版）：对话与公告由 SSE 主动推送实时追加，
// 轮询只负责补发缺口（SSE 断线/漏包期间的新增），走 since 游标不漏不重。
// SSE 活跃（15 秒内收到过心跳）→ 每 10 秒对账一次；SSE 离线 → 恢复 1 秒兜底轮询
let lastSseAt = 0, pollTick = 0;
setInterval(() => {
  if (replay.active) return;   // 回放期间不拉实时对话，避免历史与实盘混在一起
  const sseLive = Date.now() - lastSseAt < 15000;
  if (sseLive && (++pollTick % 10 !== 0)) return;
  loadChats().catch(e => console.warn('对话轮询失败', e));
  loadEvents().catch(e => console.warn('公告轮询失败', e));
}, 1000);
loadSaves().catch(e => console.warn('存档列表加载失败', e));
loadLlmConfig().catch(() => {});
// SSE 实时更新
try {
  const es = new EventSource('/api/stream');
  let tick = 0;
  es.onmessage = async (ev) => {
    try {
      if (replay.active) return;
      lastSseAt = Date.now();   // 任何消息都证明 SSE 活跃（驱动轮询降频判定）
      // 世界被重置 / 阵容变更：整体刷新（房子、居民、对话基线都要重来），不能只刷 summary。
      // 优先按 JSON 的 type 字段精确判断，避免对话文本里的子串误触发；解析失败降级回子串匹配（兼容旧消息格式）
      let sseMsg = null;
      try { sseMsg = JSON.parse(ev.data); } catch (e) {}
      const isWorldMsg = (sseMsg && typeof sseMsg === 'object' && sseMsg.type === 'world')
        || (!sseMsg && typeof ev.data === 'string' && ev.data.includes('"type":"world"'));
      // 问题4归因：setupStatus 变化信号（后端 apply_setup/game_start/create_save 广播 type=summary
      // 且带 setupStatus 字段）若进 3-tick 节流会被丢弃，建档→就绪页路由延迟 1~3 秒——立即刷新并路由
      const isStatusMsg = sseMsg && typeof sseMsg === 'object' && sseMsg.type === 'summary' && 'setupStatus' in sseMsg;
      if (isWorldMsg) { await refreshWorld(); return; }
      if (isStatusMsg) { summary = await api('/api/summary'); await loadEconomy(); renderAll(); selfHealSettingsPause(); return; }
      // town_json_scene：SSE move 指令（对话 → 角色移动），先于 3-tick 分支消费
      if (sseMsg && sseMsg.type === 'move') { handleMoveCommand(sseMsg); return; }
      // 增量传输增强版：对话/公告增量由 SSE 主动推送（后端落库点直发），实时追加本地列表；
      // 与轮询对账共用 seenChatIds/去重键，缺口仍由轮询 since 游标补发（幂等）
      if (sseMsg && sseMsg.type === 'chat') { consumeSseChat(sseMsg.data); return; }
      if (sseMsg && sseMsg.type === 'event') { consumeSseEvent(sseMsg.data); return; }
      if (++tick % 3 !== 0) return;
      summary = await api('/api/summary');
      await loadEconomy();
      await loadHistoryFor(currentIndexKey());
      // town_json_scene：不再周期拉取 /api/state 全量（1.13MB/包的最大流量项）——
      // 渲染用动态字段由 syncStateFromSummary 从 summary 派生（spec 5.2.2.6 禁止项）
      renderAll();
      // 自愈兜底：主循环暂停期已恢复周期广播，settings_pause 残留场景每 3 tick 即可自愈
      selfHealSettingsPause();
    } catch (e) { console.warn('SSE 更新失败', e); }
  };
} catch (e) { console.warn('SSE 不可用', e); }
