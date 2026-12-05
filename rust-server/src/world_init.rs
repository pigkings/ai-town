//! 世界初始化：交易员阵容可由开局设置决定（数量 2~16、每位可改写名字/风格/性格/语气）。
//! 默认阵容 = market-data.json 的 8 个规则人设，交易员 id 沿用 t-<base>（旧存档/历史坐标兼容）。
use crate::game_data::*;
use crate::models::*;
use crate::townmap;
use std::collections::HashMap;

/// AI 交易员数量范围（2026-12-05 用户定稿回退 16；地图建房点仍预计算 120 个，冗余无害）
pub const MIN_TRADERS: usize = 2;
pub const MAX_TRADERS: usize = 16;

/// 默认世界（8 个规则人设）：done=false —— 前端首次进入会弹开局向导，直到用户点「开始游戏」或跳过
pub fn create_world() -> WorldState { create_world_with_setup(0, &GameSetup::default()) }


/// 规则人设 → 开局设置条目
pub fn spec_of(p: &TraderPersona) -> TraderSpec {
    TraderSpec { base: p.id.clone(), name: p.name.clone(), style: p.style.clone(), desc: p.desc.clone(), voice: p.voice.clone() }
}

/// 默认阵容：core 经典八人原样（108 个扩展人设只进开局向导的随机选择池，见 gen_personas.py）
pub fn default_specs() -> Vec<TraderSpec> { core_personas().into_iter().map(spec_of).collect() }

/// 校验并规范化用户提交的名单：
/// · 数量夹到 [MIN_TRADERS, MAX_TRADERS]（不足则用规则人设按序补齐）；
/// · 未知 base 回退到第一个规则人设；空字段回退到基础人设的默认值；长度做上限截断。
pub fn normalize_specs(specs: &[TraderSpec], count: Option<usize>) -> Vec<TraderSpec> {
    let n = count.unwrap_or(specs.len()).clamp(MIN_TRADERS, MAX_TRADERS);
    // 空名单 = 默认经典八人阵容（兼容只调 create_world() 的旧调用）
    let n = if specs.is_empty() && count.is_none() { default_specs().len().clamp(MIN_TRADERS, MAX_TRADERS) } else { n };
    let defaults = default_specs();
    let mut out: Vec<TraderSpec> = Vec::with_capacity(n);
    for i in 0..n {
        // 缺少的条目按规则人设顺序补齐（空名单 = 默认 8 人阵容）
        let src = specs.get(i).cloned()
            .or_else(|| defaults.get(i % defaults.len()).cloned())
            .unwrap_or_default();
        let base = persona_by_id(&src.base).unwrap_or(&data().personas[0]);
        let d = spec_of(base);
        let fill = |v: &str, fallback: &str, max: usize| -> String {
            let v = v.trim();
            if v.is_empty() { fallback.to_string() } else { v.chars().take(max).collect() }
        };
        out.push(TraderSpec {
            base: base.id.clone(),
            name: fill(&src.name, &d.name, 12),
            style: fill(&src.style, &d.style, 24),
            desc: fill(&src.desc, &d.desc, 160),
            voice: fill(&src.voice, &d.voice, 160),
        });
    }
    out
}

/// 根据 setup 条目生成实际生效的人设：数值参数取自基础人设，文字取自定义值。
pub fn resolve_persona(spec: &TraderSpec) -> TraderPersona {
    let base = persona_by_id(&spec.base).unwrap_or(&data().personas[0]);
    let mut p = base.clone();
    p.id = base.id.clone();
    p.name = spec.name.trim().to_string();
    p.style = spec.style.trim().to_string();
    p.desc = spec.desc.trim().to_string();
    p.voice = spec.voice.trim().to_string();
    p
}

/// 交易员 id：阵容与默认 8 人一致时沿用 t-<base>（历史坐标/旧对话可对上）；
/// 否则同一 base 第一次出现用 t-<base>，之后追加序号 t-<base>-2、t-<base>-3。
pub fn assign_ids(specs: &[TraderSpec]) -> Vec<String> {
    let mut total: HashMap<&str, usize> = HashMap::new();
    for s in specs { *total.entry(s.base.as_str()).or_insert(0) += 1; }
    let mut seen: HashMap<&str, usize> = HashMap::new();
    let mut ids: Vec<String> = Vec::with_capacity(specs.len());
    for s in specs {
        let n = seen.entry(s.base.as_str()).or_insert(0);
        *n += 1;
        if total[s.base.as_str()] == 1 || *n == 1 { ids.push(format!("t-{}", s.base)); }
        else { ids.push(format!("t-{}-{}", s.base, n)); }
    }
    ids
}

/// 重复 base 人设（如两个 trend）会让多位交易员共享同一 player_id，而民间借贷/破产清算
/// 全链路按 player_id 匹配 → 利息扣错人、破产销债串账、借款上限合并计数。
/// 修复：先出现者保留原 player_id（旧档借据兼容），重复者改用自己的唯一 trader id。
pub fn dedupe_player_ids(traders: &mut [TraderState]) {
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for t in traders.iter_mut() {
        if seen.insert(t.player_id.clone()) { continue; }
        let mut pid = t.id.clone();
        let mut n = 2;
        while !seen.insert(pid.clone()) { pid = format!("{}-{}", t.id, n); n += 1; }
        t.player_id = pid;
    }
}

/// 新世界/新居民的交易员初始状态（起始现金 30 万、1 级小屋、4 天口粮，公平开局）
pub fn build_trader(id: &str, persona: &TraderPersona, home: Point) -> TraderState {
    let inventory = data().daily_needs.iter().map(|need| Holding {
        commodity: need.commodity.clone(), qty: need.qty * STARTING_INVENTORY_DAYS,
    }).collect();
    let nw = STARTING_CASH + house_build_cost(1, &|id| base_price_of(id));
    TraderState {
        id: id.to_string(), player_id: persona.id.clone(), name: persona.name.clone(),
        persona: persona.id.clone(), cash: STARTING_CASH, positions: vec![], inventory,
        house_level: 1, sentiment: 50.0, net_worth: nw, last_net_worth: nw,
        day_return: 0.0, shortage: false, shortage_days: 0, today_consumed: 0.0,
        home, home_slot: -1, is_player: false, next_plan: None, ai_plan_day: -1,
        total_pnl: 0.0, trade_count: 0,
        last_action: "刚搬进小镇的 1 级小房子，准备大干一场".into(),
        deliveries: 0, last_delivery_pnl: 0.0, debt: 0.0, interest_accrued: 0.0,
        margin_calls: 0, last_margin_call_day: -999, bankruptcies: 0, insolvent_days: 0,
        loss_streak: 0, pause_until_day: 0, talk_day: 1, talk_count: 0, diaries: vec![], trades: vec![],
        peer_debt: 0.0, peer_receivable: 0.0, last_upgrade_day: 0, homeless_days: 0,
        nanny_id: None, nanny_of: None, nanny_salary: 0.0, nanny_days: 0, nanny_raise_day: 0,
        renting: false, rent_monthly: 0.0, rent_due_day: 0,
        persona_def: Some(persona.clone()),
        delivery_locks: HashMap::new(),
    }
}

/// 用给定阵容创建全新世界（day 1）。经过向导确认的阵容 done=true；
/// 空名单（GameSetup::default）视为"尚未开局"，done 保持 false，由前端向导确认。
pub fn create_world_from_specs(seed: u64, specs: &[TraderSpec], done: bool) -> WorldState {
    let specs = normalize_specs(specs, None);
    let n = data().commodities.len();
    let prices: Vec<f64> = data().commodities.iter().map(|c| c.base_price).collect();
    let plaza = Point { x: townmap::PLAZA.0, y: townmap::PLAZA.1 };
    let market = MarketState {
        day: 1, tick_in_day: 0, phase: "range".into(), phase_days_left: 5,
        rate: NEUTRAL_RATE, prices: prices.clone(), basis: vec![SPOT_BASIS_BASE; n],
        prev_close: prices.clone(), day_open: prices.clone(), index: 1000.0, index_prev_close: 1000.0,
        weather: "sunny".into(), month: 1, month_open_prices: prices.clone(), last_settlement: None,
        orders: vec![], order_seq: 0, maker_inventory: vec![0.0; n], day_returns: vec![],
        volume_history: vec![], day_volume: 0.0, stability: "normal".into(), stability_days: 0,
        active_events: vec![], peer_loans: vec![], loan_seq: 0, event_seq: 0, seq: 0,
        plaza: plaza.clone(), price_history: vec![vec![]; n],
        last_tick_at: chrono::Utc::now().timestamp_millis(),
        event_bias: 1.0, event_bias_stage: "double".into(), subsidy_announced: (false, false),
        plans: vec![None; n], tick_volume: vec![Vec::new(); n],
        day_fill_value: vec![0.0; n], fair_price: prices.clone(),
        tick_open_price: prices.clone(),
        flows: HashMap::new(), flow_history: vec![], rebalance_fee_delta: 0.0,
        rebalance_rate_discount: 0.0,
        maker_b_inventory: vec![0.0; n], maker_b_last_push: vec![-1; n],
        maker_c_inventory: vec![0.0; n],
    };

    let ids = assign_ids(&specs);
    let mut traders: Vec<TraderState> = ids.iter().zip(specs.iter()).enumerate().map(|(i, (id, spec))| {
        let persona = resolve_persona(spec);
        // 住宅：默认阵容沿用历史调优位；自定义阵容前 8 位按序落在这 8 个位置，其余取评分最高的空位
        let (hx, hy) = townmap::legacy_home_for(id)
            .or_else(|| townmap::legacy_home_at(i))
            .unwrap_or((plaza.x, plaza.y));
        build_trader(id, &persona, Point { x: hx, y: hy })
    }).collect();
    dedupe_player_ids(&mut traders);

    let mut world = WorldState {
        market, traders, snapshots: vec![], events: vec![], chats: vec![],
        paused: false, speed: 1.0, town: TownMap::default(),
        // 缺陷 12：建档默认双时限仍为 1 个月（Option 化后显式 Some）
        setup: GameSetup { done, traders: specs, subsidy_months: Some(1), housing_subsidy_months: Some(1) },
        run_state: if done { "running".into() } else { "configuring".into() },
        // 问题2：新建档默认走 LLM 派发，llmSkipped 标记由建档接口按请求显式置位
        llm_skipped: false,
    };
    townmap::ensure(&mut world, seed);
    world
}

/// 用给定开局设置创建新世界（保留双补贴时限配置；未提交时按默认 1 个月建档）
pub fn create_world_with_setup(seed: u64, setup: &GameSetup) -> WorldState {
    let done = !setup.traders.is_empty();
    let specs = normalize_specs(&setup.traders, None);
    let mut w = create_world_from_specs(seed, &specs, done);
    // 缺陷 12：None = 未提交 → 建档默认 Some(1)，保证存档里始终落具体值
    w.setup.subsidy_months = Some(setup.subsidy_months.unwrap_or(1));
    w.setup.housing_subsidy_months = Some(setup.housing_subsidy_months.unwrap_or(1));
    w
}

/// 旧存档没有开局设置：按现有交易员反推名单（done 保持 false，前端据此弹一次开局向导）
pub fn specs_from_traders(world: &WorldState) -> Vec<TraderSpec> {
    world.traders.iter().filter(|t| !t.is_player).map(|t| {
        let p = persona_of(t);
        TraderSpec { base: t.persona.clone(), name: t.name.clone(), style: p.style.clone(), desc: p.desc.clone(), voice: p.voice.clone() }
    }).collect()
}

/// 补齐/规范化世界里的开局设置（Engine::new 调用）：
/// 名单为空 → 按现有交易员反推；有名单但 done 未标记 → 不动（由前端向导决定）。
pub fn normalize_setup(world: &mut WorldState) {
    if world.setup.traders.is_empty() {
        world.setup.traders = specs_from_traders(world);
    }
}

/// 缺陷 7：行情类数组长度统一对齐品种数。手工改档/旧档长度不符时按创建口径重置默认值
/// （prices=base_price、basis=SPOT_BASIS_BASE、prev_close/day_open/month_open_prices=prices、
/// maker_inventory=0、price_history=空），避免主循环 prices[i]/basis[i] 等索引越界 panic。
/// 导入档在 persistence::import_bytes 按同一清单严格拒绝（Err），本地加载走这里的宽松重置。
pub fn normalize_market_lengths(world: &mut WorldState) {
    let n = data().commodities.len();
    let base_prices: Vec<f64> = data().commodities.iter().map(|c| c.base_price).collect();
    let m = &mut world.market;
    if m.prices.len() != n { m.prices = base_prices.clone(); }
    if m.basis.len() != n { m.basis = vec![SPOT_BASIS_BASE; n]; }
    if m.prev_close.len() != n { m.prev_close = m.prices.clone(); }
    if m.day_open.len() != n { m.day_open = m.prices.clone(); }
    if m.month_open_prices.len() != n { m.month_open_prices = base_prices.clone(); }
    if m.maker_inventory.len() != n { m.maker_inventory = vec![0.0; n]; }
    if m.price_history.len() != n { m.price_history = vec![Vec::new(); n]; }
    // 做市商行情计划与 tick 级成交额（2026-12-04 重构）：旧档缺字段按空/无计划宽松重置
    if m.plans.len() != n { m.plans = vec![None; n]; }
    if m.tick_volume.len() != n { m.tick_volume = vec![Vec::new(); n]; }
    if m.day_fill_value.len() != n { m.day_fill_value = vec![0.0; n]; }
    if m.fair_price.len() != n { m.fair_price = m.prices.clone(); }
    // 做市商 B（趋势跟随者，2026-12-04）：旧档缺字段按零库存/无冷却宽松重置（−1 = 从未推进）
    if m.maker_b_inventory.len() != n { m.maker_b_inventory = vec![0.0; n]; }
    if m.maker_b_last_push.len() != n { m.maker_b_last_push = vec![-1; n]; }
    // 做市商 C（相位漂移执行者，2026-12-04）：旧档缺字段按零库存宽松重置
    if m.maker_c_inventory.len() != n { m.maker_c_inventory = vec![0.0; n]; }
}

/// P6：persona_def 数值快照升级——存档里的人设快照按当前 market-data.json 重建数值字段
/// （momentum/value/event/activity/risk/favorites/short_bias/favorite_weight/plan 全量/emoji/color），
/// 保留 name/style/desc/voice 文字覆盖（玩家自定义）。base 在当前 JSON 中不存在（被删）时
/// 保留原快照不动并告警。Engine::new 在消费前调用（与 normalize_market_lengths 同层），
/// apply_setup 新建/换人设路径写入的是最新值，天然幂等。
pub fn upgrade_persona_defs(world: &mut WorldState) {
    for t in &mut world.traders {
        let Some(def) = &mut t.persona_def else { continue };
        let Some(base) = persona_by_id(&def.id) else {
            tracing::warn!("交易员 {} 的人设快照 base「{}」在当前 market-data.json 中不存在，保留旧快照", t.id, def.id);
            continue;
        };
        def.emoji = base.emoji.clone();
        def.color = base.color.clone();
        def.risk = base.risk;
        def.momentum = base.momentum;
        def.value = base.value;
        def.event = base.event;
        def.activity = base.activity;
        def.favorites = base.favorites.clone();
        def.favorite_weight = base.favorite_weight;
        def.short_bias = base.short_bias;
        def.plan = base.plan.clone();
        // name/style/desc/voice 为玩家文字覆盖，保留不动
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_world_matches_legacy_ids() {
        let w = create_world();
        assert_eq!(w.traders.len(), 8);
        assert_eq!(w.traders[0].id, "t-trend");
        assert_eq!(w.traders[7].id, "t-swing");
        assert!(!w.setup.done, "默认世界尚未经向导确认");
        assert_eq!(w.setup.traders.len(), 8);
        // 每位都有历史调优位
        for t in &w.traders { assert!(t.home_slot >= 0, "{} 未分配建房点", t.id); }
    }

    #[test]
    fn custom_roster_count_and_ids() {
        let mut specs = default_specs();
        specs.push(spec_of(&data().personas[0])); // 重复 trend
        specs.push(spec_of(&data().personas[3]));
        let w = create_world_from_specs(3, &specs, true);
        assert_eq!(w.traders.len(), 10);
        assert!(w.setup.done);
        let ids: Vec<&str> = w.traders.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids[0], "t-trend");
        assert_eq!(ids[8], "t-trend-2");
        assert_eq!(ids[9], "t-quant-2");
        assert_eq!(ids[3], "t-quant");
        // id 必须唯一
        let uniq: std::collections::HashSet<&str> = ids.iter().copied().collect();
        assert_eq!(uniq.len(), ids.len());
        // 所有人都有房
        for t in &w.traders { assert!(t.home_slot >= 0); }
    }

    #[test]
    fn normalize_clamps_count_and_fallbacks() {
        let one = vec![TraderSpec { base: "nope".into(), name: String::new(), ..Default::default() }];
        let out = normalize_specs(&one, None);
        assert_eq!(out.len(), MIN_TRADERS);
        assert_eq!(out[0].base, data().personas[0].id, "未知 base 回退到第一个规则人设");
        assert!(!out[0].name.is_empty(), "空名字回退默认");
        let many = normalize_specs(&default_specs(), Some(99));
        assert_eq!(many.len(), MAX_TRADERS, "请求 99 超上限 16 → 被夹到 MAX_TRADERS");
        let over = normalize_specs(&default_specs(), Some(200));
        assert_eq!(over.len(), MAX_TRADERS, "超上限请求仍被夹到 MAX_TRADERS");
        let mid = normalize_specs(&default_specs(), Some(10));
        assert_eq!(mid.len(), 10, "请求人数在区间内按请求值返回");
    }

    #[test]
    fn resolve_persona_keeps_numeric_params() {
        let base = &data().personas[1];
        let spec = TraderSpec { base: "value".into(), name: "老磐石".into(), style: "死拿不动".into(), desc: "极有耐心".into(), voice: "慢吞吞".into() };
        let p = resolve_persona(&spec);
        assert_eq!(p.name, "老磐石");
        assert_eq!(p.style, "死拿不动");
        assert_eq!(p.desc, "极有耐心");
        assert_eq!(p.voice, "慢吞吞");
        assert_eq!(p.plan.min_hold_days, base.plan.min_hold_days);
        assert_eq!(p.favorites, base.favorites);
        assert_eq!(p.id, "value");
    }

    /// 缺陷 4（生成端）：重复 base 人设的 player_id 必须唯一，重复者改用自身 trader id
    #[test]
    fn duplicate_base_specs_get_unique_player_ids() {
        let mut specs = default_specs();
        specs.push(spec_of(&data().personas[0])); // 重复 trend
        let w = create_world_from_specs(3, &specs, true);
        assert_eq!(w.traders.len(), 9);
        assert_eq!(w.traders[0].player_id, "trend", "先出现者保留原 player_id");
        assert_eq!(w.traders[8].player_id, "t-trend-2", "重复 base 者改用自身唯一 id");
        let uniq: std::collections::HashSet<&str> = w.traders.iter().map(|t| t.player_id.as_str()).collect();
        assert_eq!(uniq.len(), w.traders.len(), "player_id 必须全量唯一");
    }

    #[test]
    fn legacy_world_without_setup_deserializes() {
        let w = create_world();
        let mut v = serde_json::to_value(&w).unwrap();
        v.as_object_mut().unwrap().remove("setup");
        for t in v["traders"].as_array_mut().unwrap() { t.as_object_mut().unwrap().remove("persona_def"); }
        let mut back: WorldState = serde_json::from_value(v).unwrap();
        assert!(!back.setup.done);
        normalize_setup(&mut back);
        assert_eq!(back.setup.traders.len(), 8);
        assert_eq!(back.setup.traders[0].base, "trend");
        assert_eq!(persona_of(&back.traders[0]).id, "trend");
        assert!(back.traders[0].persona_def.is_none());
    }

    // ---- P6：persona_def 数值快照升级机制 ----

    /// P6：数值与当前 JSON 不同的旧档 → 升级后数值=JSON 最新、文字=persona_def 自定义
    #[test]
    fn persona_def_upgrade_refreshes_numbers_keeps_text() {
        let mut w = create_world();
        let mut def = w.traders[0].persona_def.clone().unwrap();
        def.risk = 0.1;
        def.momentum = 0.0;
        def.plan.max_exposure = 0.9;
        def.plan.max_loss_pct = 0.0;
        def.plan.loss_streak_guard = false;
        def.favorites = vec!["gold".into()];
        def.favorite_weight = 0.5;
        def.short_bias = 0.9;
        def.name = "自定义名字".into();
        def.desc = "自定义描述".into();
        def.voice = "自定义语气".into();
        w.traders[0].persona_def = Some(def);
        upgrade_persona_defs(&mut w);
        let base = persona_by_id("trend").unwrap();
        let d = w.traders[0].persona_def.as_ref().unwrap();
        // 数值 = 当前 JSON 最新值
        assert!((d.risk - base.risk).abs() < 1e-9);
        assert!((d.momentum - base.momentum).abs() < 1e-9);
        assert!((d.plan.max_exposure - base.plan.max_exposure).abs() < 1e-9);
        assert!((d.plan.max_loss_pct - base.plan.max_loss_pct).abs() < 1e-9);
        assert!(d.plan.loss_streak_guard, "plan 全量按 JSON 重建（trend 缺省熔断 true）");
        assert_eq!(d.favorites, base.favorites);
        assert!((d.favorite_weight - base.favorite_weight).abs() < 1e-9);
        assert!((d.short_bias - base.short_bias).abs() < 1e-9);
        assert_eq!(d.emoji, base.emoji);
        assert_eq!(d.color, base.color);
        // 文字 = persona_def 玩家自定义保留
        assert_eq!(d.name, "自定义名字");
        assert_eq!(d.desc, "自定义描述");
        assert_eq!(d.voice, "自定义语气");
    }

    /// P6：base 在当前 JSON 中不存在（被删）→ 原快照保留不动
    #[test]
    fn persona_def_unknown_id_keeps_snapshot() {
        let mut w = create_world();
        let mut def = w.traders[0].persona_def.clone().unwrap();
        def.id = "ghost".into();
        def.risk = 0.1;
        def.short_bias = 0.9;
        def.plan.max_exposure = 0.9;
        w.traders[0].persona_def = Some(def);
        upgrade_persona_defs(&mut w);
        let d = w.traders[0].persona_def.as_ref().unwrap();
        assert!((d.risk - 0.1).abs() < 1e-9, "base 被删的快照数值应原样保留");
        assert!((d.short_bias - 0.9).abs() < 1e-9);
        assert!((d.plan.max_exposure - 0.9).abs() < 1e-9);
    }

    /// P6：Engine::new 消费前合并——旧档加载后 persona_def 数值与当前 JSON 一致（幂等）
    #[test]
    fn engine_new_upgrades_persona_defs() {
        let mut w = create_world();
        let mut def = w.traders[1].persona_def.clone().unwrap(); // value
        def.risk = 0.1;
        def.favorites = vec!["gold".into()];
        w.traders[1].persona_def = Some(def);
        let e = crate::engine::Engine::new(w, 7);
        let base = persona_by_id("value").unwrap();
        let d = e.world.traders[1].persona_def.as_ref().unwrap();
        assert!((d.risk - base.risk).abs() < 1e-9);
        assert_eq!(d.favorites, base.favorites);
    }
}
