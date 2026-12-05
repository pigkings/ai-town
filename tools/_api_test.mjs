// 临时 API 验证脚本：开局向导 / 设置弹窗用到的接口（测完即删）
const B = 'http://127.0.0.1:18080';
const j = async (path, body, method) => {
  const r = await fetch(B + path, { method: method || (body ? 'POST' : 'GET'), headers: { 'Content-Type': 'application/json' }, body: body ? JSON.stringify(body) : undefined });
  return r.json();
};
const assert = (c, m) => { if (!c) { console.error('FAIL:', m); process.exit(1); } console.log('ok  -', m); };

// 1) 全新世界：setup.done=false（前端据此弹向导），profile 随 summary 下发
let s = await j('/api/summary');
assert(s.setup.done === false, 'fresh world: setup.done=false → wizard opens');
assert(s.setup.traders.length === 8 && s.traders.length === 8, 'fresh world: 8 default traders');
assert(s.traders[0].profile.base === 'trend' && s.traders[0].profile.voice.includes('语速快'), 'profile.voice delivered');
assert(s.traderLimits.min === 2 && s.traderLimits.max === 16, 'traderLimits 2~16');

// 2) 开始游戏：12 位、含重复 base、自定义性格
const mk = (base, name, desc, voice) => ({ base, name, style: '自定义风格', desc, voice });
const traders = [
  mk('trend', '老风口', '更激进的追主线者', '嗓门更大'),
  mk('value', '磐石二号', '耐心极佳', '慢吞吞'),
  mk('trend', '小风口', '跟风新手', '怯生生'),
  ...['macro', 'quant', 'contrarian', 'scalper', 'hedger', 'swing', 'value', 'quant', 'hedger'].map((b, i) => ({ base: b, name: '', style: '', desc: '', voice: '' })),
];
let r = await j('/api/game/start', { setup: { done: true, traders }, llm: { base_url: 'http://127.0.0.1:11434/v1', api_key: 'ollama', model: 'test-model', features: { dialog: true, diary: true, strategy: false, event: true } } });
assert(r.ok && r.traders === 12, 'game/start created 12 traders');
s = await j('/api/summary');
assert(s.setup.done === true && s.day === 1, 'after start: done=true, day=1');
assert(s.traders[0].name === '老风口' && s.traders[0].profile.desc === '更激进的追主线者' && s.traders[0].profile.voice === '嗓门更大', 'custom name/desc/voice applied');
assert(s.traders[2].name === '小风口' && s.traders[2].persona === 'trend', 'duplicate base kept');
const ids = s.traders.map(t => t.id);
assert(new Set(ids).size === 12 && ids.includes('t-trend') && ids.includes('t-trend-2'), 'ids unique with suffix: ' + ids.filter(x => x.includes('trend')).join(','));
assert(s.traders[3].name === '破局博弈', 'empty name falls back to preset name');
const cfg = await j('/api/llm/config');
assert(cfg.model === 'test-model' && cfg.features.strategy === false, 'llm config from wizard step 2 saved');

// 3) 设置弹窗：就地改名/换性格/减到 5 人，不重置
await new Promise(res => setTimeout(res, 2500));
const before = s.traders.map(t => t.netWorth);
const keep = traders.slice(0, 5).map((t, i) => i === 0 ? { ...t, name: '老风口·改' } : { ...t, name: t.name || ['a', 'b', 'c', 'd', 'e'][i] });
r = await j('/api/setup', { setup: { done: true, traders: keep } });
assert(r.ok && r.traders === 5, 'setup applied in place → 5 traders');
assert(r.notes.some(n => n.includes('离开了小镇')), 'departure announced: ' + r.notes.filter(n => n.includes('离开')).length + ' left');
s = await j('/api/summary');
assert(s.traders.length === 5 && s.traders[0].name === '老风口·改', 'renamed in place');
assert(s.day >= 1 && s.setup.done === true, 'world not reset (day=' + s.day + ')');

// 4) 增到 9 人 + 推理强度
r = await j('/api/setup', { setup: { done: true, traders: [...keep, ...['swing', 'quant', 'value', 'macro'].map(b => ({ base: b, name: '', style: '', desc: '', voice: '' }))] }, llm: { base_url: 'http://127.0.0.1:11434/v1', api_key: 'ollama', model: 'test-model', reasoning_effort: 'low', features: { dialog: true, diary: true, strategy: true, event: true } } });
assert(r.ok && r.traders === 9, 'setup grew to 9');
const cfg2 = await j('/api/llm/config');
assert(cfg2.reasoning_effort === 'low', 'reasoning_effort saved from form');
s = await j('/api/summary');
assert(new Set(s.traders.map(t => t.id)).size === 9, 'ids still unique after growth');

// 5) ackOnly / 新建存档带阵容 / 非法输入
r = await j('/api/setup', { ackOnly: true });
assert(r.ok, 'ackOnly ok');
r = await j('/api/saves/create', { name: '向导存档', setup: { done: true, traders: traders.slice(0, 3) } });
assert(r.ok, 'saves/create with 3-trader roster');
r = await j('/api/saves/switch', { name: '向导存档' });
s = await j('/api/summary');
assert(s.traders.length === 3 && s.setup.done === true, 'switched to new save: 3 traders, done=true');
r = await j('/api/game/start', { setup: { traders: [{ base: 'nope', name: '', style: '', desc: '', voice: '' }] } });
assert(r.ok && r.traders === 2, 'unknown base + 1 trader → clamped to 2 with fallback');
s = await j('/api/summary');
assert(s.traders.length === 2 && s.traders[0].persona === 'trend', 'fallback base = first preset');

// 6) 静态页与新接口可达
const html = await (await fetch(B + '/')).text();
assert(html.includes('id="setupModal"') && !html.includes('settingsModal'), 'index.html has setupModal, old settingsModal removed');
const js = await (await fetch(B + '/app.js')).text();
assert(js.includes('Setup.open(\'start\')') && js.includes('/api/game/start'), 'app.js wires wizard');
console.log('\nALL API CHECKS PASSED');
