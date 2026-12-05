/* 期货小镇 · 纯 SVG 图标库（不使用任何 emoji） */
(function () {
  'use strict';

  // 所有图标基于 24x24 网格，stroke 继承 currentColor；需要填充的图元自带 fill。
  const P = {
    // ---------- 通用控制 ----------
    pause:    '<rect x="6" y="4" width="4" height="16" rx="1" fill="currentColor" stroke="none"/><rect x="14" y="4" width="4" height="16" rx="1" fill="currentColor" stroke="none"/>',
    play:     '<path d="M7 4l13 8-13 8z" fill="currentColor" stroke="none"/>',
    // 单步推进：双三角 + 终止竖线，明确"走一格就停"
    step:     '<path d="M3 5l9 7-9 7z" fill="currentColor" stroke="none"/><path d="M13 5l8 7-8 7z" fill="currentColor" stroke="none"/><path d="M22 4v16" stroke-width="2.4"/>',
    // 上一帧：step 的镜像
    stepBack: '<path d="M21 5l-9 7 9 7z" fill="currentColor" stroke="none"/><path d="M13 5l-8 7 8 7z" fill="currentColor" stroke="none"/><path d="M2 4v16" stroke-width="2.4"/>',
    // 一步到末尾：播放三角 + 终点竖线
    skipEnd:  '<path d="M4 4l11 8-11 8z" fill="currentColor" stroke="none"/><path d="M18 4v16" stroke-width="2.6"/>',
    // 玩家：单人剪影
    player:   '<circle cx="12" cy="8" r="3.6"/><path d="M4.5 21c0-4.1 3.4-7 7.5-7s7.5 2.9 7.5 7"/>',
    // 策略目标：靶心
    target:   '<circle cx="12" cy="12" r="8.5"/><circle cx="12" cy="12" r="4"/><circle cx="12" cy="12" r=".8" fill="currentColor" stroke="none"/><path d="M12 1.5v3M12 19.5v3M1.5 12h3M19.5 12h3"/>',
    // 导出下载：托盘 + 向下箭头
    download: '<path d="M4 15v4a1 1 0 0 0 1 1h14a1 1 0 0 0 1-1v-4"/><path d="M12 3v11M7.5 9.5L12 14l4.5-4.5" stroke-width="2"/>',
    // 导入上传：托盘 + 向上箭头
    upload:   '<path d="M4 15v4a1 1 0 0 0 1 1h14a1 1 0 0 0 1-1v-4"/><path d="M12 14V3M7.5 7.5L12 3l4.5 4.5" stroke-width="2"/>',
    // 重置世界：环形箭头 + 中心刷新点
    reset:    '<path d="M20 11a8 8 0 1 0-1.7 5.6" stroke-width="2"/><path d="M20 5v6h-6" stroke-width="2"/><circle cx="12" cy="12" r="2.2" fill="currentColor" stroke="none"/>',
    save:     '<path d="M4 3h13l3 3v15H4z"/><path d="M7 3v6h9V3M7 21v-7h10v7"/>',
    // 存档管理：抽屉式档案柜（多层抽屉 + 把手）
    folder:   '<rect x="3" y="3" width="18" height="18" rx="1.5"/><path d="M3 9h18M3 15h18"/><path d="M10 6h4M10 12h4M10 18h4" stroke-width="2"/>',
    // 关闭：带细框的方块 X，比裸叉更醒目
    close:    '<rect x="4" y="4" width="16" height="16" rx="2"/><path d="M9 9l6 6M15 9l-6 6" stroke-width="2.2"/>',
    // 设置：齿轮（8 齿 + 中心孔）
    settings: '<path d="M12 2.5l1.1 2.3 2.5-.4.5 2.5 2.3 1.1-1.2 2.2 1.2 2.2-2.3 1.1-.5 2.5-2.5-.4L12 21.5l-1.1-2.3-2.5.4-.5-2.5-2.3-1.1 1.2-2.2-1.2-2.2 2.3-1.1.5-2.5 2.5.4z" stroke-width="1.6"/><circle cx="12" cy="12" r="3" stroke-width="1.8"/>',
    // 刷新（拉取模型列表）
    refresh:  '<path d="M20 11a8 8 0 1 0-1.7 5.6" stroke-width="2"/><path d="M20 5v6h-6" stroke-width="2"/>',
    // 全屏：四角向外的实心箭头
    fullscreen:      '<path d="M4 10V4h6M20 10V4h-6M4 14v6h6M20 14v6h-6" stroke-width="2.2"/><path d="M4 4l5 5M20 4l-5 5M4 20l5-5M20 20l-5-5" stroke-width="1.8"/>',
    exitFullscreen:  '<path d="M9 4v5H4M15 4v5h5M9 20v-5H4M15 20v-5h5" stroke-width="2.2"/><path d="M9 9L4 4M15 9l5-5M9 15l-5 5M15 15l5 5" stroke-width="1.8"/>',
    plus:     '<path d="M12 4v16M4 12h16" stroke-width="2"/>',
    minus:    '<path d="M4 12h16" stroke-width="2"/>',
    left:     '<path d="M15 5l-7 7 7 7"/>',
    // 随机性格：骰子
    shuffle:  '<rect x="4" y="4" width="16" height="16" rx="3"/><circle cx="9" cy="9" r="1.1" fill="currentColor" stroke="none"/><circle cx="15" cy="15" r="1.1" fill="currentColor" stroke="none"/><circle cx="15" cy="9" r="1.1" fill="currentColor" stroke="none"/><circle cx="9" cy="15" r="1.1" fill="currentColor" stroke="none"/>',
    // 用户/居民
    users:    '<circle cx="9" cy="8" r="3"/><path d="M3 20c0-4 2.7-6 6-6s6 2 6 6"/><circle cx="18" cy="9" r="2"/><path d="M16 20c0-3 1-4.5 3.5-4.5"/>',
    trash:    '<path d="M4 7h16M9 7V4h6v3M6 7l1 14h10l1-14M10 11v6M14 11v6"/>',
    edit:     '<path d="M4 20h4L20 8l-4-4L4 16z"/><path d="M14 6l4 4"/>',
    check:    '<path d="M4 12l5 5L20 6" stroke-width="2.4"/>',
    info:     '<circle cx="12" cy="12" r="9"/><path d="M12 11v6M12 7.4v.2"/>',
    alert:    '<path d="M12 3l10 18H2z"/><path d="M12 9v5M12 17.4v.2"/>',
    down:     '<path d="M6 9l6 6 6-6"/>',
    right:    '<path d="M9 5l7 7-7 7"/>',

    // ---------- 面板 ----------
    town:     '<path d="M3 11l9-7 9 7"/><path d="M5 10v11h14V10M9 21v-6h6v6"/>',
    chart:    '<path d="M3 3v18h18"/><path d="M5 15l5-6 4 3 6-8"/>',
    traders:  '<circle cx="9" cy="8" r="3"/><path d="M3 20c0-4 2.7-6 6-6s6 2 6 6"/><circle cx="18" cy="9" r="2"/><path d="M16 20c0-3 1-4.5 3.5-4.5"/>',
    news:     '<path d="M4 4h16v16H4z"/><path d="M7 8h10M7 12h10M7 16h6"/>',
    chat:     '<path d="M4 4h16v12H9l-5 4z"/><path d="M8 9h8M8 12h5"/>',
    rank:     '<path d="M4 20V10h5v10M10.5 20V4h5v16M17 20v-7h3v7M3 20h18"/>',
    diary:    '<path d="M5 3h14v18H5z"/><path d="M8 3v18M11 8h6M11 12h6M11 16h4"/>',
    history:  '<path d="M3 12a9 9 0 1 0 3-6.7L3 8"/><path d="M3 3v5h5M12 7v5l4 2"/>',
    event:    '<path d="M12 2v4M12 18v4M2 12h4M18 12h4M4.9 4.9l2.8 2.8M16.3 16.3l2.8 2.8M19.1 4.9l-2.8 2.8M7.7 16.3l-2.8 2.8"/><circle cx="12" cy="12" r="3.5"/>',
    scale:    '<path d="M12 3v18M5 21h14M3 8h18M6 8l-3 6h6zM18 8l-3 6h6z"/>',

    // ---------- 天气 ----------
    sunny:    '<circle cx="12" cy="12" r="4.5"/><path d="M12 2v3M12 19v3M2 12h3M19 12h3M4.9 4.9l2.1 2.1M17 17l2.1 2.1M19.1 4.9L17 7M7 17l-2.1 2.1"/>',
    rain:     '<path d="M6 15a4 4 0 0 1 0-8 5.5 5.5 0 0 1 10.5 1.5A3.5 3.5 0 0 1 18 15z"/><path d="M8 18l-1 3M12 18l-1 3M16 18l-1 3"/>',
    drought:  '<circle cx="17" cy="7" r="3.5"/><path d="M2 20c3-2 5 2 8 0s5 2 8 0M6 15l-2 3M14 14l2 3"/>',
    heat:     '<path d="M10 14V5a2 2 0 0 1 4 0v9a4 4 0 1 1-4 0z"/><path d="M12 11v6M17 4c1.5 1 1.5 3 0 4M20 4c1.5 1 1.5 3 0 4"/>',
    cold:     '<path d="M12 2v20M4 6l16 12M20 6L4 18M9 5l3 2 3-2M9 19l3-2 3 2"/>',
    storm:    '<path d="M6 14a4 4 0 0 1 0-8 5.5 5.5 0 0 1 10.5 1.5A3.5 3.5 0 0 1 18 14z"/><path d="M12 13l-3 5h4l-2 4"/>',
    flood:    '<path d="M6 11a4 4 0 0 1 0-8 5.5 5.5 0 0 1 10.5 1.5A3.5 3.5 0 0 1 18 11z"/><path d="M2 16c2-1.5 4 1.5 6 0s4 1.5 6 0 4 1.5 6 0M2 20c2-1.5 4 1.5 6 0s4 1.5 6 0 4 1.5 6 0"/>',

    // ---------- 稳定档位 ----------
    tight:    '<path d="M6 11V8a6 6 0 0 1 12 0v3"/><rect x="4" y="11" width="16" height="10" rx="2"/><path d="M12 15v2"/>',
    loose:    '<path d="M6 11V8a6 6 0 0 1 12 0v3"/><rect x="4" y="11" width="16" height="10" rx="2"/><path d="M9 16h6"/>',
    normal:   '<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/>',

    // ---------- 状态 ----------
    tent:     '<path d="M12 4L3 20h18z"/><path d="M12 4v16M8 20l4-6 4 6"/>',
    key:      '<circle cx="8" cy="15" r="4"/><path d="M11 12l9-9M17 6l2 2M15 8l2 2"/>',
    broom:    '<path d="M14 3l-6 12M14 3l2 2-6 12-2-2z"/><path d="M6 14l-3 6c3 2 7 2 9 0l-3-6z"/>',
    card:     '<rect x="2" y="5" width="20" height="14" rx="2"/><path d="M2 10h20M6 15h4"/>',
    handshake:'<path d="M3 12l5-5 4 3 4-3 5 5-6 6-3-2-3 2z"/><path d="M8 7l4 3 4-3"/>',
    talk:     '<path d="M4 4h16v12H9l-5 4z"/><circle cx="9" cy="10" r=".8" fill="currentColor"/><circle cx="12" cy="10" r=".8" fill="currentColor"/><circle cx="15" cy="10" r=".8" fill="currentColor"/>',
    house:    '<path d="M3 11l9-7 9 7"/><path d="M5 10v11h14V10"/><path d="M10 21v-6h4v6"/>',
    coin:     '<circle cx="12" cy="12" r="9"/><path d="M9 9h6M12 9v7M9.5 13h5"/>',
    fire:     '<path d="M12 22c4 0 7-3 7-7 0-5-5-7-5-13-3 3-4 6-2 9-2 0-3-1-4-3-1 2-3 4-3 7 0 4 3 7 7 7z"/>',
    moodUp:   '<circle cx="12" cy="12" r="9"/><path d="M8 14c1 2 6 2 8 0"/><circle cx="9" cy="10" r=".8" fill="currentColor"/><circle cx="15" cy="10" r=".8" fill="currentColor"/>',
    moodMid:  '<circle cx="12" cy="12" r="9"/><path d="M8 14h8"/><circle cx="9" cy="10" r=".8" fill="currentColor"/><circle cx="15" cy="10" r=".8" fill="currentColor"/>',
    moodDown: '<circle cx="12" cy="12" r="9"/><path d="M8 15c1-2 6-2 8 0"/><circle cx="9" cy="10" r=".8" fill="currentColor"/><circle cx="15" cy="10" r=".8" fill="currentColor"/>',

    // ---------- 10 个品种 ----------
    wheat:    '<path d="M12 22V9M12 9c-3 0-5-2-5-5 3 0 5 2 5 5zM12 9c3 0 5-2 5-5-3 0-5 2-5 5zM12 15c-3 0-5-2-5-5 3 0 5 2 5 5zM12 15c3 0 5-2 5-5-3 0-5 2-5 5z"/>',
    hog:      '<path d="M5 12c0-4 3-7 7-7s7 3 7 7v5c0 2-2 3-4 3H9c-2 0-4-1-4-3z"/><path d="M7 11h.1M17 11h.1M9 17h6"/>',
    oil:      '<path d="M9 3h6v3l2 3v11H7V9l2-3z"/><path d="M7 13h10"/>',
    power:    '<path d="M13 2L4 14h7l-1 8 9-12h-7z"/>',
    coal:     '<path d="M4 15l4-9 8-2 4 9-5 6H8z"/><path d="M8 6l3 6 5-8M11 12l-3 9"/>',
    metal:    '<circle cx="12" cy="12" r="5"/><path d="M12 2v3M12 19v3M2 12h3M19 12h3M5 5l2 2M17 17l2 2M19 5l-2 2M7 17l-2 2"/>',
    gold:     '<path d="M3 17l4-9h10l4 9z"/><path d="M8 17v3h8v-3M7 14h10"/>',
    building: '<path d="M3 21V9l6-4v16M9 21V5l6-3v19M15 21V10l6 2v9"/><path d="M5 12h2M5 16h2M11 9h2M11 13h2M17 15h2"/>',
    fiber:    '<path d="M3 7c4 0 4 10 9 10s5-10 9-10"/><path d="M3 12c4 0 4 5 9 5s5-5 9-5"/>',
    water:    '<path d="M12 3s6 7 6 11a6 6 0 0 1-12 0c0-4 6-11 6-11z"/><path d="M9 15a3 3 0 0 0 3 3"/>',

    // ---------- 8 个人设 ----------
    trend:     '<path d="M4 20L20 4M20 4h-6M20 4v6"/><path d="M4 14l4-4 3 3 5-6"/>',
    value:     '<path d="M12 2l8 4v6c0 5-3.5 8.5-8 10-4.5-1.5-8-5-8-10V6z"/><path d="M9 12l2 2 4-4"/>',
    macro:     '<path d="M4 20c2-6 6-9 12-10l4-6M16 4h4v4"/><path d="M4 20h16"/>',
    quant:     '<rect x="4" y="6" width="16" height="13" rx="2"/><path d="M12 3v3M8 11h8M8 15h4M17 11h.1"/>',
    contrarian:'<path d="M4 8h16M4 8l3-3M4 8l3 3M20 16H4M20 16l-3-3M20 16l-3 3"/>',
    scalper:   '<path d="M13 2L5 13h6l-1 9 9-12h-6z"/>',
    hedger:    '<path d="M12 3c-5 0-8 3-8 7 0 5 3 9 8 11 5-2 8-6 8-11 0-4-3-7-8-7z"/><path d="M8 12h8M12 8v8"/>',
    swing:     '<path d="M2 12c3-8 6 8 10 0s7-8 10 0"/>',

    // ---------- 市场阶段 ----------
    bull:      '<path d="M4 16V8M4 8h5M4 12h4M13 16V8l5 8V8"/>',
    bear:      '<path d="M4 8v8M4 8h5M4 12h4M13 8v8l5-8v8"/>',
    range:     '<path d="M3 8h18M3 16h18M8 5v14M16 5v14"/>',
  };

  // 品种/人设/天气/阶段 id → 图标名
  const MAP = {
    fiber: 'fiber', building: 'building', steel: 'metal', water: 'water', coal: 'coal',
    gold: 'gold', oil: 'oil', wheat: 'wheat', hog: 'hog', power: 'power',
    trend: 'trend', value: 'value', macro: 'macro', quant: 'quant',
    contrarian: 'contrarian', scalper: 'scalper', hedger: 'hedger', swing: 'swing',
    sunny: 'sunny', rain: 'rain', drought: 'drought', heat: 'heat',
    cold: 'cold', storm: 'storm', flood: 'flood',
    bull: 'bull', bear: 'bear', range: 'range',
    tight: 'tight', loose: 'loose', normal: 'normal',
  };

  // 图标路径原本只占 24x24 viewBox 的中间一小块，视觉留白过大。
  // 统一围绕中心放大，让图形更饱满地撑满图标框（1.18 倍仍在 viewBox 内，不会被裁切）。
  const ICON_ZOOM = 1.18;

  /** 返回内联 SVG 字符串。name 可直接是图标名，也可是品种/人设/天气 id。 */
  function ic(name, cls) {
    const key = MAP[name] || name;
    const body = P[key] || P.info;
    return '<svg class="ic' + (cls ? ' ' + cls : '') + '" viewBox="0 0 24 24" fill="none" ' +
      'stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" ' +
      'aria-hidden="true" focusable="false">' +
      '<g transform="translate(12 12) scale(' + ICON_ZOOM + ') translate(-12 -12)">' + body + '</g>' +
      '</svg>';
  }

  /** 把页面里所有 <span data-ic="name"></span> 填充为 SVG */
  function mountIcons(root) {
    (root || document).querySelectorAll('[data-ic]').forEach(function (node) {
      // 只放 SVG 自身需要的 class。若把宿主的 class（如 ctl / modal-close）复制进来，
      // SVG 会继承按钮的边框、背景与绝对定位，导致图标错位、留白变大。
      node.innerHTML = ic(node.getAttribute('data-ic'));
      node.removeAttribute('data-ic');
    });
  }

  window.ic = ic;
  window.mountIcons = mountIcons;
})();
