//! 世界状态数据结构（serde 可序列化，作为 API 与 SQLite 持久化的契约）
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

pub type PlayerId = String;

fn minus_one() -> i32 { -1 }


/// 实物交割入库的锁定台账（U1：锁定期内主动变现通道计价被封顶，堵"接货→立即抛售"套利）。
/// 品种级"最新批次"口径：同一品种再次接货时覆盖旧条目。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DeliveryLock {
    /// 接货入库的交易日
    pub day: i32,
    /// 接货时的结算价（锁定期内变现计价上限 = 结算价 × 1.002）
    pub settle_price: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Point { pub x: i32, pub y: i32 }

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct TilePos { pub x: i32, pub y: i32 }

/// 场景道具（不随交易员变化的固定地物）：瀑布、风车、篝火、水井等。
/// 坐标为瓦片左上角 + 瓦片尺寸，随 WorldState 一起存档，渲染与寻路共用同一份数据。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TownProp {
    pub kind: String,
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    /// 是否阻挡通行（瀑布、风车为 true；篝火等小摆设也是 true）
    pub blocking: bool,
}

/// 预计算的建房点：世界创建时一次性算好，新居民进来直接取评分最高的空位，
/// 不再在前端临时搜索。owner 为空表示可用。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HouseSlot {
    pub x: i32,
    pub y: i32,
    /// 综合评分（越小越好）：方位 + 距镇中心距离 + 通道/门口拥挤度
    pub score: f64,
    /// 到镇中心的步行步数，-1 表示不可达
    pub reach: i32,
    #[serde(default)]
    pub owner: String,
    #[serde(default)]
    pub occupied: bool,
    /// 初始 8 家的历史调校位，保证老地图观感延续
    #[serde(default)]
    pub seed: bool,
}

/// 小镇地图：地形网格推导出的全部场景坐标（树/水域/瀑布/道具/建房点）。
/// 一旦生成即写入存档，回放与后续扩展都以存档里的坐标为准。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TownMap {
    pub version: i32,
    pub width: i32,
    pub height: i32,
    pub tile: i32,
    pub seed: u64,
    pub plaza: Point,
    pub trees: Vec<TilePos>,
    pub props: Vec<TownProp>,
    /// 不可通行的瀑布/激流格（从地形网格 class=3 得到）
    pub waterfall: Vec<TilePos>,
    /// 水域格（class=2）
    pub water: Vec<TilePos>,
    /// 预计算建房点，前若干位已分配给初始居民
    pub slots: Vec<HouseSlot>,
}

/// 现货（仓库）操作腿：买进仓库占库容，卖出仓库物资换现金。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct SpotLeg {
    /// buy / sell / none
    pub action: String,
    pub commodity: String,
    pub qty: f64,
    #[serde(default)]
    pub reason: String,
}

/// 期货挂单腿：以限价单形式挂出，由撮合引擎逐 tick 撮合。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct FuturesLeg {
    /// buy / sell / none
    pub action: String,
    pub commodity: String,
    pub qty: f64,
    /// 限价，0 表示按对手价（市价可成交价）
    #[serde(default)]
    pub limit: f64,
    #[serde(default)]
    pub reason: String,
}

/// 次日交易策略：现货 + 期货各一腿，日终生成，次日开盘执行；大模型可覆盖规则版策略。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct DayPlan {
    /// 该计划对应的交易日
    pub day: i32,
    #[serde(default)]
    pub spot: SpotLeg,
    #[serde(default)]
    pub futures: FuturesLeg,
    #[serde(default)]
    pub note: String,
    /// rule / ai
    #[serde(default)]
    pub source: String,
    /// 是否已执行（避免重复下单）
    #[serde(default)]
    pub applied: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventTargetState { pub commodity: String, pub impact: f64 }

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MarketEvent {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub description: String,
    pub targets: Vec<EventTargetState>,
    pub sentiment: f64,
    pub sentiment_scope: String,
    pub start_day: i32,
    pub start_tick: i32,
    pub duration_days: f64,
    pub risk_delta: Option<f64>,
    pub fee_delta: Option<f64>,
    pub color: String,
    pub emoji: String,
    /// 来源预设 id（手动/AI 事件为空串，serde 缺省兼容旧档）。同预设活跃期间不重复抽取：
    /// 事件影响随时间衰减到 0（到期移除）后，才会再次进入随机池。
    #[serde(default)]
    pub preset_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settlement {
    pub month: i32, pub day: i32, pub index: f64, pub traders: i32, pub pnl: f64,
    pub interest: f64, pub margin_calls: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PeerLoan {
    pub id: String,
    pub lender: PlayerId,
    pub lender_name: String,
    pub borrower: PlayerId,
    pub borrower_name: String,
    pub principal: f64,
    pub remaining: f64,
    pub rate: f64,
    pub base_rate: f64,
    pub start_day: i32,
    pub due_day: i32,
    pub rollovers: i32,
    pub interest_paid: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MarketOrder {
    pub id: String,
    pub commodity: String,
    pub side: String,   // buy / sell
    pub qty: f64,
    pub price: f64,
    pub owner: String,
    pub owner_name: String,
    pub created_at: i64,
    pub expires_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MarketState {
    pub day: i32,
    pub tick_in_day: i32,
    pub phase: String,
    pub phase_days_left: i32,
    pub rate: f64,
    pub prices: Vec<f64>,
    pub basis: Vec<f64>,
    pub prev_close: Vec<f64>,
    pub day_open: Vec<f64>,
    pub index: f64,
    pub index_prev_close: f64,
    pub weather: String,
    pub month: i32,
    pub month_open_prices: Vec<f64>,
    pub last_settlement: Option<Settlement>,
    pub orders: Vec<MarketOrder>,
    pub order_seq: i64,
    pub maker_inventory: Vec<f64>,
    pub day_returns: Vec<f64>,
    pub volume_history: Vec<f64>,
    pub day_volume: f64,
    pub stability: String,
    pub stability_days: i32,
    pub active_events: Vec<MarketEvent>,
    pub peer_loans: Vec<PeerLoan>,
    pub loan_seq: i64,
    pub event_seq: i64,
    pub seq: i64,
    pub plaza: Point,
    pub price_history: Vec<Vec<f64>>,
    pub last_tick_at: i64,
    /// 事件偏置：净负向预设的抽取权重乘数（5.18）。持久化值仅供诊断，
    /// 加载后一律按 day+双时限重算覆盖（6.1-9）
    #[serde(default = "default_event_bias")]
    pub event_bias: f64,
    /// 当前偏置档位名：double / single_stop / half（闸门关闭时如实显示为 gated）
    #[serde(default = "default_event_bias_stage")]
    pub event_bias_stage: String,
    /// 双补贴到期公告幂等标记：(固定补贴已公告, 住房补贴已公告)，防重启重复（5.16-4）
    #[serde(default)]
    pub subsidy_announced: (bool, bool),
    /// 行情计划（做市商模型，2026-12-04 重构）：每品种一条——事件落地/到期时重算目标价
    /// 与达成节奏（1~25 tick），update_prices 按计划步进（做市商吃单净效果），到点清空
    #[serde(default)]
    pub plans: Vec<Option<PricePlan>>,
    /// tick 级成交额（每品种保留最近 30 个 tick）：做市商正态分布盘口总量 = 近 30 tick 均值 / 2
    #[serde(default)]
    pub tick_volume: Vec<Vec<f64>>,
    /// 每品种当日成交额（趋势延续排名用）：end_day 统计成交前五生成排名事件后清零
    #[serde(default)]
    pub day_fill_value: Vec<f64>,
    /// 做市商公允锚（每品种）：最近一次成交的噪声前价格——成交噪声把现价推离锚后，
    /// 做市商买卖挂单中心半回归锚位（噪声偏移被逐步调节回来）
    #[serde(default)]
    pub fair_price: Vec<f64>,
    /// tick 级限速基准（2026-12-05 撮合层限速）：本 tick 开盘价——成交价相对它最多
    /// ±TICK_MOVE_CAP（match_commodity 限带 + enforce_tick_speed 兜底夹取）。
    /// 每 tick 由 tick() 开头覆盖，持久化值无意义（serde default 兼容旧档，
    /// Engine::new 加载时按当前 prices 重置对齐）
    #[serde(default)]
    pub tick_open_price: Vec<f64>,
    /// 三向现金流账本（专项 I 收入结构再平衡，2026-12-04）：trader id → 当期累计。
    /// 月末交割日汇总进 flow_history（再平衡器输入）后清零
    #[serde(default)]
    pub flows: HashMap<String, TraderFlow>,
    /// 三向分解月度历史（最多保留 12 期：前端经济脉搏与长跑诊断共用）
    #[serde(default)]
    pub flow_history: Vec<FlowPeriod>,
    /// 收入再平衡费率调节（三向分解驱动，独立于稳定性 STABILITY 通道与事件 fee_delta）：
    /// 磨损主导时交易所降费减负（负值），盈利恢复后归零
    #[serde(default)]
    pub rebalance_fee_delta: f64,
    /// 收入再平衡利率减免（pp，≥0）：磨损主导时同步下调贷款月息，磨损构成里
    /// 利息占比逐月上升（杠杆加深），费率通道无法覆盖
    #[serde(default)]
    pub rebalance_rate_discount: f64,
    /// 做市商 B（趋势跟随者）库存（每品种，多头正向/空头负向）：与 A 独立记账，
    /// 月末与 A 同口径折半
    #[serde(default)]
    pub maker_b_inventory: Vec<f64>,
    /// 做市商 B 每品种上次顺势推进的全局 tick 序号（冷却判定，seq 口径）
    #[serde(default)]
    pub maker_b_last_push: Vec<i64>,
    /// 做市商 C（相位漂移执行者）库存（每品种，多头正向/空头负向）：市价吃单的
    /// 积压台账，月末与 A/B 同口径折半
    #[serde(default)]
    pub maker_c_inventory: Vec<f64>,
}

/// 三向现金流分解（专项 I）：把每个交易者 30 天结算周期的净现金流按来源拆为三项，
/// 用于诊断"盈利来源是否适配事件驱动 + 网格 + 指标体系"与"消费/补贴平衡"。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct TraderFlow {
    /// 市场净流：已实现盈亏 − 手续费 − 融资利息 − 交割费（磨损为负贡献）
    pub trading: f64,
    /// 消费支出（正数 = 支出）：日常消耗 + 情绪消费 + 物业费 + 房租 + 雇主包吃/工资支出
    pub consumption: f64,
    /// 转移收入（正数 = 收入）：固定补贴 + 住房补贴 + 保洁日薪 + 保姆工资收入
    pub subsidy: f64,
}

/// 三向分解的月度汇总（close_flow_period 落档）
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct FlowPeriod {
    /// 汇总所属月份（与 last_settlement.month 同口径）
    pub month: i32,
    pub trading: f64,
    pub consumption: f64,
    pub subsidy: f64,
    /// 磨损合计（手续费 + 融资利息 + 交割费）：再平衡器"磨损主导"判定的输入
    pub wear: f64,
    /// 磨损构成（专项 I 观测项）：交易手续费部分——降费通道唯一可作用项
    #[serde(default)]
    pub wear_fee: f64,
    /// 磨损构成：融资利息部分
    #[serde(default)]
    pub wear_interest: f64,
    /// 磨损构成：交割手续费部分
    #[serde(default)]
    pub wear_delivery: f64,
}

/// 行情计划：做市商"调节大手"的任务单（2026-12-04 成交驱动定稿，2026-12-05 渐进治理）。
/// target = base_price × (1 + Σ 活跃事件 impact×coef)（base 锚定，回归计划 target=base）；
/// **价格由成交驱动**：玩家/AI 吃掉做市商引导单 → 成交价即最新价；
/// 价格穿越 target（或到达 0.1% 阈值）即任务完成、计划清空。
/// 渐进语义：ticks_left 每 tick 递减一步，引导价 = start→target 匀速路径上的当前进度点
///（refresh_maker_quotes 路径插值消费）——事件目标点位一步步达成，不再一步定格。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PricePlan {
    pub target: f64,
    pub start: f64,
    pub ticks_left: i32,
    /// 计划总步数（渐进治理新增，serde default 兼容旧档：旧档 total=0 时
    /// 消费侧回退 ticks_left 口径，下次 rebuild 重建后恢复完整路径语义）
    #[serde(default)]
    pub total: i32,
}

fn default_event_bias() -> f64 { 1.0 }
fn default_event_bias_stage() -> String { "double".into() }

/// 持仓：qty 带符号，正数=多头、负数=空头，avg_cost=开仓价（多空通用）。
/// 浮动/已实现盈亏统一用 (price - avg_cost) * qty，净值用 qty * price。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Position { pub commodity: String, pub qty: f64, pub avg_cost: f64, pub opened_day: i32 }

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Holding { pub commodity: String, pub qty: f64 }

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Diary {
    pub day: i32, pub cash: f64, pub net_worth: f64, pub day_return: f64,
    pub total_pnl: f64, pub debt: f64, pub sentiment: f64, pub house_level: i32,
    pub trades: i32, pub consumed: f64, pub text: String,
}

/// 一笔持仓操作记录：开仓/加仓/平仓/交割，平仓条带已实现盈亏。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TradeLog {
    pub day: i32,
    pub tick: i32,
    pub side: String,   // buy / sell
    /// open/add/close/partial/deliver 为多头；openShort/addShort/closeShort/shortPartial 为空头
    pub action: String,
    pub commodity: String,
    pub qty: f64,
    pub price: f64,
    /// 已实现盈亏，仅平仓/交割有效；开仓为 0
    #[serde(default)]
    pub pnl: f64,
    /// 触发原因：手动/止盈/止损/交割/自救等
    #[serde(default)]
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TraderState {
    pub id: String,
    pub player_id: PlayerId,
    pub name: String,
    pub persona: String,
    pub cash: f64,
    pub positions: Vec<Position>,
    pub inventory: Vec<Holding>,
    pub house_level: i32,
    pub sentiment: f64,
    pub net_worth: f64,
    pub last_net_worth: f64,
    pub day_return: f64,
    pub shortage: bool,
    pub shortage_days: i32,
    pub today_consumed: f64,
    pub home: Point,
    /// 存档内建房点索引（TownMap.slots），-1/缺省表示尚未分配
    #[serde(default = "minus_one")]
    pub home_slot: i32,
    /// 是否为真人玩家（加入游戏的第 9 位交易员）。玩家自己下单，AI 不代劳。
    #[serde(default)]
    pub is_player: bool,
    /// 次日交易策略（现货 + 期货），日终生成、次日开盘执行
    #[serde(default)]
    pub next_plan: Option<DayPlan>,
    /// 最近一次 AI 策略覆盖的交易日，防止同一天重复执行
    #[serde(default = "minus_one")]
    pub ai_plan_day: i32,
    pub total_pnl: f64,
    pub trade_count: i64,
    pub last_action: String,
    pub deliveries: i32,
    pub last_delivery_pnl: f64,
    pub debt: f64,
    pub interest_accrued: f64,
    pub margin_calls: i32,
    pub last_margin_call_day: i32,
    pub bankruptcies: i32,
    pub insolvent_days: i32,
    pub loss_streak: i32,
    pub pause_until_day: i32,
    pub talk_day: i32,
    pub talk_count: i32,
    pub diaries: Vec<Diary>,
    /// 历史持仓操作（最近 200 条），serde default 以兼容旧存档
    #[serde(default)]
    pub trades: Vec<TradeLog>,
    pub peer_debt: f64,
    pub peer_receivable: f64,
    pub last_upgrade_day: i32,
    pub homeless_days: i32,
    pub nanny_id: Option<String>,
    pub nanny_of: Option<String>,
    pub nanny_salary: f64,
    pub nanny_days: i32,
    pub nanny_raise_day: i32,
    pub renting: bool,
    pub rent_monthly: f64,
    pub rent_due_day: i32,
    /// 开局设置里改写后的人设（名字/风格/性格/语气 + 基础人设的数值参数）。
    /// 旧存档缺省为 None，此时按 persona id 回退到 market-data.json 的规则人设。
    #[serde(default)]
    pub persona_def: Option<crate::game_data::TraderPersona>,
    /// 实物交割锁定台账（U1）：品种 → { 接货日, 结算价 }，随存档持久化重启不丢
    #[serde(default)]
    pub delivery_locks: HashMap<String, DeliveryLock>,
}

/// 开局设置里的一位交易员。base 决定风控参数、偏好品种与图标（规则人设 id），
/// 其余四项可自由改写，改写后的结果随存档保存并进入大模型提示词。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TraderSpec {
    #[serde(default)]
    pub base: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub style: String,
    #[serde(default)]
    pub desc: String,
    #[serde(default)]
    pub voice: String,
}

impl Default for TraderSpec {
    fn default() -> Self { TraderSpec { base: "trend".into(), name: String::new(), style: String::new(), desc: String::new(), voice: String::new() } }
}

/// 开局设置：交易员名单 + 是否已完成开局向导 + 双补贴发放时限。
/// 随 WorldState 存档（每个存档记住自己的阵容）；旧存档缺省 done=false，
/// 前端据此在首次进入时弹出开局向导。
/// 缺陷 12：双时限改为 Option——None = 前端未提交（RUNNING 态沿用存档现值并跳过锁定比较，
/// 不再被 serde default=1 伪造成"提交了 1"触发 409）；存档内始终落具体值（Some）。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GameSetup {
    #[serde(default)]
    pub done: bool,
    #[serde(default)]
    pub traders: Vec<TraderSpec>,
    /// 固定补贴（210 元/天）发放时限，单位：合约月，∈ [1,12]，默认 1（5.16-1）；None = 未提交
    #[serde(default)]
    pub subsidy_months: Option<i32>,
    /// 房级住房补贴发放时限，单位：合约月，∈ [1,12]，默认 1；与固定补贴互不联动（5.16-1）；None = 未提交
    #[serde(default)]
    pub housing_subsidy_months: Option<i32>,
}

impl GameSetup {
    /// 运行期生效值：未提交/旧档缺失时按默认 1 个月（5.16-1）
    pub fn subsidy_months_or_default(&self) -> i32 { self.subsidy_months.unwrap_or(1) }
    pub fn housing_subsidy_months_or_default(&self) -> i32 { self.housing_subsidy_months.unwrap_or(1) }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotTrader {
    pub player_id: PlayerId, pub name: String, pub cash: f64, pub net_worth: f64,
    pub sentiment: f64, pub house_level: i32, pub shortage: bool, pub debt: f64,
    pub homeless: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MarketSnapshot {
    pub seq: i64, pub day: i32, pub tick: i32, pub index: f64, pub prices: Vec<f64>,
    /// 基差、阶段、天气、利率：回放时用于还原行情面板（旧存档缺省为空/默认值）
    #[serde(default)]
    pub basis: Vec<f64>,
    #[serde(default)]
    pub phase: String,
    #[serde(default)]
    pub weather: String,
    #[serde(default)]
    pub rate: f64,
    pub traders: Vec<SnapshotTrader>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventLog {
    pub seq: i64, pub day: i32, pub kind: String, pub title: String,
    pub description: String, pub targets: Vec<EventTargetState>, pub sentiment: f64,
    pub duration_days: f64, pub risk_delta: Option<f64>, pub fee_delta: Option<f64>,
    pub emoji: String, pub color: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub id: String,
    pub speaker: String,
    pub speaker_name: String,
    pub text: String,
    pub day: i32,
    pub kind: String, // chat / diary / system
    pub created_at: i64,
    /// 对话对象（交易员 id）。空串表示自言自语/手动点评。
    #[serde(default)]
    pub target: String,
    /// 对话对象的显示名
    #[serde(default)]
    pub target_name: String,
    /// 回复的消息 id，用于把一问一答串成对话
    #[serde(default)]
    pub reply_to: String,
    /// 这场对话的动机（还钱 / 请教 / 抱怨生活等），由引擎给出、大模型可参考
    #[serde(default)]
    pub motive: String,
}

/// SSE 移动指令（town_json_scene）：即发即弃，不落库不持久化。
/// target 为听话者 home（后端权威兜底坐标），前端本地 A* 寻路走到其周围空位（Q1 方案 B：仅下发目标点，
/// path 字段保留可选定义但本期不填）；seq 为后端自增序号，为后续"强覆盖"策略预留判据，本期前端仅记录不比较。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MoveCommand {
    pub r#type: String, // "move"
    pub role_id: String,
    pub target_id: String,
    pub target: Point,
    pub seq: u64,
    pub chat_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorldState {
    pub market: MarketState,
    pub traders: Vec<TraderState>, // 按 persona 顺序排列
    pub snapshots: Vec<MarketSnapshot>,
    pub events: Vec<EventLog>,
    pub chats: Vec<ChatMessage>,
    pub paused: bool,
    pub speed: f64,
    /// 小镇地图坐标（树/水域/瀑布/道具/预计算建房点）。旧存档缺省，启动时自动补齐。
    #[serde(default)]
    pub town: TownMap,
    /// 开局设置（交易员名单 / 是否已完成向导 / 双补贴时限）。旧存档缺省，Engine::new 会按现有交易员补齐名单。
    #[serde(default)]
    pub setup: GameSetup,
    /// 存档状态机（5.17）：configuring（配置中，引擎暂停）/ ready（就绪，等待开始）/ running（游戏中）。
    /// 旧存档缺省为空串，加载入口按 setup.done 映射（true→running、false→configuring）。
    #[serde(default)]
    pub run_state: String,
    /// 问题2归因：llmSkipped 此前只是建档请求级字段，不随档落盘——llmSkipped 档的 LlmClient
    /// 仍持默认配置（features 全开），dialog 等任务照常派发并请求默认地址 → 连续失败熔断
    /// → llm_stalled 自动暂停。落档后引擎各派发点据此走纯规则版，不派发任何 LLM 任务。
    /// 旧档缺省 false（行为不变）；运行中保存有效 LLM 配置即解除（热生效）。
    #[serde(default)]
    pub llm_skipped: bool,
}
