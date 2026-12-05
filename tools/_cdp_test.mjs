// 临时 CDP 脚本：用无头 Chrome 实际渲染开局向导三步 + 设置面板，截图并抓前端异常（测完即删）
import fs from 'fs';
const shots = '/home/cn/Downloads/ai-town-main/.tmp/shots';
const log = (...a) => fs.appendFileSync('/home/cn/Downloads/ai-town-main/.tmp/cdp.log', a.join(' ') + '\n');
fs.writeFileSync('/home/cn/Downloads/ai-town-main/.tmp/cdp.log', '');
const dialogs = [];
const sleep = (ms) => new Promise(r => setTimeout(r, ms));
const targets = await (await fetch('http://127.0.0.1:9333/json')).json();
const page = targets.find(t => t.type === 'page');
const ws = new WebSocket(page.webSocketDebuggerUrl);
await new Promise(r => ws.onopen = r);
let seq = 0; const pending = new Map(); const errors = [];
ws.onmessage = (ev) => {
  const m = JSON.parse(ev.data);
  if (m.id && pending.has(m.id)) { pending.get(m.id)(m); pending.delete(m.id); }
  if (m.method === 'Runtime.exceptionThrown') errors.push('EXC ' + JSON.stringify(m.params.exceptionDetails).slice(0, 300));
  if (m.method === 'Runtime.consoleAPICalled' && (m.params.type === 'error' || m.params.type === 'warning'))
    errors.push(m.params.type.toUpperCase() + ' ' + m.params.args.map(a => a.value || a.description || '').join(' ').slice(0, 300));
  // alert/confirm 会卡住页面：自动点确定并记录文案
  if (m.method === 'Page.javascriptDialogOpening') {
    dialogs.push(m.params.type + ': ' + m.params.message);
    send('Page.handleJavaScriptDialog', { accept: true });
  }
};
const send = (method, params = {}) => new Promise(res => { const id = ++seq; pending.set(id, res); ws.send(JSON.stringify({ id, method, params })); });
const evaluate = async (expr) => {
  const r = await send('Runtime.evaluate', { expression: expr, awaitPromise: true, returnByValue: true });
  if (r.result.exceptionDetails) throw new Error('eval failed: ' + JSON.stringify(r.result.exceptionDetails).slice(0, 300));
  return r.result.result.value;
};
const shot = async (name) => {
  const r = await send('Page.captureScreenshot', { format: 'png' });
  fs.writeFileSync(`${shots}/${name}.png`, Buffer.from(r.result.data, 'base64'));
  log('shot', name);
};
await send('Page.enable'); await send('Runtime.enable');
await send('Emulation.setDeviceMetricsOverride', { width: 1500, height: 1000, deviceScaleFactor: 1, mobile: false });
await send('Page.navigate', { url: 'http://127.0.0.1:18080/' });
await sleep(3500);
const check = (c, m) => { if (!c) { log('FAIL', m); process.exitCode = 1; } else log('ok  -', m); };

// 1) 首次进入：向导自动弹出，停在第一步
check(await evaluate(`!document.querySelector('#setupModal').classList.contains('hidden')`), 'wizard auto-opens on first visit');
const rows1 = await evaluate(`document.querySelectorAll('.trader-edit').length`);
check(rows1 === 8, 'step1 renders 8 trader rows: ' + rows1);
check(await evaluate(`document.querySelector('#setupTitle').textContent.includes('开局设置')`), 'title = 开局设置');
await shot('1-wizard-traders');

// 2) 增删、改名、换人设、随机
await evaluate(`document.querySelector('[data-act="inc"]').click()`);
check(await evaluate(`document.querySelectorAll('.trader-edit').length`) === 9, '+1 → 9 rows');
await evaluate(`document.querySelector('[data-act="inc"]').click()`);
await evaluate(`document.querySelector('[data-act="remove"]').click()`);
check(await evaluate(`document.querySelectorAll('.trader-edit').length`) === 9, 'remove first → 9 rows');
await evaluate(`(() => { const inp = document.querySelector('.te-name'); inp.value = '老风口'; inp.dispatchEvent(new Event('input', {bubbles:true})); })()`);
const sel = `document.querySelectorAll('.trader-edit select[data-f="base"]')[1]`;
await evaluate(`(() => { const s = ${sel}; s.value = 'scalper'; s.dispatchEvent(new Event('change', {bubbles:true})); })()`);
check(await evaluate(`Setup.draft[0].name`) === '老风口', 'rename captured in draft');
check(await evaluate(`Setup.draft[1].base`) === 'scalper' && (await evaluate(`Setup.draft[1].name`)) === '猎豹速击', 'changing base swaps text to preset');
await evaluate(`document.querySelector('[data-act="shuffle"]').click()`);
check(await evaluate(`Setup.draft.length`) === 9, 'shuffle keeps count');
await shot('2-wizard-edited');
check(await evaluate(`new Set(Setup.draft.map(s => s.name)).size === Setup.draft.length`), 'shuffle: names unique even with 9 traders from 8 presets');

// 3) 第二步：AI 大模型
await evaluate(`document.querySelector('#setupNext').click()`);
await sleep(600);
check(await evaluate(`!!document.querySelector('#llmBaseUrl')`), 'step2 renders LLM form');
check(await evaluate(`document.querySelector('#llmBaseUrl').value.length > 0`), 'llm base_url prefilled: ' + await evaluate(`document.querySelector('#llmBaseUrl').value`));
check(await evaluate(`!document.querySelector('#featDialog')`), 'wizard step2 hides feature toggles (kept for settings)');
await shot('3-wizard-llm');

// 4) 第三步：开始游戏
await evaluate(`document.querySelector('#setupNext').click()`);
check(await evaluate(`document.querySelectorAll('.setup-chip').length`) === 9, 'step3 shows 9 chips');
check(await evaluate(`!!document.querySelector('.setup-warn')`) === false, 'fresh world: no reset warning');
await shot('4-wizard-start');

// 5) 真的点开始游戏 → 世界按 9 人阵容重置
await evaluate(`document.querySelector('#setupGo').click()`);
await sleep(1500);
check(await evaluate(`document.querySelector('#setupModal').classList.contains('hidden')`), 'wizard closes after start');
check(await evaluate(`summary.traders.length`) === 9, 'world has 9 traders');
check(await evaluate(`summary.setup.done`) === true, 'setup.done=true');
check(await evaluate(`document.querySelectorAll('.trader-card').length`) === 9, 'trader list shows 9 cards');
check(await evaluate(`document.querySelector('#mechanicsBar').textContent.includes('9 位 AI')`), 'mechanics bar says 9 位 AI');
await shot('5-game-started');

// 6) 设置面板：改名字保存 → 就地生效
await evaluate(`Setup.open('settings')`);
await sleep(400);
check(await evaluate(`document.querySelectorAll('.setup-step').length`) === 2, 'settings has 2 tabs');
check(await evaluate(`document.querySelector('#setupTitle').textContent.includes('设置')`), 'title = 设置');
await shot('6-settings-traders');
await evaluate(`(() => { const inp = document.querySelectorAll('.te-name')[2]; inp.value = '改名第三位'; inp.dispatchEvent(new Event('input', {bubbles:true})); })()`);
await evaluate(`document.querySelector('#setupSave').click()`);
await sleep(1200);
check(await evaluate(`summary.traders[2].name`) === '改名第三位', 'rename applied in place');
check(await evaluate(`document.querySelector('#setupModal').classList.contains('hidden')`), 'settings closes after save');
// AI 标签页
await evaluate(`Setup.open('settings'); Setup.step = 1; Setup.render()`);
await sleep(600);
check(await evaluate(`!!document.querySelector('#featDialog') && !!document.querySelector('#llmReasoning') && !!document.querySelector('#liveSpeed')`), 'settings AI tab has features/reasoning/speed');
await shot('7-settings-llm');
// 关闭（非 start 模式不应再发 ack）
await evaluate(`Setup.close()`);
// 重置模式：进行中的世界要出现警告（无玩家时 1 秒/tick，等待自然推进不可靠，直接构造 day>1）
await evaluate(`Setup.savedDay = summary.day; summary.day = 5; Setup.open('reset'); Setup.step = 2; Setup.render()`);
check(await evaluate(`!!document.querySelector('.setup-warn') && !!document.querySelector('#setupApplyOnly')`), 'reset mode warns + offers apply-only');
await shot('8-reset-warning');
await evaluate(`Setup.close(); summary.day = Setup.savedDay`);

// 7) 详情弹窗的人设也来自 profile
await evaluate(`openTrader(0)`);
check(await evaluate(`document.querySelector('#detailBody h2').textContent.includes(summary.traders[0].name)`), 'detail modal uses profile name');
await evaluate(`document.querySelector('#closeModal').click()`);

log('\nfrontend errors:', errors.length ? '\n' + errors.join('\n') : 'none');
log('dialogs:', dialogs.length ? dialogs.join(' | ') : 'none');
if (errors.length || dialogs.some(d => d.startsWith('alert'))) process.exitCode = 1;
ws.close();
process.exit(process.exitCode || 0);
