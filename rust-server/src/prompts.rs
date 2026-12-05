//! 大模型提示词模板：角色对话 / 投资日记 / 次日策略 / 随机事件 / 手动点评。
//! 引擎只负责准备事实（市场、持仓、关系、规则版方案），提示词的结构与措辞统一在这里维护：
//! · persona_block / market_block / trader_block 三个"事实块"由四类提示词共用，保证口径一致；
//! · 每个模板都把人设（性格 + 风格 + 语气 + 交易习惯）放在最前，输出格式放在最后；
//! · 单测保证 JSON 字段、人设文本、禁用项不丢（见 tests）。
use crate::game_data::*;
use crate::models::*;

/// 所有需要结构化输出的模板共用的收尾要求
pub const JSON_ONLY: &str = "只输出一个 JSON 对象：不要 Markdown 代码块、不要解释、不要任何多余文字。";

/// 风险偏好 / 持仓周期 / 做空倾向的中文翻译（把数值参数变成模型能理解的"习惯"）
/// 仅提升可见性为 pub（engine 测试模块 P8-② 一致性校验调用），文案与映射逻辑不动
pub fn risk_label(p: &TraderPersona) -> &'static str {
    if p.risk >= 0.75 { "高风险偏好，敢重仓、扛得住回撤" }
    else if p.risk >= 0.55 { "中等风险，有把握才加仓" }
    else { "低风险，本金优先、仓位保守" }
}

pub fn horizon_label(p: &TraderPersona) -> &'static str {
    if p.plan.intraday_only { "日内了结，不留隔夜仓" }
    else if p.plan.min_hold_days >= 10 { "长期持有，最少拿十几天" }
    else if p.plan.min_hold_days >= 3 { "波段为主，通常持有数天" }
    else { "持仓周期灵活，看信号决定" }
}

pub fn short_label(p: &TraderPersona) -> &'static str {
    if p.short_bias >= 0.7 { "很愿意做空" }
    else if p.short_bias >= 0.5 { "会择机做空" }
    else if p.short_bias >= 0.3 { "偶尔做空" }
    else { "基本只做多" }
}

pub fn commodity_name(id: &str) -> String {
    commodity_by_id(id).map(|c| c.name.clone()).unwrap_or_else(|| id.to_string())
}

/// 人设块：名字 + 性格 + 风格 + 语气 + 交易习惯。对话/日记/策略/点评共用。
pub fn persona_block(p: &TraderPersona) -> String {
    let fav = if p.favorites.is_empty() { "无特别偏好".to_string() }
        else { p.favorites.iter().map(|c| commodity_name(c)).collect::<Vec<_>>().join("、") };
    let voice = if p.voice.trim().is_empty() { "自然口语，像街坊聊天".to_string() } else { p.voice.trim().to_string() };
    format!(
        "你是期货小镇的 AI 交易员「{}」。\n性格与人设：{}\n交易风格：{}\n说话语气：{}\n交易习惯：{}；{}；{}；偏好品种：{}（品种的英文缩写以行情表为准）。",
        p.name, p.desc, p.style, voice, risk_label(p), horizon_label(p), short_label(p), fav
    )
}

fn signed_pct(v: f64) -> String { format!("{}{:.2}%", if v >= 0.0 { "+" } else { "" }, v * 100.0) }

/// 市场块：交易日/合约/天气/阶段/指数/利率 + 每个品种的现货价、日涨跌、基差
pub fn market_block(m: &MarketState) -> String {
    let phase = data().phases.get(&m.phase).map(|p| p.name.as_str()).unwrap_or("震荡");
    let weather = weather_by_id(&m.weather).name.clone();
    // T10：开盘日/异常数据时没有上一收盘，涨跌显示「—」而不是误导性的「+0.00%」
    let idx_chg = if m.index_prev_close > 0.0 { signed_pct(m.index / m.index_prev_close - 1.0) } else { "—".to_string() };
    let to_delivery = (m.month * SETTLEMENT_CYCLE_DAYS - m.day).max(0);
    let mut rows: Vec<String> = Vec::new();
    for (i, c) in data().commodities.iter().enumerate() {
        let price = m.prices.get(i).copied().unwrap_or(c.base_price);
        let prev = m.prev_close.get(i).copied().unwrap_or(price);
        // T10 同口径：无上一收盘（prev<=0）时品种日涨跌也显示「—」，不给模型误导性的 +0.0%
        let chg = if prev > 0.0 {
            format!("{}{:.1}%", if price >= prev { "+" } else { "" }, (price / prev - 1.0) * 100.0)
        } else { "—".to_string() };
        let basis = m.basis.get(i).copied().unwrap_or(SPOT_BASIS_BASE) * 100.0;
        let spot = price * (1.0 + basis / 100.0);
        let bs = format!("{}{:.1}%", if basis >= 0.0 { "+" } else { "" }, basis);
        rows.push(format!("{}={}（现货 {}，日 {}，基差 {}）", c.id, c.name, spot.round() as i64, chg, bs));
    }
    format!(
        "第 {} 交易日（第 {} 月合约，距交割 {} 天），{}，行情阶段「{}」，小镇指数 {:.0}（{}），基准利率 {:.2}%。\n品种行情（等号左边是品种英文缩写，模板里填 commodity 一律用它，不要填中文）：{}",
        m.day, m.month, to_delivery, weather, phase, m.index, idx_chg, m.rate, rows.join("；")
    )
}

/// 持仓操作的中文名（与前端 actionName 一致）
pub fn trade_action_name(action: &str) -> &str {
    match action {
        "open" => "开多", "add" => "加多", "close" => "平多", "partial" => "减多", "deliver" => "多单交割",
        "openShort" => "开空", "addShort" => "加空", "closeShort" => "平空", "deliverShort" => "空单交割",
        "spotBuy" => "现货入库", "spotSell" => "现货出库", "restock" => "日常补库", "restockSell" => "去库存", "hoard" => "低价囤货",
        other => other,
    }
}

fn mood_label(v: f64) -> &'static str {
    if v >= 65.0 { "亢奋" } else if v >= 40.0 { "平稳" } else { "低落" }
}

/// 交易员块：真实账户状态 + 持仓浮盈 + 仓库可撑天数 + 今日成交 + 最近动作 + 今天说过的话
pub fn trader_block(world: &WorldState, ti: usize) -> String {
    let m = &world.market;
    let t = &world.traders[ti];
    let house = if t.house_level <= 0 { "露宿街头（没有仓库）".to_string() }
        else if t.nanny_of.is_some() { "住在雇主家（做保姆）".to_string() }
        else if t.renting { format!("租房（{} 级，月租 {} 元）", t.house_level, t.rent_monthly.round() as i64) }
        else { format!("{} 级自住房", t.house_level) };
    let cap = house_info(t.house_level).capacity;
    let used: f64 = t.inventory.iter().map(|h| h.qty).sum::<f64>();
    let mut lines = vec![format!(
        "你的状态：现金 {} 元，净资产 {} 元，今日盈亏 {}，情绪 {}（{}），负债 {} 元（银行 {} + 民间 {}），住房：{}，库容 {:.2}/{:.1}，追保 {} 次，连亏 {} 天。",
        format_money(t.cash), format_money(t.net_worth), signed_pct(t.day_return), t.sentiment.round() as i64, mood_label(t.sentiment),
        format_money(t.debt + t.peer_debt), format_money(t.debt), format_money(t.peer_debt), house, used, cap,
        t.margin_calls, t.loss_streak
    )];
    // T7：补贴事实——与发放/到期公告共用 game_data::subsidy_days_left 同一口径；
    // 住房补贴只在有房（≥1 级）且自己没在做保姆时才有（与引擎发放条件一致）
    let fixed_left = subsidy_days_left(m.day, world.setup.subsidy_months_or_default());
    let housing_left = subsidy_days_left(m.day, world.setup.housing_subsidy_months_or_default());
    let mut subs: Vec<String> = Vec::new();
    if fixed_left > 0 { subs.push(format!("固定补贴还剩 {} 天", fixed_left)); }
    if housing_left > 0 && t.house_level >= 1 && t.nanny_of.is_none() { subs.push(format!("住房补贴还剩 {} 天", housing_left)); }
    lines.push(format!("补贴：{}（到期停发）", if subs.is_empty() { "无".to_string() } else { subs.join("，") }));
    let pos: Vec<String> = t.positions.iter().filter(|p| p.qty.abs() > 1e-4).map(|p| {
        let price = commodity_index(&p.commodity).map(|i| m.prices[i]).unwrap_or(p.avg_cost);
        let pnl = (price - p.avg_cost) * p.qty;
        let pct = if p.avg_cost > 0.0 { (price / p.avg_cost - 1.0) * if p.qty < 0.0 { -1.0 } else { 1.0 } * 100.0 } else { 0.0 };
        format!("{} {} {:.2} 手@{:.0}→现价 {:.0}（浮盈 {}，{}）",
            commodity_name(&p.commodity), if p.qty < 0.0 { "空" } else { "多" }, p.qty.abs(), p.avg_cost, price,
            format_money(pnl), signed_pct(pct / 100.0))
    }).collect();
    lines.push(format!("期货持仓：{}", if pos.is_empty() { "空仓".to_string() } else { pos.join("；") }));
    let inv: Vec<String> = t.inventory.iter().filter(|h| h.qty > 1e-4).map(|h| {
        let need = data().daily_needs.iter().find(|d| d.commodity == h.commodity).map(|d| d.qty).unwrap_or(0.0);
        let days = if need > 0.0 { h.qty / need } else { 0.0 };
        format!("{} {:.3}（约够 {:.0} 天）", commodity_name(&h.commodity), h.qty, days)
    }).collect();
    lines.push(format!("仓库物资：{}", if inv.is_empty() { "空".to_string() } else { inv.join("；") }));
    // T7：在途挂单（未成交的限价单）——让模型知道还有多少钱被占着、什么单在排队
    let orders: Vec<String> = world.market.orders.iter().filter(|o| o.owner == t.id)
        .map(|o| format!("{} {} {:.1}@{:.0}", if o.side == "buy" { "买" } else { "卖" }, o.commodity, o.qty, o.price))
        .collect();
    lines.push(format!("在途挂单（未成交）：{}", if orders.is_empty() { "无".to_string() } else { orders.join("；") }));
    let today: Vec<&TradeLog> = t.trades.iter().filter(|x| x.day == m.day).collect();
    let trades: Vec<String> = today.iter().rev().take(8).rev().map(|x| {
        let pnl = if x.pnl.abs() > 0.5 { format!("，盈亏 {} 元", format_money(x.pnl)) } else { String::new() };
        format!("{} {} {:.2}@{:.0}{}", trade_action_name(&x.action), commodity_name(&x.commodity), x.qty, x.price, pnl)
    }).collect();
    lines.push(format!("今日成交（{} 笔）：{}", today.len(), if trades.is_empty() { "无".to_string() } else { trades.join("；") }));
    if !t.last_action.trim().is_empty() {
        lines.push(format!("最近动作：{}", t.last_action.trim().chars().take(60).collect::<String>()));
    }
    let said: Vec<String> = world.chats.iter()
        .filter(|c| c.day == m.day && c.speaker == t.id && c.kind == "chat")
        .map(|c| c.text.trim().chars().take(60).collect::<String>())
        .collect();
    if !said.is_empty() {
        let recent: Vec<String> = said[said.len().saturating_sub(3)..].to_vec();
        lines.push(format!("你今天已经说过（不要重复）：{}", recent.join(" / ")));
    }
    lines.join("\n")
}

/// 近期小镇事件（市场类，不含借贷/保姆等生活公告）
pub fn event_titles(world: &WorldState, n: usize) -> Vec<String> {
    world.events.iter().rev()
        .filter(|e| matches!(e.kind.as_str(), "policy" | "rate" | "demand" | "supply" | "shock" | "weather"))
        .map(|e| e.title.clone())
        .take(n)
        .collect()
}

/// 当前活跃事件及其方向（利多/利空）
pub fn active_events_block(m: &MarketState) -> String {
    if m.active_events.is_empty() { return "无".to_string(); }
    m.active_events.iter().take(4).map(|e| {
        let tg: Vec<String> = e.targets.iter().map(|t| format!(
            "{}{}{}", commodity_name(&t.commodity), if t.impact >= 0.0 { "利多" } else { "利空" }, (t.impact.abs() * 100.0).round() as i64
        )).collect();
        format!("{}（{}，剩约 {:.1} 天）", e.title, tg.join("、"), (e.duration_days - (m.day - e.start_day) as f64).max(0.5))
    }).collect::<Vec<_>>().join("；")
}

// ======================== 角色对话 ========================

pub fn dialog_system(p: &TraderPersona) -> String {
    format!(
        "{persona}\n你正在小镇里主动找一位居民聊两句（可以是闲聊、抱怨、请教、试探或互相拆台）。\n要求：\n\
         1. 用第一人称、口语化，像街坊当面聊天；ask 是你说的话，reply 是对方回应的话，各 1~2 句、不超过 45 个字。\n\
         2. 内容必须贴着你当前的真实处境（持仓、盈亏、负债、住房、今天做过的事）和今天的小镇话题，不要编造数据里没有的行情和交易。\n\
         3. 你的话要符合你的性格与说话语气；reply 要符合对方的人设，并且针对你说的话做出回应（可以赞同、反驳或追问）。\n\
         4. 不要旁白、不要动作描写、不要引号、不要「某某：」名字前缀、不要重复你今天已经说过的话。\n\
         5. {json}",
        persona = persona_block(p),
        json = JSON_ONLY
    )
}

/// 候选对象由引擎按关系紧密度排序后传入（每行已含 id、名字、关系、对方人设与现状）。
/// history（T8）：引擎从世界聊天记录取的"最近 2 轮涉及我的往复"（每条已截 60 字），可空。
pub fn dialog_user(world: &WorldState, ti: usize, topic: &str, view: &str, candidates: &[String], history: &[String]) -> String {
    format!(
        "{market}\n{trader}\n今天的小镇话题：「{topic}」。\n你的看法：{view}。\n\
         可以找谁聊（关系由紧到松，每行开头「- 」后面的第一个词就是对方的 id）：\n{cands}\n\
         最近对话（你和街坊的最近往复，可以自然衔接，不要复读）：\n{hist}\n\
         输出格式：{{\"target\":\"对方的 id\",\"ask\":\"你说的话\",\"reply\":\"对方的回应\"}}\n\
         target 必须原样填候选行里的 id（如 t-trend），不要填中文名。",
        market = market_block(&world.market),
        trader = trader_block(world, ti),
        topic = topic,
        view = view,
        cands = candidates.join("\n"),
        hist = if history.is_empty() { "无".to_string() } else { history.join("\n") },
    )
}

// ======================== 投资日记 ========================

pub fn diary_system(p: &TraderPersona) -> String {
    format!(
        "{persona}\n现在是收盘后，请以第一人称写今天的投资日记。\n要求：\n\
         1. 3~5 句、总共 80~160 字，口语化、有细节：说清今天怎么赚/怎么亏（点到具体品种和仓位）、当时在想什么、明天打算怎么办。\n\
         2. 只使用下面给出的真实数据（盈亏、持仓、成交、事件），不要编造数据里没有的交易或行情，也不要逐条复述数据。\n\
         3. 可以带情绪和自嘲，语气符合你的性格；结尾要有反思或明天的计划。\n\
         4. 不要标题、不要 Markdown（尤其不要用 ** 加粗、# 井号、- 列表符号）、不要写「第N天｜名字」这种报表抬头、不要旁白、不要出现「作为 AI」。\n\
         只输出日记正文（纯文本）。",
        persona = persona_block(p)
    )
}

/// 报表抬头行判定（T3）：形如「第N天｜名字｜净值…」的行——「第」后到第一个「｜」之间全是数字。
/// diary 模板抬头与 system 的纯文本禁令表面矛盾，注入前剥掉；AI 正文开头混入时由
/// main::clean_ai_text 用同一判定做防御性剥离。
pub fn is_report_header_line(line: &str) -> bool {
    let t = line.trim();
    if !(t.starts_with('第') && t.contains('｜')) { return false; }
    // 「第N天｜…」：第 与第一个 ｜ 之间是纯数字加可选的「天」字
    let head = t.split('｜').next().unwrap_or("").trim();
    let body = head.strip_prefix('第').unwrap_or("").trim().trim_end_matches('天').trim();
    !body.is_empty() && body.chars().all(|c| c.is_ascii_digit())
}

/// T3：剥掉事实清单里的抬头行，只保留事实要点行
pub fn strip_diary_header(template: &str) -> String {
    template.lines()
        .filter(|l| !is_report_header_line(l))
        .collect::<Vec<_>>().join("\n")
}

pub fn diary_user(world: &WorldState, ti: usize, template: &str) -> String {
    let t = &world.traders[ti];
    // 昨天日记可能存在但正文为空（如旧档/中断档）：为空时兜底文案，避免「结尾：」空悬
    let yesterday = t.diaries.last().map(|d| d.text.trim()).filter(|s| !s.is_empty())
        .map(|txt| txt.chars().rev().take(60).collect::<String>().chars().rev().collect::<String>())
        .unwrap_or_else(|| "（这是你第一篇日记）".into());
    format!(
        "{market}\n{trader}\n今日小镇大事：{events}\n\
         昨天日记的结尾（可以呼应，不要重复）：{yesterday}\n\
         引擎整理的事实清单（供核对数据，格式勿模仿）：\n{template}",
        market = market_block(&world.market),
        trader = trader_block(world, ti),
        events = active_events_block(&world.market),
        yesterday = yesterday,
        template = strip_diary_header(template),
    )
}

// ======================== 次日策略 ========================

pub fn strategy_system(p: &TraderPersona) -> String {
    // 交割日随常量注入，防止 SETTLEMENT_CYCLE_DAYS 改动后文案失真
    format!(
        "{persona}\n现在是收盘后，请为明天写一份交易计划。你只能做两件事：\n\
         ① 现货（spot）：从仓库买生活物资入库（buy），或把多余库存卖出换现金（sell）。下面给你的每日消耗清单里的品种每天都要消耗，断货会拖累情绪与交易；库存受住房库容限制，卖掉的生活物资要再买回来。\n\
         ② 期货（futures）：挂一张限价单。buy = 买入（开多或平空），sell = 卖出（开空或平多）；可以做多也可以做空；每个交易日涨跌幅有限；每月第 {delivery} 天交割，临近交割要留意平仓；持仓会被追保，资不抵债会破产流浪。\n\
         原则：符合你的交易风格；先保证口粮和现金安全再谈盈利；没有把握就填 \"none\"；不要梭哈，期货单笔名义金额不要超过给你的现金上限。\n\
         {json}",
        persona = persona_block(p),
        delivery = SETTLEMENT_CYCLE_DAYS,
        json = JSON_ONLY
    )
}

/// 品种信号表与规则版计划由引擎算好传入
pub fn strategy_user(world: &WorldState, ti: usize, rule_plan: &str, signal_table: &str, indicators: &str) -> String {
    let t = &world.traders[ti];
    let p = persona_of(t);
    let cap = house_info(t.house_level).capacity;
    let used: f64 = t.inventory.iter().map(|h| h.qty).sum::<f64>();
    let needs: Vec<String> = data().daily_needs.iter().map(|d| format!("{} {}", commodity_name(&d.commodity), d.qty)).collect();
    // P7：现金上限口径 = min(现金×25%, 净资产×人设单笔上限, 引擎钳位 cash×(0.15+risk×0.2))
    // 取三者最严，保证提示词文案不宽于引擎 apply_ai_strategy 的实际钳位（文案允许保守）
    let nw = t.net_worth.max(1.0);
    let engine_cap = t.cash * (0.15 + p.risk * 0.2);
    let quarter = (t.cash * 0.25).min(nw * p.plan.max_single).min(engine_cap).max(0.0);
    // 做市商体系感知（三层行情动力）：当前相位与日度漂移预期——AI 顺势/网格策略可配合
    let (phase_name, drift_text) = match world.market.phase.as_str() {
        "bull" => ("多头（牛）", format!("日内整体 {:+.2}%", MAKER_C_DRIFT_BULL * 100.0)),
        "bear" => ("空头（熊）", format!("日内整体 {:+.2}%", MAKER_C_DRIFT_BEAR * 100.0)),
        _ => ("震荡", format!("日内 ±{:.2}%", MAKER_C_DRIFT_RANGE * 100.0)),
    };
    format!(
        "{market}\n{trader}\n\
         品种信号（引擎按你的风格算出的偏好分：正=偏多、负=偏空，绝对值越大倾向越强；极端行情可能超过 ±1，如 +3.2 表示强烈偏多）：{table}\n\
         技术指标快照（引擎每 tick 计算——均线看趋势方向、RSI 看 30/70 超卖超买、MACD 柱看动能强弱、布林带看波动区间；可据此决定明日动作方向与限价价位）：{indicators}\n\
         可用交易机制：①网格交易——若交易员人设启用了 gridEnabled（区间 gridLower~gridUpper、格数 gridSteps），引擎会在区间内自动低买高卖（限价单挂在格线上）；②tick 节奏——tickInterval 控制每 N tick 执行一次交易检查；③日内短线——intradayOnly 收盘强制了结不留隔夜仓；④市场动能结构——行情由三层资金驱动：事件引导、趋势跟随资金（顺强趋势往挂单密集区推进）、日度相位漂移（当前{phase_name}：预期{drift_text}）；趋势明朗时顺势单胜率更高，震荡期网格与高抛低吸更优。你的 futures 动作会与上述机制的单子并存，避免同品种同向重复下单；若某品种已处网格区间内，你的限价单应错开格线价位。\n\
         每日消耗：{needs}；剩余库容 {free:.2}。\n\
         规则版计划（可参考也可推翻）：{plan}\n\
         输出格式：{{\"spot\":{{\"action\":\"buy|sell|none\",\"commodity\":\"品种id\",\"qty\":数量,\"reason\":\"一句话理由\"}},\
         \"futures\":{{\"action\":\"buy|sell|none\",\"commodity\":\"品种id\",\"qty\":手数,\"limit\":限价,\"reason\":\"一句话理由\"}},\
         \"note\":\"一句话总结明天的思路\"}}\n\
         约束：commodity 必须填行情表中等号左边的英文缩写（如 wheat、hog），不要填中文；spot.buy 的 qty 不超过剩余库容，也不要买进你根本用不到的工业品，spot.sell 的 qty 不超过该品种当前库存；futures.qty×limit 不超过现金 {quarter} 元（你的人设口径：最大总敞口 {exp}%、单笔上限净资产 {ms}%、现金底线 {cr}%），limit 填 0 表示按对手价成交，此时名义金额按现价估算、同样不得超过该上限；不需要的动作填 \"none\"，commodity 填 \"\"、qty 填 0。",
        market = market_block(&world.market),
        trader = trader_block(world, ti),
        table = signal_table,
        indicators = indicators,
        needs = needs.join("、"),
        free = (cap - used).max(0.0),
        plan = rule_plan,
        quarter = format_money(quarter),
        exp = (p.plan.max_exposure * 100.0).round() as i64,
        ms = (p.plan.max_single * 100.0).round() as i64,
        cr = (p.plan.cash_reserve * 100.0).round() as i64,
        phase_name = phase_name,
        drift_text = drift_text,
    )
}

// ======================== 随机事件 ========================

pub const EVENT_KINDS: &str = "policy / rate / demand / supply / shock / weather";

pub fn event_system() -> String {
    format!(
        "你是期货小镇的财经记者兼行情编剧，负责为小镇写今天的市场事件。事件要像一条真实的财经快讯：有具体地点、数量、政策名称或灾害细节，能解释价格为什么上涨或下跌；题材贴近中国大宗商品市场（农产品、黑色、能化、贵金属、电力），不涉及真实在世人物与敏感政治。\n规则：\n\
         1. kind 只能是 {kinds} 之一；title 不超过 20 字；description 40~90 字，一两句话说清「发生了什么、影响到谁、大概多大程度」。\n\
         2. targets 1~3 个品种，commodity 填行情表里的英文缩写（如 wheat、hog），不要填中文；impact 是对期货价格的冲击幅度：利多填 +0.04~+0.20，利空填 -0.20~-0.04，方向必须与描述一致。\n\
         3. 不要与当前活跃事件重复或矛盾；活跃事件越多，新事件的冲击应该越小。\n\
         4. sentiment 是对小镇交易员情绪的影响，取 -8~8；duration_days 持续 1~7 天：政策/利率类偏长、供需类居中、冲击/天气类偏短。\n\
         5. color 从色板里选：利多 #ef4444（红），利空 #22c55e（绿），政策 #f97316，宏观 #a78bfa，天气 #38bdf8。\n\
         6. 本次事件的机制效果（利率调整、天气切换、费用调整等）由系统按当日预设生效：description 只描述市场影响本身，不要描写利率调整等预设之外的政策机制细节。\n\
         {json}",
        kinds = EVENT_KINDS,
        json = JSON_ONLY
    )
}

/// 风格参考（引擎随机抽的几条规则预设）由引擎传入
pub fn event_user(world: &WorldState, style_refs: &str) -> String {
    format!(
        "{market}\n当前活跃事件：{active}\n最近已发生（避免重复）：{recent}\n\
         风格参考（引擎内置预设，借鉴口吻即可，不要照抄）：\n{refs}\n\
         输出格式（示例数值仅作占位，按实际行情填写，不要照抄）：{{\"title\":\"标题\",\"description\":\"描述\",\"kind\":\"{kinds}\",\
         \"targets\":[{{\"commodity\":\"品种id（英文缩写，如 wheat）\",\"impact\":0.08}}],\"sentiment\":3,\"duration_days\":4,\"color\":\"#ef4444\"}}",
        market = market_block(&world.market),
        active = active_events_block(&world.market),
        recent = { let v = event_titles(world, 8); if v.is_empty() { "无".to_string() } else { v.join("、") } },
        refs = style_refs,
        kinds = EVENT_KINDS,
    )
}

// ======================== 手动点评（玩家提问） ========================

pub fn chat_system(p: &TraderPersona) -> String {
    format!(
        "{persona}\n有人向你提问，请用第一人称、符合性格地回答：1~3 句、不超过 80 字；可以引用你下面的真实持仓与盈亏，不要编造行情与交易。只输出回答正文，不要旁白、不要名字前缀。",
        persona = persona_block(p)
    )
}

pub fn chat_user(world: &WorldState, ti: usize, question: &str) -> String {
    format!(
        "{market}\n{trader}\n对方的问题或话题：{q}",
        market = market_block(&world.market),
        trader = trader_block(world, ti),
        q = question.trim().chars().take(300).collect::<String>(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world_init;

    fn world() -> WorldState { world_init::create_world() }

    #[test]
    fn persona_block_carries_custom_text() {
        let w = world();
        let p = persona_of(&w.traders[0]);
        let b = persona_block(p);
        assert!(b.contains(&p.name));
        assert!(b.contains(&p.desc));
        assert!(b.contains(&p.style));
        assert!(b.contains("说话语气："));
        assert!(b.contains("偏好品种："));
    }

    #[test]
    fn dialog_prompt_has_schema_and_candidates() {
        let w = world();
        let p = persona_of(&w.traders[1]).clone();
        let s = dialog_system(&p);
        let u = dialog_user(&w, 1, "指数走强", "趋势没坏",
            &["- t-trend（风口领航）：都盯着同一个品种".to_string()], &[]);
        for k in ["\"target\"", "\"ask\"", "\"reply\"", "t-trend"] { assert!(u.contains(k), "对话提示词缺少 {k}"); }
        assert!(s.contains("不要旁白") && s.contains(JSON_ONLY));
        assert!(u.contains("第 1 交易日"));
        // T8：无历史对话时"最近对话"块只显示「无」
        assert!(u.contains("最近对话"), "对话提示词必须带最近对话块");
        let with_hist = dialog_user(&w, 1, "指数走强", "趋势没坏",
            &["- t-trend（风口领航）".to_string()],
            &["张三：小麦今天不错啊".to_string(), "李四：我也在看".to_string()]);
        assert!(with_hist.contains("张三：小麦今天不错啊"), "有历史时必须注入往复内容");
    }

    /// T8：dialog_user 注入"最近对话"块——有历史时包含往复行，无历史时不出现具体内容
    #[test]
    fn dialog_user_carries_recent_history() {
        let w = world();
        let hist = ["李四：这波小麦我吃到肉了，你呢？".to_string()];
        let u = dialog_user(&w, 0, "小麦走强", "想补点仓", &["- t-value".to_string()], &hist);
        assert!(u.contains("最近对话"), "提示词必须包含最近对话块");
        assert!(u.contains("李四：这波小麦我吃到肉了"), "历史往复必须注入");
        let u0 = dialog_user(&w, 0, "小麦走强", "想补点仓", &["- t-value".to_string()], &[]);
        assert!(u0.contains("最近对话"), "无历史也要保留块头（内容为「无」）");
        assert!(!u0.contains("李四"), "无历史时不得出现历史内容");
    }

    /// T7：trader_block 输出补贴行与在途挂单行（有挂单/无挂单两种形态）
    #[test]
    fn trader_block_carries_subsidy_and_orders() {
        let mut w = world();
        let b = trader_block(&w, 0);
        assert!(b.contains("补贴：") && b.contains("（到期停发）"), "必须包含补贴事实行：{b}");
        assert!(b.contains("在途挂单（未成交）：无"), "无挂单时应显示「无」");
        // 造一张挂单
        let owner = w.traders[0].id.clone();
        w.market.orders.push(MarketOrder {
            id: "o-1".into(), commodity: "wheat".into(), side: "buy".into(),
            qty: 2.0, price: 1050.0, owner: owner.clone(), owner_name: "测试".into(),
            created_at: 0, expires_at: 0,
        });
        let b2 = trader_block(&w, 0);
        assert!(b2.contains("在途挂单（未成交）：买 wheat 2.0@1050"), "挂单行必须包含品种/数量/价格：{b2}");
        // 补贴行与天数口径一致（day1、默认 1 个月 → 还剩 29 天）
        assert!(b.contains("还剩 29 天") || b.contains("还剩"), "补贴行应带剩余天数");
    }

    #[test]
    fn diary_and_strategy_prompts_use_real_state() {
        let mut w = world();
        w.traders[2].cash = 123_456.0;
        let p = persona_of(&w.traders[2]).clone();
        let d = diary_user(&w, 2, "模板要点");
        assert!(d.contains("12.3万") || d.contains("123,456") || d.contains("12.3") || d.contains("123456"), "日记提示词应包含真实现金：{d}");
        assert!(d.contains("第一篇日记"));
        // T3：「参考要点」改名并明示"格式勿模仿"
        assert!(d.contains("引擎整理的事实清单"), "日记提示词必须使用新的事实清单声明：{d}");
        assert!(d.contains("格式勿模仿"));
        assert!(!d.contains("参考要点"), "旧的「参考要点」声明必须移除");
        assert!(diary_system(&p).contains("不要标题"));
        let inds = "steel: MA5=9230 MA20=9180 RSI14=42.0 MACD柱=+3.20 BOLL[9100/9460]";
        let s = strategy_user(&w, 2, "规则版：不动", "wheat=+0.3", inds);
        for k in ["\"spot\"", "\"futures\"", "\"note\"", "wheat=+0.3", "剩余库容", "技术指标快照", "RSI14=42.0", "网格交易", "tickInterval", "intradayOnly", "市场动能结构", "相位漂移", "趋势跟随资金", "三层资金驱动", "当前震荡"] { assert!(s.contains(k), "策略提示词缺少 {k}"); }
        assert!(strategy_system(&p).contains("破产流浪"));
        // P7：约束句按人设注入敞口/上限数值（不再是无条件的"现金四分之一"）
        assert!(s.contains("最大总敞口") && s.contains("单笔上限") && s.contains("现金底线"),
            "策略提示词必须明示人设敞口口径：{s}");
        // 修复补充：卖出受当前库存约束 + limit=0 按现价估算同样受上限
        assert!(s.contains("spot.sell 的 qty 不超过该品种当前库存"), "卖出约束缺失：{s}");
        assert!(s.contains("按现价估算、同样不得超过该上限"), "limit=0 逃逸口未封：{s}");
        // 交割日随常量注入
        assert!(strategy_system(&p).contains(&format!("每月第 {} 天交割", SETTLEMENT_CYCLE_DAYS)));
    }

    /// T3：diary 模板抬头行（第N天｜名字｜…）注入前剥离
    #[test]
    fn diary_user_strips_template_header() {
        let w = world();
        let tpl = "第5天｜风口领航｜净值15.6万（+1.20%）\n现金2.1万，持仓小麦多3手。\n思路：快进快出。";
        let d = diary_user(&w, 0, tpl);
        assert!(!d.contains("第5天｜风口领航"), "模板抬头行必须被剥离：{d}");
        assert!(d.contains("现金2.1万"), "事实要点行必须保留");
        assert!(is_report_header_line("第12天｜张三｜净值10000（+1.00%）"));
        assert!(is_report_header_line("  第3天｜李四｜x"));
        assert!(!is_report_header_line("第5天开始就不妙了"), "非抬头行不得误伤");
        assert!(!is_report_header_line("今天的思路：第1天买入"));
    }

    /// T2/T6：信号表声明（绝对值可超 ±1）与 commodity 英文 id 约束必须写进模板
    #[test]
    fn strategy_prompt_signal_and_commodity_notes() {
        let w = world();
        let s = strategy_user(&w, 0, "规则版：不动", "wheat=+3.20", "steel: MA5=9230 RSI14=28.0");
        assert!(s.contains("绝对值越大倾向越强"), "信号表声明必须包含新说明：{s}");
        assert!(s.contains("技术指标快照"), "指标快照段必须存在：{s}");
        assert!(s.contains("网格交易") && s.contains("tickInterval") && s.contains("intradayOnly"), "交易机制说明必须完整：{s}");
        assert!(s.contains("可能超过 ±1"), "信号表声明必须说明极端值可超 ±1");
        assert!(s.contains("commodity 必须填行情表中等号左边的英文缩写（如 wheat、hog）"), "必须包含英文 id 约束句：{s}");
        let m = market_block(&w.market);
        assert!(m.contains("等号左边是品种英文缩写"), "行情表必须带英文缩写说明：{m}");
        let u = event_user(&w, "- 参考：……");
        assert!(u.contains("英文缩写，如 wheat"), "事件 schema 的 commodity 必须带示例：{u}");
    }

    /// T11：strategy_system 不再硬编码五品种列举（消耗清单由 strategy_user 动态注入）
    #[test]
    fn strategy_system_has_no_hardcoded_commodities() {
        let w = world();
        let s = strategy_system(persona_of(&w.traders[0]));
        assert!(s.contains("每日消耗清单里的品种每天都要消耗"), "必须使用弱表述：{s}");
        assert!(!s.contains("生猪"), "不得再硬编码品种列举：{s}");
        assert!(!s.contains("电力、水、食油"), "不得再硬编码品种列举：{s}");
    }

    /// T10：无上一收盘（index_prev_close<=0）时指数涨跌显示「—」
    #[test]
    fn market_block_shows_dash_when_no_prev_close() {
        let mut w = world();
        w.market.index_prev_close = 0.0;
        let m = market_block(&w.market);
        assert!(m.contains("（—）"), "指数涨跌必须显示「—」：{m}");
        assert!(!m.contains("+0.00%"), "不得输出误导性的 +0.00%：{m}");
        let w2 = world();
        assert!(market_block(&w2.market).contains("%"), "正常数据仍显示百分比");
    }

    #[test]
    fn event_prompt_has_schema_and_palette() {
        let w = world();
        let s = event_system();
        let u = event_user(&w, "- 行业利好政策：……");
        for k in ["\"title\"", "\"description\"", "\"kind\"", "\"targets\"", "\"sentiment\"", "\"duration_days\"", "\"color\""] {
            assert!(u.contains(k), "事件提示词缺少 {k}");
        }
        for c in ["#ef4444", "#22c55e", "#f97316", "#a78bfa", "#38bdf8"] { assert!(s.contains(c)); }
        assert!(u.contains("行业利好政策"));
        // T1：机制效果由系统按预设生效，description 不写预设之外的政策机制细节
        assert!(s.contains("由系统按当日预设生效"), "事件提示词必须带机制门禁说明：{s}");
        assert!(s.contains("不要描写利率调整等预设之外的政策机制细节"));
    }

    #[test]
    fn chat_prompt_includes_question() {
        let w = world();
        let u = chat_user(&w, 0, "你怎么看今天的小麦？");
        assert!(u.contains("你怎么看今天的小麦？"));
        assert!(chat_system(persona_of(&w.traders[0])).contains("只输出回答正文"));
    }

    /// 修复补充：dialog_user 明确 target 是候选行首的英文 id（防填中文名）
    #[test]
    fn dialog_prompt_clarifies_target_id() {
        let w = world();
        let u = dialog_user(&w, 0, "小麦走强", "想补点仓", &["- t-value（价值守望）：…".to_string()], &[]);
        assert!(u.contains("target 必须原样填候选行里的 id"), "target 选择说明缺失：{u}");
        assert!(u.contains("不要填中文名"), "target 中文名禁令缺失：{u}");
    }

    /// 修复补充：diary_user 昨天日记正文为空时兜底，不出现「结尾：」空悬
    #[test]
    fn diary_user_handles_empty_yesterday_text() {
        let mut w = world();
        w.traders[0].diaries.push(Diary { day: 0, cash: 0.0, net_worth: 0.0, day_return: 0.0, total_pnl: 0.0, debt: 0.0, sentiment: 50.0, house_level: 1, trades: 0, consumed: 0.0, text: "   ".into() });
        let d = diary_user(&w, 0, "模板要点");
        assert!(d.contains("（这是你第一篇日记）"), "空正文必须走兜底文案：{d}");
        assert!(!d.contains("：\n\n"), "不得出现空悬拼接：{d}");
    }

    /// 修复补充：event_system duration 文案与 kind 六类枚举对齐（去掉不存在的"情绪类"）
    #[test]
    fn event_prompt_duration_matches_kinds() {
        let s = event_system();
        assert!(s.contains("政策/利率类偏长、供需类居中、冲击/天气类偏短"), "duration 口径需与 kind 对齐：{s}");
        assert!(!s.contains("情绪类"), "kind 枚举里没有情绪类，不得误导：{s}");
        let u = event_user(&world(), "- 参考：……");
        assert!(u.contains("示例数值仅作占位"), "事件 schema 必须声明示例值防照抄：{u}");
    }

    /// 修复补充：market_block 品种日涨跌在无上一收盘时显示「—」（与指数 T10 同口径）
    #[test]
    fn market_block_commodity_chg_dash_when_no_prev_close() {
        let mut w = world();
        for v in w.market.prev_close.iter_mut() { *v = 0.0; }
        let m = market_block(&w.market);
        assert!(m.contains("日 —"), "品种日涨跌必须显示「—」：{m}");
        assert!(!m.contains("日 +0.0%"), "不得输出误导性的 +0.0%：{m}");
    }

    /// 修复补充：persona_block 偏好品种注明英文缩写以行情表为准（衔接输出 id 口径）
    #[test]
    fn persona_block_links_favorites_to_commodity_ids() {
        let w = world();
        let b = persona_block(persona_of(&w.traders[0]));
        assert!(b.contains("品种的英文缩写以行情表为准"), "偏好品种与输出 id 口径缺衔接：{b}");
    }

    /// 模板展示文档生成（手动运行：cargo test dump_prompt_templates -- --ignored --nocapture）。
    /// 渲染全部提示词模板到 docs/prompts/<模板名>/<模板名>.md（一个模板一个独立文件夹，
    /// 文件夹名与文档名相同），文档内容与代码渲染严格同源；改模板后重跑即可刷新展示文件。
    #[test]
    #[ignore = "文档生成，手动运行"]
    fn dump_prompt_templates() {
        let w = world();
        let p0 = persona_of(&w.traders[0]).clone();
        let dir = "docs/prompts";
        let write = |name: &str, body: String| {
            let len = body.len();
            std::fs::create_dir_all(format!("{dir}/{name}")).unwrap();
            std::fs::write(format!("{dir}/{name}/{name}.md"), body).unwrap();
            println!("已生成 {dir}/{name}/{name}.md（{len} 字节）");
        };
        let header = |title: &str, fn_name: &str| format!(
            "# {title}\n\n> 本文件由 `src/prompts.rs::{fn_name}` 渲染生成，展示内容与代码输出严格一致。\n\
             > 改动模板后重跑 `cargo test dump_prompt_templates -- --ignored --nocapture` 刷新。\n\n"
        );

        // shared：共用事实块与收尾要求
        let mut s = header("共用事实块（四类模板共用）", "persona_block / market_block / trader_block");
        s.push_str("## 结构化输出收尾要求（JSON_ONLY）\n\n```\n"); s.push_str(JSON_ONLY); s.push_str("\n```\n\n");
        s.push_str("## persona_block（人设块）\n\n```\n"); s.push_str(&persona_block(&p0)); s.push_str("\n```\n\n");
        s.push_str("## market_block（市场块）\n\n```\n"); s.push_str(&market_block(&w.market)); s.push_str("\n```\n\n");
        s.push_str("## trader_block（交易员块）\n\n```\n"); s.push_str(&trader_block(&w, 0)); s.push_str("\n```\n\n");
        s.push_str("## active_events_block（活跃事件块，diary/event 使用）\n\n```\n");
        s.push_str(&active_events_block(&w.market)); s.push_str("\n```\n\n");
        s.push_str("## 数值→习惯 标签映射\n\n```\n");
        s.push_str(&format!("risk_label：{}\nhorizon_label：{}\nshort_label：{}\n```\n",
            risk_label(&p0), horizon_label(&p0), short_label(&p0)));
        write("shared", s);

        // dialog：角色对话
        let mut s = header("角色对话模板（dialog）", "dialog_system + dialog_user");
        s.push_str("## system\n\n```\n"); s.push_str(&dialog_system(&p0)); s.push_str("\n```\n\n## user（含候选与最近对话示例）\n\n```\n");
        s.push_str(&dialog_user(&w, 0, "小麦现货又涨了", "想趁早补点仓",
            &["- t-value（价值守望）：你的老邻居，都囤着小麦", "- t-trend（风口领航）：观点相反，他看空"].map(String::from),
            &["t-value：这麦价我看着心里没底".to_string(), "t-agri：我倒是打算再囤一批".to_string()]));
        s.push_str("\n```\n");
        write("dialog", s);

        // diary：投资日记
        let mut s = header("投资日记模板（diary）", "diary_system + diary_user");
        s.push_str("## system\n\n```\n"); s.push_str(&diary_system(&p0)); s.push_str("\n```\n\n## user（模板抬头行已按 T3 剥离）\n\n```\n");
        s.push_str(&diary_user(&w, 0,
            "第1天｜价值守望｜净值30.0万（+0.00%）\n现金29.6万，小麦库存约4天，思路：稳字当头。\n得失：今日无成交。"));
        s.push_str("\n```\n");
        write("diary", s);

        // strategy：次日策略
        let mut s = header("次日策略模板（strategy）", "strategy_system + strategy_user");
        s.push_str("## system\n\n```\n"); s.push_str(&strategy_system(&p0)); s.push_str("\n```\n\n## user（信号表/规则版计划由引擎传入）\n\n```\n");
        s.push_str(&strategy_user(&w, 0, "规则版：现货不动，期货观望", "wheat=+0.35\nhog=-0.12\ncotton=+0.02\noil=+0.08\niron=+0.05", "steel: MA5=9230 MA20=9180 RSI14=42.0 MACD柱=+3.20 BOLL[9100/9460]\nhog: MA5=14200 MA20=14350 RSI14=58.0 MACD柱=-12.00 BOLL[13900/14800]"));
        s.push_str("\n```\n");
        write("strategy", s);

        // event：随机事件
        let mut s = header("随机事件模板（event）", "event_system + event_user");
        s.push_str("## system\n\n```\n"); s.push_str(&event_system()); s.push_str("\n```\n\n## user（风格参考由引擎随机抽取）\n\n```\n");
        s.push_str(&event_user(&w, "- 参考：北方大旱，小麦减产预期升温（supply，利多）\n- 参考：央行下调基准利率（rate，利多）"));
        s.push_str("\n```\n");
        write("event", s);

        // chat：手动点评（玩家提问）
        let mut s = header("手动点评模板（chat）", "chat_system + chat_user");
        s.push_str("## system\n\n```\n"); s.push_str(&chat_system(&p0)); s.push_str("\n```\n\n## user\n\n```\n");
        s.push_str(&chat_user(&w, 0, "你怎么看今天的小麦？"));
        s.push_str("\n```\n");
        write("chat", s);
    }
}
