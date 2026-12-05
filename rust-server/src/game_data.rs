//! 静态游戏数据：data/market-data.json 为唯一规则数据源（原 market.ts 导出已移除）。
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommodityDef {
    pub id: String,
    pub name: String,
    pub short: String,
    pub emoji: String,
    pub category: String,
    pub unit: String,
    pub base_price: f64,
    pub volatility: f64,
    pub beta: f64,
    pub rate_sensitivity: f64,
    pub desc: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WeatherDef {
    pub id: String,
    pub name: String,
    pub emoji: String,
    pub desc: String,
    #[serde(default)]
    pub supply: HashMap<String, f64>,
    #[serde(default)]
    pub demand: HashMap<String, f64>,
    pub sentiment: f64,
    pub weight: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HouseLevelDef {
    pub level: i32,
    pub name: String,
    pub emoji: String,
    pub capacity: f64,
    pub labor: f64,
    #[serde(default)]
    pub materials: HashMap<String, f64>,
    pub comfort: f64,
    pub upkeep_base: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhaseDef {
    pub name: String,
    pub emoji: String,
    pub color: String,
    pub desc: String,
    pub daily_drift: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TraderPlan {
    pub max_exposure: f64,
    pub max_single: f64,
    pub cash_reserve: f64,
    pub panic_cash: f64,
    pub stop: f64,
    pub take: f64,
    pub take_qty: f64,
    pub entry: f64,
    pub exit: f64,
    pub max_loss_pct: f64,
    pub min_hold_days: i32,
    pub intraday_only: bool,
    pub theme_only: bool,
    pub review_days: i32,
    pub dip_buy: f64,
    pub leverage: bool,
    /// P4：连亏熔断开关（与单笔亏损上限 max_loss_pct 拆分双语义）。
    /// true = 连亏 2 天停手复盘；max_loss_pct=0 的人设单笔上限不生效，但熔断由本字段独立控制。
    /// 缺省 true——风控不应被人设区分器劫持，旧档/旧 JSON 无此字段时熔断照常全员生效。
    #[serde(default = "default_true")]
    pub loss_streak_guard: bool,
    // ---- 量化交易机制（2026-12-04）：tick 节奏 + 网格交易，serde default 兼容旧 JSON ----
    /// tick 操作节奏：每 N tick 执行一次交易检查/网格挂单校准（0/1 = 每 tick 既有逻辑；
    /// 短线客可配 1~5 提高操作密度）
    #[serde(default)]
    pub tick_interval: i32,
    /// 网格交易开关：启用后引擎在 gridLower~gridUpper 区间自动低买高卖（每 tick
    /// 在价格下方最近格线挂限价买单、上方格线挂限价卖单）
    #[serde(default)]
    pub grid_enabled: bool,
    /// 网格绑定品种 id（空 = 网格不执行）；网格通常专注单品种区间震荡
    #[serde(default)]
    pub grid_commodity: String,
    /// 网格区间下沿价格（≤0 = 网格不执行）
    #[serde(default)]
    pub grid_lower: f64,
    /// 网格区间上沿价格
    #[serde(default)]
    pub grid_upper: f64,
    /// 网格格数（执行时 clamp 2~20），每格名义预算 = 净资产×max_single/steps
    #[serde(default)]
    pub grid_steps: i32,
}

fn default_true() -> bool { true }

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TraderPersona {
    pub id: String,
    pub name: String,
    pub style: String,
    pub emoji: String,
    pub color: String,
    pub risk: f64,
    pub momentum: f64,
    pub value: f64,
    pub event: f64,
    pub activity: f64,
    #[serde(default)]
    pub favorites: Vec<String>,
    /// P5：favorites 品种的信号加成强度（缺省 0.12，与旧固定加成一致）
    #[serde(default = "default_favorite_weight")]
    pub favorite_weight: f64,
    /// 做空倾向：信号转跌时开空的概率（0~1）。缺省 0.4。
    #[serde(default = "default_short_bias")]
    pub short_bias: f64,
    pub desc: String,
    /// 说话语气 / 口头禅：只给大模型对话与日记用，不参与任何数值计算（旧 JSON 缺省为空）
    #[serde(default)]
    pub voice: String,
    /// 经典八人标记：开局默认阵容只取 core:true 的人设；false（含旧 JSON 缺省）= 仅进随机选择池。
    #[serde(default)]
    pub core: bool,
    pub plan: TraderPlan,
}

fn default_short_bias() -> f64 { 0.4 }
fn default_favorite_weight() -> f64 { 0.12 }

/// 角色名数据库条目：提供"人格文字"（名字/风格/描述/语气），数值参数仍由 base 人设提供。
/// riskTier ∈ {high, mid, low}，供前端随机生成时匹配对应风险档的人设模板。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersonaName {
    pub id: String,
    pub name: String,
    pub style: String,
    pub desc: String,
    pub voice: String,
    pub risk_tier: String,
}

// ---------------- 人设解析 ----------------
// 规则人设（market-data.json）是模板；开局设置允许每位交易员改写名字/风格/性格/语气，
// 改写结果存在 TraderState.persona_def 里（随存档走），数值参数仍取自基础人设。
// 引擎与提示词统一通过 persona_of() 取人设，旧存档没有 persona_def 时回退到规则人设。

pub fn persona_by_id(id: &str) -> Option<&'static TraderPersona> {
    data().personas.iter().find(|p| p.id == id)
}

/// 开局默认阵容的人设来源：JSON 中 core:true 的经典八人；
/// 极端情况（手工删光 core 标记）回退取前 8 个，保证默认世界仍可创建。
pub fn core_personas() -> Vec<&'static TraderPersona> {
    let core: Vec<&TraderPersona> = data().personas.iter().filter(|p| p.core).collect();
    if core.is_empty() { data().personas.iter().take(8).collect() } else { core }
}

/// 按风险档取人设模板：随机生成新角色时按名字库的 riskTier 匹配对应档位的数值参数来源。
/// 档位映射：high→risk≥0.75，low→risk≤0.45，mid→其余；该档为空时回退全池。
/// 当前仅单测消费（校验档位映射正确性），运行期按 favorite_weight/risk 直取
#[allow(dead_code)]
pub fn personas_by_risk_tier(tier: &str) -> Vec<&'static TraderPersona> {
    let matched: Vec<&TraderPersona> = data().personas.iter().filter(|p| match tier {
        "high" => p.risk >= 0.75,
        "low"  => p.risk <= 0.45,
        _      => p.risk > 0.45 && p.risk < 0.75,
    }).collect();
    if matched.is_empty() { data().personas.iter().collect() } else { matched }
}

/// 真人玩家的"人设"：不参与 AI 决策，只给日记/对话提供中性的风格描述
pub fn player_persona() -> &'static TraderPersona {
    static P: OnceLock<TraderPersona> = OnceLock::new();
    P.get_or_init(|| {
        // P10：模板按 id 显式取 "trend"，不再依赖 personas 数组顺序
        let mut p = persona_by_id("trend").unwrap_or(&data().personas[0]).clone();
        p.id = "player".into();
        p.name = "玩家".into();
        p.style = "自己的节奏".into();
        p.desc = "真人玩家：自己看盘、自己下单、自己承担盈亏。".into();
        p.voice = String::new();
        p.emoji = String::new();
        p.color = "#c2620a".into();
        p.activity = 0.0;
        p.short_bias = 0.0;
        p.favorites.clear();
        p.plan.intraday_only = false;
        p.plan.theme_only = false;
        p.plan.leverage = false;
        p.plan.dip_buy = 0.0;
        p.plan.max_loss_pct = 0.0;
        p
    })
}

/// 交易员当前生效的人设：自定义（persona_def）> 规则人设 > 第一个规则人设
pub fn persona_of(t: &crate::models::TraderState) -> &TraderPersona {
    if t.is_player { return player_persona(); }
    if let Some(p) = &t.persona_def { return p; }
    persona_by_id(&t.persona).unwrap_or_else(|| {
        // P10：未知 persona id 回退第一个规则人设时告警（每 (trader,id) 只报一次，防刷日志）
        warn_persona_fallback_once(&t.persona, &t.id);
        &data().personas[0]
    })
}

/// P10：persona_of 未知 id 回退的去重告警（首条打出、重复静默）
fn warn_persona_fallback_once(unknown: &str, trader: &str) {
    static WARNED: OnceLock<Mutex<HashMap<String, ()>>> = OnceLock::new();
    let set = WARNED.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(mut s) = set.lock() {
        // P4 复查修正：insert 返回 Some 表示 key 已存在（重复告警）→ 静默；
        // 返回 None 表示首条 → 落到下方 warn 打出。旧写法 is_none 时 return 把首条吞掉、
        // 后续每次刷屏，恰好写反。
        if s.insert(format!("{trader}:{unknown}"), ()).is_some() { return; }
        tracing::warn!("交易员 {trader} 的 persona id「{unknown}」不在当前 market-data.json 中，已回退第一个规则人设");
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventTarget {
    pub commodity: String,
    pub impact: f64,
    /// 关联系数：该品种与本事件的关联强度。生效冲击 = impact × coef（缺省 1.0 = 旧事件不变）。
    /// coef < 1 表示间接受影响品种（如产业链上下游联动），主品种通常 1.0。
    #[serde(default = "default_coef")]
    pub coef: f64,
}

fn default_coef() -> f64 { 1.0 }

/// 事件对某品种的生效冲击 = 影响值 × 关联系数。全引擎统一入口，禁止直接读 target.impact。
pub fn event_target_impact(t: &EventTarget) -> f64 { t.impact * t.coef }

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventPreset {
    pub id: String,
    #[serde(rename = "kind")]
    pub kind: String,
    pub title: String,
    pub description: String,
    #[serde(default)]
    pub targets: Vec<EventTarget>,
    pub pick_commodity_impact: Option<f64>,
    pub sentiment: f64,
    pub sentiment_scope: String,
    pub duration_days: f64,
    pub rate_delta: Option<f64>,
    pub risk_delta: Option<f64>,
    pub fee_delta: Option<f64>,
    pub weather: Option<String>,
    pub color: String,
    pub emoji: String,
    /// 抽取权重基线：JSON 缺省 1.0；事件偏置只乘在"净负向"预设的有效权重上，正/中性恒 1.0
    #[serde(default = "default_event_weight")]
    pub weight: f64,
}

fn default_event_weight() -> f64 { 1.0 }

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DailyNeed {
    pub commodity: String,
    pub qty: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Weekday {
    pub name: String,
    pub short: String,
    pub delivery: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GameData {
    pub commodities: Vec<CommodityDef>,
    pub weathers: Vec<WeatherDef>,
    pub house_levels: Vec<HouseLevelDef>,
    pub phases: HashMap<String, PhaseDef>,
    pub personas: Vec<TraderPersona>,
    /// 角色名数据库：随机生成新角色时抽名字/风格/描述/语气（旧档 JSON 无此字段时为空）。
    #[serde(default)]
    pub persona_names: Vec<PersonaName>,
    pub event_presets: Vec<EventPreset>,
    pub daily_needs: Vec<DailyNeed>,
    pub weekdays: Vec<Weekday>,
    pub trade_fee_by_level: Vec<f64>,
    pub consume_discount_by_level: Vec<f64>,
    pub house_subsidy_by_level: Vec<f64>,
    pub chore_days_by_level: Vec<f64>,
}

static DATA: OnceLock<GameData> = OnceLock::new();

pub fn data() -> &'static GameData {
    DATA.get_or_init(|| {
        // 优先从可执行文件同级 data/ 目录加载，回退到源码目录
        let candidates = [
            std::path::PathBuf::from("rust-server/data/market-data.json"),
            std::path::PathBuf::from("data/market-data.json"),
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("data/market-data.json"),
        ];
        for path in candidates {
            if let Ok(text) = std::fs::read_to_string(&path) {
                if let Ok(d) = serde_json::from_str::<GameData>(&text) {
                    // P8：启动期人设一致性校验，不满足直接 panic 早失败
                    validate_personas(&d);
                    return d;
                }
            }
        }
        panic!("无法加载 market-data.json（请从 rust-server/ 目录启动服务）");
    })
}

/// P8：人设一致性校验（启动期早失败，data() 加载后立即执行）：数值语义与品种引用有效性
/// 集中检查，不满足 panic（错误信息指明人设与字段）。loss_streak_guard 为 bool 由 serde
/// 类型系统保证，无需运行期校验。favorites 校验直接查 d.commodities，避免 data() 重入死锁。
/// P4 复查补项：所有 event_presets.targets 同样必须是有效品种 id——坏引用会让事件冲击
/// 静默丢失（如旧 cotton 无此品种，-0.14 冲击直接蒸发），静态统计口径与实际生效机制分叉。
pub fn validate_personas(d: &GameData) {
    for p in &d.personas {
        let plan = &p.plan;
        assert!(plan.entry > 0.0 && plan.exit < 0.0,
            "人设 {} plan.entry/exit 语义错误：entry={} exit={}（要求 entry>0>exit）", p.id, plan.entry, plan.exit);
        assert!(plan.stop > 0.0 && plan.stop < 1.0,
            "人设 {} plan.stop={} 应 ∈ (0,1)", p.id, plan.stop);
        assert!(plan.take > 1.0,
            "人设 {} plan.take={} 应 > 1", p.id, plan.take);
        assert!(p.short_bias >= 0.0 && p.short_bias <= 1.0,
            "人设 {} short_bias={} 应 ∈ [0,1]", p.id, p.short_bias);
        assert!(plan.max_exposure > 0.0 && plan.max_exposure <= 1.0,
            "人设 {} plan.maxExposure={} 应 ∈ (0,1]", p.id, plan.max_exposure);
        assert!(plan.max_single > 0.0 && plan.max_single <= 1.0,
            "人设 {} plan.maxSingle={} 应 ∈ (0,1]", p.id, plan.max_single);
        assert!(plan.cash_reserve >= 0.0 && plan.cash_reserve <= 1.0,
            "人设 {} plan.cashReserve={} 应 ∈ [0,1]", p.id, plan.cash_reserve);
        assert!(plan.take_qty > 0.0 && plan.take_qty <= 1.0,
            "人设 {} plan.takeQty={} 应 ∈ (0,1]", p.id, plan.take_qty);
        assert!(p.favorite_weight >= 0.0 && p.favorite_weight <= 1.0,
            "人设 {} favoriteWeight={} 应 ∈ [0,1]", p.id, p.favorite_weight);
        for f in &p.favorites {
            assert!(d.commodities.iter().any(|c| &c.id == f),
                "人设 {} favorites 引用未知品种 {}", p.id, f);
        }
    }
    // 角色名数据库：id/name 全库唯一、不与现有人设名冲突、riskTier 合法、文字长度受限。
    // 这些字段会直接进 LLM 提示词与前端展示，坏数据会污染整个随机生成链路。
    let persona_names: HashSet<&str> = d.personas.iter().map(|p| p.name.as_str()).collect();
    let mut name_ids: HashSet<&str> = HashSet::new();
    let mut name_names: HashSet<&str> = HashSet::new();
    for n in &d.persona_names {
        assert!(name_ids.insert(&n.id), "名字库 id 重复: {}", n.id);
        assert!(name_names.insert(&n.name), "名字库 name 重复: {}", n.name);
        assert!(!persona_names.contains(n.name.as_str()), "名字库与现有人设名冲突: {}", n.name);
        assert!(matches!(n.risk_tier.as_str(), "high" | "mid" | "low"),
            "名字库 {} riskTier={} 应为 high/mid/low", n.id, n.risk_tier);
        assert!(!n.name.is_empty() && n.name.chars().count() <= 12, "名字库 {} name 长度非法", n.id);
        assert!(!n.style.is_empty() && n.style.chars().count() <= 24, "名字库 {} style 长度非法", n.id);
        assert!(!n.desc.is_empty() && n.desc.chars().count() <= 160, "名字库 {} desc 长度非法", n.id);
        assert!(n.voice.chars().count() <= 60, "名字库 {} voice 长度非法", n.id);
    }
    for ep in &d.event_presets {
        assert!(ep.duration_days >= 1.0, "事件预设 {} durationDays={} 应 ≥ 1", ep.id, ep.duration_days);
        for tgt in &ep.targets {
            assert!(d.commodities.iter().any(|c| c.id == tgt.commodity),
                "事件预设 {} targets 引用未知品种 {}（冲击会静默丢失，请改用有效品种 id）",
                ep.id, tgt.commodity);
            assert!(tgt.coef > 0.0 && tgt.coef <= 2.0,
                "事件预设 {} 品种 {} 关联系数 coef={} 应 ∈ (0,2]", ep.id, tgt.commodity, tgt.coef);
            assert!((tgt.impact * tgt.coef).abs() <= 0.25,
                "事件预设 {} 品种 {} 生效冲击 impact×coef={} 超过 ±0.25",
                ep.id, tgt.commodity, tgt.impact * tgt.coef);
        }
    }
}

// ---- 常量（market-data.json 与本文件为唯一规则数据源，原 market.ts 导出已移除） ----
pub const MARKET_TICKS_PER_DAY: i32 = 60;
pub const MARKET_TICK_MS: i64 = 60_000;
pub const NEUTRAL_RATE: f64 = 3.0;
pub const RETAIL_PREMIUM: f64 = 1.12;
pub const MAX_PRICE_RATIO: f64 = 2.8;
pub const MIN_PRICE_RATIO: f64 = 0.35;
pub const STARTING_CASH: f64 = 300_000.0;
pub const STARTING_INVENTORY_DAYS: f64 = 4.0;
pub const SETTLEMENT_CYCLE_DAYS: i32 = 30;
pub const DELIVERY_FEE: f64 = 0.0006;
pub const DELIVERY_DOWN_PAYMENT: f64 = 0.4;
pub const MAKER_ID: &str = "maker";
pub const MAKER_SPREAD: f64 = 0.004;
pub const MAKER_QUOTE_NOTIONAL: f64 = 45_000.0;
pub const MAKER_INVENTORY_LIMIT: f64 = 600_000.0;
pub const MAKER_INVENTORY_SKEW: f64 = 0.012;
// ---- 做市商 B（趋势跟随者，2026-12-04 行情直线治理）：既自挂单提供第二层流动性，
// ---- 又顺势往"非 A/B 挂单量最大的墙"推进，让价格被市场参与者的真实挂单密度牵引。
// ---- 全程确定性判断（零 rng 消耗，长跑节奏不变）；顺势吃墙 = 系统向挂墙 AI 让利。
/// 做市商 B 的 owner id（与 A 共用撮合与成交噪声通道，库存独立记账）
pub const MAKER_B_ID: &str = "maker-b";
/// 趋势观察窗口（tick 数）：price_history 近 N 个 tick 的首尾斜率
pub const MAKER_B_TREND_WINDOW: usize = 15;
/// 趋势强度阈值：|近窗口斜率| ≥ 该值才判定有趋势（0.3%：门槛高些防抖动交易放大磨损）
pub const MAKER_B_TREND_THRESHOLD: f64 = 0.003;
/// 墙聚合价格档宽（相对价格的千分比）：档内挂单量合并计为同一面墙
pub const MAKER_B_WALL_TICK: f64 = 0.002;
/// 顺势推进的最小墙名义：墙太小不值得推（噪声墙）
pub const MAKER_B_WALL_MIN_NOTIONAL: f64 = 40_000.0;
/// 单次顺势推进的名义上限（2026-12-05 渐进治理：45k→32k，穿墙单步移动变小、行情更平滑）
pub const MAKER_B_PUSH_NOTIONAL: f64 = 32_000.0;
/// 推进量占墙名义的比例：吃穿墙但不一次吃完（留尾巴维持牵引）
pub const MAKER_B_PUSH_RATIO: f64 = 0.6;
/// B 库存（多头正向/空头负向）绝对名义上限：超限后顺该方向推进缩量停止
pub const MAKER_B_INVENTORY_LIMIT: f64 = 800_000.0;
/// 顺势推进冷却（tick）：同品种两次推进的最小间隔，防抖动（2026-12-05 渐进治理 10→15：
/// "做市商一步步来"——B 每次推进之间留更长消化期，趋势推进呈台阶而非连续直线）
pub const MAKER_B_PUSH_INTERVAL: i64 = 15;
/// 平时自挂单（双向窄价差）单侧名义
pub const MAKER_B_PASSIVE_NOTIONAL: f64 = 25_000.0;
/// 自挂单贴中心偏移（比 A 的正态盘口窄，形成第二层近价流动性）
pub const MAKER_B_PASSIVE_OFFSET: f64 = 0.001;
// ---- 做市商 C（相位漂移执行者，2026-12-04 行情直线治理二期）：市价吃单驱动日度相位漂移，
// ---- 牛 +0.85%/熊 −0.95%/震荡 ±0.06% 每天。价格仍由成交驱动（C 吃单成交 → prices 更新）。
// ---- 漂移方向为纯函数（震荡期方向 = (day×31+i×17)%2 确定性哈希）：零状态零 rng 消耗。
// ---- 增量补偿语义（初版"day_open 锚定回归"已废弃）：C 只顺漂移方向补足不足，事件超额
// ---- 漂移（超涨/超跌）交给 A 回归盘口自然收敛，C 绝不反向压制——否则事件行情被抹平。
/// 做市商 C 的 owner id（市价吃单，不挂常驻盘口）
pub const MAKER_C_ID: &str = "maker-c";
/// 牛市日度漂移：+0.85%/天
pub const MAKER_C_DRIFT_BULL: f64 = 0.0085;
/// 熊市日度漂移：−0.95%/天
pub const MAKER_C_DRIFT_BEAR: f64 = -0.0095;
/// 震荡期日度漂移幅度：±0.06%/天（低于盘口档位粒度 0.15% → C 静默，由 A/B 自然波动体现）
pub const MAKER_C_DRIFT_RANGE: f64 = 0.0006;
/// C 行动的最小漂移幅度门槛：低于盘口一档粒度（0.15%）的漂移意图静默（吃一次至少跳一档）
pub const MAKER_C_DRIFT_MIN: f64 = 0.0015;
/// 补足死区（一档粒度）：当日已实现漂移与目标差额低于该值 → 不值得吃单（吃一次至少跳一档）
pub const MAKER_C_EAT_DEADBAND: f64 = 0.0015;
/// 市价吃单名义：每次行动吃一档（约 0.15%）——单次小步，剩余不足次日继续
pub const MAKER_C_EAT_NOTIONAL: f64 = 6_000.0;
/// C 行动节流：每 3 tick 行动一次（60 tick/天 × 1/3 = 20 次机会，实际由补偿死区节流到 ~6 次）
pub const MAKER_C_ACT_EVERY: i32 = 3;
/// C 库存（多头正向/空头负向）绝对名义上限：超限后该方向停手（市价吃单会持续积压库存）
pub const MAKER_C_INVENTORY_LIMIT: f64 = 1_000_000.0;
/// 成交噪声幅度：有人下单成交后最新价 = 成交价 × (1 + gaussian × volatility × 本系数)
///（正态随机偏移，做市商买卖挂单负责把噪声偏移调节回公允锚）
pub const TRADE_NOISE_AMP: f64 = 0.0015;
/// AI 对话批量合成（对话合成降并发，2026-12-05）：攒批 N 条对话意图打包成一次
/// 大模型请求生成 N 段对话——请求数 1/N，AI 忙冻结窗口同比例缩短
pub const DIALOG_BATCH: usize = 4;
/// 对话意图攒批池老化（tick）：低活跃期攒不满 DIALOG_BATCH 条的意图最多等这么久
/// 也打包发出（n<N 同样走批量通道，build/parse 均参数化），防意图滞留
pub const DIALOG_BATCH_AGE_TICKS: i32 = 30;
/// tick 级价格限速（2026-12-05 渐进治理）：单 tick 内最新价相对本 tick 撮合前价
/// 最多移动 ±2.5‰（60 tick/天 → 日内理论上限 15%，仍宽于日涨跌停带 5.9%~9.3%
/// 对 prev_close 的约束面）。断崖/直线的最后闸门：AI 高频吃单同向突破多档时，
/// 价格也只能一格一格走（撮合后 clamp，涨跌停带内静默夹取、不触发触板公告）
pub const TICK_MOVE_CAP: f64 = 0.0025;
pub const ORDER_TTL_TICKS: i64 = 120;
pub const LIMIT_ORDER_SLIPPAGE: f64 = 0.004;
pub const LOAN_TO_VALUE: f64 = 0.95;
pub const LOAN_RATE_MONTHLY: f64 = 0.6;
pub const MIN_LOAN: f64 = 20_000.0;
pub const MAX_DEBT_RATIO: f64 = 0.6;
// ---- 做空机制 ----
/// 全部空头名义价值上限 = 净资产 × 该比例
pub const MAX_SHORT_RATIO: f64 = 0.6;
/// 单笔做空最小名义价值
pub const MIN_SHORT_NOTIONAL: f64 = 20_000.0;
pub const RISK_APPETITE_MIN: f64 = 0.55;
pub const RISK_APPETITE_MAX: f64 = 1.15;
pub const MARGIN_CALL_PENALTY: f64 = 8.0;
pub const CREDIT_PREMIUM_PER_CALL: f64 = 0.15;
pub const CREDIT_PREMIUM_MAX: f64 = 0.75;
pub const DAILY_LIMIT_BASE: f64 = 0.045;
pub const DAILY_LIMIT_VOL: f64 = 0.03;
pub const POLICY_RATE_STEP: f64 = 0.25;
pub const POLICY_HIKE_THRESHOLD: f64 = 0.06;
pub const POLICY_CUT_THRESHOLD: f64 = -0.06;
pub const RATE_NEUTRAL_PULL: f64 = 0.02;
pub const BANKRUPTCY_GRACE_DAYS: i32 = 2;
pub const BANKRUPTCY_RELIEF: f64 = 0.0;
pub const HOUSE_BUY_BUFFER: f64 = 15_000.0;
pub const SYSTEM_JOB_CHORE_DAYS: f64 = 0.5;
pub const SYSTEM_JOB_WAGE: f64 = 120.0;
pub const RENT_PRICE_DIVISOR: f64 = 20.0;
pub const RENT_PERIOD_DAYS: i32 = 30;
pub const RENT_MIN_CASH_MONTHS: f64 = 3.0;
pub const NANNY_REST_DAYS: f64 = 0.25;
pub const NANNY_MIN_EMPLOYER_LEVEL: i32 = 2;
pub const NANNY_SALARY_FLOOR: f64 = 1800.0;
pub const NANNY_SALARY_PER_LEVEL: f64 = 300.0;
pub const NANNY_EMPLOYER_NET_WORTH: f64 = 180_000.0;
pub const NANNY_QUIT_CASH: f64 = 75_000.0;
pub const NANNY_RAISE_RATE: f64 = 1.25;
pub const NANNY_RAISE_COOLDOWN_DAYS: i32 = 15;
pub const NANNY_MAX_SALARY_MULTIPLE: f64 = 2.5;
pub const HOUSE_DOWNGRADE_REFUND: f64 = 0.8;
pub const HOUSE_UPKEEP_RATE: f64 = 0.001;
pub const SPOT_BASIS_BASE: f64 = 0.02;
pub const SPOT_BASIS_PULL: f64 = 0.3;
/// 现货升水上限：短缺/利多事件最多把现货推到期货价的 +12%
pub const SPOT_BASIS_MAX: f64 = 0.12;
/// 现货贴水下限：丰收/抛储/需求走弱最多把现货压到期货价的 −6%。
/// 允许负基差，空头才可能用库存实物交割，双轨制才有双向意义。
pub const SPOT_BASIS_MIN: f64 = -0.06;
pub const SETTLEMENT_AVG_TICKS: usize = 10;
pub const HOARD_BUY_RATIO: f64 = 0.95;
pub const HOARD_SELL_RATIO: f64 = 1.1;
pub const HOARD_RESERVE_DAYS: f64 = 5.0;
pub const HOARD_BUDGET_RATIO: f64 = 0.4;
pub const HOARD_SELL_HAIRCUT: f64 = 0.98;
pub const EVENT_IMPACT_DAILY_CAP: f64 = 0.25;
pub const SENTIMENT_PULL: f64 = 0.15;
pub const MAKER_STRESS_SPREAD: f64 = 0.1;
pub const MAKER_STRESS_SPREAD_MAX: f64 = 0.02;
pub const MAX_TALKS_PER_DAY: i32 = 30;
pub const DIARY_MAX_ENTRIES: usize = 30;
pub const MAX_PEER_LOANS: usize = 6;
pub const PEER_RATE_FACTOR_MIN: f64 = 1.2;
pub const PEER_RATE_FACTOR_MAX: f64 = 2.0;
pub const PEER_LOAN_TERM_DAYS: i32 = 30;
pub const PEER_LOAN_MAX: f64 = 120_000.0;
pub const PEER_LOAN_MIN: f64 = 10_000.0;
pub const PEER_LENDER_RESERVE: f64 = 60_000.0;
pub const PEER_ROLLOVER_STEP: f64 = 0.5;
pub const PEER_ROLLOVER_MAX: f64 = 1.5;
pub const PEER_BORROW_TRIGGER: f64 = 45_000.0;
pub const PEER_LENDER_EXPOSURE_RATIO: f64 = 0.4;
pub const FOOD_SUBSIDY: f64 = 150.0;
pub const HOUSING_SUBSIDY: f64 = 60.0;
pub const SHELTER_CHANCE: f64 = 0.08;
pub const SHELTER_MAX_DAYS: i32 = 7;
pub const STABILITY_VOL_WINDOW: usize = 5;
pub const STABILITY_VOL_DAYS: usize = 3;
pub const STABILITY_VOL_THRESHOLD: f64 = 0.025;
pub const STABILITY_SENTIMENT_LOW: f64 = 40.0;
pub const STABILITY_VOLUME_LOW: f64 = 0.6;
pub const STABILITY_VOLUME_BASE: usize = 20;
pub const STABILITY_HOLD_DAYS: i32 = 4;
pub const STABILITY_TIGHT_MARGIN: f64 = 0.75;
pub const STABILITY_LOOSE_MARGIN: f64 = 1.15;
pub const STABILITY_TIGHT_FEE: f64 = 0.0004;
pub const STABILITY_LOOSE_FEE: f64 = -0.0004;
// ---- 情绪统一区间（U5：稳定档位与其余路径必须同一口径） ----
pub const SENTIMENT_MIN: f64 = 3.0;
pub const SENTIMENT_MAX: f64 = 97.0;
// ---- 双补贴发放时限（5.16：固定补贴 N 个月 / 房级住房补贴 M 个月，各自独立、默认 1） ----
pub const SUBSIDY_MONTHS_MAX: i32 = 12;
/// 固定补贴每日发放额（150 口粮 + 60 生活 = 210）
pub const FIXED_SUBSIDY_DAILY: f64 = FOOD_SUBSIDY + HOUSING_SUBSIDY;
// ---- U1 交割锁定台账 ----
/// 实物交割入库后的最短锁定期：锁定期内主动变现通道计价被封顶，堵"接货→立即抛售"套利
pub const DELIVERY_LOCK_DAYS: i32 = 10;
/// 锁定期内变现计价上限倍率：结算价 × 1.002（毛收益 ≤ 0.2%，覆盖交割费后无利可图）
pub const DELIVERY_SELL_CAP_RATIO: f64 = 1.002;
// ---- U4 民间借贷滚存上限（与"展期利率封顶"风控对称） ----
/// 滚存总额上限 A：借款本金 × 2
pub const PEER_DEBT_PRINCIPAL_MULT: f64 = 2.0;
/// 滚存总额上限 B：借款人流动净资产 × 0.8（超限即强制清算，不得展期）
pub const PEER_DEBT_NET_WORTH_RATIO: f64 = 0.8;
// ---- 事件概率自适应补贴机制（5.18：唯一输入 = 双补贴窗口"发放中数量"） ----
/// 双发期（两个窗口都在发）：净负向抽取权重乘数 1.0、日触发概率 32%
pub const EVENT_BIAS_DOUBLE: f64 = 1.00;
/// 单停期（恰好一个窗口还在发）：1.10 / 34%
pub const EVENT_BIAS_SINGLE_STOP: f64 = 1.10;
pub const EVENT_TRIGGER_RATE_BASE: f64 = 0.32;
pub const EVENT_TRIGGER_RATE_SINGLE_STOP: f64 = 0.34;
/// 双停期档位同时是硬上限（5.18-2a：任何情况不得上调）
pub const EVENT_BIAS_MAX: f64 = 1.25;
pub const EVENT_TRIGGER_RATE_HALF: f64 = 0.36;
/// 触发概率硬上限（5.18-2a 回退链护栏：任何调参不得超过 40%，tasks.md 10.4）
#[allow(dead_code)]
pub const EVENT_TRIGGER_RATE_MAX: f64 = 0.40;
/// 双停期瞬时有效正负比下限：负向权重占比不得 > 55.6%（负向不得独占事件抽取）
#[allow(dead_code)]
pub const EVENT_BIAS_PNR_FLOOR: f64 = 0.8;
/// 候选 III 静态正负比闸门：条数口径与幅度口径都必须 ≤ 1.3，偏置机制才允许真实启用
pub const STATIC_PNR_RATIO_MAX: f64 = 1.3;
// ---- 收入结构再平衡（专项 I：三向分解驱动的系统性调节，2026-12-04） ----
/// 再平衡轻量降费步长：当期市场净流（trading）为负但未达深度条件时采用
pub const REBALANCE_FEE_STEP: f64 = 0.0003;
/// 再平衡降费硬顶：深度磨损档用满（与 STABILITY ±0.0004 通道独立叠加，总幅度受 fee_adjustment 外层 clamp 约束；
/// 做市商 B 引入后 AI 交易活跃度翻倍、磨损加深，硬顶随实测加深至 0.0012）
pub const REBALANCE_FEE_MAX: f64 = 0.0012;
/// 再平衡轻量利率减免步长（pp）：轻磨损档贷款月息减免
pub const REBALANCE_RATE_STEP: f64 = 0.05;
/// 再平衡利率减免硬顶（pp）：深度磨损档/连负档贷款月息减免（做市商 B 引入后磨损加深，随实测加深至 0.25pp）
pub const REBALANCE_RATE_MAX: f64 = 0.25;
/// 深度磨损阈值：当期磨损（手续费+利息+交割费）超过当期消费支出 × 该比例 → 用满降费档
pub const REBALANCE_WEAR_RATIO: f64 = 0.25;
/// 盈利恢复阈值：当期交易净流 ≥ 当期消费 × 该比例 → 费率归零（滞回下沿，防降费档震荡）
pub const REBALANCE_RECOVER_RATIO: f64 = 0.1;
/// 三向分解月度历史保留期数
pub const FLOW_HISTORY_MAX: usize = 12;
// ---- 停发期消费紧缩（专项 I 消费/补贴平衡：收入收缩 → 消费收缩的市场逻辑） ----
/// 固定补贴停发后，全体居民日常消耗量按此系数紧缩
pub const AUSTERITY_FACTOR: f64 = 0.80;
/// 固定补贴停发后，零售溢价基准按此系数下调（萧条期物价回落，全市场消费自动减负）
pub const AUSTERITY_PREMIUM_FACTOR: f64 = 0.9;
// ---- 库存瘦身（专项 I 估值漏损治理，实测反噬已回滚 2026-12-04）：库存是对抗零售 ----
// ---- 溢价的缓冲与低价套利工具，长周期囤货在回归锚模型下的估值漏损被低价囤货收益 ----
// ---- 对冲，净缩库存反而放大溢价现金消费并砍掉套利盈利路径（多种子实测均值恶化 2.7pp） ----
pub const RESTOCK_DAYS_MIN: f64 = 6.0;
pub const RESTOCK_DAYS_MAX: f64 = 18.0;

/// 停发期紧缩系数：固定补贴窗口关闭 → 1.0，开启 → AUSTERITY_FACTOR（紧缩生效）
pub fn austerity_factor(day: i32, fixed_months: i32) -> f64 {
    if subsidy_window(day, fixed_months) { 1.0 } else { AUSTERITY_FACTOR }
}

/// 停发期零售溢价紧缩：窗口内 1.0、停发后 AUSTERITY_PREMIUM_FACTOR
pub fn austerity_premium(day: i32, fixed_months: i32) -> f64 {
    if subsidy_window(day, fixed_months) { 1.0 } else { AUSTERITY_PREMIUM_FACTOR }
}

pub fn clamp(v: f64, lo: f64, hi: f64) -> f64 { v.max(lo).min(hi) }

pub fn commodity_index(id: &str) -> Option<usize> {
    data().commodities.iter().position(|c| c.id == id)
}

pub fn commodity_by_id(id: &str) -> Option<&'static CommodityDef> {
    data().commodities.iter().find(|c| c.id == id)
}

pub fn weather_by_id(id: &str) -> &'static WeatherDef {
    data().weathers.iter().find(|w| w.id == id).unwrap_or(&data().weathers[0])
}

pub fn house_def(level: i32) -> &'static HouseLevelDef {
    if level <= 0 {
        // 露宿街头：0 级，无库容、无物业
        return &data().house_levels[0]; // 临时返回，实际由 caller 处理
    }
    let idx = ((level - 1) as usize).min(data().house_levels.len() - 1);
    &data().house_levels[idx]
}

/// 房子定义：0 级返回专门的无家可归定义
pub fn house_info(level: i32) -> HouseLevelDef {
    if level <= 0 {
        return HouseLevelDef {
            level: 0, name: "露宿街头".into(), emoji: "⛺".into(), capacity: 0.0,
            labor: 0.0, materials: HashMap::new(), comfort: 0.0, upkeep_base: 0.0,
        };
    }
    house_def(level).clone()
}

pub fn trade_fee_rate(level: i32) -> f64 {
    let arr = &data().trade_fee_by_level;
    arr[(level.max(0) as usize).min(arr.len() - 1)]
}

pub fn consume_discount(level: i32) -> f64 {
    let arr = &data().consume_discount_by_level;
    arr[(level.max(0) as usize).min(arr.len() - 1)]
}

pub fn house_subsidy(level: i32) -> f64 {
    let arr = &data().house_subsidy_by_level;
    arr[(level.max(0) as usize).min(arr.len() - 1)]
}

pub fn chore_days_for_level(level: i32) -> f64 {
    let arr = &data().chore_days_by_level;
    if level <= 0 { return 0.0; }
    arr[((level - 1) as usize).min(arr.len() - 1)]
}

pub fn daily_limit_pct(volatility: f64) -> f64 {
    DAILY_LIMIT_BASE + volatility * DAILY_LIMIT_VOL
}

pub fn base_price_of(id: &str) -> f64 {
    commodity_by_id(id).map(|c| c.base_price).unwrap_or(0.0)
}

pub fn house_materials_cost(level: i32, spot: &dyn Fn(&str) -> f64) -> f64 {
    let info = house_info(level);
    let mut total = 0.0;
    for (id, qty) in &info.materials {
        total += spot(id) * qty;
    }
    total.round()
}

pub fn house_build_cost(level: i32, spot: &dyn Fn(&str) -> f64) -> f64 {
    (house_info(level).labor + house_materials_cost(level, spot)).round()
}

pub fn house_upkeep(level: i32, spot: &dyn Fn(&str) -> f64) -> f64 {
    (house_info(level).upkeep_base + house_build_cost(level, spot) * HOUSE_UPKEEP_RATE).round()
}

pub fn house_upgrade_cash(level: i32, spot: &dyn Fn(&str) -> f64) -> f64 {
    if level <= 1 { return 0.0; }
    let diff = house_build_cost(level, spot) - house_build_cost(level - 1, spot);
    (diff - house_materials_cost(level, spot)).max(0.0)
}

pub fn month_of(day: i32) -> i32 { ((day.max(1) - 1) / SETTLEMENT_CYCLE_DAYS) + 1 }
pub fn day_of_cycle(day: i32) -> i32 { ((day.max(1) - 1) % SETTLEMENT_CYCLE_DAYS) + 1 }


/// 民间借款展期利率：以基准月息为底，每次 +50%、累计封顶 +150%（不连乘）
pub fn peer_rollover_rate(base: f64, rollovers: i32) -> f64 {
    base * (1.0 + PEER_ROLLOVER_MAX.min(PEER_ROLLOVER_STEP * rollovers.max(0) as f64))
}

// ---------------- 双补贴窗口与事件偏置（5.16 / 5.18 的唯一事实源） ----------------
// 补贴发放（end_day_trader）、到期公告（end_day 汇总层）、summary 剩余天数、偏置档位
// 四处必须共用同一函数，禁止口径分叉。

/// 补贴发放窗口：day ≤ 30×months（含尾日）。months 钳位到 [1, 12]，缺省语义由存档 default=1 承担。
pub fn subsidy_window(day: i32, months: i32) -> bool {
    let months = months.clamp(1, SUBSIDY_MONTHS_MAX);
    day <= SETTLEMENT_CYCLE_DAYS * months
}

/// 补贴剩余天数：max(0, 30×months − day)，归零表示发放期已结束。
pub fn subsidy_days_left(day: i32, months: i32) -> i32 {
    let months = months.clamp(1, SUBSIDY_MONTHS_MAX);
    (SETTLEMENT_CYCLE_DAYS * months - day).max(0)
}

/// 事件偏置档位：净负向抽取权重乘数 + 当日触发概率。
/// 函数签名仅含三个标量参数——稳定档位/情绪/破产人数在编译期就不可能进入判定（5.18-6 解耦）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BiasStage {
    pub bias: f64,
    pub trigger_rate: f64,
    /// 档位名：double（双发）/ single_stop（单停）/ half（双停）
    pub stage: &'static str,
}

/// 偏置三档：窗口数 2 → (1.00, 32%)、1 → (1.10, 34%)、0 → (1.25, 36%)。
/// 唯一输入 = 双补贴窗口"发放中数量"（5.18-1）。
pub fn event_bias_stage(day: i32, subsidy_months: i32, housing_months: i32) -> BiasStage {
    let fixed = subsidy_window(day, subsidy_months);
    let housing = subsidy_window(day, housing_months);
    match (fixed, housing) {
        (true, true) => BiasStage { bias: EVENT_BIAS_DOUBLE, trigger_rate: EVENT_TRIGGER_RATE_BASE, stage: "double" },
        (true, false) | (false, true) => BiasStage { bias: EVENT_BIAS_SINGLE_STOP, trigger_rate: EVENT_TRIGGER_RATE_SINGLE_STOP, stage: "single_stop" },
        (false, false) => BiasStage { bias: EVENT_BIAS_MAX, trigger_rate: EVENT_TRIGGER_RATE_HALF, stage: "half" },
    }
}

    /// 事件预设净冲击静态分类：targets 生效冲击（impact×coef）求和（targets 为空取 pick_commodity_impact 符号）。
    /// >0 正 / <0 负 / =0 中性。分类只看预设本身，不含任何运行期偏置（候选 III 验收口径）。
    pub fn event_preset_impact_sum(preset: &EventPreset) -> f64 {
        if preset.targets.is_empty() {
            preset.pick_commodity_impact.unwrap_or(0.0)
        } else {
            preset.targets.iter().map(event_target_impact).sum()
        }
    }

    /// 事件时效分类（按维持天数）：短期 ≤3 / 中期 4~14 / 长期 >14（长期政策等）。
    /// 影响随时间线性衰减（见 Engine::event_decay），到期后事件回到事件池，可被再次随机抽中。
    /// 当前仅单测消费（校验时效分类），运行期衰减按 duration 数值直算
    #[allow(dead_code)]
    pub fn event_term(days: f64) -> &'static str {
        if days <= 3.0 { "short" } else if days <= 14.0 { "mid" } else { "long" }
    }

pub fn event_preset_sign(preset: &EventPreset) -> i8 {
    let sum = event_preset_impact_sum(preset);
    if sum > 1e-9 { 1 } else if sum < -1e-9 { -1 } else { 0 }
}

/// 事件库静态正负比统计：（正条数, 负条数, 正幅度合计, |负幅度|合计）。
/// 进程级 OnceLock 缓存：事件库运行期不变，权重按 1.0 静态基线统计（不得用偏置稀释口径）。
pub fn event_library_balance() -> (usize, usize, f64, f64) {
    static CACHE: OnceLock<(usize, usize, f64, f64)> = OnceLock::new();
    *CACHE.get_or_init(|| {
        let mut pos_n = 0usize; let mut neg_n = 0usize;
        let mut pos_mag = 0.0f64; let mut neg_mag = 0.0f64;
        for p in &data().event_presets {
            let mag = event_preset_impact_sum(p).abs();
            match event_preset_sign(p) {
                1 => { pos_n += 1; pos_mag += mag; }
                -1 => { neg_n += 1; neg_mag += mag; }
                _ => {}
            }
        }
        (pos_n, neg_n, pos_mag, neg_mag)
    })
}

/// 候选 III 闸门：条数口径与幅度口径同时 ≤ 1.3 才视为达标（spec 5.18-8）。
pub fn event_library_gate_ok() -> bool {
    let (pos_n, neg_n, pos_mag, neg_mag) = event_library_balance();
    if neg_n == 0 || neg_mag <= 1e-9 { return false; }
    (pos_n as f64) / (neg_n as f64) <= STATIC_PNR_RATIO_MAX
        && pos_mag / neg_mag <= STATIC_PNR_RATIO_MAX
}

pub fn format_money(v: f64) -> String {
    let v = v.round() as i64;
    if v.abs() >= 10_000 {
        format!("{:.1}万", v as f64 / 10_000.0)
    } else {
        format!("{}", v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weather_supply_positive_means_shortage() {
        // 正 = 利多/短缺。干旱推高小麦/食油，寒潮推高电力，降雨压低建材。
        let drought = weather_by_id("drought");
        assert!(drought.supply["wheat"] > 0.0);
        assert!(drought.supply["oil"] > 0.0);
        let cold = weather_by_id("cold");
        assert!(cold.supply["power"] > 0.0);
        let rain = weather_by_id("rain");
        assert!(rain.supply["building"] < 0.0);
        // 所有天气 supply 与描述方向一致：灾害类不出现负值
        for w in &data().weathers {
            if matches!(w.id.as_str(), "drought" | "heat" | "cold" | "storm" | "flood") {
                for v in w.supply.values() { assert!(*v >= 0.0, "灾害天气 {} 出现负供给冲击", w.id); }
            }
        }
    }

    #[test]
    fn house_def_zero_is_homeless() {
        let h = house_info(0);
        assert_eq!(h.level, 0);
        assert_eq!(h.capacity, 0.0);
        assert_eq!(h.labor, 0.0);
        assert!(h.materials.is_empty());
        assert_eq!(house_info(1).level, 1);
    }

    #[test]
    fn peer_rollover_rate_no_compounding() {
        let base = 0.01;
        assert!((peer_rollover_rate(base, 1) - 0.015).abs() < 1e-9);
        assert!((peer_rollover_rate(base, 2) - 0.02).abs() < 1e-9);
        assert!((peer_rollover_rate(base, 3) - 0.025).abs() < 1e-9); // 不是 0.01*(1.5^3)
        assert!((peer_rollover_rate(base, 10) - 0.025).abs() < 1e-9); // 封顶 +150%
    }

    /// P4/P5 之后人设池扩容（108 个扩展人设）：融资仍然只有 macro、swing。
    #[test]
    fn leverage_personas_count() {
        let lev: Vec<&str> = data().personas.iter().filter(|p| p.plan.leverage).map(|p| p.id.as_str()).collect();
        assert_eq!(lev, vec!["macro", "swing"], "融资仅限破局博弈与波浪轮转，扩展人设一律不融资");
    }

    #[test]
    fn personas_have_voice_for_prompts() {
        // 说话语气直接进对话/日记提示词，规则人设必须都填上，且不能太长（提示词里只占一行）
        for p in &data().personas {
            assert!(!p.voice.trim().is_empty(), "人设 {} 缺少 voice", p.id);
            assert!(p.voice.chars().count() <= 60, "人设 {} 的 voice 过长", p.id);
        }
    }

    #[test]
    fn core_data_loaded() {
        assert_eq!(data().commodities.len(), 10);
        // 人设池：8 经典 + 108 扩展 = 116（扩展人设只进随机选择池，见 gen_personas.py）
        assert_eq!(data().personas.len(), 116);
        assert_eq!(data().personas.iter().filter(|p| p.core).count(), 8);
        assert_eq!(data().weathers.len(), 7);
        assert_eq!(data().house_levels.len(), 5);
        assert!(!data().event_presets.is_empty());
    }

    #[test]
    fn persona_name_pool_loaded() {
        let pool = &data().persona_names;
        assert_eq!(pool.len(), 255, "名字库 255 条（见 gen_names.py）");
        for tier in ["high", "mid", "low"] {
            assert!(pool.iter().any(|n| n.risk_tier == tier), "名字库缺少 {} 档", tier);
            assert!(!personas_by_risk_tier(tier).is_empty(), "{} 档应有对应人设模板", tier);
        }
        // 名字库与现有人设名不冲突（校验已在 validate_personas 覆盖，这里再断言一次便于定位）
        let persona_names: Vec<&str> = data().personas.iter().map(|p| p.name.as_str()).collect();
        for n in pool {
            assert!(!persona_names.contains(&n.name.as_str()), "名字库与人设重名: {}", n.name);
        }
    }

    #[test]
    fn personas_by_risk_tier_maps_correctly() {
        let high = personas_by_risk_tier("high");
        let low = personas_by_risk_tier("low");
        let mid = personas_by_risk_tier("mid");
        assert!(high.iter().all(|p| p.risk >= 0.75), "high 档应全为 risk≥0.75");
        assert!(low.iter().all(|p| p.risk <= 0.45), "low 档应全为 risk≤0.45");
        assert!(mid.iter().all(|p| p.risk > 0.45 && p.risk < 0.75), "mid 档区间错误");
    }

    // ---- 双补贴窗口纯函数（5.16-2） ----
    #[test]
    fn subsidy_window_includes_tail_day() {
        // N=1：day 1~30 发放、31 停发
        assert!(subsidy_window(1, 1));
        assert!(subsidy_window(30, 1), "含尾日");
        assert!(!subsidy_window(31, 1));
        // N=3：day 90 发放、91 停发
        assert!(subsidy_window(90, 3));
        assert!(!subsidy_window(91, 3));
        // months 钳位 [1,12]
        assert!(subsidy_window(360, 12));
        assert!(!subsidy_window(361, 12));
        assert!(subsidy_window(30, 0), "非法值钳位为 1");
        assert!(subsidy_window(360, 13), "非法值钳位为 12（窗口长达 360 天）");
        assert!(!subsidy_window(361, 13), "钳位 12 后 day 361 已超窗");
        assert_eq!(subsidy_days_left(31, 13), 329, "months=13 按 12 天计");
    }

    #[test]
    fn subsidy_days_left_zero_semantics() {
        assert_eq!(subsidy_days_left(1, 1), 29);
        assert_eq!(subsidy_days_left(30, 1), 0);
        assert_eq!(subsidy_days_left(31, 1), 0);
        assert_eq!(subsidy_days_left(91, 3), 0);
        assert_eq!(subsidy_days_left(90, 3), 0);
        assert_eq!(subsidy_days_left(89, 3), 1);
    }

    // ---- 事件偏置档位纯函数（5.18-2 / 5.18-9） ----
    #[test]
    fn event_bias_stage_three_levels() {
        let d = event_bias_stage(10, 1, 1);
        assert_eq!((d.bias, d.trigger_rate, d.stage), (1.00, 0.32, "double"));
        let s = event_bias_stage(40, 1, 3);
        assert_eq!((s.bias, s.trigger_rate, s.stage), (1.10, 0.34, "single_stop"));
        let h = event_bias_stage(40, 1, 1);
        assert_eq!((h.bias, h.trigger_rate, h.stage), (1.25, 0.36, "half"));
    }

    #[test]
    fn event_bias_stage_timeline_n1_m3() {
        // N=1/M=3 时间轴：day 1~30 双发、31~90 单停、91 起双停
        assert_eq!(event_bias_stage(1, 1, 3).stage, "double");
        assert_eq!(event_bias_stage(30, 1, 3).stage, "double");
        assert_eq!(event_bias_stage(31, 1, 3).stage, "single_stop");
        assert_eq!(event_bias_stage(90, 1, 3).stage, "single_stop");
        assert_eq!(event_bias_stage(91, 1, 3).stage, "half");
    }

    #[test]
    fn event_bias_stage_n_equals_1_skips_single_stop() {
        // N=M=1：day 30 双发、day 31 直接跳到双停（两窗口同日到期一次跳变）
        assert_eq!(event_bias_stage(30, 1, 1).stage, "double");
        assert_eq!(event_bias_stage(31, 1, 1).stage, "half");
    }

    // ---- 事件预设静态分类（5.18-4 / 6.1-10） ----
    #[test]
    fn event_preset_sign_classification() {
        let pos = data().event_presets.iter().filter(|p| event_preset_sign(p) == 1).count();
        let neg = data().event_presets.iter().filter(|p| event_preset_sign(p) == -1).count();
        let zero = data().event_presets.iter().filter(|p| event_preset_sign(p) == 0).count();
        assert_eq!(pos + neg + zero, data().event_presets.len(), "每条预设必属三类之一");
    }

    /// P4 复查：事件预设 targets 引用未知品种必须 panic 早失败
    /// （旧 cotton 引用不在 10 品种中，-0.14 冲击静默丢失、静态统计口径与生效机制分叉）
    #[test]
    fn event_preset_unknown_target_panics() {
        let mut bad = data().clone();
        bad.event_presets[0].targets.push(EventTarget { commodity: "cotton".into(), impact: -0.14, coef: 1.0 });
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| validate_personas(&bad)));
        assert!(result.is_err(), "targets 含未知品种必须 panic 早失败");
        // 对照：有效品种 id 通过校验
        let mut ok = data().clone();
        ok.event_presets[0].targets.push(EventTarget { commodity: "fiber".into(), impact: -0.14, coef: 1.0 });
        validate_personas(&ok);
    }

    #[test]
    fn event_library_balance_cache_consistent() {
        let a = event_library_balance();
        let b = event_library_balance();
        assert_eq!(a, b, "OnceLock 缓存必须进程级一致");
        let (pos_n, neg_n, _, _) = a;
        assert_eq!(pos_n + neg_n + data().event_presets.iter().filter(|p| event_preset_sign(p) == 0).count(),
            data().event_presets.len());
    }

    #[test]
    fn all_event_weights_default_baseline() {
        // 事件库静态基线：全部权重 1.0（候选 III 只靠新增净负向预设调结构，不靠权重倾斜）
        for p in &data().event_presets {
            assert!((p.weight - 1.0).abs() < 1e-9, "预设 {} 权重应为 1.0，实际 {}", p.id, p.weight);
        }
    }

    /// 候选 III（5.15.1-2）：事件库静态正负比双口径闸门——条数比与幅度比必须同时 ≤ 1.3，
    /// 达标后偏置机制（5.18）才允许真实启用。分类按权重 1.0 静态基线统计，不得用偏置稀释口径。
    #[test]
    fn event_library_static_balance_gate() {
        let (pos_n, neg_n, pos_mag, neg_mag) = event_library_balance();
        println!("[候选III] {} 正 / {} 负，条数比 {:.3}，幅度比 {:.3}",
            pos_n, neg_n, pos_n as f64 / neg_n as f64, pos_mag / neg_mag);
        assert!(neg_n >= 21, "候选 III 后净负向预设应 ≥ 21 条，实际 {}", neg_n);
        let n_ratio = pos_n as f64 / neg_n as f64;
        let m_ratio = pos_mag / neg_mag;
        assert!(n_ratio <= STATIC_PNR_RATIO_MAX, "条数口径 {:.3} 超过 {:.1}", n_ratio, STATIC_PNR_RATIO_MAX);
        assert!(m_ratio <= STATIC_PNR_RATIO_MAX, "幅度口径 {:.3} 超过 {:.1}", m_ratio, STATIC_PNR_RATIO_MAX);
        assert!(event_library_gate_ok(), "双口径闸门应达标");
    }

    /// 净负向预设的叙事一致性（8.1：描述/情绪/持续天数与规则叙事一致，幅度为负）
    #[test]
    fn new_negative_presets_narrative() {
        for id in ["recession_economy", "demand_collapse", "liquidity_dry", "credit_delinquency", "wage_freeze", "trade_deflation"] {
            let p = data().event_presets.iter().find(|p| p.id == id)
                .unwrap_or_else(|| panic!("候选 III 预设 {} 缺失", id));
            assert!(event_preset_impact_sum(p) < 0.0, "预设 {} 应为净负向", id);
            assert!(p.sentiment < 0.0, "预设 {} 情绪应为负", id);
            assert!(p.duration_days >= 3.0, "预设 {} 持续天数应足够形成趋势", id);
            assert!(!p.description.is_empty(), "预设 {} 描述缺失", id);
        }
        // liquidity_dry 带加息机制修饰符（design E 清单）
        let dry = data().event_presets.iter().find(|p| p.id == "liquidity_dry").unwrap();
        assert_eq!(dry.rate_delta, Some(0.2), "流动性枯竭应抬升利率 0.20");
    }

    // ==================== P 系列行为层数据优化（审计 P2/P4/P5/P8） ====================

    /// P2：shortBias 数值回归叙事——contrarian/hedger/quant 三处下调后的读回断言
    #[test]
    fn persona_short_bias_rebalanced() {
        let get = |id: &str| data().personas.iter().find(|p| p.id == id).unwrap();
        assert!((get("contrarian").short_bias - 0.40).abs() < 1e-9, "contrarian shortBias 应为 0.40");
        assert!((get("hedger").short_bias - 0.20).abs() < 1e-9, "hedger shortBias 应为 0.20");
        assert!((get("quant").short_bias - 0.55).abs() < 1e-9, "quant shortBias 应为 0.55");
        // P8-③ 联动：macro desc 无做空叙事，0.65 下调为 0.45；swing 0.6 压线同步下调 0.5
        assert!((get("macro").short_bias - 0.45).abs() < 1e-9, "macro shortBias 应为 0.45");
        assert!((get("swing").short_bias - 0.50).abs() < 1e-9, "swing shortBias 应为 0.50");
    }

    /// P2/P8-③：desc 关键词与 short_bias 联动——高做空倾向（≥0.6）必须带做空/防御叙事
    #[test]
    fn persona_desc_matches_short_bias() {
        for p in &data().personas {
            if p.short_bias >= 0.6 {
                assert!(p.desc.contains('空') || p.desc.contains("防御"),
                    "人设 {} short_bias={:.2} 为高做空倾向，desc 应含「空」或「防御」：{}", p.id, p.short_bias, p.desc);
            }
        }
        // P2 改后的三处叙事自洽：scalper 高做空（0.75）desc 已补多空双向；contrarian 双向叙事；hedger 避险优先
        let scalper = data().personas.iter().find(|p| p.id == "scalper").unwrap();
        assert!(scalper.desc.contains("多空双向"), "scalper desc 应含多空双向叙事");
        let contrarian = data().personas.iter().find(|p| p.id == "contrarian").unwrap();
        assert!(contrarian.desc.contains("做空") && contrarian.desc.contains("低吸"), "contrarian desc 应为双向叙事");
        let hedger = data().personas.iter().find(|p| p.id == "hedger").unwrap();
        assert!(hedger.desc.contains("避险优先"), "hedger desc 应强调避险优先");
    }

    /// P8-①：risk 与敞口/止损纪律一致性——risk≥0.75 ⇒ [max_exposure≥0.6 且 stop≥0.9] 或 max_loss>0；
    /// risk≤0.4 ⇒ max_exposure≤0.5
    #[test]
    fn persona_consistency_risk_vs_exposure() {
        for p in &data().personas {
            if p.risk >= 0.75 {
                let guarded = p.plan.max_exposure >= 0.6 && p.plan.stop >= 0.9;
                assert!(guarded || p.plan.max_loss_pct > 0.0,
                    "人设 {} risk={:.2} 高风险但既无重仓+宽止损纪律也无单笔亏损上限", p.id, p.risk);
            }
            if p.risk <= 0.4 {
                assert!(p.plan.max_exposure <= 0.5,
                    "人设 {} risk={:.2} 低风险但 maxExposure={:.2} 超过 0.5", p.id, p.risk, p.plan.max_exposure);
            }
        }
    }

    /// P8-②：prompts 的 risk_label/horizon_label/short_label 映射输出与 JSON 数值匹配
    /// （只调用不改 prompts 文案；函数仅提升可见性为 pub）
    #[test]
    fn persona_labels_match_numbers() {
        use crate::prompts::{horizon_label, risk_label, short_label};
        let get = |id: &str| data().personas.iter().find(|p| p.id == id).unwrap();
        // risk_label 分档（value 0.5 < 0.55 落低风险档；macro 0.68 落中风险档）
        assert_eq!(risk_label(get("trend")), "高风险偏好，敢重仓、扛得住回撤");
        assert_eq!(risk_label(get("macro")), "中等风险，有把握才加仓");
        assert_eq!(risk_label(get("value")), "低风险，本金优先、仓位保守");
        assert_eq!(risk_label(get("hedger")), "低风险，本金优先、仓位保守");
        // horizon_label 分档
        assert_eq!(horizon_label(get("scalper")), "日内了结，不留隔夜仓");
        assert_eq!(horizon_label(get("value")), "长期持有，最少拿十几天");
        assert_eq!(horizon_label(get("macro")), "波段为主，通常持有数天");
        assert_eq!(horizon_label(get("trend")), "持仓周期灵活，看信号决定");
        // short_label 分档（P2 调整后的数值 → 文案必须同步自洽）
        assert_eq!(short_label(get("scalper")), "很愿意做空");
        assert_eq!(short_label(get("quant")), "会择机做空");
        assert_eq!(short_label(get("swing")), "会择机做空");
        assert_eq!(short_label(get("contrarian")), "偶尔做空");
        assert_eq!(short_label(get("trend")), "基本只做多");
    }

    /// 扩展人设池质量门槛：id/名字全池唯一，保证「随机性格」抽到的角色有辨识度。
    #[test]
    fn persona_pool_ids_and_names_unique() {
        let ids: std::collections::HashSet<&str> = data().personas.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids.len(), data().personas.len(), "人设 id 全池唯一");
        let names: std::collections::HashSet<&str> = data().personas.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names.len(), data().personas.len(), "人设名字全池唯一");
    }

    /// 扩展事件池（47 原始 + 生成注入 = 1024）：真实新闻原型风格，长期/中期/短期三档时效齐备，
    /// 且静态正负比双口径闸门在 1024 规模下依然达标。
    #[test]
    fn event_pool_expanded_with_terms() {
        assert_eq!(data().event_presets.len(), 1024);
        let (mut short, mut mid, mut long) = (0usize, 0usize, 0usize);
        for p in &data().event_presets {
            match event_term(p.duration_days) {
                "short" => short += 1,
                "mid" => mid += 1,
                _ => long += 1,
            }
        }
        assert!(long >= 100 && mid >= 200 && short >= 100,
            "三档时效分布异常: long={long} mid={mid} short={short}");
        assert!(event_library_gate_ok(), "1024 规模下静态闸门应达标");
    }

    /// 关联系数语义：生效冲击 = impact × coef；旧 JSON 缺省 coef=1.0（serde default 兼容）。
    #[test]
    fn event_target_coef_semantics() {
        let t = EventTarget { commodity: "steel".into(), impact: 0.10, coef: 0.5 };
        assert!((event_target_impact(&t) - 0.05).abs() < 1e-9, "生效冲击 = 影响值 × 关联系数");
        let legacy: EventTarget = serde_json::from_str(r#"{"commodity":"steel","impact":0.1}"#).unwrap();
        assert!((legacy.coef - 1.0).abs() < 1e-9, "旧事件缺省 coef=1.0，行为不变");
        // 全池至少存在 coef < 1 的间接受影响品种（新事件体系的产业链联动）
        assert!(data().event_presets.iter().any(|p| p.targets.iter().any(|t| t.coef < 1.0)),
            "新事件池应包含间接受影响品种（coef < 1）");
    }

    /// P4/P5：新字段 serde 兼容——旧档 JSON 无 lossStreakGuard/favoriteWeight 时缺省
    /// （熔断全员生效 true、偏好强度 0.12）；新档显式值读回
    #[test]
    fn persona_new_fields_serde_compat() {
        let legacy = r##"{"id":"x","name":"甲","style":"s","emoji":"e","color":"#fff","risk":0.5,
            "momentum":0,"value":0,"event":0,"activity":1,"favorites":["steel"],"shortBias":0.3,
            "desc":"d","voice":"v",
            "plan":{"maxExposure":0.5,"maxSingle":0.3,"cashReserve":0.2,"panicCash":0,"stop":0.9,
            "take":1.1,"takeQty":0.5,"entry":0.3,"exit":-0.3,"maxLossPct":0,"minHoldDays":0,
            "intradayOnly":false,"themeOnly":false,"reviewDays":0,"dipBuy":0,"leverage":false}}"##;
        let p: TraderPersona = serde_json::from_str(legacy).unwrap();
        assert!(p.plan.loss_streak_guard, "旧档缺省 loss_streak_guard=true（熔断全员生效）");
        assert!((p.favorite_weight - 0.12).abs() < 1e-9, "旧档缺省 favorite_weight=0.12");
        let modern = r##"{"id":"y","name":"乙","style":"s","emoji":"e","color":"#fff","risk":0.5,
            "momentum":0,"value":0,"event":0,"activity":1,"favorites":["hog"],"shortBias":0.3,
            "favoriteWeight":0.16,"desc":"d","voice":"v",
            "plan":{"maxExposure":0.5,"maxSingle":0.3,"cashReserve":0.2,"panicCash":0,"stop":0.9,
            "take":1.1,"takeQty":0.5,"entry":0.3,"exit":-0.3,"maxLossPct":0,"minHoldDays":0,
            "intradayOnly":false,"themeOnly":false,"reviewDays":0,"dipBuy":0,"leverage":false,
            "lossStreakGuard":false}}"##;
        let p2: TraderPersona = serde_json::from_str(modern).unwrap();
        assert!(!p2.plan.loss_streak_guard, "新档显式 lossStreakGuard=false 读回");
        assert!((p2.favorite_weight - 0.16).abs() < 1e-9, "新档显式 favoriteWeight=0.16 读回");
    }

    /// P5：favorites 偏好强度与错开重合——value 加 coal（weight 0.10）、contrarian 换 hog（weight 0.16），
    /// 两人 favorites 不再完全重合
    #[test]
    fn persona_favorite_weight_split() {
        let get = |id: &str| data().personas.iter().find(|p| p.id == id).unwrap();
        let value = get("value");
        let contrarian = get("contrarian");
        assert_eq!(value.favorites, vec!["wheat", "oil", "coal"], "value favorites 应含 coal");
        assert_eq!(contrarian.favorites, vec!["hog", "wheat"], "contrarian favorites 应换 hog");
        assert!((value.favorite_weight - 0.10).abs() < 1e-9);
        assert!((contrarian.favorite_weight - 0.16).abs() < 1e-9);
        // 交集只剩 wheat，不再完全重合
        let overlap: Vec<&String> = value.favorites.iter().filter(|f| contrarian.favorites.contains(f)).collect();
        assert_eq!(overlap, vec![&String::from("wheat")], "value 与 contrarian 的 favorites 应错开重合");
        // 其余人保持缺省 0.12
        let trend = get("trend");
        assert!((trend.favorite_weight - 0.12).abs() < 1e-9, "未显式配置的人设 favorite_weight 应为缺省 0.12");
    }

    // ---- P8：validate_personals 启动期校验本身的行为 ----

    fn ok_persona(id: &str) -> TraderPersona {
        serde_json::from_str(&format!(r##"{{"id":"{id}","name":"n","style":"s","emoji":"e","color":"#fff",
            "risk":0.5,"momentum":0,"value":0,"event":0,"activity":1,"favorites":["steel"],"shortBias":0.3,
            "desc":"d","voice":"v",
            "plan":{{"maxExposure":0.5,"maxSingle":0.3,"cashReserve":0.2,"panicCash":0,"stop":0.9,
            "take":1.1,"takeQty":0.5,"entry":0.3,"exit":-0.3,"maxLossPct":0,"minHoldDays":0,
            "intradayOnly":false,"themeOnly":false,"reviewDays":0,"dipBuy":0,"leverage":false}}}}"##)).unwrap()
    }

    fn minimal_data(personas: Vec<TraderPersona>) -> GameData {
        GameData {
            commodities: vec![CommodityDef {
                id: "steel".into(), name: "钢铁".into(), short: "钢铁".into(), emoji: "⚙️".into(),
                category: "工业".into(), unit: "元/手".into(), base_price: 8800.0, volatility: 1.3,
                beta: 1.25, rate_sensitivity: -0.8, desc: "d".into(),
            }],
            weathers: vec![], house_levels: vec![], phases: HashMap::new(),
            personas, persona_names: vec![], event_presets: vec![], daily_needs: vec![], weekdays: vec![],
            trade_fee_by_level: vec![], consume_discount_by_level: vec![],
            house_subsidy_by_level: vec![], chore_days_by_level: vec![],
        }
    }

    /// P8：非法 plan 数值必须 panic 且错误信息指明人设与字段
    #[test]
    fn validate_personas_rejects_bad_plan() {
        let mut bad = ok_persona("bad");
        bad.plan.stop = 1.2; // 违反 0<stop<1
        let d = minimal_data(vec![ok_persona("good"), bad]);
        let err = std::panic::catch_unwind(|| validate_personas(&d))
            .err().unwrap_or_else(|| panic!("非法 plan.stop=1.2 必须触发校验失败"));
        let msg = err.downcast_ref::<String>().cloned().or_else(|| err.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default();
        assert!(msg.contains("bad") && msg.contains("stop"), "错误信息应指明人设与字段：{msg}");
    }

    /// P8：favorites 引用未知品种必须 panic
    #[test]
    fn validate_personas_rejects_unknown_favorite() {
        let mut bad = ok_persona("bad");
        bad.favorites = vec!["cotton".into()];
        let d = minimal_data(vec![bad]);
        assert!(std::panic::catch_unwind(|| validate_personas(&d)).is_err(),
            "favorites 含未知品种 cotton 必须触发校验失败");
    }
}
