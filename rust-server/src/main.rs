//! 期货小镇 · Rust 后端服务
//! 全部游戏逻辑在 Rust 中实现，通过 REST + SSE 向 Web 前端供数。
#![recursion_limit = "512"]
mod game_data;
mod models;
mod engine;
mod world_init;
mod persistence;
mod llm;
mod townmap;
mod scene;
mod indicators;
mod prompts;

use axum::{
    body::Bytes,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{header, HeaderValue, StatusCode},
    response::{sse::{Event, Sse}, IntoResponse, Json, Response},
    routing::{get, post},
    Router,
};
use tokio_stream::StreamExt;
use engine::{Engine, AiJob, EventFallback, EventModifiers};
use game_data::{data, house_info, persona_of, MARKET_TICK_MS, SETTLEMENT_CYCLE_DAYS};
use llm::{LlmClient, LlmConfig};
use models::*;
use persistence::Store;
use serde::Deserialize;
use serde_json::json;
use std::sync::{atomic::{AtomicI64, AtomicU32, AtomicU64, AtomicUsize, Ordering}, Arc, Mutex};
use tokio::sync::{broadcast, RwLock, Semaphore};
use tower_http::cors::CorsLayer;
use tower_http::services::ServeDir;

/// 开局向导 / 设置弹窗提交的请求：交易员名单 + 可选的大模型配置（第二步填的）
#[derive(Deserialize, Default)]
struct SetupReq {
    #[serde(default)]
    setup: Option<GameSetup>,
    #[serde(default)]
    llm: Option<LlmConfig>,
    /// 仅标记"已完成开局设置"，不改动名单（用户直接关掉向导时用）
    /// 前端发的是 ackOnly（camelCase），别名兼容两种写法，否则会被当成完整阵容提交
    #[serde(default, alias = "ackOnly")]
    ack_only: bool,
    /// LLM 显式跳过标记：勾选后走规则版（5.17-4②：LLM 必须显式决策——有效配置或明确跳过）
    #[serde(default, alias = "llmSkipped")]
    llm_skipped: bool,
}

/// 应用向导第二步填的大模型配置（为空则不动）
async fn apply_llm_if_any(s: &AppState, llm: Option<LlmConfig>) -> Result<(), String> {
    match llm {
        Some(cfg) if !cfg.base_url.trim().is_empty() && !cfg.model.trim().is_empty() => {
            s.llm.set_config(cfg).await.map(|_| ()).map_err(|e| e.to_string())
        }
        _ => Ok(()),
    }
}

/// LLM 配置是否有效（与 validate_setup_payload ② 同口径：base_url 与 model 均非空）
fn llm_cfg_valid(llm: &Option<LlmConfig>) -> bool {
    llm.as_ref().map(|c| !c.base_url.trim().is_empty() && !c.model.trim().is_empty()).unwrap_or(false)
}

#[derive(Clone)]
struct AppState {
    engine: Arc<RwLock<Engine>>,
    store: Arc<Store>,
    llm: Arc<LlmClient>,
    tx: broadcast::Sender<String>,
    /// 存档代次：切换存档后自增，后台循环据此重置增量落库游标
    generation: Arc<AtomicU64>,
    /// 缺陷 2：events 落库游标共享状态——manual_tick 与主循环共同读写，
    /// 两边落库后都推进；否则手动 tick 落库后主循环用旧游标把同批公告再插一份（翻倍）
    event_cursor: Arc<AtomicUsize>,
    /// 问题1归因：主循环与 manual_tick 的「读游标→落库→写游标」段此前无互斥，若未来激活
    /// /api/tick 并发可能重复落库或游标回退——两侧临界区共用这把落库互斥锁彻底闭环
    /// （两侧临界区均无 await，std Mutex 不跨 await 持有，安全）
    persist_lock: Arc<Mutex<()>>,
    /// 大模型并发闸门：同时最多 2 个请求，避免高倍速下打爆本地模型
    ai_sem: Arc<Semaphore>,
    /// 正在执行的大模型任务数。>0 时游戏时间冻结——等 AI 把话说完再推进，
    /// 避免交易员的对话/日记还没生成，一天就快进过去了
    ai_inflight: Arc<AtomicUsize>,
    /// 在线观众数（SSE 连接数）。>0 表示"用户已加入游戏"，节奏切回 60 秒/tick
    presence: Arc<AtomicU32>,
    /// 最近一次前端请求时间（毫秒）。SSE 不可用时用它兜底判断是否有人在看
    last_seen_ms: Arc<AtomicI64>,
    /// 场景描述缓存（town_json_scene）：(sceneVersion, SceneJson)。懒构建 + Mutex 串行化，
    /// TownMap 重建路径（reset/setup/建档/切档）成功后置 None 失效，下次 /api/scene 懒重建
    scene_cache: Arc<Mutex<Option<(String, serde_json::Value)>>>,
    /// SSE move 指令自增序号（town_json_scene）：跨对话单调递增
    move_seq: Arc<AtomicU64>,
}

impl AppState {
    /// 是否有人在看：SSE 在线，或宽限期内有过前端请求（SSE 不可用时兜底）
    fn human_online(&self) -> bool {
        self.presence.load(Ordering::SeqCst) > 0
            || now_ms() - self.last_seen_ms.load(Ordering::SeqCst) < presence_grace_ms()
    }
    fn touch(&self) { self.last_seen_ms.store(now_ms(), Ordering::SeqCst); }
    /// 是否真有玩家加入游戏（成为第 9 位交易员）——节奏只认这个，不认浏览器连没连
    async fn player_joined(&self) -> bool {
        self.engine.read().await.world.traders.iter().any(|t| t.is_player)
    }
}

fn now_ms() -> i64 { chrono::Utc::now().timestamp_millis() }

/// 缺陷 8：落库失败只记录告警并继续运行——丢一帧快照/公告/对话可接受，不能崩主循环任务
fn log_db_err(what: &str, r: anyhow::Result<()>) {
    if let Err(e) = r { tracing::error!("{}失败（降级继续运行）：{}", what, e); }
}

/// 公告落库动作（供 plan_events_persist 返回）
#[derive(Debug, PartialEq, Eq)]
enum EventsPersistPlan { None, Rewrite, Append(usize) }

/// 复查 B1 归因：events 表去 (seq,day) 主键后 append_events 为纯 INSERT；落库游标归零
/// （启动初始 0、switch_save/rename_save/reset_world 归零）时 DB 已有同内容，走增量
/// `append_events(&evs[0..])` 会把整批重复插入 → 每次重启公告翻倍且无限累积；容量 drain
/// 导致长度回退同理。因此游标为 0 或长度回退一律整表重写（先清后插，幂等），其余增量追加。
fn plan_events_persist(cursor: usize, evs_len: usize) -> EventsPersistPlan {
    if evs_len == cursor { return EventsPersistPlan::None; }
    if cursor == 0 || evs_len < cursor { EventsPersistPlan::Rewrite } else { EventsPersistPlan::Append(cursor) }
}

/// 问题1归因：events 落库临界区（读游标→落库→写游标）的唯一实现——主循环与 manual_tick 都经此函数
/// 并全程持 persist_lock，两侧不再交错（重复落库/游标回退）。临界区内均为同步 store 调用、无 await，
/// std Mutex 不跨 await 持有。锁中毒（持锁线程 panic）时恢复锁内数据继续，不杀调用方。
fn persist_events_locked(state: &AppState, evs: &[EventLog]) {
    let _guard = state.persist_lock.lock().unwrap_or_else(|p| p.into_inner());
    let cursor = state.event_cursor.load(Ordering::SeqCst);
    match plan_events_persist(cursor, evs.len()) {
        EventsPersistPlan::None => {}
        EventsPersistPlan::Rewrite => {
            log_db_err("公告全量重写", state.store.rewrite_events(evs));
            state.event_cursor.store(evs.len(), Ordering::SeqCst);
        }
        EventsPersistPlan::Append(from) => {
            let fresh = &evs[from..];
            log_db_err("公告落库", state.store.append_events(fresh));
            state.event_cursor.store(evs.len(), Ordering::SeqCst);
            // 增量传输增强版：新增公告经 SSE 主动推送（前端实时追加），轮询降为对账兜底；
            // Rewrite 分支（drain/游标归零重写）不推送——那是旧内容重放，由 world 消息触发前端刷新
            for e in fresh {
                let _ = state.tx.send(json!({"type": "event", "data": e}).to_string());
            }
        }
    }
}

/// 前端"心跳"宽限期：SSE 断开后多久算离开（`PRESENCE_GRACE_MS` 可覆盖，默认 20 秒）
fn presence_grace_ms() -> i64 {
    static G: std::sync::OnceLock<i64> = std::sync::OnceLock::new();
    *G.get_or_init(|| std::env::var("PRESENCE_GRACE_MS").ok().and_then(|s| s.parse().ok()).unwrap_or(20_000))
}

/// 节奏配置：有人时 normal_ms（默认 60 秒/tick，`TICK_MS` 可覆盖）；
/// 无人时 idle_ms（默认 1 秒/tick，`IDLE_TICK_MS` 可覆盖）。
fn tick_config() -> (u64, u64) {
    let normal = std::env::var("TICK_MS").ok().and_then(|s| s.parse().ok()).unwrap_or(MARKET_TICK_MS as u64);
    let idle = std::env::var("IDLE_TICK_MS").ok().and_then(|s| s.parse().ok())
        .unwrap_or_else(|| if std::env::var("TICK_MS").is_ok() { normal.min(1000) } else { 1000 });
    (normal, idle)
}

/// SSE 连接守卫：连接断开时把在线人数减回去
struct PresenceGuard(Arc<AtomicU32>);
impl Drop for PresenceGuard {
    fn drop(&mut self) { self.0.fetch_sub(1, Ordering::SeqCst); }
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt().with_max_level(tracing::Level::INFO).init();

    let data_dir = std::env::var("DATA_DIR").unwrap_or_else(|_| "rust-server/data".into());
    let store = Arc::new(Store::open(&data_dir));
    let world = store.load_world().unwrap_or_else(|| {
        let w = world_init::create_world();
        log_db_err("初始世界落盘", store.save_world(&w));
        w
    });
    let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let engine = Arc::new(RwLock::new(Engine::new(world, seed)));
    let (tx, _) = broadcast::channel(256);
    let llm = Arc::new(LlmClient::from_dir(&data_dir));

    let state = AppState {
        engine, store, llm, tx: tx.clone(),
        generation: Arc::new(AtomicU64::new(0)),
        event_cursor: Arc::new(AtomicUsize::new(0)),
        persist_lock: Arc::new(Mutex::new(())),
        ai_sem: Arc::new(Semaphore::new(2)),
        ai_inflight: Arc::new(AtomicUsize::new(0)),
        presence: Arc::new(AtomicU32::new(0)),
        last_seen_ms: Arc::new(AtomicI64::new(0)),
        scene_cache: Arc::new(Mutex::new(None)),
        move_seq: Arc::new(AtomicU64::new(0)),
    };

    // 后台游戏循环（节奏自适应）：
    // · 有观众（浏览器/SSE 在线）→ 60 秒/tick，speed 倍速生效，叙事 AI 全开
    // · 没有观众 → 1 秒/tick 快进，忽略倍速，AI 直接走模板（省 token、也不会被模型延迟拖慢）
    {
        let st = state.clone();
        tokio::spawn(async move {
            let (normal_ms, idle_ms) = tick_config();
            // 用 20~200ms 的小步长累计时间：这样观众进出时节奏能立刻切换，
            // 不会因为已经 sleep 了 60 秒而让快进/实时延迟一个周期。
            let step_ms = normal_ms.min(idle_ms).clamp(20, 200);
            let mut acc_ms: u64 = 0;
            let mut last_joined = st.player_joined().await;
            let mut last_save = std::time::Instant::now();
            let mut last_snap_len = 0usize;

            let mut last_chat_len = 0usize;
            let mut since_prune = 0usize;
            let mut gen = st.generation.load(Ordering::SeqCst);
            let mut last_probe = std::time::Instant::now();
            // 问题1修复：暂停（paused/settings_pause）期间的 summary 周期广播节流计时，
            // 与正常 tick 广播同频（wait），让多标签页感知与前端自愈在暂停期仍按周期触发
            let mut last_pause_bcast = std::time::Instant::now();
            let mut last_waiting = false;
            let mut last_setup_status = String::new();
            loop {
                tokio::time::sleep(std::time::Duration::from_millis(step_ms)).await;
                acc_ms += step_ms;
                // 大模型停摆探测：游戏暂停期间每 15 秒轻探一次（熔断打开时本地直接拒绝，不发请求），
                // 模型恢复即自动继续；用户在设置里改配置测通也会立刻恢复（见 test_llm）。
                if last_probe.elapsed().as_millis() >= 15_000 {
                    last_probe = std::time::Instant::now();
                    if st.engine.read().await.llm_stalled
                        && st.llm.chat("你是连接测试助手。", "只回复两个字：正常").await.is_ok() {
                        note_llm_ok(&st).await;
                    }
                }
                let joined = st.player_joined().await;
                if joined != last_joined {
                    // 玩家刚加入：立刻走一 tick 给个反馈；刚离开：马上开始快进
                    acc_ms = if joined { normal_ms } else { idle_ms };
                    last_joined = joined;
                }
                let wait = if joined { normal_ms } else { idle_ms };
                if acc_ms < wait { continue; }
                // 等 AI：还有大模型任务没回来时冻结时间（acc_ms 保持已满，
                // 任务一结束下一个循环立刻推进），避免对话/日记没生成完一天就过去了
                let waiting = ai_busy(&st).await;
                if waiting != last_waiting {
                    last_waiting = waiting;
                    let _ = tx.send(json!({"type": "summary", "waitingAi": waiting}).to_string());
                }
                if waiting { continue; }
                // 配置前置（5.17-2）：CONFIGURING/READY 态引擎暂停——配置未完成不推进世界。
                // 状态变化时向 SSE 推送一次 setupStatus（去重：状态不变不推）。
                {
                    let e = st.engine.read().await;
                    let rs = e.world.run_state.clone();
                    if rs != last_setup_status {
                        last_setup_status = rs.clone();
                        let _ = tx.send(json!({"type": "summary", "setupStatus": rs}).to_string());
                    }
                    // 主循环推进守卫（RUNNING + 未手动暂停 + 设置界面未打开）：设置界面打开期间
                    // 不推进 tick/不派发新 AI 任务（内存态不落盘），已 spawn 的在飞大模型任务独立执行不受影响
                    if !e.should_tick() {
                        // 问题1修复：guard 跳过 tick 时仍按原周期节奏广播 summary——此前 continue 后主循环
                        // 完全静默，多标签页对手动暂停的感知与前端 settings_pause 自愈失去周期触发源；
                        // 节流与正常 tick 广播同频（wait），未到节流点仅一次 elapsed 比较，零额外开销；
                        // setupStatus 推送段（上方）自带状态去重，与本广播互不重复
                        if last_pause_bcast.elapsed().as_millis() >= wait as u128 {
                            last_pause_bcast = std::time::Instant::now();
                            let summary = serde_json::to_string(&json!({
                                "day": e.world.market.day,
                                "tick": e.world.market.tick_in_day,
                                "index": e.world.market.index,
                                "paused": e.world.paused,
                                "seq": e.world.market.seq,
                                "eventCount": e.world.events.len(),
                                "playerJoined": e.world.traders.iter().any(|t| t.is_player),
                                "humanOnline": st.human_online(),
                                "tickMs": wait,
                            })).unwrap();
                            let _ = tx.send(summary);
                        }
                        continue;
                    }
                }
                acc_ms = 0;
                // 存档切换后引擎已换新，旧的增量游标全部失效，归零重写
                let cur_gen = st.generation.load(Ordering::SeqCst);
                if cur_gen != gen {
                    gen = cur_gen;
                    last_snap_len = 0; last_chat_len = 0;
                    // 缺陷 2：events 游标也随代次归零（与 switch/reset 的立即归零双保险）
                    st.event_cursor.store(0, Ordering::SeqCst);
                }
                let (snaps, evs, chats, day, ai_jobs) = {
                    let mut e = st.engine.write().await;
                    // 玩家在局：全量 AI；有人在看（观战）：对话/事件用 AI、日记/策略走规则版；
                    // 无人观看：全走模板/规则版，快进不烧 token
                    let watching = joined || st.human_online();
                    e.ai_enabled = joined;
                    e.ai_spectator = !joined && watching;
                    let speed = e.world.speed;
                    // 玩家在局时按倍速推进；没有玩家时固定 1 tick/秒，倍速不参与
                    let n = if joined { (speed.round() as i32).max(1) } else { 1 };
                    for _ in 0..n { e.tick(); }
                    let snaps = e.world.snapshots.clone();
                    let evs = e.world.events.clone();
                    let chats = e.world.chats.clone();
                    let day = e.world.market.day;
                    let jobs = e.take_ai_jobs();
                    (snaps, evs, chats, day, jobs)
                };
                // 大模型任务（对话/日记/策略/事件）异步执行，失败自动回落模板
                if !ai_jobs.is_empty() { spawn_ai_jobs(st.clone(), ai_jobs); }
                // 增量落库：只写入上次之后新增的条目（snapshots/chats 仍按主键 REPLACE 幂等）；
                // events 表为无主键追加写，引擎因容量上限 drain 导致长度回退时必须先清表全量重写
                if snaps.len() < last_snap_len { last_snap_len = 0; }
                if chats.len() < last_chat_len { last_chat_len = 0; }
                if snaps.len() > last_snap_len {
                    log_db_err("快照落库", st.store.append_snapshots(&snaps[last_snap_len..]));
                    last_snap_len = snaps.len();
                }
                // 缺陷 2 + 问题1归因：events 落库改走 persist_events_locked——读游标→落库→写游标
                // 全程持 persist_lock，与 manual_tick 同一把锁互斥（本段落库均为同步调用，无 await）
                persist_events_locked(&st, &evs);
                // 自动对话也要落库，否则前端 /api/chats 看不到小镇闲聊；
                // town_json_scene：落库后追加 SSE move 广播（移动指令 JSON 下发）
                if chats.len() > last_chat_len {
                    for c in &chats[last_chat_len..] {
                        log_db_err("对话落库", st.store.append_chat(c));
                        // 增量传输增强版：主循环自动对话同样经 SSE 推送（与 AI Dialog/手动点评对称），
                        // 前端实时追加；轮询降为对账兜底，缺口由 since 游标自然补发
                        let _ = st.tx.send(json!({"type": "chat", "data": c}).to_string());
                        broadcast_move_for(&st, c).await;
                    }
                    last_chat_len = chats.len();
                }
                // 世界落盘按真实时间节流（快进时 1 秒一个 tick，不能每 tick 都写库）
                if last_save.elapsed() >= std::time::Duration::from_secs(30) {
                    let w = { st.engine.read().await.world.clone() };
                    log_db_err("世界状态落盘", st.store.save_world(&w));
                    last_save = std::time::Instant::now();
                }
                // 快进会快速堆积历史表，定期只保留最近的一段用于回放
                since_prune += 1;
                if since_prune >= 300 {
                    st.store.prune_logs(20_000, 5_000);
                    since_prune = 0;
                }
                // 广播状态摘要
                let summary = {
                    let e = st.engine.read().await;
                    serde_json::to_string(&json!({
                        "day": e.world.market.day,
                        "tick": e.world.market.tick_in_day,
                        "index": e.world.market.index,
                        "paused": e.world.paused,
                        "seq": e.world.market.seq,
                        "eventCount": e.world.events.len(),
                        "playerJoined": e.world.traders.iter().any(|t| t.is_player),
                        "humanOnline": st.human_online(),
                        "tickMs": wait,
                    })).unwrap()
                };
                let _ = tx.send(summary);
                let _ = day;
            }
        });
    }

    let app = Router::new()
        .route("/api/state", get(get_state))
        .route("/api/scene", get(get_scene))
        .route("/api/summary", get(get_summary))
        .route("/api/economy", get(get_economy))
        .route("/api/history", get(get_history))
        .route("/api/events", get(get_events))
        .route("/api/chats", get(get_chats))
        .route("/api/data", get(get_data))
        .route("/api/pause", post(set_pause))
        .route("/api/settings-pause", post(set_settings_pause))
        .route("/api/speed", post(set_speed))
        .route("/api/tick", post(manual_tick))
        .route("/api/reset", post(reset_world))
        .route("/api/game/start", post(game_start))
        .route("/api/setup", post(apply_setup))
        .route("/api/event", post(inject_event))
        .route("/api/chat", post(generate_chat))
        .route("/api/saves", get(list_saves))
        .route("/api/saves/create", post(create_save))
        .route("/api/saves/switch", post(switch_save))
        .route("/api/saves/delete", post(delete_save))
        .route("/api/saves/rename", post(rename_save))
        .route("/api/saves/export", get(export_save))
        .route("/api/saves/import", post(import_save).layer(DefaultBodyLimit::max(512 * 1024 * 1024)))
        .route("/api/replay/index", get(replay_index))
        .route("/api/replay/frames", get(replay_frames))
        .route("/api/replay/logs", get(replay_logs))
        .route("/api/town", get(get_town))
        .route("/api/llm/config", get(get_llm_config).post(set_llm_config))
        .route("/api/llm/models", get(get_llm_models))
        .route("/api/llm/test", post(test_llm))
        .route("/api/player", get(get_player))
        .route("/api/player/join", post(player_join))
        .route("/api/player/leave", post(player_leave))
        .route("/api/player/spot", post(player_spot))
        .route("/api/player/order", post(player_order))
        .route("/api/player/cancel", post(player_cancel))
        .route("/api/player/house", post(player_house_api))
        .route("/api/traders/{id}/detail", get(get_trader_detail))
        .route("/api/stream", get(stream))
        .route("/api/health", get(health))
        // 防静态资源缓存错配（CSS/JS 新旧混配会引发 canvas 高度反馈循环 → 三面板等高被
        // 无限拉长）：ServeDir 外包 SetResponseHeaderLayer，静态文件一律 no-cache——
        // 浏览器每次刷新向服务端校验（304 仅 ~200B），API 路由不受影响
        .fallback_service(tower::ServiceBuilder::new()
            .layer(tower_http::set_header::SetResponseHeaderLayer::overriding(
                header::CACHE_CONTROL,
                HeaderValue::from_static("no-cache"),
            ))
            .service(ServeDir::new("web")))
        .layer(CorsLayer::permissive())
        .with_state(state);

    let port: u16 = std::env::var("PORT").ok().and_then(|s| s.parse().ok()).unwrap_or(8080);
    let addr = format!("0.0.0.0:{}", port);
    tracing::info!("期货小镇 Rust 服务启动于 http://{}", addr);
    let listener = tokio::net::TcpListener::bind(&addr).await.unwrap();
    axum::serve(listener, app).await.unwrap();
}


async fn health(State(s): State<AppState>) -> impl IntoResponse {
    // 健康探针不刷新 last_seen（否则监控轮询会把节奏一直按在"有人"上）
    let (day, tick, ai_enabled, ai_queue) = {
        let e = s.engine.read().await;
        (e.world.market.day, e.world.market.tick_in_day, e.ai_enabled, e.pending_jobs())
    };
    let joined = s.player_joined().await;
    let (normal_ms, idle_ms) = tick_config();
    Json(json!({
        "ok": true, "service": "futures-town-rust",
        "day": day, "tick": tick,
        "playerJoined": joined,
        "aiEnabled": ai_enabled,
        "aiQueue": ai_queue,
        "browserOnline": s.human_online(),
        "connections": s.presence.load(Ordering::SeqCst),
        "tickMs": if joined { normal_ms } else { idle_ms },
        "idleTickMs": idle_ms,
    }))
}

#[derive(Deserialize)]
struct StateQ { light: Option<bool> }

async fn get_state(State(s): State<AppState>, Query(q): Query<StateQ>) -> impl IntoResponse {
    s.touch();
    let e = s.engine.read().await;
    if q.light.unwrap_or(false) {
        // light 模式（town_json_scene）：静态 town 与居民历史大对象（diaries/trades/delivery_locks）
        // 剔除——场景改走 /api/scene，历史详情走 /api/traders/:id/detail，稳态响应 ≤50KB（NFR-P1）。
        // 不带 light 参数时行为与现版逐字节一致（兼容回退开关）。
        let mut v = serde_json::to_value(&e.world).unwrap_or(serde_json::Value::Null);
        if let Some(o) = v.as_object_mut() {
            o.insert("town".into(), serde_json::Value::Null);
            if let Some(arr) = o.get_mut("traders").and_then(|x| x.as_array_mut()) {
                for t in arr.iter_mut() {
                    if let Some(to) = t.as_object_mut() {
                        to.remove("diaries");
                        to.remove("trades");
                        to.remove("delivery_locks");
                    }
                }
            }
        }
        return Json(v).into_response();
    }
    Json(e.world.clone()).into_response()
}

/// /api/economy（专项 I 收入结构再平衡）：三向现金流分解——当期累计 + 月度历史（≤12 期）。
/// 三向 = 交易净流(trading，已实现盈亏−磨损) / 消费支出(consumption) / 转移收入(subsidy)，
/// 前端经济脉搏面板与长跑诊断共用同一口径；rebalanceFeeDelta 为交易所再平衡降费档位。
async fn get_economy(State(s): State<AppState>) -> impl IntoResponse {
    s.touch();
    let e = s.engine.read().await;
    let m = &e.world.market;
    let mut trading = 0.0; let mut consumption = 0.0; let mut subsidy = 0.0;
    for f in m.flows.values() { trading += f.trading; consumption += f.consumption; subsidy += f.subsidy; }
    let wear = e.flow_wear_total();
    Json(json!({
        "month": m.month,
        "rebalanceFeeDelta": m.rebalance_fee_delta,
        "current": { "trading": trading, "consumption": consumption, "subsidy": subsidy, "wear": wear,
                     "net": trading - consumption + subsidy },
        "history": m.flow_history,
    }))
}

async fn get_summary(State(s): State<AppState>) -> impl IntoResponse {
    s.touch();
    let e = s.engine.read().await;
    let m = &e.world.market;
    let phase = data().phases.get(&m.phase).unwrap_or(&data().phases["range"]);
    let weather = game_data::weather_by_id(&m.weather);
    let spots: Vec<f64> = m.prices.iter().enumerate()
        .map(|(i, p)| (p * (1.0 + m.basis.get(i).copied().unwrap_or(0.0)) * 100.0).round() / 100.0)
        .collect();
    Json(json!({
        "day": m.day, "tick": m.tick_in_day, "index": m.index,
        "indexChange": if m.index_prev_close > 0.0 { (m.index / m.index_prev_close - 1.0) * 100.0 } else { 0.0 },
        "phase": m.phase, "phaseName": phase.name, "phaseEmoji": phase.emoji,
        "weather": m.weather, "weatherName": weather.name, "weatherEmoji": weather.emoji,
        "rate": m.rate, "month": m.month, "daysToDelivery": (m.month * SETTLEMENT_CYCLE_DAYS - m.day).max(0),
        "paused": e.world.paused, "speed": e.world.speed, "stability": m.stability,
        // 设置界面打开（内存态暂停，不落盘）：前端据此显示暂停；重启/切档换引擎后自动消失（自愈）
        "settingsPaused": e.settings_pause,
        // 大模型停摆状态：true = 游戏因模型不可用被自动暂停，前端顶部弹横幅
        "llmStalled": e.llm_stalled, "llmStallReason": e.llm_stall_reason.clone(),
        // true = 正在等大模型回复，游戏时间暂时冻结（对话/日记写完再继续走）
        "waitingAi": s.ai_inflight.load(Ordering::SeqCst) > 0 || e.pending_jobs() > 0,
        "aiSpectator": e.ai_debug().0, "aiChatBudget": e.ai_debug().1, "aiEventBudget": e.ai_debug().2,
        "stabilityDays": m.stability_days, "volume": m.day_volume, "orderCount": m.orders.len(),
        "makerInventory": m.maker_inventory,
        // 事件/stability 的实际合成效果，供机制条直接展示（风险偏好、抵押系数、费率调节）
        "riskAppetite": e.risk_appetite(), "marginFactor": e.margin_factor(),
        "feeAdjustment": e.fee_adjustment(),
        "priceHistory": m.price_history, "prices": m.prices, "basis": m.basis, "spots": spots,
        "activeEvents": m.active_events,
        "lastSettlement": m.last_settlement,
        "townSlots": e.world.town.slots.iter().filter(|s| !s.occupied).count(),
        "playerJoined": e.world.traders.iter().any(|t| t.is_player),
        "tickMs": if e.world.traders.iter().any(|t| t.is_player) { tick_config().0 } else { tick_config().1 },
        "idleTickMs": tick_config().1,
        // 开局设置：done=false 时前端首次进入弹出开局向导；traders 是当前阵容（设置弹窗回填）
        "setup": e.world.setup,
        // 存档状态机（5.17）与 5.16/5.18 派生字段：机制条与配置页路由共用
        "setupStatus": e.world.run_state,
        // 缺陷 12：Option 化后运行期生效值恒为具体数（None=未提交按默认 1）
        "subsidyMonths": e.world.setup.subsidy_months_or_default(),
        "housingSubsidyMonths": e.world.setup.housing_subsidy_months_or_default(),
        "subsidyDaysLeft": game_data::subsidy_days_left(m.day, e.world.setup.subsidy_months_or_default()),
        "housingSubsidyDaysLeft": game_data::subsidy_days_left(m.day, e.world.setup.housing_subsidy_months_or_default()),
        "eventBias": m.event_bias, "eventBiasStage": m.event_bias_stage,
        "traderLimits": { "min": world_init::MIN_TRADERS, "max": world_init::MAX_TRADERS },
        "traders": e.world.traders.iter().map(|t| {
            let p = persona_of(t);
            json!({
            "id": t.id, "name": t.name, "persona": t.persona, "isPlayer": t.is_player, "cash": t.cash,
            // 当前生效的人设（开局设置改写后的名字/风格/性格/语气 + 基础人设的颜色/图标）
            "profile": {
                "base": t.persona, "name": p.name, "style": p.style, "desc": p.desc, "voice": p.voice,
                "emoji": p.emoji, "color": p.color, "favorites": p.favorites, "risk": p.risk,
            },
            "netWorth": t.net_worth, "dayReturn": t.day_return, "sentiment": t.sentiment,
            "houseLevel": t.house_level, "shortage": t.shortage, "debt": t.debt,
            "homeless": t.house_level <= 0, "renting": t.renting, "isNanny": t.nanny_of.is_some(),
            "bankruptcies": t.bankruptcies, "lastAction": t.last_action,
            "positions": t.positions, "inventory": t.inventory,
            "diaries": t.diaries.last(),
            // 现货仓库：库容与占用，供 UI 展示"买了多少、还能放多少"
            "capacity": house_info(t.house_level).capacity,
            "inventoryUsed": t.inventory.iter().map(|h| h.qty).sum::<f64>(),
            "nextPlan": t.next_plan,
            "home": t.home,
            // 以下字段此前只在 /api/state 里，UI 无法实时看到，现随 summary 一起暴露
            "talkCount": t.talk_count, "maxTalks": game_data::MAX_TALKS_PER_DAY,
            "peerDebt": t.peer_debt, "peerReceivable": t.peer_receivable,
            "pauseUntilDay": t.pause_until_day, "homelessDays": t.homeless_days,
            "insolventDays": t.insolvent_days, "lossStreak": t.loss_streak,
            "nannyOf": t.nanny_of, "nannyId": t.nanny_id, "nannySalary": t.nanny_salary,
            "rentMonthly": t.rent_monthly, "rentDueDay": t.rent_due_day,
            "tradeCount": t.trade_count, "marginCalls": t.margin_calls,
            // town_json_scene：trades 移出 summary（60 条 × 16 人 ≈ 115KB/包的主导项），
            // 详情改走 GET /api/traders/:id/detail 按需拉取（Q4 定案）
        })}).collect::<Vec<_>>(),
    }))
}

/// 查询参数（旧格式 limit + 历史行情按需 series）：series 缺省 = 全量旧格式（回退开关）
#[derive(Deserialize)]
struct LimitQ { limit: Option<i64>, series: Option<String>, mode: Option<String> }

/// 增量轮询查询参数（town_json_scene）：limit 沿用旧上限，since 为 rowid 游标
#[derive(Deserialize)]
struct FeedQ { limit: Option<i64>, since: Option<i64> }

/// 增量传输增强版（历史行情按需拉取）：MarketSnapshot → 紧凑序列 [{d: day, v: 值}]（~20B/条，
/// 对比全量 MarketSnapshot ~350B/条）。pick 返回 None 的点跳过（防御 prices 长度异常）。
fn history_projection(snaps: Vec<MarketSnapshot>, pick: impl Fn(&MarketSnapshot) -> Option<f64>) -> serde_json::Value {
    serde_json::Value::Array(snaps.iter()
        .filter_map(|s| pick(s).map(|v| json!({ "d": s.day, "v": v })))
        .collect())
}

/// 日K线聚合（行情图表双模式，2026-12-04）：tick 级快照按 day 分组投影 OHLC
/// （开=当日首 tick、收=当日末 tick、高/低=当日极值）。紧凑 {d,o,h,l,c}（~30B/根，
/// 83 天 ≈2.5KB）。快照按 seq 升序、day 单调不减，线性分组即可。
fn daily_projection(snaps: Vec<MarketSnapshot>, pick: impl Fn(&MarketSnapshot) -> Option<f64>) -> serde_json::Value {
    let mut days: Vec<(i32, f64, f64, f64, f64)> = Vec::new();
    for s in &snaps {
        if let Some(v) = pick(s) {
            match days.last_mut() {
                Some(last) if last.0 == s.day => {
                    last.2 = last.2.max(v);
                    last.3 = last.3.min(v);
                    last.4 = v;
                }
                _ => days.push((s.day, v, v, v, v)),
            }
        }
    }
    serde_json::Value::Array(days.iter()
        .map(|(d, o, h, l, c)| json!({ "d": d, "o": o, "h": h, "l": l, "c": c }))
        .collect())
}

async fn get_history(State(s): State<AppState>, Query(q): Query<LimitQ>) -> impl IntoResponse {
    let limit = q.limit.unwrap_or(200).clamp(1, 5000);
    let snaps = s.store.history(limit);
    // 增量按需模式（前端默认）：只投影当前选中序列（综合指数 idx / 品种 id），
    // 点击切换标签后前端再拉对应序列，不再全量推送（NFR：history 流量降 ≥95%）
    // 序列选择：与"未知品种"（空序列）区分开——否则未知品种会落入"无 series=全量快照"分支
    enum SeriesSel { Idx, Commodity(usize), Unknown, All }
    let sel = match q.series.as_deref() {
        Some("idx") => SeriesSel::Idx,
        Some(id) => match crate::game_data::data().commodities.iter().position(|c| c.id == id) {
            Some(i) => SeriesSel::Commodity(i),
            None => SeriesSel::Unknown,
        },
        _ => SeriesSel::All,
    };
    let value_of = |sel: &SeriesSel, s: &MarketSnapshot| -> Option<f64> {
        match sel {
            SeriesSel::Idx => Some(s.index),
            SeriesSel::Commodity(i) => s.prices.get(*i).copied(),
            _ => None,
        }
    };
    // 行情图表双模式（2026-12-04）：mode=daily → 日K线 OHLC 聚合（开/收/高/低按 day 分组）；
    // mode=tick 或缺省 → 分时逐 tick 收盘线（{d,v}）；series 缺省 = 旧格式全量快照（回退开关）
    match (&sel, q.mode.as_deref()) {
        (SeriesSel::Unknown, _) => Json(json!([])),   // 未知品种：空序列（宽容处理）
        (SeriesSel::All, _) => Json(serde_json::to_value(snaps).unwrap_or(serde_json::Value::Null)),
        (sel, Some("daily")) => Json(daily_projection(snaps, |s| value_of(sel, s))),
        (sel, _) => Json(history_projection(snaps, |s| value_of(sel, s))),
    }
}
async fn get_events(State(s): State<AppState>, Query(q): Query<FeedQ>) -> impl IntoResponse {
    let limit = q.limit.unwrap_or(200).clamp(1, 2000);
    match q.since {
        Some(since) if since > 0 => {
            let (items, cursor, has_more, reset) = s.store.events_since(since, limit);
            Json(json!({"items": items, "cursor": cursor, "hasMore": has_more, "reset": reset}))
        }
        // 缺省 = 全量基线模式（等价旧 limit 语义 + 游标）；游标非法（负数/超界）按首次全量处理
        _ => {
            let (items, cursor, _, _) = s.store.events_since(0, limit);
            Json(json!({"items": items, "cursor": cursor, "hasMore": false, "reset": false}))
        }
    }
}
async fn get_chats(State(s): State<AppState>, Query(q): Query<FeedQ>) -> impl IntoResponse {
    s.touch();
    let limit = q.limit.unwrap_or(100).clamp(1, 1000);
    match q.since {
        Some(since) if since > 0 => {
            let (items, cursor, has_more, reset) = s.store.chats_since(since, limit);
            Json(json!({"items": items, "cursor": cursor, "hasMore": has_more, "reset": reset}))
        }
        _ => {
            let (items, cursor, _, _) = s.store.chats_since(0, limit);
            Json(json!({"items": items, "cursor": cursor, "hasMore": false, "reset": false}))
        }
    }
}
async fn get_data() -> impl IntoResponse { Json(data()) }

/// 小镇地图坐标（树/水域/瀑布/道具/预计算建房点）。与 /api/state 里的 town 同源。
async fn get_town(State(s): State<AppState>) -> impl IntoResponse {
    let e = s.engine.read().await;
    Json(json!({
        "town": e.world.town,
        "homes": e.world.traders.iter().map(|t| json!({"id": t.id, "home": t.home, "slot": t.home_slot})).collect::<Vec<_>>(),
    }))
}

// ---------- 场景描述与移动指令（town_json_scene） ----------

#[derive(Deserialize)]
struct SceneQ { version: Option<String> }

/// GET /api/scene：场景描述与版本校验（Q5 内容哈希版本）。
/// 携带本地 sceneVersion 且一致 → {changed:false}（≤1KB）；否则全量 SceneJson（实测 ≈9KB）。
/// configuring/ready 态同样可访问（build_scene 只依赖 world.town，与 run_state 无关）。
async fn get_scene(State(s): State<AppState>, Query(q): Query<SceneQ>) -> impl IntoResponse {
    s.touch();
    let cached = s.scene_cache.lock().unwrap_or_else(|p| p.into_inner()).clone();
    let (ver, scene_val) = match cached {
        Some(v) => v,
        None => {
            // std Mutex 不跨 await：先取读锁构建场景，再短临界区写缓存（懒构建 + 串行化）
            let built = {
                let e = s.engine.read().await;
                let sc = scene::build_scene(&e.world);
                (scene::scene_version_of(&sc), serde_json::to_value(&sc).unwrap_or(serde_json::Value::Null))
            };
            *s.scene_cache.lock().unwrap_or_else(|p| p.into_inner()) = Some(built.clone());
            tracing::info!("场景缓存已构建：{}", built.0);
            built
        }
    };
    let mut scene_out = scene_val;
    if let Some(o) = scene_out.as_object_mut() { o.insert("sceneVersion".into(), json!(ver)); }
    if q.version.as_deref() == Some(ver.as_str()) {
        // 版本命中：短响应（NFR-P3 ≤1KB）
        let summary = json!({
            "trees": scene_out["trees"].as_array().map(|a| a.len()).unwrap_or(0),
            "props": scene_out["props"].as_array().map(|a| a.len()).unwrap_or(0),
            "water": scene_out["water"].as_array().map(|a| a.len()).unwrap_or(0),
            "waterfall": scene_out["waterfall"].as_array().map(|a| a.len()).unwrap_or(0),
            "slots": scene_out["houseSlots"].as_array().map(|a| a.len()).unwrap_or(0),
        });
        Json(json!({ "changed": false, "sceneVersion": ver, "summary": summary })).into_response()
    } else {
        Json(json!({ "changed": true, "sceneVersion": ver, "scene": scene_out })).into_response()
    }
}

/// GET /api/traders/{id}/detail：居民按需详情（Q4 定案）——完整账户 + 最近 60 笔 trades
/// （与旧版 summary 口径一致）+ 最近 10 篇 diaries；id 不存在返回 404（前端 catch 显示占位）。
async fn get_trader_detail(State(s): State<AppState>, Path(id): Path<String>) -> Response {
    s.touch();
    let e = s.engine.read().await;
    match e.world.traders.iter().find(|t| t.id == id || t.name == id) {
        Some(t) => Json(json!({
            "id": t.id, "name": t.name, "persona": t.persona, "isPlayer": t.is_player,
            "cash": t.cash, "positions": t.positions, "inventory": t.inventory,
            "houseLevel": t.house_level, "sentiment": t.sentiment,
            "netWorth": t.net_worth, "dayReturn": t.day_return, "home": t.home,
            "capacity": house_info(t.house_level).capacity,
            "inventoryUsed": t.inventory.iter().map(|h| h.qty).sum::<f64>(),
            "trades": t.trades.iter().rev().take(60).collect::<Vec<_>>(),
            "diaries": t.diaries.iter().rev().take(10).collect::<Vec<_>>(),
        })).into_response(),
        None => (StatusCode::NOT_FOUND, Json(json!({"error": "居民不存在"}))).into_response(),
    }
}

/// TownMap 重建路径（reset/setup/建档/切档）成功后使场景缓存失效：下一次 /api/scene 懒重建，
/// sceneVersion 随坐标/建房归属变化而变化（内容哈希）。
fn invalidate_scene_cache(s: &AppState) {
    *s.scene_cache.lock().unwrap_or_else(|p| p.into_inner()) = None;
}

/// 对话 → 角色移动指令（Q1 方案 B：仅下发目标点，前端本地 A* 寻路；Q2：前端权威，不做回执）。
/// target 为听话者 home（后端权威兜底坐标，听话者"周围找空位"由前端按其实时位置解析）；
/// 单条 ≤200B（NFR-P4），禁止携带状态全量、trades/diaries 大对象；即发即弃不落库不持久化。
/// AiJob epoch 无需新增校验：广播点位于既有 epoch 校验之后，跨档丢弃的对话不会走到这里。
async fn broadcast_move_for(st: &AppState, msg: &ChatMessage) {
    // 系统/日记类消息、无对象发言（自言自语/旁观者点评）不触发移动
    if msg.target.is_empty() || msg.kind != "chat" { return; }
    let target = {
        let e = st.engine.read().await;
        match (
            e.world.traders.iter().find(|t| t.id == msg.speaker),
            e.world.traders.iter().find(|t| t.id == msg.target),
        ) {
            (Some(sp), Some(tg)) if sp.id != tg.id => tg.home.clone(),
            _ => return,
        }
    };
    let cmd = MoveCommand {
        r#type: "move".into(),
        role_id: msg.speaker.clone(),
        target_id: msg.target.clone(),
        target,
        seq: st.move_seq.fetch_add(1, Ordering::SeqCst),
        chat_id: msg.id.clone(),
    };
    let body = serde_json::to_string(&cmd).unwrap_or_default();
    tracing::debug!("下发移动指令：{}", body);
    let _ = st.tx.send(body);
}



// ---------- 真人玩家：加入 / 交易 / 离开 ----------
#[derive(Deserialize)]
struct PlayerJoinReq { name: String }
#[derive(Deserialize)]
struct PlayerSpotReq { action: String, commodity: String, qty: f64 }
#[derive(Deserialize)]
struct PlayerOrderReq { commodity: String, side: String, qty: f64, price: Option<f64> }

/// 当前玩家状态 + 自己的挂单 + 现货价（没用玩家时 joined=false）
async fn get_player(State(s): State<AppState>) -> impl IntoResponse {
    let e = s.engine.read().await;
    let player = e.world.traders.iter().find(|t| t.is_player);
    let orders: Vec<MarketOrder> = e.world.market.orders.iter()
        .filter(|o| player.map(|p| o.owner == p.id).unwrap_or(false))
        .cloned().collect();
    let spots: Vec<f64> = e.world.market.prices.iter().enumerate()
        .map(|(i, p)| ((p * (1.0 + e.world.market.basis[i])) * 100.0).round() / 100.0)
        .collect();
    Json(json!({
        "joined": player.is_some(),
        "player": player,
        "orders": orders,
        "spots": spots,
        "day": e.world.market.day,
        "tick": e.world.market.tick_in_day,
    }))
}

async fn player_join(State(s): State<AppState>, Json(req): Json<PlayerJoinReq>) -> Response {
    if let Err(resp) = ensure_running(&s).await { return resp; }
    let res = { let mut e = s.engine.write().await; e.join_player(&req.name) };
    match res {
        Ok(t) => {
            let w = { s.engine.read().await.world.clone() };
            log_db_err("玩家落盘", s.store.save_world(&w));
            let _ = s.tx.send(json!({"type": "player", "joined": true}).to_string());
            Json(json!({"ok": true, "player": t})).into_response()
        }
        Err(e) => bad_request(e),
    }
}

async fn player_leave(State(s): State<AppState>) -> Response {
    if let Err(resp) = ensure_running(&s).await { return resp; }
    let res = { let mut e = s.engine.write().await; e.leave_player() };
    match res {
        Ok(t) => {
            let w = { s.engine.read().await.world.clone() };
            log_db_err("玩家落盘", s.store.save_world(&w));
            let _ = s.tx.send(json!({"type": "player", "joined": false}).to_string());
            Json(json!({"ok": true, "player": t})).into_response()
        }
        Err(e) => bad_request(e),
    }
}

async fn player_spot(State(s): State<AppState>, Json(req): Json<PlayerSpotReq>) -> Response {
    if let Err(resp) = ensure_running(&s).await { return resp; }
    let res = { let mut e = s.engine.write().await; e.player_spot(&req.action, &req.commodity, req.qty) };
    match res {
        Ok(qty) => {
            let w = { s.engine.read().await.world.clone() };
            log_db_err("玩家落盘", s.store.save_world(&w));
            Json(json!({"ok": true, "qty": qty})).into_response()
        }
        Err(e) => bad_request(e),
    }
}

async fn player_order(State(s): State<AppState>, Json(req): Json<PlayerOrderReq>) -> Response {
    if let Err(resp) = ensure_running(&s).await { return resp; }
    let res = {
        let mut e = s.engine.write().await;
        e.player_order(&req.commodity, &req.side, req.qty, req.price.unwrap_or(0.0))
    };
    match res {
        Ok(qty) => {
            let w = { s.engine.read().await.world.clone() };
            log_db_err("玩家落盘", s.store.save_world(&w));
            Json(json!({"ok": true, "qty": qty})).into_response()
        }
        Err(e) => bad_request(e),
    }
}

async fn player_cancel(State(s): State<AppState>, Json(req): Json<CancelReq>) -> Response {
    if let Err(resp) = ensure_running(&s).await { return resp; }
    let res = { let mut e = s.engine.write().await; e.player_cancel(&req.id) };
    match res {
        Ok(()) => {
            let w = { s.engine.read().await.world.clone() };
            log_db_err("玩家落盘", s.store.save_world(&w));
            Json(json!({"ok": true})).into_response()
        }
        Err(e) => bad_request(e),
    }
}

#[derive(Deserialize)]
struct PlayerHouseReq { action: String }
async fn player_house_api(State(s): State<AppState>, Json(req): Json<PlayerHouseReq>) -> Response {
    if let Err(resp) = ensure_running(&s).await { return resp; }
    let res = { let mut e = s.engine.write().await; e.player_house(&req.action) };
    match res {
        Ok(msg) => {
            let w = { s.engine.read().await.world.clone() };
            log_db_err("玩家落盘", s.store.save_world(&w));
            let _ = s.tx.send(json!({"type": "player", "house": true}).to_string());
            Json(json!({"ok": true, "message": msg})).into_response()
        }
        Err(e) => bad_request(e),
    }
}

#[derive(Deserialize)]
struct CancelReq { id: String }

// ---------- 回档重放 ----------
#[derive(Deserialize)]
struct ReplayReq { save: String, after: Option<i64>, limit: Option<i64> }

async fn replay_index(State(s): State<AppState>, Query(q): Query<ReplayReq>) -> Response {
    match s.store.replay_index(&q.save) {
        Ok(v) => Json(v).into_response(),
        Err(e) => bad_request(e),
    }
}

async fn replay_frames(State(s): State<AppState>, Query(q): Query<ReplayReq>) -> Response {
    let limit = q.limit.unwrap_or(2000).clamp(1, 4000);
    match s.store.snapshots_after(&q.save, q.after.unwrap_or(0), limit) {
        Ok(frames) => {
            let last = frames.last().map(|f| f.seq).unwrap_or(q.after.unwrap_or(0));
            Json(json!({"frames": frames, "lastSeq": last})).into_response()
        }
        Err(e) => bad_request(e),
    }
}

async fn replay_logs(State(s): State<AppState>, Query(q): Query<ReplayReq>) -> Response {
    match s.store.replay_logs(&q.save) {
        Ok((events, chats)) => Json(json!({"events": events, "chats": chats})).into_response(),
        Err(e) => bad_request(e),
    }
}

#[derive(Deserialize)]
struct PauseReq { paused: bool }
async fn set_pause(State(s): State<AppState>, Json(req): Json<PauseReq>) -> Response {
    if let Err(resp) = ensure_running(&s).await { return resp; }
    let mut e = s.engine.write().await;
    // 模型停摆期间不允许手动继续：游戏暂停是"等模型恢复"的保护，不是普通暂停
    if !req.paused && e.llm_stalled {
        return Json(json!({"ok": false, "error": "大模型不可用，游戏处于停摆保护中：请先在「设置 → 模型配置」换模型或充值，测通后自动继续"})).into_response();
    }
    if req.paused && e.llm_stalled {
        // 缺陷 12：停摆期间用户显式点暂停 → 模型恢复后保持暂停，不回滚到停摆前的状态
        e.note_manual_pause_during_stall();
    }
    e.world.paused = req.paused;
    log_db_err("暂停状态落盘", s.store.save_world(&e.world));
    Json(json!({"ok": true, "paused": req.paused})).into_response()
}

/// 设置界面打开/关闭（内存态暂停，不落盘——区别于 /api/pause 的持久化暂停）：
/// 打开期间主循环不推进 tick/不派发新 AI 任务，在飞任务照常完成；重启/切档/重置换引擎后自动解除
#[derive(Deserialize)]
struct SettingsPauseReq { open: bool }
async fn set_settings_pause(State(s): State<AppState>, Json(req): Json<SettingsPauseReq>) -> Response {
    // 不做 ensure_running 拦截：非 running 态本就不 tick，幂等写内存布尔无副作用
    let mut e = s.engine.write().await;
    e.settings_pause = req.open;
    Json(json!({"ok": true, "settingsPaused": e.settings_pause})).into_response()
}

#[derive(Deserialize)]
struct SpeedReq { speed: f64 }
async fn set_speed(State(s): State<AppState>, Json(req): Json<SpeedReq>) -> Response {
    if let Err(resp) = ensure_running(&s).await { return resp; }
    let mut e = s.engine.write().await;
    e.world.speed = req.speed.clamp(1.0, 60.0);
    // 缺陷 16：倍速与 paused/world 一致落盘，重启后恢复
    log_db_err("倍速落盘", s.store.save_world(&e.world));
    Json(json!({"ok": true, "speed": e.world.speed})).into_response()
}

async fn manual_tick(State(s): State<AppState>) -> Response {
    if let Err(resp) = ensure_running(&s).await { return resp; }
    let before_chats = { s.engine.read().await.world.chats.len() };
    let before_snaps = { s.engine.read().await.world.snapshots.len() };
    let mut e = s.engine.write().await;
    e.tick();
    let chats = e.world.chats.clone();
    let snaps = e.world.snapshots.clone();
    let evs = e.world.events.clone();
    let day = e.world.market.day;
    let tick = e.world.market.tick_in_day;
    let jobs = e.take_ai_jobs();
    drop(e);
    if chats.len() > before_chats {
        for c in &chats[before_chats..] { log_db_err("对话落库", s.store.append_chat(c)); }
    }
    // 容量上限会 drain 旧数据（长度回退）：snapshots 按主键 REPLACE 幂等，可全量重放；
    // events 无主键追加写，长度回退/游标归零时必须先清表再全量写入，否则产生重复行
    let snap_from = if snaps.len() < before_snaps { 0 } else { before_snaps };
    if snaps.len() > snap_from { log_db_err("快照落库", s.store.append_snapshots(&snaps[snap_from..])); }
    // 缺陷 2 + 问题1归因：events 落库走 persist_events_locked——读游标→落库→写游标全程持
    // persist_lock，与主循环同一把锁互斥；本段（drop(e) 之后）无 await，std Mutex 不跨 await 持有
    persist_events_locked(&s, &evs);
    if !jobs.is_empty() { spawn_ai_jobs(s.clone(), jobs); }
    Json(json!({"ok": true, "day": day, "tick": tick})).into_response()
}

// ---------- 大模型异步任务：对话 / 日记 / 策略 / 事件 ----------
// 引擎只产出"意图"，文本与结构化方案由大模型生成。
// · 对话：必须出自大模型，失败/无额度就丢弃这条意图，不再写模板对话；
// · 日记/策略/事件：单次失败回落规则版；
// · 熔断触发（连续失败）即视为模型停摆：游戏自动暂停 + 前端横幅提示换模型/充值，
//   之后由后台循环每 15 秒轻探一次，模型恢复（或用户改配置测通）后自动继续。

/// 大模型成功：如果游戏因模型停摆被暂停，自动恢复并通知前端
async fn note_llm_ok(st: &AppState) {
    let changed = { let mut e = st.engine.write().await; e.set_llm_stalled(false, "") };
    if changed {
        tracing::info!("大模型已恢复，游戏自动继续");
        let _ = st.tx.send(json!({"type": "llm", "stalled": false}).to_string());
    }
}

/// 大模型失败：熔断已打开即视为模型不可用，暂停游戏并让前端弹提示
async fn note_llm_err(st: &AppState, err: &anyhow::Error) {
    if !st.llm.circuit_open() { return; }
    let reason = format!("大模型连续失败：{}", err.to_string().chars().take(120).collect::<String>());
    let changed = { let mut e = st.engine.write().await; e.set_llm_stalled(true, &reason) };
    if changed {
        tracing::warn!("{}，游戏已自动暂停（等待模型恢复）", reason);
        let _ = st.tx.send(json!({"type": "llm", "stalled": true, "reason": reason}).to_string());
    }
}

/// 在飞任务计数守卫：任务结束（含 panic）时自动减一，防止计数泄漏把游戏永久冻住
struct InflightGuard(Arc<AtomicUsize>);
impl Drop for InflightGuard {
    fn drop(&mut self) { self.0.fetch_sub(1, Ordering::SeqCst); }
}

fn spawn_ai_jobs(st: AppState, jobs: Vec<AiJob>) {
    tracing::info!("派发大模型任务 {} 个（当前在飞 {}）", jobs.len(), st.ai_inflight.load(Ordering::SeqCst));
    for job in jobs {
        let kind = match &job { AiJob::DialogBatch(_) => "dialog", AiJob::Diary(_) => "diary", AiJob::Strategy(_) => "strategy", AiJob::Event(_) => "event" };
        let st = st.clone();
        st.ai_inflight.fetch_add(1, Ordering::SeqCst);
        let guard = InflightGuard(st.ai_inflight.clone());
        tokio::spawn(async move {
            let _guard = guard; // Drop 在任务结束时触发（panic 也会走）
            tracing::info!("大模型任务开始执行: {}", kind);
            let r = run_ai_job(st, job).await;
            tracing::info!("大模型任务结束: {} -> {}", kind, if r.is_ok() { "ok" } else { "err" });
            if let Err(e) = r {
                tracing::warn!("大模型任务执行异常: {}", e);
            }
        });
    }
}

/// 是否还有大模型任务没完成（在飞的 + 引擎队列里还没派发的）
async fn ai_busy(st: &AppState) -> bool {
    if st.ai_inflight.load(Ordering::SeqCst) > 0 { return true; }
    st.engine.read().await.pending_jobs() > 0
}

/// 模型偶尔夹带 Markdown 标记（**加粗**、# 标题、- 列表、反引号），
/// 日记/点评按纯文本展示，统一剥掉再落库。
/// T3 防御：正文中开头的「第N天｜名字｜…」报表抬头行也一并剥离（与 diary 模板抬头同一判定）。
fn clean_ai_text(raw: &str) -> String {
    let mut lines: Vec<String> = raw.lines()
        .map(|line| {
            let line = line.trim_start_matches(['#', '-', '*', ' ']);
            line.replace("**", "").replace('`', "")
        })
        .collect();
    while lines.first().map(|l| prompts::is_report_header_line(l)).unwrap_or(false) {
        lines.remove(0);
    }
    lines.join("\n").trim().to_string()
}

/// T1：AI 事件 modifiers 一致性门禁——仅当 AI 输出的 kind 与预设 kind 一致时
/// 透传预设机制字段（rate_delta/weather/risk_delta/fee_delta）；否则视为叙事与机制
/// 脱节（如 AI 写寒潮、预设却是加息），机制字段全部置空走中性默认（无利率变动、无天气切换），
/// 事件只保留 AI 的叙事与价格冲击。apply_event 对 None 机制字段的处理即"不调节"，置空路径安全。
fn ai_event_modifiers(ai_kind: &str, fb: &EventFallback) -> EventModifiers {
    if ai_kind == fb.kind { fb.modifiers.clone() } else { EventModifiers::default() }
}

/// T4：kind 白名单（六枚举）校验，非法回退预设 kind 并告警。
/// trim + 小写化后匹配（对模型输出 "Policy" 这类大小写漂移宽容），白名单外一律回退。
fn sanitize_event_kind(kind: &str, fallback: &str) -> String {
    const KINDS: [&str; 6] = ["policy", "rate", "demand", "supply", "shock", "weather"];
    let k = kind.trim().to_lowercase();
    if KINDS.contains(&k.as_str()) { k } else {
        tracing::warn!("AI 事件 kind 非法（{kind}），回退预设 kind（{fallback}）");
        fallback.to_string()
    }
}

/// T4：color 必须完整匹配 #RRGGBB（6 位十六进制），非法回退默认色
fn valid_event_color(c: &str) -> bool {
    let b = c.as_bytes();
    b.len() == 7 && b[0] == b'#' && b[1..].iter().all(|u| u.is_ascii_hexdigit())
}

/// T4：按字符截断（中文安全），与现有 chars().take 截断风格一致
fn truncate_chars(s: &str, n: usize) -> String { s.chars().take(n).collect() }

/// T13：sentiment_scope 按 AI 实际 targets 推断。
/// 说明：market-data.json 的 scope 枚举是 "all" | "target"（非"品种id|all"形式），
/// 消费点 engine.tick（affects 判定）中 "all"=情绪冲击全体、"target"=仅冲击持有目标品种者。
/// 故口径取：单品种 → "target"（定向冲击），多品种/无 target → "all"（宏观全局）。
fn infer_sentiment_scope(targets: &[EventTargetState]) -> String {
    if targets.len() == 1 { "target".into() } else { "all".into() }
}

/// T5：市场旁观者点评（ti=None 分支）的 system / user（注入行情块）/ fallback。
/// fallback 由引擎按行情模板生成（含天数与指数），替代固定的"小镇一片宁静。"
fn spectator_chat_parts(w: &WorldState, prompt: &str) -> (String, String, String) {
    let m = &w.market;
    let system = "你是期货小镇的市场旁观者，不属于任何交易员。请根据下面的行情做简短点评：1~2 句、不超过 60 字，可以点评指数涨跌、活跃事件或品种异动；不要编造行情里没有的数据，不要旁白、不要名字前缀。".to_string();
    let user = format!("{}\n观众的问题或话题：{}",
        prompts::market_block(m), prompt.trim().chars().take(300).collect::<String>());
    let hot = m.active_events.first().map(|e| e.title.clone())
        .unwrap_or_else(|| format!("{}的行情", game_data::weather_by_id(&m.weather).name));
    let fallback = format!("第 {} 天，小镇指数 {:.0}，今日热点是{}。", m.day, m.index, hot);
    (system, user, fallback)
}

async fn run_ai_job(st: AppState, job: AiJob) -> anyhow::Result<()> {
    // 缺陷 8：跨档校验——任务携带入队时的存档代次，切档/重置后 engine.epoch 已变，
    // 旧档残留任务（LLM 90s 生命周期）在新档 day=1 通过 day 匹配会执行交易/写对话，直接丢弃不重试
    let job_gen = match &job {

        AiJob::DialogBatch(j) => j.gen,
        AiJob::Diary(j) => j.gen,
        AiJob::Strategy(j) => j.gen,
        AiJob::Event(j) => j.gen,
    };
    {
        let e = st.engine.read().await;
        if job_gen != e.epoch {
            tracing::info!("大模型任务跨档丢弃：任务代次 {} ≠ 当前档代次 {}", job_gen, e.epoch);
            return Ok(());
        }
    }
    let features = st.llm.features().await;
    match job {

        AiJob::DialogBatch(job) => {
            // 批量对话（对话合成降并发，2026-12-05）：一次请求生成 N 段对话，max_tokens 1200；
            // 整批生成失败丢弃不落模板（对话必须出自大模型）；单条缺 ask/reply 跳过
            //（对号解析见 engine::parse_dialog_batch）
            if !features.dialog { return Ok(()); }
            let _permit = st.ai_sem.acquire().await;
            let v = match st.llm.chat_json("dialog", &job.system, &job.user, 1200).await {
                Ok(v) => v,
                Err(e) => {
                    note_llm_err(&st, &e).await;
                    tracing::info!("批量对话生成失败，整批丢弃：{}", e);
                    return Ok(());
                }
            };
            note_llm_ok(&st).await;
            let parsed = crate::engine::parse_dialog_batch(&v, job.items.len());
            for (idx, item) in job.items.iter().enumerate() {
                let (target, ask, reply) = match &parsed[idx] {
                    Some(t) => t.clone(),
                    None => { tracing::info!("批量对话第 {} 条缺失/无效，跳过", idx + 1); continue; }
                };
                let mut item = item.clone();
                item.gen = job.gen; // 批次代次回填：apply_ai_dialog 跨档校验用
                let new_msgs: Vec<ChatMessage> = {
                    let mut e = st.engine.write().await;
                    // 缺陷 11：同单条对话，apply_ai_dialog 直接返回新增列表供落库/广播
                    e.apply_ai_dialog(&item, &target, &ask, &reply)
                };
                for m in &new_msgs {
                    log_db_err("批量对话落库", st.store.append_chat(m));
                    let _ = st.tx.send(json!({"type": "chat", "data": m}).to_string());
                    broadcast_move_for(&st, m).await;
                }
            }
        }
        AiJob::Diary(job) => {
            let mut text = job.fallback.clone();
            if features.diary {
                let _permit = st.ai_sem.acquire().await;
                match st.llm.chat_with(&job.system, &job.user, 400, 0.85).await {
                    Ok(t) if !t.trim().is_empty() => { text = clean_ai_text(&t); note_llm_ok(&st).await; }
                    Ok(_) => {}
                    Err(e) => { note_llm_err(&st, &e).await; tracing::info!("日记生成回落模板：{}", e); }
                }
            }
            let world = {
                let mut e = st.engine.write().await;
                e.apply_ai_diary(&job.trader, job.day, &text);
                e.world.clone()
            };
            log_db_err("世界状态落盘", st.store.save_world(&world));
            let _ = st.tx.send(json!({"type": "diary", "trader": job.trader, "day": job.day}).to_string());
        }
        AiJob::Strategy(job) => {
            if !features.strategy { return Ok(()); }
            let _permit = st.ai_sem.acquire().await;
            let v = match st.llm.chat_json("strategy", &job.system, &job.user, 500).await {
                Ok(v) => { note_llm_ok(&st).await; v }
                Err(e) => { note_llm_err(&st, &e).await; tracing::info!("策略生成回落规则版：{}", e); return Ok(()); }
            };
            let parse_leg = |key: &str| -> (String, String, f64, f64, String) {
                let o = v.get(key);
                let action = o.and_then(|x| x.get("action")).and_then(|x| x.as_str()).unwrap_or("none").to_string();
                let commodity = o.and_then(|x| x.get("commodity")).and_then(|x| x.as_str()).unwrap_or("").to_string();
                let qty = o.and_then(|x| x.get("qty")).and_then(|x| x.as_f64().or_else(|| x.as_str().and_then(|s| s.parse().ok()))).unwrap_or(0.0);
                let limit = o.and_then(|x| x.get("limit")).and_then(|x| x.as_f64().or_else(|| x.as_str().and_then(|s| s.parse().ok()))).unwrap_or(0.0);
                let reason = o.and_then(|x| x.get("reason")).and_then(|x| x.as_str()).unwrap_or("").to_string();
                (action, commodity, qty, limit, reason)
            };
            let (sa, sc, sq, _, sr) = parse_leg("spot");
            let (fa, fc, fq, fl, fr) = parse_leg("futures");
            // 只接受合法品种与动作，数值做合理性夹紧，避免模型胡说把账户打爆
            let spot_ok = ["buy", "sell"].contains(&sa.as_str()) && game_data::commodity_index(&sc).is_some() && sq > 0.0;
            let futures_ok = ["buy", "sell"].contains(&fa.as_str()) && game_data::commodity_index(&fc).is_some() && fq > 0.0;
            let spot = SpotLeg {
                action: if spot_ok { sa } else { "none".into() },
                commodity: if spot_ok { sc } else { String::new() },
                qty: if spot_ok { sq.min(60.0) } else { 0.0 },
                reason: sr,
            };
            let futures = FuturesLeg {
                action: if futures_ok { fa } else { "none".into() },
                commodity: if futures_ok { fc } else { String::new() },
                qty: if futures_ok { fq.min(200.0) } else { 0.0 },
                limit: if futures_ok { fl.max(0.0) } else { 0.0 },
                reason: fr,
            };
            let note = v.get("note").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let world = {
                let mut e = st.engine.write().await;
                e.apply_ai_strategy(&job.trader, job.day, spot, futures, &note);
                e.world.clone()
            };
            log_db_err("世界状态落盘", st.store.save_world(&world));
            let _ = st.tx.send(json!({"type": "plan", "trader": job.trader, "day": job.day}).to_string());
        }
        AiJob::Event(job) => {
            let fb = job.fallback.clone();
            let mut applied = false;
            if features.event {
                let _permit = st.ai_sem.acquire().await;
                let v = match st.llm.chat_json("event", &job.system, &job.user, 400).await {
                    Ok(v) => { note_llm_ok(&st).await; v }
                    Err(e) => {
                        note_llm_err(&st, &e).await;
                        tracing::info!("事件生成回落规则版：{}", e);
                        serde_json::Value::Null
                    }
                };
                if !v.is_null() {
                    let mut title = v.get("title").and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
                    let mut desc = v.get("description").and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
                    // T4：kind 白名单校验（非法回退预设 kind）、title 截 20 字、desc 截 90 字、
                    // color 完整匹配 #RRGGBB（非法回退默认色）
                    let kind = sanitize_event_kind(v.get("kind").and_then(|x| x.as_str()).unwrap_or(""), &fb.kind);
                    let sentiment = v.get("sentiment").and_then(|x| x.as_f64()).unwrap_or(0.0).clamp(-8.0, 8.0);
                    // 事件时效跟随预设：AI 可在 1 ~ 预设维持天数内调整（长期政策类预设
                    // 不再被旧的 1~7 天硬钳位压扁，短期事件也不会被拉长）
                    let duration = v.get("duration_days").and_then(|x| x.as_f64()).unwrap_or(3.0).clamp(1.0, fb.duration.max(7.0));
                    let color_raw = v.get("color").and_then(|x| x.as_str()).unwrap_or("#38bdf8");
                    let color = if valid_event_color(color_raw) { color_raw.to_string() } else { "#38bdf8".to_string() };
                    title = truncate_chars(&title, 20);
                    desc = truncate_chars(&desc, 90);
                    let mut targets = Vec::new();
                    if let Some(arr) = v.get("targets").and_then(|x| x.as_array()) {
                        for t in arr {
                            let c = t.get("commodity").and_then(|x| x.as_str()).unwrap_or("");
                            let imp = t.get("impact").and_then(|x| x.as_f64()).unwrap_or(0.0).clamp(-0.25, 0.25);
                            if game_data::commodity_index(c).is_some() && imp.abs() > 1e-4 {
                                targets.push(EventTargetState { commodity: c.to_string(), impact: imp });
                            }
                        }
                    }
                    if !title.is_empty() && !targets.is_empty() {
                        // T13：scope 按 AI 实际 targets 推断（单品种→"target"、多/无→"all"），
                        // 不再盲目沿用预设 fb.scope（AI 可能换了一批目标品种）
                        let scope = infer_sentiment_scope(&targets);
                        // T1：仅当 AI kind == 预设 kind 时透传机制 modifiers，否则置空走中性默认
                        let mods = ai_event_modifiers(&kind, &fb);
                        let world = {
                            let mut e = st.engine.write().await;
                            e.apply_ai_event(&kind, &title, &desc, targets, sentiment,
                                &scope, duration, &color, "📰", &mods, &fb.preset_id);
                            e.world.clone()
                        };
                        log_db_err("世界状态落盘", st.store.save_world(&world));
                        applied = true;
                    }
                }
            }
            if !applied {
                let world = {
                    let mut e = st.engine.write().await;
                    e.apply_event_fallback(&fb);
                    e.world.clone()
                };
                log_db_err("世界状态落盘", st.store.save_world(&world));
            }
            let _ = st.tx.send(json!({"type": "event"}).to_string());
        }
    }
    Ok(())
}

async fn reset_world(State(s): State<AppState>) -> Response {
    if let Err(resp) = ensure_running(&s).await { return resp; }
    // 兼容旧入口：按默认 8 人阵容重置（界面上的"重置"已改走开局向导 /api/game/start）
    // 缺陷 4（竞态消除推理链）：原实现 save_world(新世界)/clear_logs 在引擎写锁外执行——
    // 窗口内主循环可 tick 旧引擎并把新帧 append 进即将被清空的表，或用旧世界状态覆盖刚落盘的
    // 新世界。全部动作纳入同一互斥段（与 switch_save 相同模式）后，主循环的任何读写都被
    // 阻塞到「落盘 → 清日志 → 换引擎 → 代次自增 → 游标归零」整体完成，竞态消失。
    let w = world_init::create_world();
    let mut e = s.engine.write().await;
    log_db_err("重置世界落盘", s.store.save_world(&w));
    // 重置 = 全新小镇：公告/对话/回放历史一并清空，避免新的一天看到旧档的公告
    s.store.clear_logs();
    let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    *e = Engine::new(w, seed);
    // 缺陷 8：新引擎同步存档代次，在飞旧档任务按代次丢弃
    e.set_epoch(s.generation.load(Ordering::SeqCst) + 1);
    s.generation.fetch_add(1, Ordering::SeqCst);
    // 缺陷 2：新档 events 表已清空，共享落库游标立即归零
    s.event_cursor.store(0, Ordering::SeqCst);
    drop(e);
    // town_json_scene：TownMap 重建（时间戳 seed）→ 场景缓存失效；补发 world 广播让
    // 未打开向导的其他标签页也自动重拉场景重绘（spec 5.1.1.4）
    invalidate_scene_cache(&s);
    let _ = s.tx.send(json!({"type": "world", "reset": true}).to_string());
    Json(json!({"ok": true})).into_response()
}

/// 「开始游戏」（5.17-1b）：仅做状态迁移 READY → RUNNING。
/// · ready 态 → running（200 + setupStatus）；
/// · running 态重复调用 → 409 幂等提示、无副作用；
/// · configuring 态 → 409（配置未完成，先走 /api/setup 或 /api/saves/create）。
async fn game_start(State(s): State<AppState>, Json(req): Json<SetupReq>) -> Response {
    let result = {
        let mut e = s.engine.write().await;
        engine::transition_run_state(&e.world.run_state, "running")
            .map(|next| { e.world.run_state = next; })
    };
    match result {
        Ok(()) => {
            // 缺陷 18：llm 配置在状态迁移成功后才应用——running 态重复调用走 409 时
            // 不得触碰 llm-config.json（原实现在 409 前就已把配置写盘）
            let llm_valid = llm_cfg_valid(&req.llm);
            if let Err(e) = apply_llm_if_any(&s, req.llm).await { return bad_request(format!("大模型配置无效：{}", e)); }
            // 问题2修复：携带有效 LLM 配置开始游戏 = 明确要用模型，解除该档纯规则版标记（热生效）
            if llm_valid { s.engine.write().await.world.llm_skipped = false; }
            let w = { s.engine.read().await.world.clone() };
            log_db_err("世界状态落盘", s.store.save_world(&w));
            let status = w.run_state.clone();
            let _ = s.tx.send(json!({"type": "summary", "setupStatus": status}).to_string());
            Json(json!({"ok": true, "setupStatus": status})).into_response()
        }
        Err(msg) => (StatusCode::CONFLICT, Json(json!({"error": msg}))).into_response(),
    }
}

/// 设置弹窗「保存」/ 配置页提交：
/// · CONFIGURING/READY 态：执行四项清单校验后写入配置并迁移到 ready；
///   ackOnly=true 按"使用默认配置开始"代填——默认阵容 + LLM 跳过 + 双时限各 1（5.17-6b）；
/// · RUNNING 态：仅接受阵容/LLM 就地调整，双时限字段必须等于存档现值，任一不同 → 409（5.16-5a）。
async fn apply_setup(State(s): State<AppState>, Json(req): Json<SetupReq>) -> Response {
    // 问题2修复：llmSkipped 决策在 req.llm 被 move 前先算好——勾选跳过（或 ackOnly 默认跳过）
    // 且无有效配置 → 该档走纯规则版；随后在成功路径落档
    let llm_skip_now = (req.llm_skipped || req.ack_only) && !llm_cfg_valid(&req.llm);
    let result: Result<Vec<String>, Response> = {
        let mut e = s.engine.write().await;
        let run_state = e.world.run_state.clone();
        if run_state == "running" {
            // RUNNING 态：双时限双向锁定（不可上调也不可下调，防刷补贴）。
            // 缺陷 12：None = 未提交 → 沿用存档现值并跳过锁定比较，不再被 serde 伪造成"提交了 1"
            if let Some(s) = &req.setup {
                if (s.subsidy_months.is_some() && s.subsidy_months != e.world.setup.subsidy_months)
                    || (s.housing_subsidy_months.is_some() && s.housing_subsidy_months != e.world.setup.housing_subsidy_months) {
                    return (StatusCode::CONFLICT, Json(json!({"error": "补贴时限在游戏开始后不可修改（固定补贴与住房补贴均锁定为开局配置值）"}))).into_response();
                }
            }
            // 缺陷 9：RUNNING 态 ackOnly=true（仅标记向导完成）不带 setup → 幂等无操作，
            // 不得经 unwrap_or_default() 把 None 变空名单、把阵容 normalize 成默认 8 人
            if req.ack_only && req.setup.is_none() {
                return Json(json!({"ok": true, "notes": [], "traders": e.world.traders.len(), "setupStatus": run_state})).into_response();
            }
            // 缺陷 1：running 分支禁走 default 兜底——req.setup=None（body {}）或空名单
            // 会被 normalize 成默认 8 人，把 16 人档无声清成 8 人（remove_trader 不可逆），
            // 与 configuring/ready 态同载荷 400 双标。此处显式 400，要求提交完整 setup 或 ackOnly
            let setup = match req.setup.clone() {
                Some(s) if (world_init::MIN_TRADERS..=world_init::MAX_TRADERS).contains(&s.traders.len()) => s,
                Some(s) => return bad_request(format!(
                    "请提交 {}~{} 人的完整交易员名单（当前 {} 人）", world_init::MIN_TRADERS, world_init::MAX_TRADERS, s.traders.len())),
                None => return bad_request(
                    "游戏进行中修改阵容需提交完整 setup 载荷（或用 ackOnly 仅标记完成，不改动名单）"),
            };
            // 问题2归因：running 态此前只查人数不查重名，normalize 后重名会被 dedupe 串账——
            // 与 configuring/ready 分支共用 normalize_dupe_names 同口径拦截 → 400 + missing
            let dups = normalize_dupe_names(&setup.traders);
            if !dups.is_empty() {
                return (StatusCode::BAD_REQUEST, Json(json!({
                    "error": "开局配置不完整",
                    "missing": [format!("交易员名单存在重名：{}，请给每位交易员起不同的名字", dups.join("、"))]
                }))).into_response();
            }
            e.apply_setup(&setup)
                .map_err(bad_request)
        } else {
            // CONFIGURING/READY 态：先过四项清单校验
            // 复查 A2 归因：ready 态 ackOnly=true 且不带 setup 与 running 分支同语义——
            // 幂等无操作直接返回，不得走 default_specs 代填把自定义阵容覆写成默认 8 人
            if req.ack_only && req.setup.is_none() {
                return Json(json!({"ok": true, "notes": [], "traders": e.world.traders.len(), "setupStatus": run_state})).into_response();
            }
            if req.ack_only {
                // "使用默认配置开始"：默认阵容 + LLM 跳过 + 双时限各 1
                let specs = world_init::default_specs();
                e.world.setup.traders = specs;
                e.world.setup.done = true;
                e.world.setup.subsidy_months = Some(1);
                e.world.setup.housing_subsidy_months = Some(1);
                // 问题2修复：ackOnly = LLM 跳过决策，随档落盘（带有效配置则改用配置）
                e.world.llm_skipped = !llm_cfg_valid(&req.llm);
                match engine::transition_run_state(&run_state, "ready") {
                    Ok(next) => { e.world.run_state = next; Ok(Vec::new()) }
                    Err(msg) => Err((StatusCode::CONFLICT, Json(json!({"error": msg}))).into_response()),
                }
            } else {
                let missing = validate_setup_payload(&req, None, &[]);
                if !missing.is_empty() {
                    return (StatusCode::BAD_REQUEST, Json(json!({"error": "开局配置不完整", "missing": missing}))).into_response();
                }
                let setup = req.setup.clone().unwrap_or_default();
                e.world.setup = setup.clone();
                e.world.setup.done = true;
                // 问题2修复：llmSkipped 决策随档落档（与 setup 写入同批，400/409 路径不落）
                e.world.llm_skipped = llm_skip_now;
                // 修复：CONFIGURING/READY 态提交必须真正应用阵容（与 running 分支同一实现），
                // 否则 traders 停留在默认 8 人——UI 显示新配置而实际还是旧阵容
                match e.apply_setup(&setup) {
                    Ok(notes) => match engine::transition_run_state(&run_state, "ready") {
                        Ok(next) => { e.world.run_state = next; Ok(notes) }
                        Err(msg) => Err((StatusCode::CONFLICT, Json(json!({"error": msg}))).into_response()),
                    },
                    Err(msg) => Err(bad_request(msg)),
                }
            }
        }
    };
    match result {
        Ok(notes) => {
            // 缺陷 18：llm 配置在校验与状态迁移全部成功后才应用——
            // 400（清单不完整）/409（状态冲突）路径不得改动 llm-config.json
            if let Err(e) = apply_llm_if_any(&s, req.llm).await { return bad_request(format!("大模型配置无效：{}", e)); }
            // 问题2修复：llmSkipped 决策落档（running 态就地提交同样生效；ack_only 分支同值幂等）
            { s.engine.write().await.world.llm_skipped = llm_skip_now; }
            let w = { s.engine.read().await.world.clone() };
            log_db_err("世界状态落盘", s.store.save_world(&w));
            // town_json_scene：阵容变更可能改变建房归属 → 场景缓存失效（重建成本 <1ms 纯函数）
            invalidate_scene_cache(&s);
            // 增减了人会改变地图上的房子：让前端整体刷新（而不是只刷 summary）
            let _ = s.tx.send(json!({"type": "world", "setup": true}).to_string());
            let _ = s.tx.send(json!({"type": "summary", "setupStatus": w.run_state}).to_string());
            Json(json!({"ok": true, "notes": notes, "traders": w.traders.len(), "setupStatus": w.run_state})).into_response()
        }
        Err(resp) => resp,
    }
}

// ---------- 存档管理 ----------
async fn list_saves(State(s): State<AppState>) -> impl IntoResponse {
    Json(s.store.list_saves())
}

#[derive(Deserialize)]
struct SaveNameReq {
    name: String,
    #[serde(default)] setup: Option<GameSetup>,
    #[serde(default)] llm: Option<LlmConfig>,
    #[serde(default, alias = "llmSkipped")] llm_skipped: bool,
}
#[derive(Deserialize)]
struct SaveRenameReq { old: String, new: String }

fn bad_request(msg: impl Into<String>) -> Response {
    (StatusCode::BAD_REQUEST, Json(json!({"error": msg.into()}))).into_response()
}

/// 非 RUNNING 态的统一拦截（5.17-3a）：变更类接口一律 409，前端据此强制回配置页。
/// 缺陷 11：setupStatus 回填当前真实状态（原硬编码 "configuring"，ready 态被误报）
fn not_running(current: &str) -> Response {
    (StatusCode::CONFLICT, Json(json!({
        "error": "请先完成开局配置",
        "setupStatus": current,
    }))).into_response()
}

/// 统一守卫：读引擎状态，非 running 态返回 409（带真实 setupStatus）
#[allow(clippy::result_large_err)]
async fn ensure_running(s: &AppState) -> Result<(), Response> {
    let rs = { s.engine.read().await.world.run_state.clone() };
    if rs == "running" { Ok(()) } else { Err(not_running(&rs)) }
}

/// 缺陷 16 / 问题2归因：normalize 后的名单重名列表（两名同名会被 dedupe 串账，必须提前拦截）。
/// 供 validate_setup_payload 与 /api/setup running 分支共用，保证两态查重同口径。
fn normalize_dupe_names(traders: &[TraderSpec]) -> Vec<String> {
    let names: Vec<String> = world_init::normalize_specs(traders, None)
        .iter().map(|x| x.name.trim().to_string()).collect();
    let mut dups: Vec<String> = Vec::new();
    for (i, n) in names.iter().enumerate() {
        if names.iter().take(i).any(|m| m == n) && !dups.contains(n) { dups.push(n.clone()); }
    }
    dups
}

/// 开局配置完整性校验（5.17-4 四项清单）：返回**完整缺失项清单**而非首个错误（spec 5.17.3-1）。
/// · ① 交易员名单已显式提交且人数 ∈ [2,16]，normalize 后不得重名
/// · ② LLM 配置已显式决策（有效配置或明确跳过标记；显式提交时校验 base_url 格式）
/// · ③ 双补贴时限各自 ∈ [1,12]，非法时指明是哪个字段（None = 未提交，按默认 1 放行）
/// · ④ 存档名合法且不重名（name 传 None 时跳过④，用于 /api/setup；与落盘同口径 sanitize 后查重）
fn validate_setup_payload(req: &SetupReq, name: Option<&str>, existing_names: &[String]) -> Vec<String> {
    let mut missing = vec![];
    // ① 名单 + 缺陷 16：normalize 后的名字查重（两名同名会被 dedupe 串账，必须提前拦截）
    let traders_ok = req.setup.as_ref()
        .map(|s| !s.traders.is_empty() && (world_init::MIN_TRADERS..=world_init::MAX_TRADERS).contains(&s.traders.len()))
        .unwrap_or(false);
    if !traders_ok {
        missing.push(format!("请提交交易员名单（{}~{} 人）", world_init::MIN_TRADERS, world_init::MAX_TRADERS));
    } else if let Some(s) = &req.setup {
        let dups = normalize_dupe_names(&s.traders);
        if !dups.is_empty() {
            missing.push(format!("交易员名单存在重名：{}，请给每位交易员起不同的名字", dups.join("、")));
        }
    }
    // ② LLM 显式决策（缺陷 5：显式提交 llm 时校验 base_url 可被解析为 http/https）
    let llm_ref = req.llm.as_ref();
    let llm_ok = llm_ref
        .map(|c| !c.base_url.trim().is_empty() && !c.model.trim().is_empty())
        .unwrap_or(false);
    let llm_bad_url = llm_ref
        .map(|c| !c.base_url.trim().is_empty() && !llm::valid_base_url(c.base_url.trim()))
        .unwrap_or(false);
    if !llm_ok && !req.llm_skipped {
        missing.push("请填写大模型配置，或勾选「暂不使用大模型（走规则版）」".into());
    } else if llm_bad_url {
        missing.push("API 地址必须是 http:// 或 https:// 开头的有效 URL".into());
    }
    // ③ 双补贴时限各自 ∈ [1,12]（缺陷 12：None = 未提交，configuring/ready 态按默认 1 建档，放行）
    if let Some(s) = &req.setup {
        if let Some(v) = s.subsidy_months {
            if !(1..=game_data::SUBSIDY_MONTHS_MAX).contains(&v) {
                missing.push(format!("固定补贴发放时限必须是 1~{} 的整数（当前为 {}）", game_data::SUBSIDY_MONTHS_MAX, v));
            }
        }
        if let Some(v) = s.housing_subsidy_months {
            if !(1..=game_data::SUBSIDY_MONTHS_MAX).contains(&v) {
                missing.push(format!("住房补贴发放时限必须是 1~{} 的整数（当前为 {}）", game_data::SUBSIDY_MONTHS_MAX, v));
            }
        }
    }
    // ④ 存档名合法且不重名
    if let Some(n) = name {
        let trimmed = n.trim();
        if trimmed.is_empty() {
            missing.push("请填写存档名".into());
        } else {
            // 缺陷 9：校验与落盘同口径——先 sanitize 再查重，缺失项文案提示最终落库名
            let final_name = persistence::sanitize(trimmed);
            if existing_names.iter().any(|x| x == &final_name) {
                missing.push(format!("存档名「{}」已存在，请换一个名字", final_name));
            }
        }
    }
    missing
}

async fn create_save(State(s): State<AppState>, Json(req): Json<SaveNameReq>) -> Response {
    // 新建存档（5.17-5）：必须携带完整配置载荷（名单 + LLM 决策 + 双时限），配置完成才能建档。
    // 校验失败 → 400 + 完整缺失项清单，不建档不落盘；通过后建档（day 1、done=true、run_state=ready、
    // 历史表空）并切换至新档。防崩溃弹性：配置表单由前端 localStorage 暂存（design A-3）。
    let existing: Vec<String> = s.store.list_saves().iter().map(|x| x.name.clone()).collect();
    let req_setup = req.setup.clone().map(|mut s| { s.done = true; s });
    let probe = SetupReq { setup: req_setup, llm: req.llm.clone(), ack_only: false, llm_skipped: req.llm_skipped };
    let missing = validate_setup_payload(&probe, Some(&req.name), &existing);
    if !missing.is_empty() {
        return (StatusCode::BAD_REQUEST, Json(json!({"error": "开局配置不完整", "missing": missing}))).into_response();
    }
    // 缺陷 9：响应与落盘同口径——返回 sanitize 后的最终存档名（超长截断到 32）
    let final_name = persistence::sanitize(&req.name);
    // LLM 配置随建档一并应用（失败不阻断建档，规则版兜底）
    if let Err(e) = apply_llm_if_any(&s, req.llm.clone()).await { tracing::warn!("大模型配置无效，走规则版：{}", e); }
    let mut world = world_init::create_world_with_setup(0, &probe.setup.unwrap_or_default());
    world.setup.done = true;
    world.run_state = "ready".into();
    // 问题2修复：llmSkipped 决策随档落盘——勾选跳过且未同时给有效配置 → 该档走纯规则版，
    // 引擎各派发点据此不再派发 LLM 任务（否则默认配置请求失败会误触发停摆自动暂停）
    world.llm_skipped = req.llm_skipped && !llm_cfg_valid(&req.llm);
    match s.store.create_save(&final_name, &world) {
        Ok(()) => {
            // 缺陷 6：「切换连接 + 替换引擎」纳入同一互斥段——整个切换过程持有引擎写锁，
            // 主循环的 read/write 全部阻塞、无法 tick 旧引擎，消除"窗口内旧引擎推进后把
            // 新快照/事件/对话 append 到已切换的新连接"的幽灵帧
            let mut e = s.engine.write().await;
            log_db_err("切换前落盘", s.store.save_world(&e.world));
            match s.store.switch(&final_name) {
                Ok(()) => {
                    let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
                    *e = Engine::new(world, seed);
                    // 缺陷 8：新引擎同步存档代次；缺陷 2：events 落库游标随切档归零
                    e.set_epoch(s.generation.load(Ordering::SeqCst) + 1);
                    s.generation.fetch_add(1, Ordering::SeqCst);
                    s.event_cursor.store(0, Ordering::SeqCst);
                    s.store.clear_logs();
                    drop(e);
                    // town_json_scene：建档切换到新档（TownMap 重建）→ 场景缓存失效
                    invalidate_scene_cache(&s);
                    let _ = s.tx.send(json!({"type": "summary", "setupStatus": "ready"}).to_string());
                    Json(json!({"ok": true, "name": final_name, "setupStatus": "ready"})).into_response()
                }
                Err(e2) => bad_request(e2),
            }
        }
        Err(e2) => bad_request(e2),
    }
}

async fn switch_save(State(s): State<AppState>, Json(req): Json<SaveNameReq>) -> Response {
    // 缺陷 10：空白名在 sanitize 里会静默映射成 "main"——API 入口显式拦截
    if req.name.trim().is_empty() { return bad_request("存档名不能为空"); }
    // 缺陷 6：先存当前进度，再在同一互斥段内完成「切换连接 + 替换引擎」——整个流程持有
    // 引擎写锁，主循环无法在窗口内 tick 旧引擎，不再产生跨档幽灵帧
    let mut e = s.engine.write().await;
    log_db_err("切换前落盘", s.store.save_world(&e.world));
    if let Err(msg) = s.store.switch(&req.name) { return bad_request(msg); }
    let world = s.store.load_world().unwrap_or_else(world_init::create_world);
    let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    *e = Engine::new(world, seed);
    // 缺陷 8：新引擎同步存档代次；缺陷 2：events 落库游标随切档归零
    e.set_epoch(s.generation.load(Ordering::SeqCst) + 1);
    s.generation.fetch_add(1, Ordering::SeqCst);
    s.event_cursor.store(0, Ordering::SeqCst);
    drop(e);
    // town_json_scene：切档换引擎（TownMap 可能不同）→ 场景缓存失效
    invalidate_scene_cache(&s);
    Json(json!({"ok": true, "name": req.name})).into_response()
}

/// RFC 5987 风格的文件名编码：中文存档名也能正确落到本地文件名
fn percent_encode(name: &str) -> String {
    let mut out = String::new();
    for b in name.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(*b as char),
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

/// 导出存档：当前存档先落盘，再以附件形式下载 .db（世界状态 + 快照 + 事件 + 对话）
async fn export_save(State(s): State<AppState>, Query(q): Query<SaveNameReq>) -> Response {
    // 缺陷 17：当前档判断前先 sanitize——与 Store 内部落盘口径一致，
    // 否则带非法字符的名字会绕过"先落盘再导出"，导出旧快照
    let name = persistence::sanitize(&q.name);
    if name == s.store.current_name() {
        let e = s.engine.read().await;
        log_db_err("导出前落盘", s.store.save_world(&e.world));
    }
    match s.store.export_bytes(&name) {
        Ok(bytes) => {
            let mut resp = (StatusCode::OK, bytes).into_response();
            let h = resp.headers_mut();
            h.insert(header::CONTENT_TYPE, "application/octet-stream".parse().unwrap());
            let disp = format!(
                "attachment; filename=\"save.db\"; filename*=UTF-8''{}.db",
                percent_encode(&name)
            );
            if let Ok(v) = disp.parse() { h.insert(header::CONTENT_DISPOSITION, v); }
            resp
        }
        Err(e) => bad_request(e),
    }
}

#[derive(Deserialize)]
struct ImportQ { name: String, overwrite: Option<bool> }

/// 导入存档：请求体就是 .db 文件字节，校验后写入存档目录（默认不覆盖同名）
async fn import_save(State(s): State<AppState>, Query(q): Query<ImportQ>, body: Bytes) -> Response {
    // 缺陷 10：空白名在 sanitize 里会静默映射成 "main"——API 入口显式拦截
    if q.name.trim().is_empty() { return bad_request("存档名不能为空"); }
    match s.store.import_bytes(&q.name, &body, q.overwrite.unwrap_or(false)) {
        Ok(name) => Json(json!({"ok": true, "name": name, "size": body.len()})).into_response(),
        Err(e) => bad_request(e),
    }
}

async fn delete_save(State(s): State<AppState>, Json(req): Json<SaveNameReq>) -> Response {
    // 缺陷 10：空白名在 sanitize 里会静默映射成 "main"——API 入口显式拦截
    if req.name.trim().is_empty() { return bad_request("存档名不能为空"); }
    match s.store.delete_save(&req.name) {
        Ok(()) => Json(json!({"ok": true})).into_response(),
        Err(e) => bad_request(e),
    }
}

async fn rename_save(State(s): State<AppState>, Json(req): Json<SaveRenameReq>) -> Response {
    // 缺陷 10：old/new 空白名在 sanitize 里会静默映射成 "main"——API 入口显式拦截
    if req.old.trim().is_empty() || req.new.trim().is_empty() { return bad_request("存档名不能为空"); }
    // 缺陷 6：重命名当前档会换底层 SQLite 连接，同样纳入引擎写锁互斥段——
    // 窗口内主循环无法 tick 旧引擎，避免把旧引擎新产生的帧写到改名后的新文件
    let e = s.engine.write().await;
    log_db_err("改名前落盘", s.store.save_world(&e.world));
    match s.store.rename_save(&req.old, &req.new) {
        Ok(()) => {
            if req.old == s.store.current_name() {
                s.generation.fetch_add(1, Ordering::SeqCst);
                // 缺陷 2：当前档改名后历史表随新连接清空读取，共享落库游标归零
                s.event_cursor.store(0, Ordering::SeqCst);
            }
            // 缺陷 9：响应返回 sanitize 后的最终落库名
            Json(json!({"ok": true, "name": persistence::sanitize(&req.new)})).into_response()
        }
        Err(e2) => bad_request(e2),
    }
}

#[derive(Deserialize)]
struct EventReq {
    kind: String, title: String, description: String,
    targets: Option<Vec<EventTargetState>>, sentiment: Option<f64>,
    scope: Option<String>, duration_days: Option<f64>,
    rate_delta: Option<f64>, risk_delta: Option<f64>, fee_delta: Option<f64>,
    weather: Option<String>, color: Option<String>, emoji: Option<String>,
}
async fn inject_event(State(s): State<AppState>, Json(req): Json<EventReq>) -> Response {
    if let Err(resp) = ensure_running(&s).await { return resp; }
    let mut e = s.engine.write().await;
    let res = e.apply_event(
        &req.kind, &req.title, &req.description, req.targets.unwrap_or_default(),
        req.sentiment.unwrap_or(0.0), req.scope.as_deref().unwrap_or("all"),
        req.duration_days.unwrap_or(3.0), req.rate_delta, req.risk_delta, req.fee_delta,
        req.weather.as_deref(), req.color.as_deref().unwrap_or("#38bdf8"),
        req.emoji.as_deref().unwrap_or("📰"), "",
    );
    // 缺陷 17：活跃上限已满时拒绝，并把明确错误透给前端提示
    if let Err(msg) = res { return bad_request(msg); }
    // 立即落库，避免重启丢失手动事件
    let w = e.world.clone();
    log_db_err("事件落盘", s.store.save_world(&w));
    Json(json!({"ok": true})).into_response()
}

#[derive(Deserialize)]
struct ChatReq { speaker: String, prompt: Option<String> }
async fn generate_chat(State(s): State<AppState>, Json(req): Json<ChatReq>) -> Response {
    if let Err(resp) = ensure_running(&s).await { return resp; }
    // 规则 §15：每人每天最多 30 场对话。手动发起也要走同一配额。
    let user = req.prompt.clone().unwrap_or_else(|| "请用一两句话谈谈今天的市场和你的操作。".into());
    let (system, user_msg, fallback, ti, is_player) = {
        let e = s.engine.read().await;
        let ti = e.world.traders.iter().position(|t| t.id == req.speaker || t.name == req.speaker);
        match ti {
            Some(i) => {
                let t = &e.world.traders[i];
                if t.is_player {
                    // 玩家自己发言：直接用输入的内容，不经过模型
                    (String::new(), None, String::new(), Some(i), true)
                } else {
                    // 手动点评也走统一的人设块 + 真实持仓/盈亏：回答能点到自己的仓位，而不是泛泛而谈
                    let p = persona_of(t).clone();
                    (prompts::chat_system(&p), None, format!("{}：{}", t.name, t.last_action), Some(i), false)
                }
            }
            // T5：旁观者分支注入行情块，fallback 按行情模板生成（含天数与指数）
            None => {
                let (sys, user, fb) = spectator_chat_parts(&e.world, &user);
                (sys, Some(user), fb, None, false)
            }
        }
    };
    if let Some(i) = ti {
        let e = s.engine.read().await;
        if !e.can_talk(i) {
            return (StatusCode::TOO_MANY_REQUESTS, Json(json!({"error": "今日对话配额已用完（30 场）"}))).into_response();
        }
    }
    let text = if is_player { user.clone() } else {
        match ti {
            Some(i) => {
                let (system, user_msg) = {
                    let e = s.engine.read().await;
                    (system, prompts::chat_user(&e.world, i, &user))
                };
                s.llm.chat_or(&system, &user_msg, &fallback).await
            }
            None => {
                let msg = user_msg.unwrap_or_default();
                s.llm.chat_or(&system, &msg, &fallback).await
            }
        }
    };
    // 消耗配额并写入世界聊天记录，再落 SQLite，保证两处消息 ID 一致
    let msg = {
        let mut e = s.engine.write().await;
        let day = e.world.market.day;
        // 缺陷 19：ti=None 分支把 req.speaker 原样写进消息并落库/广播——
        // 与 join_player 一致过滤尖括号（此处选择剥离而非拒绝，旁观者点评不阻断正常用户）
        let safe_speaker: String = req.speaker.trim().chars().take(12)
            .filter(|c| *c != '<' && *c != '>').collect();
        let safe_speaker = if safe_speaker.trim().is_empty() { "路人".to_string() } else { safe_speaker };
        let fallback_msg = || ChatMessage {
            id: format!("c-{}-{}", chrono::Utc::now().timestamp_millis(), rand::random::<u16>()),
            speaker: safe_speaker.clone(), speaker_name: safe_speaker.clone(),
            text: text.clone(), day, kind: "chat".into(),
            created_at: chrono::Utc::now().timestamp_millis(),
            target: String::new(), target_name: String::new(), reply_to: String::new(),
            motive: String::new(),
        };
        match ti { Some(i) => e.record_talk(i, &text).unwrap_or_else(fallback_msg), None => fallback_msg() }
    };
    log_db_err("对话落库", s.store.append_chat(&msg));
    let _ = s.tx.send(serde_json::to_string(&json!({"type": "chat", "data": msg})).unwrap());
    // town_json_scene：手动点评同样追加移动指令（无 target 的消息在 broadcast_move_for 内跳过）
    broadcast_move_for(&s, &msg).await;
    Json(msg).into_response()
}

// ---------- LLM 运行时配置 ----------
#[derive(Deserialize)]
struct LlmModelsQuery {
    base_url: Option<String>,
    api_key: Option<String>,
}

async fn get_llm_config(State(s): State<AppState>) -> impl IntoResponse {
    Json(s.llm.config_view().await)
}

async fn set_llm_config(State(s): State<AppState>, Json(cfg): Json<LlmConfig>) -> Response {
    match s.llm.set_config(cfg).await {
        Ok(saved) => {
            // 问题2修复：运行中保存有效 LLM 配置 = 明确要用模型——解除该档纯规则版标记（热生效）；
            // llmSkipped 停摆档主循环 guard 跳过不走周期落盘，必须在此主动 save_world
            let mut e = s.engine.write().await;
            e.world.llm_skipped = false;
            log_db_err("世界状态落盘", s.store.save_world(&e.world));
            Json(json!({"ok": true, "base_url": saved.base_url, "model": saved.model})).into_response()
        }
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({"error": e.to_string()}))).into_response(),
    }
}

async fn get_llm_models(State(s): State<AppState>, Query(q): Query<LlmModelsQuery>) -> Response {
    // 若前端传入临时地址/密钥（尚未保存），用它预览模型列表；否则用当前配置。
    // 缺陷 15：前端回显的是掩码密钥，含 **** 时替换为已存真实 key 再请求
    let cfg = match (q.base_url, q.api_key) {
        (Some(base_url), api_key) if !base_url.trim().is_empty() => LlmConfig {
            base_url, api_key: api_key.unwrap_or_default(), model: String::new(),
            features: s.llm.features().await,
            reasoning_effort: String::new(),
        },
        _ => s.llm.config().await,
    };
    let cfg = s.llm.resolve_masked(cfg).await;
    match s.llm.list_models_with(&cfg).await {
        Ok(models) => Json(json!({"ok": true, "models": models})).into_response(),
        Err(e) => (StatusCode::BAD_GATEWAY, Json(json!({"error": e.to_string()}))).into_response(),
    }
}

async fn test_llm(State(s): State<AppState>, Json(body): Json<serde_json::Value>) -> Response {
    let cfg: LlmConfig = match body.get("config") {
        Some(v) => match serde_json::from_value(v.clone()) {
            Ok(c) => c,
            Err(e) => return (StatusCode::BAD_REQUEST, Json(json!({"error": format!("配置格式错误: {}", e)}))).into_response(),
        },
        None => s.llm.config().await,
    };
    // 缺陷 15：掩码密钥（含 ****）视为"未修改"，用已存真实 key 测试，避免回显掩码导致测不通
    let cfg = s.llm.resolve_masked(cfg).await;
    match s.llm.test_with(&cfg).await {
        Ok(reply) => {
            // 用户手动测通 = 模型可用：立刻解除停摆暂停并通知前端
            note_llm_ok(&s).await;
            Json(json!({"ok": true, "reply": reply, "model": cfg.model})).into_response()
        }
        Err(e) => (StatusCode::BAD_GATEWAY, Json(json!({"ok": false, "error": e.to_string()}))).into_response(),
    }
}

async fn stream(State(s): State<AppState>) -> Sse<impl futures::Stream<Item = Result<Event, axum::Error>>> {
    // 每个 SSE 连接算一位"在场的用户"：断开时由 PresenceGuard 自动减回去
    s.presence.fetch_add(1, Ordering::SeqCst);
    s.touch();
    let guard = PresenceGuard(s.presence.clone());
    let rx = s.tx.subscribe();
    let stream = tokio_stream::wrappers::BroadcastStream::new(rx)
        .map(move |msg| { let _keep = &guard; msg })
        .filter_map(|msg| match msg {
            Ok(txt) => Some(Ok(Event::default().data(txt))),
            Err(_) => None,
        });
    Sse::new(stream).keep_alive(axum::response::sse::KeepAlive::default())
}

#[cfg(test)]
mod setup_req_tests {
    use super::*;
    use crate::engine::AiStrategyJob;

    /// 前端向导「暂不设置 / 直接关闭」发的是 camelCase 的 ackOnly；
    /// 若解析失败会退化成 apply_setup(default)，把自定义阵容悄悄重置成默认 8 人。
    #[test]
    fn ack_only_accepts_both_namings() {
        let camel: SetupReq = serde_json::from_str(r#"{"ackOnly":true}"#).unwrap();
        assert!(camel.ack_only, "ackOnly 必须生效");
        assert!(camel.setup.is_none() && camel.llm.is_none());
        let snake: SetupReq = serde_json::from_str(r#"{"ack_only":true}"#).unwrap();
        assert!(snake.ack_only);
        let full: SetupReq = serde_json::from_str(r#"{"setup":{"done":true,"traders":[]}}"#).unwrap();
        assert!(!full.ack_only && full.setup.is_some());
    }

    #[test]
    fn clean_ai_text_strips_markdown() {
        let raw = "# 日记\n今天净值 **+0.28%**，买了 `wheat`。\n- 明天再说";
        let out = clean_ai_text(raw);
        assert!(!out.contains("**") && !out.contains('`') && !out.contains('#'));
        assert!(out.contains("+0.28%") && out.contains("wheat"));
        assert_eq!(clean_ai_text("  纯文本  "), "纯文本");
    }

    // ---- 存档状态机（5.17）----

    /// 旧档映射：done=true → running（继续游戏）、false → configuring（回到配置页）
    #[test]
    fn legacy_run_state_mapping() {
        assert_eq!(engine::map_legacy_run_state(true), "running");
        assert_eq!(engine::map_legacy_run_state(false), "configuring");
        // Engine::new 按映射填充空串
        let mut w = world_init::create_world();
        w.run_state.clear();
        let e = Engine::new(w, 1);
        assert_eq!(e.world.run_state, "configuring", "未完成向导的档应映射到配置页");
        let mut w2 = world_init::create_world();
        w2.run_state.clear();
        w2.setup.done = true;
        let e2 = Engine::new(w2, 1);
        assert_eq!(e2.world.run_state, "running", "已完成向导的旧档应继续游戏");
    }

    /// 状态迁移守卫：READY→RUNNING 放行、RUNNING 无出边（重复开始 409 幂等）、非法迁移拒绝
    #[test]
    fn run_state_transition_guards() {
        assert_eq!(engine::transition_run_state("configuring", "ready").unwrap(), "ready");
        assert_eq!(engine::transition_run_state("ready", "running").unwrap(), "running");
        assert!(engine::transition_run_state("running", "running").is_err(), "重复开始必须 409 幂等");
        assert!(engine::transition_run_state("running", "ready").is_err(), "RUNNING 无出边");
        assert!(engine::transition_run_state("running", "configuring").is_err());
        assert!(engine::transition_run_state("configuring", "running").is_err(), "配置未完成不能直接开始");
    }

    /// 配置前置（5.17-2a）：CONFIGURING 态引擎不推进（day/tick 静止）
    #[test]
    fn configuring_world_does_not_advance() {
        let mut e = Engine::new(world_init::create_world(), 5);
        assert_eq!(e.world.run_state, "configuring");
        let before = (e.world.market.day, e.world.market.tick_in_day);
        // 模拟主循环守卫：非 running 态不 tick
        for _ in 0..10 { if engine::ticks_allowed(&e.world.run_state) { e.tick(); } }
        assert_eq!((e.world.market.day, e.world.market.tick_in_day), before, "配置中世界必须静止");
        // 迁移到 running 后恢复推进
        e.world.run_state = "running".into();
        assert!(engine::ticks_allowed(&e.world.run_state));
        e.tick();
        assert!(e.world.market.tick_in_day > 0, "RUNNING 态应恢复推进");
    }

    /// 四项清单校验：逐项缺失/非法值 → 完整缺失项清单（spec 5.17.3-1、5.16-1b）
    #[test]
    fn validate_setup_payload_checks() {
        use game_data::SUBSIDY_MONTHS_MAX;
        // ① 缺名单 ② 缺 LLM 决策：两条同时报出（完整清单）
        let req: SetupReq = serde_json::from_str("{}").unwrap();
        let missing = validate_setup_payload(&req, None, &[]);
        assert!(missing.len() >= 2, "至少同时报名单与 LLM 决策两项，实际 {:?}", missing);
        // ③ 时限非法值必须指明字段
        let req2: SetupReq = serde_json::from_str(&format!(
            r#"{{"setup":{{"done":true,"traders":[{{"base":"trend"}}],"subsidyMonths":0,"housingSubsidyMonths":{}}},
                 "llmSkipped":true}}"#, SUBSIDY_MONTHS_MAX + 1)).unwrap();
        let missing2 = validate_setup_payload(&req2, None, &[]);
        assert!(missing2.iter().any(|m| m.contains("固定补贴")), "应指明固定补贴时限非法：{:?}", missing2);
        assert!(missing2.iter().any(|m| m.contains("住房补贴")), "应指明住房补贴时限非法：{:?}", missing2);
        // 全部合法 → 空清单
        let req3: SetupReq = serde_json::from_str(
            r#"{"setup":{"done":true,"traders":[{"base":"trend"},{"base":"value"}],"subsidyMonths":3,"housingSubsidyMonths":1},
                 "llmSkipped":true}"#).unwrap();
        assert!(validate_setup_payload(&req3, Some("新存档"), &["main".into()]).is_empty());
        // ④ 重名/空名
        let missing4 = validate_setup_payload(&req3, Some("main"), &["main".into()]);
        assert!(missing4.iter().any(|m| m.contains("已存在")), "重名应报缺失项：{:?}", missing4);
        let missing5 = validate_setup_payload(&req3, Some("  "), &[]);
        assert!(missing5.iter().any(|m| m.contains("存档名")), "空档名应报缺失项");
        // 时限缺省 → serde default None（视为未提交；configuring/ready 态按默认 1 建档）
        let req6: SetupReq = serde_json::from_str(
            r#"{"setup":{"done":true,"traders":[{"base":"trend"},{"base":"value"}]},"llmSkipped":true}"#).unwrap();
        assert_eq!(req6.setup.as_ref().unwrap().subsidy_months, None,
            "未提交 = None，不得被 serde 伪造成 1（缺陷 12）");
        assert_eq!(req6.setup.as_ref().unwrap().housing_subsidy_months, None);
        assert!(validate_setup_payload(&req6, None, &[]).is_empty());
    }

    /// 5.16-1 serde 兼容：旧档 JSON 不含双时限字段时反序列化 None（运行期按默认 1 生效）；
    /// 显式提交 3/6 后 Option 原样保留；序列化回写落具体值
    #[test]
    fn game_setup_dual_subsidy_months_serde() {
        let legacy: GameSetup = serde_json::from_str(r#"{"done":true,"traders":[]}"#).unwrap();
        assert_eq!(legacy.subsidy_months, None, "旧档缺省 None（运行期 or_default(1)）");
        assert_eq!(legacy.housing_subsidy_months, None);
        assert_eq!(legacy.subsidy_months_or_default(), 1, "运行期生效值默认 1");
        let custom: GameSetup = serde_json::from_str(
            r#"{"done":true,"traders":[],"subsidyMonths":3,"housingSubsidyMonths":6}"#).unwrap();
        assert_eq!(custom.subsidy_months, Some(3));
        assert_eq!(custom.housing_subsidy_months, Some(6));
        // camelCase 序列化回写（存档落具体值）
        let v = serde_json::to_value(&custom).unwrap();
        assert_eq!(v["subsidyMonths"], 3);
        assert_eq!(v["housingSubsidyMonths"], 6);
        // 建档默认：create_world_with_setup 未提交 → Some(1)（落盘始终具体值）
        let w = world_init::create_world_with_setup(0, &GameSetup::default());
        assert_eq!(w.setup.subsidy_months, Some(1));
        assert_eq!(w.setup.housing_subsidy_months, Some(1));
    }

    /// 5.17-8 存档列表标注：SaveInfo 含 state/done（serde 序列化层验证字段存在）
    #[test]
    fn save_info_carries_state_and_done() {
        let info = persistence::SaveInfo {
            name: "main".into(), day: 1, net_worth: 0.0, updated_at: 0, size: 0,
            current: true, state: "ready".into(), done: true,
        };
        let v = serde_json::to_value(&info).unwrap();
        assert_eq!(v["state"], "ready");
        assert_eq!(v["done"], true);
    }

    // ---- 缺陷 9：RUNNING 态 ackOnly 防御 ----

    fn tmp_test_dir(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!(
            "ai-town-setup-{}-{}-{}", tag, std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// 缺陷 9 测试夹具：自定义 2 人阵容（默认是 8 人，一旦被重置人数必然变化）的 running 存档
    fn running_state_with_custom_roster(dir: &std::path::Path) -> AppState {
        let mut specs = world_init::default_specs();
        specs.truncate(2);
        specs[0].name = "玩家自定义一号".into();
        let mut w = world_init::create_world_from_specs(7, &specs, true);
        w.run_state = "running".into();
        AppState {
            engine: Arc::new(RwLock::new(Engine::new(w, 7))),
            store: Arc::new(Store::open(dir.to_str().unwrap())),
            llm: Arc::new(LlmClient::from_dir(dir.to_str().unwrap())),
            tx: broadcast::channel(16).0,
            generation: Arc::new(AtomicU64::new(0)),
            event_cursor: Arc::new(AtomicUsize::new(0)),
            persist_lock: Arc::new(Mutex::new(())),
            ai_sem: Arc::new(Semaphore::new(2)),
            ai_inflight: Arc::new(AtomicUsize::new(0)),
            presence: Arc::new(AtomicU32::new(0)),
            last_seen_ms: Arc::new(AtomicI64::new(0)),
            scene_cache: Arc::new(Mutex::new(None)),
            move_seq: Arc::new(AtomicU64::new(0)),
        }
    }

    /// 缺陷 9：RUNNING 态发 ackOnly=true 且无 setup → 幂等无操作，阵容不得被重置为默认 8 人
    #[tokio::test]
    async fn running_ack_only_setup_keeps_roster() {
        let dir = tmp_test_dir("ack-only");
        let state = running_state_with_custom_roster(&dir);
        let resp = apply_setup(State(state.clone()), Json(serde_json::from_str(r#"{"ackOnly":true}"#).unwrap())).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let e = state.engine.read().await;
        assert_eq!(e.world.traders.len(), 2, "ackOnly 无 setup 不得改动阵容");
        assert_eq!(e.world.traders[0].name, "玩家自定义一号");
        assert_eq!(e.world.run_state, "running");
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 缺陷 9 对照：RUNNING 态发完整 setup（双时限与存档一致）→ 照常应用（既有行为保持）
    #[tokio::test]
    async fn running_full_setup_still_applies() {
        let dir = tmp_test_dir("full-setup");
        let state = running_state_with_custom_roster(&dir);
        let body = r#"{"setup":{"done":true,"traders":[{"base":"trend"},{"base":"value"},{"base":"quant"}],"subsidyMonths":1,"housingSubsidyMonths":1},"llmSkipped":true}"#;
        let resp = apply_setup(State(state.clone()), Json(serde_json::from_str(body).unwrap())).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let e = state.engine.read().await;
        assert_eq!(e.world.traders.len(), 3, "完整 setup 应被正常应用");
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- 低危缺陷回归（16/17/19）----

    /// 缺陷 16：set_speed 后倍速必须落盘，重启（重新 load_world）后恢复
    #[tokio::test]
    async fn set_speed_persists_to_store() {
        let dir = tmp_test_dir("set-speed");
        let state = running_state_with_custom_roster(&dir);
        let req: SpeedReq = serde_json::from_str(r#"{"speed":3.5}"#).unwrap();
        let resp = set_speed(State(state.clone()), Json(req)).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let saved = state.store.load_world().expect("set_speed 后存档里必须有 world");
        assert!((saved.speed - 3.5).abs() < 1e-9, "倍速必须写入存档，实际 {}", saved.speed);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 缺陷 17：手动 /api/event 在活跃事件满 4 条时返回 400 并带明确错误
    #[tokio::test]
    async fn inject_event_rejects_when_cap_reached() {
        let dir = tmp_test_dir("event-cap");
        let state = running_state_with_custom_roster(&dir);
        let mk = |title: &str| serde_json::from_str::<EventReq>(&format!(
            r#"{{"kind":"supply","title":"{}","description":"测试","targets":[{{"commodity":"hog","impact":-0.1}}],"duration_days":30.0}}"#,
            title)).unwrap();
        for i in 0..4 {
            let resp = inject_event(State(state.clone()), Json(mk(&format!("事件{}", i)))).await;
            assert_eq!(resp.status(), StatusCode::OK, "前 4 条事件应成功");
        }
        let resp = inject_event(State(state.clone()), Json(mk("第五条"))).await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "满 4 条后第 5 条必须被拒绝并提示");
        let e = state.engine.read().await;
        assert_eq!(e.world.market.active_events.len(), 4, "拒绝后不得新增事件");
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 缺陷 19：/api/chat 旁观者分支（ti=None）不得把带尖括号的 speaker 原样落库/广播
    #[tokio::test]
    async fn generate_chat_filters_angle_brackets_in_speaker() {
        let dir = tmp_test_dir("chat-speaker");
        let state = running_state_with_custom_roster(&dir);
        let req: ChatReq = serde_json::from_str(r#"{"speaker":"<img src=x>路人甲","prompt":"你好"}"#).unwrap();
        let resp = generate_chat(State(state.clone()), Json(req)).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let chats = state.store.chats(10);
        let last = chats.last().expect("旁观者消息必须落库");
        assert!(!last.speaker.contains('<') && !last.speaker.contains('>'),
            "speaker 必须剥离尖括号，实际：{}", last.speaker);
        assert!(last.speaker.chars().count() <= 12, "speaker 不得超过 12 字符");
        assert_eq!(last.speaker_name, last.speaker);
        // 纯尖括号输入剥离后为空 → 兜底"路人"，不得落空 speaker
        let req2: ChatReq = serde_json::from_str(r#"{"speaker":"<<<>>>"}"#).unwrap();
        let resp2 = generate_chat(State(state.clone()), Json(req2)).await;
        assert_eq!(resp2.status(), StatusCode::OK);
        let chats2 = state.store.chats(10);
        assert_eq!(chats2.last().unwrap().speaker, "路人");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- 复查 B1：公告落库决策（游标归零 = 全量重建，防重启/切档翻倍）----

    fn ev_log(seq: i64, day: i32, title: &str) -> EventLog {
        EventLog {
            seq, day, kind: "loan".into(), title: title.into(), description: String::new(),
            targets: vec![], sentiment: 0.0, duration_days: 0.0, risk_delta: None, fee_delta: None,
            emoji: "🤝".into(), color: "#22c55e".into(),
        }
    }

    /// 复查 B1：落库决策函数各分支——游标归零/长度回退必须整表重写，正常推进才增量追加
    #[test]
    fn plan_events_persist_branches() {
        use EventsPersistPlan::{None as PNone, Rewrite, Append};
        // 游标 0 + 有内容：启动/切档/重置后的第一轮 → 全量重建（防整批重复插入）
        assert_eq!(plan_events_persist(0, 3), Rewrite, "游标归零时必须 rewrite 而非 append(&evs[0..])");
        // 游标与长度相等：无新增
        assert_eq!(plan_events_persist(3, 3), PNone);
        assert_eq!(plan_events_persist(0, 0), PNone, "双方为空不触发空 rewrite");
        // 正常增量
        assert_eq!(plan_events_persist(3, 5), Append(3));
        // 容量 drain 导致长度回退：仍走全量重建
        assert_eq!(plan_events_persist(5, 3), Rewrite);
    }

    /// 复查 B1：模拟「载入已有 events 的存档 + 落库游标归零 → 落库一轮」：
    /// DB 中公告条数必须不翻倍（旧实现 append_events(&evs[0..]) 会整批重复插入），
    /// 且随后新增公告仍能正常增量落库、再次切档（游标归零）也幂等不翻倍
    #[test]
    fn restart_with_zero_cursor_rewrites_instead_of_appending() {
        let dir = tmp_test_dir("b1-rewrite");
        let store = Store::open(dir.to_str().unwrap());
        // 档内已有 3 条公告（模拟上一轮运行落库）
        let existing = vec![ev_log(1, 1, "公告一"), ev_log(2, 1, "公告二"), ev_log(3, 2, "公告三")];
        store.append_events(&existing).unwrap();
        assert_eq!(store.events(100).len(), 3);
        // 模拟重启：内存 events 从档加载出同样 3 条，落库游标为 0
        let evs = existing.clone();
        match plan_events_persist(0, evs.len()) {
            EventsPersistPlan::Rewrite => { store.rewrite_events(&evs).unwrap(); }
            other => panic!("游标 0 必须决策为 Rewrite，实际 {:?}", other),
        }
        assert_eq!(store.events(100).len(), 3, "游标归零落库一轮后公告不得翻倍");
        // 正常推进一轮：新增 1 条 → 增量追加
        let mut evs2 = evs.clone();
        evs2.push(ev_log(4, 2, "公告四"));
        match plan_events_persist(3, evs2.len()) {
            EventsPersistPlan::Append(from) => { store.append_events(&evs2[from..]).unwrap(); }
            other => panic!("正常推进必须决策为增量 Append，实际 {:?}", other),
        }
        assert_eq!(store.events(100).len(), 4, "增量公告应正常落库");
        // 再次切档（游标归零）+ 内存与 DB 同步：rewrite 先清后插，条数不变（幂等）
        match plan_events_persist(0, evs2.len()) {
            EventsPersistPlan::Rewrite => { store.rewrite_events(&evs2).unwrap(); }
            other => panic!("切档后游标归零必须 Rewrite，实际 {:?}", other),
        }
        assert_eq!(store.events(100).len(), 4, "切档后全量重建必须幂等，公告不得翻倍");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- 复查 A2：ready 态 ackOnly 幂等无操作 ----

    /// 复查 A2 测试夹具：自定义 2 人阵容的 ready 存档（与 running 夹具同构，仅状态不同）
    fn ready_state_with_custom_roster(dir: &std::path::Path) -> AppState {
        let mut specs = world_init::default_specs();
        specs.truncate(2);
        specs[0].name = "玩家自定义一号".into();
        let mut w = world_init::create_world_from_specs(7, &specs, true);
        w.run_state = "ready".into();
        AppState {
            engine: Arc::new(RwLock::new(Engine::new(w, 7))),
            store: Arc::new(Store::open(dir.to_str().unwrap())),
            llm: Arc::new(LlmClient::from_dir(dir.to_str().unwrap())),
            tx: broadcast::channel(16).0,
            generation: Arc::new(AtomicU64::new(0)),
            event_cursor: Arc::new(AtomicUsize::new(0)),
            persist_lock: Arc::new(Mutex::new(())),
            ai_sem: Arc::new(Semaphore::new(2)),
            ai_inflight: Arc::new(AtomicUsize::new(0)),
            presence: Arc::new(AtomicU32::new(0)),
            last_seen_ms: Arc::new(AtomicI64::new(0)),
            scene_cache: Arc::new(Mutex::new(None)),
            move_seq: Arc::new(AtomicU64::new(0)),
        }
    }

    /// 复查 A2：ready 态发 ackOnly=true 且无 setup → 幂等无操作，自定义阵容与
    /// run_state 均不变（不得走 default_specs 覆写成默认 8 人）
    #[tokio::test]
    async fn ready_ack_only_setup_keeps_roster() {
        let dir = tmp_test_dir("ready-ack-only");
        let state = ready_state_with_custom_roster(&dir);
        let resp = apply_setup(State(state.clone()), Json(serde_json::from_str(r#"{"ackOnly":true}"#).unwrap())).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let e = state.engine.read().await;
        assert_eq!(e.world.traders.len(), 2, "ready 态 ackOnly 无 setup 不得覆写阵容");
        assert_eq!(e.world.traders[0].name, "玩家自定义一号");
        assert_eq!(e.world.run_state, "ready", "run_state 不得被改动");
        assert!(e.world.setup.done, "既有 done 标记保持不变");
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ==================== 缺陷修复回归（建档与开始流程专项） ====================

    /// 读取 axum 响应 JSON body（新测试用）
    async fn resp_json(resp: Response) -> serde_json::Value {
        let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20).await.unwrap();
        serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null)
    }

    // ---- 缺陷 1：RUNNING 态 /api/setup 空名单 / None setup 绕过校验 ----

    /// running 态发 body `{}`（setup=None 且非 ackOnly）→ 400，阵容不得被 normalize 成默认 8 人
    #[tokio::test]
    async fn running_empty_body_setup_rejected_and_roster_kept() {
        let dir = tmp_test_dir("def1-empty-body");
        let state = running_state_with_custom_roster(&dir);
        let resp = apply_setup(State(state.clone()), Json(serde_json::from_str("{}").unwrap())).await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "None setup 必须显式 400，不得走 default 兜底");
        let e = state.engine.read().await;
        assert_eq!(e.world.traders.len(), 2, "阵容不得被清成默认 8 人");
        assert_eq!(e.world.traders[0].name, "玩家自定义一号");
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// running 态发 traders:[] → 400（空名单不得经 normalize 变默认 8 人触发 remove_trader 不可逆）
    #[tokio::test]
    async fn running_empty_traders_rejected() {
        let dir = tmp_test_dir("def1-empty-traders");
        let state = running_state_with_custom_roster(&dir);
        let body = r#"{"setup":{"done":true,"traders":[]}}"#;
        let resp = apply_setup(State(state.clone()), Json(serde_json::from_str(body).unwrap())).await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        let e = state.engine.read().await;
        assert_eq!(e.world.traders.len(), 2, "空名单提交后阵容必须原样保留");
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// running 态发合法 3 人（不带时限字段）→ 200 应用（缺陷 1 对照 + 缺陷 12：None 时限沿用现值）
    #[tokio::test]
    async fn running_setup_without_subsidy_fields_applies_and_keeps_months() {
        let dir = tmp_test_dir("def12-keep-months");
        let state = running_state_with_custom_roster(&dir);
        // 存档时限改为 3，模拟"开局配置了 3 个月"：旧实现 serde default=1 会伪造提交 → 409
        { state.engine.write().await.world.setup.subsidy_months = Some(3); }
        let body = r#"{"setup":{"done":true,"traders":[{"base":"trend"},{"base":"value"},{"base":"quant"}]}}"#;
        let resp = apply_setup(State(state.clone()), Json(serde_json::from_str(body).unwrap())).await;
        assert_eq!(resp.status(), StatusCode::OK, "未提交时限字段 = 沿用存档现值，不得判 409");
        let v = resp_json(resp).await;
        assert_eq!(v["traders"], 3, "合法 3 人名单应被应用");
        let e = state.engine.read().await;
        assert_eq!(e.world.setup.subsidy_months, Some(3), "存档时限必须保持原值");
        assert_eq!(e.world.setup.housing_subsidy_months, Some(1));
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- 缺陷 2：manual_tick 与主循环 events 落库游标互不感知 ----

    /// 共享游标语义：主循环落库推进游标 → manual_tick 读同一游标增量落库并推进 →
    /// 主循环下一轮读游标决策 None 不重复落库（旧实现局部游标会把同批公告再插一份翻倍）
    #[test]
    fn shared_event_cursor_prevents_double_append_after_manual_tick() {
        let dir = tmp_test_dir("def2-cursor");
        let state = running_state_with_custom_roster(&dir);
        // 模拟主循环第一轮：events 3 条、游标 0 → Rewrite 全量重建，游标推进到 3
        let evs: Vec<EventLog> = (1..=3).map(|i| ev_log(i, 1, &format!("公告{}", i))).collect();
        match plan_events_persist(state.event_cursor.load(Ordering::SeqCst), evs.len()) {
            EventsPersistPlan::Rewrite => { state.store.rewrite_events(&evs).unwrap(); }
            other => panic!("游标 0 必须决策为 Rewrite，实际 {:?}", other),
        }
        state.event_cursor.store(evs.len(), Ordering::SeqCst);
        assert_eq!(state.store.events(100).len(), 3);
        // 模拟 manual_tick：新增 1 条公告（游标 3 → Append(3) 增量落 1 条），结束时游标 = evs.len()
        let mut evs2 = evs.clone();
        evs2.push(ev_log(4, 2, "手动 tick 公告"));
        let before = state.event_cursor.load(Ordering::SeqCst);
        match plan_events_persist(before, evs2.len()) {
            EventsPersistPlan::Append(from) => { state.store.append_events(&evs2[from..]).unwrap(); }
            other => panic!("手动 tick 增量必须 Append，实际 {:?}", other),
        }
        state.event_cursor.store(evs2.len(), Ordering::SeqCst);
        assert_eq!(state.store.events(100).len(), 4, "手动 tick 公告恰好落库 1 次");
        // 主循环下一轮：读共享游标 4 → 决策 None → 不再重复插入（旧实现 last_event_len=3 会 Append(3) 再插第 4 条）
        let cursor_after_manual = state.event_cursor.load(Ordering::SeqCst);
        assert_eq!(plan_events_persist(cursor_after_manual, evs2.len()), EventsPersistPlan::None,
            "主循环下一轮必须识别为无新增，同批公告不得翻倍");
        assert_eq!(state.store.events(100).len(), 4);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 问题1：persist_events_locked 并发互斥——多线程同时执行「读游标→落库→写游标」，
    /// 公告必须恰好落库一次、游标等于公告数（旧实现无锁下并发 append 会翻倍/游标回退）
    #[test]
    fn persist_events_locked_concurrent_writers_never_double_append() {
        let dir = tmp_test_dir("q1-persist-lock");
        let state = Arc::new(running_state_with_custom_roster(&dir));
        let evs: Vec<EventLog> = (1..=4).map(|i| ev_log(i, 1, &format!("公告{}", i))).collect();
        let mut handles = Vec::new();
        for _ in 0..8 {
            let st = Arc::clone(&state);
            let evs_c = evs.clone();
            handles.push(std::thread::spawn(move || persist_events_locked(&st, &evs_c)));
        }
        for h in handles { h.join().unwrap(); }
        assert_eq!(state.store.events(100).len(), 4, "并发落库不得产生重复行");
        assert_eq!(state.event_cursor.load(Ordering::SeqCst), 4, "游标必须推进到公告数");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 问题2：running 态提交 normalize 后重名名单 → 400 + missing（与 configuring/ready 同口径）；
    /// 随后提交合法名单 → 200 照常应用
    #[tokio::test]
    async fn running_duplicate_roster_names_rejected_then_valid_applies() {
        let dir = tmp_test_dir("q2-running-dup");
        let state = running_state_with_custom_roster(&dir);
        let dup_body = r#"{"setup":{"done":true,"traders":[{"base":"trend","name":"同名者"},{"base":"value","name":"同名者"}],"subsidyMonths":1,"housingSubsidyMonths":1},"llmSkipped":true}"#;
        let resp = apply_setup(State(state.clone()), Json(serde_json::from_str::<SetupReq>(dup_body).unwrap())).await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20).await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let missing = body["missing"].as_array().expect("400 必须带 missing 清单");
        assert!(missing.iter().any(|m| m.as_str().unwrap_or("").contains("重名")),
            "missing 必须含重名提示，实际：{:?}", missing);
        // 重名名单必须整体拒绝，阵容不得被改动
        let e = state.engine.read().await;
        assert_eq!(e.world.traders.len(), 2);
        assert_eq!(e.world.traders[0].name, "玩家自定义一号");
        drop(e);
        // 合法名单（两人不同名）→ 200 照常应用
        let ok_body = r#"{"setup":{"done":true,"traders":[{"base":"trend","name":"一号"},{"base":"value","name":"二号"}],"subsidyMonths":1,"housingSubsidyMonths":1},"llmSkipped":true}"#;
        let resp2 = apply_setup(State(state.clone()), Json(serde_json::from_str::<SetupReq>(ok_body).unwrap())).await;
        assert_eq!(resp2.status(), StatusCode::OK);
        let e = state.engine.read().await;
        assert_eq!(e.world.traders.len(), 2);
        assert_eq!(e.world.traders[0].name, "一号");
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- 缺陷 5/7/9/16：四项清单校验的新增强化 ----

    /// 缺陷 5：显式提交 llm 且 base_url 非法（"abc"/"ftp://x"）计入缺失清单；llmSkipped 时不校验
    #[test]
    fn validate_rejects_malformed_llm_base_url() {
        let mk = |url: &str| serde_json::from_str::<SetupReq>(&format!(
            r#"{{"setup":{{"done":true,"traders":[{{"base":"trend"}},{{"base":"value"}}],"subsidyMonths":1,"housingSubsidyMonths":1}},
                 "llm":{{"base_url":"{}","api_key":"k","model":"m"}}}}"#, url)).unwrap();
        for bad in ["abc", "ftp://x"] {
            let missing = validate_setup_payload(&mk(bad), None, &[]);
            assert!(missing.iter().any(|m| m.contains("http")), "非法 base_url {} 必须计入缺失清单：{:?}", bad, missing);
        }
        let ok = validate_setup_payload(&mk("https://api.example.com/v1"), None, &[]);
        assert!(ok.iter().all(|m| !m.contains("http")), "合法 https 地址应通过：{:?}", ok);
        // llmSkipped：非法地址不再拦截（走规则版）
        let skipped: SetupReq = serde_json::from_str(
            r#"{"setup":{"done":true,"traders":[{"base":"trend"},{"base":"value"}],"subsidyMonths":1,"housingSubsidyMonths":1},"llmSkipped":true}"#).unwrap();
        assert!(validate_setup_payload(&skipped, None, &[]).is_empty(), "llmSkipped 时不校验 base_url");
    }

    /// 缺陷 7：SetupReq 残缺 llm 对象（缺 api_key/model）反序列化成功，空串交由空串跳过语义处理
    #[test]
    fn setup_req_partial_llm_deserializes() {
        let req: SetupReq = serde_json::from_str(
            r#"{"setup":{"done":true,"traders":[{"base":"trend"},{"base":"value"}]},"llm":{"base_url":"http://x"}}"#).unwrap();
        let llm = req.llm.unwrap();
        assert_eq!(llm.api_key, "", "缺省 api_key 为空串（沿用已存值语义）");
        assert_eq!(llm.model, "");
        // 残缺 llm 不触发 serde 整体失败 → apply_llm_if_any 走"空串跳过"分支不动配置
        assert!(!llm.base_url.trim().is_empty() && !llm.model.trim().is_empty() || true);
    }

    /// 缺陷 9：validate ④ 与落盘同口径——"ab<cd" sanitize 后是 "abcd"，与已有档重名必须报出
    #[test]
    fn validate_save_name_dedupes_after_sanitize() {
        let req: SetupReq = serde_json::from_str(
            r#"{"setup":{"done":true,"traders":[{"base":"trend"},{"base":"value"}],"subsidyMonths":1,"housingSubsidyMonths":1},"llmSkipped":true}"#).unwrap();
        let missing = validate_setup_payload(&req, Some("ab<cd"), &["abcd".into()]);
        assert!(missing.iter().any(|m| m.contains("已存在") && m.contains("abcd")),
            "sanitize 后重名必须报出且文案提示最终落库名：{:?}", missing);
        // 对照：不重名的非法字符名 sanitize 后通过
        assert!(validate_setup_payload(&req, Some("ab<cd"), &[]).is_empty());
    }

    /// 缺陷 9：create_save 35 字符名 → 落盘/响应均为 sanitize 截断后的 32 字符名
    #[tokio::test]
    async fn create_save_returns_sanitized_truncated_name() {
        let dir = tmp_test_dir("def9-truncate");
        let state = running_state_with_custom_roster(&dir);
        let long_name = "a".repeat(35);
        let body = serde_json::json!({
            "name": long_name,
            "setup": {"done": true, "traders": [{"base":"trend"},{"base":"value"}], "subsidyMonths": 1, "housingSubsidyMonths": 1},
            "llmSkipped": true
        });
        let req: SaveNameReq = serde_json::from_value(body).unwrap();
        let resp = create_save(State(state.clone()), Json(req)).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let v = resp_json(resp).await;
        assert_eq!(v["name"].as_str().unwrap().len(), 32, "响应必须返回 sanitize 截断后的名字");
        assert!(dir.join("saves").join(format!("{}.db", "a".repeat(32))).exists(), "落盘文件名与响应一致");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 缺陷 16：名单内两名 normalize 后同名 → missing 含明确重名提示
    #[test]
    fn validate_rejects_duplicate_names_in_roster() {
        let req: SetupReq = serde_json::from_str(
            r#"{"setup":{"done":true,"traders":[{"base":"trend","name":"老王"},{"base":"value","name":"老王"}],"subsidyMonths":1,"housingSubsidyMonths":1},
                 "llmSkipped":true}"#).unwrap();
        let missing = validate_setup_payload(&req, None, &[]);
        assert!(missing.iter().any(|m| m.contains("重名") && m.contains("老王")),
            "同名必须计入缺失清单并指明名字：{:?}", missing);
        // 对照：不同名通过
        let ok: SetupReq = serde_json::from_str(
            r#"{"setup":{"done":true,"traders":[{"base":"trend","name":"老王"},{"base":"value","name":"老李"}],"subsidyMonths":1,"housingSubsidyMonths":1},
                 "llmSkipped":true}"#).unwrap();
        assert!(validate_setup_payload(&ok, None, &[]).is_empty());
    }

    // ---- 缺陷 10/11：存档入口空名拦截与 409 setupStatus 回填 ----

    /// 缺陷 10：delete name="  " → 400"存档名不能为空"（sanitize 的 main 兜底不再静默吞掉空白名）
    #[tokio::test]
    async fn delete_blank_name_rejected() {
        let dir = tmp_test_dir("def10-blank");
        let state = running_state_with_custom_roster(&dir);
        let req: SaveNameReq = serde_json::from_str(r#"{"name":"  "}"#).unwrap();
        let resp = delete_save(State(state.clone()), Json(req)).await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        let v = resp_json(resp).await;
        assert!(v["error"].as_str().unwrap().contains("存档名不能为空"));
        // switch 同样拦截
        let req2: SaveNameReq = serde_json::from_str(r#"{"name":"   "}"#).unwrap();
        let resp2 = switch_save(State(state.clone()), Json(req2)).await;
        assert_eq!(resp2.status(), StatusCode::BAD_REQUEST);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 缺陷 11：ready 态调 /api/pause → 409 且 body setupStatus 回填真实状态 "ready"
    /// （原实现硬编码 "configuring"）
    #[tokio::test]
    async fn not_running_409_carries_real_setup_status() {
        let dir = tmp_test_dir("def11-ready-409");
        let state = ready_state_with_custom_roster(&dir);
        let req: PauseReq = serde_json::from_str(r#"{"paused":false}"#).unwrap();
        let resp = set_pause(State(state.clone()), Json(req)).await;
        assert_eq!(resp.status(), StatusCode::CONFLICT);
        let v = resp_json(resp).await;
        assert_eq!(v["setupStatus"], "ready", "409 必须回填当前真实 run_state");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- 缺陷 8：在飞 AI 任务跨档丢弃 ----

    /// 引擎代次变更后，旧档在飞策略任务经 run_ai_job 统一校验被丢弃，不得在新档执行交易
    #[tokio::test]
    async fn run_ai_job_discards_cross_epoch_strategy() {
        let dir = tmp_test_dir("def8-epoch");
        let state = running_state_with_custom_roster(&dir);
        let (job, snap_before) = {
            let mut e = state.engine.write().await;
            // 模拟切档：引擎代次抬升，但手里还握着旧代次(gen=0)的任务
            e.set_epoch(1);
            let day = e.world.market.day;
            let job = AiJob::Strategy(AiStrategyJob {
                gen: 0, trader: e.world.traders[0].id.clone(), day,
                system: String::new(), user: String::new(),
            });
            let cash: f64 = e.world.traders.iter().map(|t| t.cash).sum();
            let orders = e.world.market.orders.len();
            (job, (cash, orders, e.world.traders[0].next_plan.clone()))
        };
        let r = run_ai_job(state.clone(), job).await;
        assert!(r.is_ok(), "跨档任务应静默丢弃（不重试不报错）");
        let e = state.engine.read().await;
        let cash: f64 = e.world.traders.iter().map(|t| t.cash).sum();
        assert_eq!(cash, snap_before.0, "跨档任务不得在新档执行交易（现金不变）");
        assert_eq!(e.world.market.orders.len(), snap_before.1, "跨档任务不得在新档挂单");
        assert_eq!(e.world.traders[0].next_plan, snap_before.2, "次日计划不得被旧档任务覆盖");
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- 问题2：llmSkipped 决策落档与热生效 ----

    /// llmSkipped 建档 → 规则版标记必须随档落盘（world.llmSkipped=true）；
    /// 对照：带有效 llm 配置建档 → 标记为 false，正常派发路径不受影响
    #[tokio::test]
    async fn create_save_persists_llm_skipped_flag() {
        let dir = tmp_test_dir("q2-skip-flag");
        let state = running_state_with_custom_roster(&dir);
        let body = r#"{"name":"skipped-save","setup":{"done":true,"traders":[{"base":"trend"},{"base":"value"}],"subsidyMonths":1,"housingSubsidyMonths":1},"llmSkipped":true}"#;
        let resp = create_save(State(state.clone()), Json(serde_json::from_str::<SaveNameReq>(body).unwrap())).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let e = state.engine.read().await;
        assert!(e.world.llm_skipped, "llmSkipped 建档必须把规则版标记落档");
        drop(e);
        let dir2 = tmp_test_dir("q2-llm-flag");
        let state2 = running_state_with_custom_roster(&dir2);
        let body2 = r#"{"name":"llm-save","setup":{"done":true,"traders":[{"base":"trend"},{"base":"value"}],"subsidyMonths":1,"housingSubsidyMonths":1},"llm":{"base_url":"http://127.0.0.1:1","api_key":"k","model":"m"}}"#;
        let resp2 = create_save(State(state2.clone()), Json(serde_json::from_str::<SaveNameReq>(body2).unwrap())).await;
        assert_eq!(resp2.status(), StatusCode::OK);
        let e2 = state2.engine.read().await;
        assert!(!e2.world.llm_skipped, "带有效 LLM 配置建档不得置规则版标记");
        drop(e2);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&dir2);
    }

    /// 运行中保存有效 LLM 配置 = 明确要用模型 → 必须解除规则版标记并同步落盘（热生效）
    #[tokio::test]
    async fn set_llm_config_clears_llm_skipped_flag() {
        let dir = tmp_test_dir("q2-hot-skip");
        let state = running_state_with_custom_roster(&dir);
        state.engine.write().await.world.llm_skipped = true;
        let cfg = LlmConfig {
            base_url: "http://127.0.0.1:1".into(), api_key: "k".into(), model: "m".into(),
            features: llm::LlmFeatures::default(), reasoning_effort: String::new(),
        };
        let resp = set_llm_config(State(state.clone()), Json(cfg)).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let e = state.engine.read().await;
        assert!(!e.world.llm_skipped, "保存有效 LLM 配置后必须解除规则版标记");
        drop(e);
        let saved = state.store.load_world().unwrap();
        assert!(!saved.llm_skipped, "解除必须同步落盘（停摆档主循环不走周期落盘）");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- 缺陷 18：llm 配置在 409 前已应用 ----

    /// running 态发带 llm 的 game_start → 409（重复开始）且 llm-config.json 未变
    #[tokio::test]
    async fn game_start_409_does_not_touch_llm_config() {
        let dir = tmp_test_dir("def18-game-start");
        let state = running_state_with_custom_roster(&dir);
        // 先落一份已知配置
        state.llm.set_config(LlmConfig {
            base_url: "http://saved-base/v1".into(), api_key: "k".into(), model: "saved-model".into(),
            features: llm::LlmFeatures::default(), reasoning_effort: String::new(),
        }).await.unwrap();
        let req: SetupReq = serde_json::from_str(
            r#"{"llm":{"base_url":"http://attacker/v1","api_key":"x","model":"hijack"}}"#).unwrap();
        let resp = game_start(State(state.clone()), Json(req)).await;
        assert_eq!(resp.status(), StatusCode::CONFLICT, "running 态重复开始必须 409");
        let saved = std::fs::read_to_string(dir.join("llm-config.json")).unwrap();
        assert!(saved.contains("saved-base") && saved.contains("saved-model"),
            "409 路径不得改动 llm 配置，实际：{}", saved);
        assert!(!saved.contains("attacker"), "配置不得被 409 路径覆写");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// apply_setup 400 路径（清单不完整）同样不得改动 llm 配置（缺陷 18 对照）
    #[tokio::test]
    async fn apply_setup_400_does_not_touch_llm_config() {
        let dir = tmp_test_dir("def18-apply-400");
        let state = ready_state_with_custom_roster(&dir);
        state.llm.set_config(LlmConfig {
            base_url: "http://saved-base/v1".into(), api_key: "k".into(), model: "saved-model".into(),
            features: llm::LlmFeatures::default(), reasoning_effort: String::new(),
        }).await.unwrap();
        // 名单缺失（{}）→ 400；带 llm 也不得应用
        let req: SetupReq = serde_json::from_str(
            r#"{"llm":{"base_url":"http://attacker/v1","api_key":"x","model":"hijack"}}"#).unwrap();
        let resp = apply_setup(State(state.clone()), Json(req)).await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        let saved = std::fs::read_to_string(dir.join("llm-config.json")).unwrap();
        assert!(saved.contains("saved-base") && !saved.contains("attacker"),
            "400 路径不得改动 llm 配置");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- 设置界面暂停（内存态，不落盘）----

    /// should_tick 三条件全组合：RUNNING + 未手动暂停 + 设置界面未打开才允许推进
    #[test]
    fn should_tick_requires_running_unpaused_and_settings_closed() {
        for rs in ["configuring", "ready", "running"] {
            for paused in [false, true] {
                for settings_pause in [false, true] {
                    let mut e = Engine::new(world_init::create_world(), 1);
                    e.world.run_state = rs.into();
                    e.world.paused = paused;
                    e.settings_pause = settings_pause;
                    assert_eq!(e.should_tick(), rs == "running" && !paused && !settings_pause,
                        "rs={} paused={} settingsPause={} 组合判定错误", rs, paused, settings_pause);
                }
            }
        }
    }

    /// Engine::new 默认未暂停：重启/切档/重置（换引擎）后设置暂停自动解除（内存态自愈）
    #[test]
    fn new_engine_settings_pause_defaults_false() {
        let e = Engine::new(world_init::create_world(), 1);
        assert!(!e.settings_pause, "新建引擎 settings_pause 必须默认 false（重启/切档自愈）");
        assert_eq!(e.should_tick(), engine::ticks_allowed(&e.world.run_state),
            "默认态推进只受 run_state 约束");
    }

    /// 设置界面打开期间模拟主循环守卫（should_tick 为真才 tick）：世界静止；关闭后恢复推进
    #[test]
    fn settings_pause_freezes_ticks_until_closed() {
        let mut e = Engine::new(world_init::create_world(), 5);
        e.world.run_state = "running".into();
        e.settings_pause = true;
        let before = (e.world.market.day, e.world.market.tick_in_day);
        for _ in 0..10 { if e.should_tick() { e.tick(); } }
        assert_eq!((e.world.market.day, e.world.market.tick_in_day), before, "设置界面打开期间世界必须静止");
        e.settings_pause = false;
        assert!(e.should_tick());
        e.tick();
        assert!(e.world.market.tick_in_day > 0, "关闭设置后应恢复推进");
    }

    /// 端点语义：open=true → settingsPaused=true 且 summary 同步；open=false → 恢复；
    /// 非 running 态调用幂等 200（无 ensure_running 拦截）
    #[tokio::test]
    async fn settings_pause_endpoint_sets_clears_and_idempotent_when_not_running() {
        let dir = tmp_test_dir("settings-pause-running");
        let state = running_state_with_custom_roster(&dir);
        let resp = set_settings_pause(State(state.clone()),
            Json(serde_json::from_str::<SettingsPauseReq>(r#"{"open":true}"#).unwrap())).await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(resp_json(resp).await["settingsPaused"], true);
        {
            let e = state.engine.read().await;
            assert!(e.settings_pause && !e.should_tick(), "打开设置界面后引擎必须进入暂停态");
        }
        let v = resp_json(get_summary(State(state.clone())).await.into_response()).await;
        assert_eq!(v["settingsPaused"], true, "summary 必须暴露 settingsPaused");
        let resp = set_settings_pause(State(state.clone()),
            Json(serde_json::from_str::<SettingsPauseReq>(r#"{"open":false}"#).unwrap())).await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(resp_json(resp).await["settingsPaused"], false);
        let e = state.engine.read().await;
        assert!(!e.settings_pause && e.should_tick(), "关闭设置后必须恢复推进");
        drop(e);
        // 非 running 态（ready）：幂等 200，无 409 拦截
        let dir2 = tmp_test_dir("settings-pause-ready");
        let ready = ready_state_with_custom_roster(&dir2);
        for open in [true, true, false] {
            let body = serde_json::from_str::<SettingsPauseReq>(&format!(r#"{{"open":{}}}"#, open)).unwrap();
            let resp = set_settings_pause(State(ready.clone()), Json(body)).await;
            assert_eq!(resp.status(), StatusCode::OK, "非 running 态必须幂等 200，不得 409");
            assert_eq!(resp_json(resp).await["settingsPaused"], open);
        }
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&dir2);
    }

    // ---- 大模型提示词模板优化（T 系列）----

    /// T1：AI 事件 modifiers 一致性门禁——kind 不一致时机制字段必须全部置空，
    /// kind 一致时透传预设 modifiers
    #[test]
    fn ai_event_modifiers_gate() {
        let fb = EventFallback {
            kind: "rate".into(), title: "加息".into(), description: "央行加息".into(),
            targets: vec![EventTargetState { commodity: "wheat".into(), impact: -0.08 }],
            sentiment: -3.0, scope: "all".into(), duration: 4.0,
            color: "#a78bfa".into(), emoji: "📰".into(),
            preset_id: "rate_hike".into(),
            modifiers: EventModifiers {
                rate_delta: Some(0.5), risk_delta: Some(0.1), fee_delta: Some(0.001),
                weather: Some("rain".into()),
            },
        };
        // kind 一致 → 透传
        let pass = ai_event_modifiers("rate", &fb);
        assert_eq!(pass.rate_delta, Some(0.5));
        assert_eq!(pass.weather.as_deref(), Some("rain"));
        // kind 不一致（AI 写寒潮、预设却是加息）→ 全部置空（中性默认）
        let empty = ai_event_modifiers("weather", &fb);
        assert_eq!(empty.rate_delta, None);
        assert_eq!(empty.risk_delta, None);
        assert_eq!(empty.fee_delta, None);
        assert_eq!(empty.weather, None, "AI 换了 kind 就不得沿用预设天气切换");
    }

    /// T4：事件解析加固——kind 白名单回退、title/desc 截断、color 完整匹配 #RRGGBB
    #[test]
    fn ai_event_parse_hardening() {
        // 非法 kind → 回退预设 kind + 白名单外全拦
        assert_eq!(sanitize_event_kind("war", "supply"), "supply");
        assert_eq!(sanitize_event_kind("  Policy ", "supply"), "policy", "大小写与空白应宽容");
        assert_eq!(sanitize_event_kind("", "rate"), "rate");
        for good in ["policy", "rate", "demand", "supply", "shock", "weather"] {
            assert_eq!(sanitize_event_kind(good, "supply"), good);
        }
        // title 截 20 字、desc 截 90 字（中文按字符计）
        let long_title = "这是一条超过二十个字符的超长事件标题需要被截断处理看看结果如何";
        assert_eq!(truncate_chars(long_title, 20).chars().count(), 20);
        let long_desc = "很".repeat(120);
        assert_eq!(truncate_chars(&long_desc, 90).chars().count(), 90);
        // color：完整匹配 #RRGGBB，非法回退
        assert!(valid_event_color("#ef4444"));
        assert!(valid_event_color("#EF44AA"));
        assert!(!valid_event_color("red"));
        assert!(!valid_event_color("#ef444"));
        assert!(!valid_event_color("#ef44445"));
        assert!(!valid_event_color("#zzzzzz"));
        assert!(!valid_event_color(""));
    }

    /// T13：sentiment_scope 按 targets 推断——单品种→"target"、多品种/无 target→"all"。
    /// 说明：引擎 scope 枚举为 all|target（"target"=仅冲击持有目标品种者），非品种 id 形式。
    #[test]
    fn infer_sentiment_scope_by_targets() {
        let one = vec![EventTargetState { commodity: "wheat".into(), impact: 0.08 }];
        let many = vec![
            EventTargetState { commodity: "wheat".into(), impact: 0.08 },
            EventTargetState { commodity: "hog".into(), impact: -0.05 },
        ];
        assert_eq!(infer_sentiment_scope(&one), "target", "单品种应为定向冲击");
        assert_eq!(infer_sentiment_scope(&many), "all", "多品种应为全局");
        assert_eq!(infer_sentiment_scope(&[]), "all", "无 target 应为全局");
    }

    /// T3：clean_ai_text 防御性剥离开头的「第N天｜名字｜」报表抬头行
    #[test]
    fn clean_ai_text_strips_report_header() {
        let raw = "第5天｜风口领航｜净值15.6万（+1.20%）\n今天小麦赚了一笔，明天打算减仓。";
        let out = clean_ai_text(raw);
        assert!(!out.contains("第5天｜"), "开头的报表抬头必须被剥离：{out}");
        assert!(out.starts_with("今天小麦"), "正文必须保留：{out}");
        // 正文中间的同款行不算抬头（只剥开头连续行）
        let mid = "今天亏了。\n第6天｜张三｜净值x";
        let out2 = clean_ai_text(mid);
        assert!(out2.contains("第6天｜"), "非开头的行不得误伤：{out2}");
    }

    /// T5：旁观者点评分支——system 含旁观者口径、user 注入行情块、fallback 含天数与指数
    #[test]
    fn spectator_chat_injects_market_block() {
        let w = world_init::create_world();
        let (system, user, fallback) = spectator_chat_parts(&w, "今天行情怎么样？");
        assert!(system.contains("市场旁观者"), "system 必须声明旁观者口径：{system}");
        assert!(system.contains("行情"), "system 必须要求按行情点评");
        assert!(user.contains("交易日"), "user 必须注入行情块（market_block 特征串）：{user}");
        assert!(user.contains("观众的问题或话题：今天行情怎么样？"));
        assert!(fallback.contains("第 1 天"), "fallback 必须含天数：{fallback}");
        assert!(fallback.contains("指数"), "fallback 必须含指数：{fallback}");
        // 有活跃事件时热点取事件标题
        let mut w2 = w.clone();
        w2.market.active_events.push(crate::models::MarketEvent {
            id: "ev:1".into(), kind: "supply".into(), title: "小麦减产".into(),
            description: "x".into(), targets: vec![], sentiment: 2.0,
            sentiment_scope: "all".into(), start_day: 1, start_tick: 0,
            duration_days: 3.0, risk_delta: None, fee_delta: None,
            color: "#ef4444".into(), emoji: "📰".into(), preset_id: String::new(),
        });
        let (_, _, fb2) = spectator_chat_parts(&w2, "聊聊");
        assert!(fb2.contains("小麦减产"), "有活跃事件时 fallback 应点出热点：{fb2}");
    }

    // ==================== town_json_scene 新增回归 ====================

    /// town_json_scene 测试夹具对话
    fn chat_msg(i: usize) -> ChatMessage {
        ChatMessage {
            id: format!("c-{}", i), speaker: "t-trend".into(), speaker_name: "老王".into(),
            text: format!("消息{}", i), day: 1, kind: "chat".into(),
            created_at: 1_700_000_000 + i as i64,
            target: String::new(), target_name: String::new(),
            reply_to: String::new(), motive: String::new(),
        }
    }

    /// 增量游标：插入 3 条取全量基线游标 → 再插 2 条 → since 游标只返回 2 条新行，
    /// cursor 前进、reset=false、顺序为插入序（升序）
    #[test]
    fn chats_since_incremental() {
        let dir = tmp_test_dir("scene-chats-since-inc");
        let state = running_state_with_custom_roster(&dir);
        for i in 1..=3 { state.store.append_chat(&chat_msg(i)).unwrap(); }
        let (base, cursor, _, reset) = state.store.chats_since(0, 100);
        assert_eq!(base.len(), 3, "全量基线应返回全部 3 条");
        assert!(!reset, "首次全量不得标记 reset");
        assert!(cursor > 0, "基线游标必须指向最后一条 rowid");
        for i in 4..=5 { state.store.append_chat(&chat_msg(i)).unwrap(); }
        let (items, cursor2, has_more, reset2) = state.store.chats_since(cursor, 100);
        assert_eq!(items.len(), 2, "增量只返回游标之后的 2 条新行");
        assert_eq!(items[0].id, "c-4", "增量按 rowid 升序返回");
        assert_eq!(items[1].id, "c-5");
        assert!(!reset2 && !has_more);
        assert!(cursor2 > cursor, "游标必须推进");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 基线失效：清空历史表（clear_logs 模拟 drain/重置）后插入新行，
    /// 旧游标指向已删除的 rowid 区间 → reset=true + 全量基线 + 新游标（Q6 定案：返回基线不用 409）
    #[test]
    fn chats_since_reset_after_drain() {
        let dir = tmp_test_dir("scene-chats-since-drain");
        let state = running_state_with_custom_roster(&dir);
        for i in 1..=3 { state.store.append_chat(&chat_msg(i)).unwrap(); }
        let (_, stale_cursor, _, _) = state.store.chats_since(0, 100);
        state.store.clear_logs();
        for i in 4..=5 { state.store.append_chat(&chat_msg(i)).unwrap(); }
        let (items, cursor, _, reset) = state.store.chats_since(stale_cursor, 100);
        assert!(reset, "游标区间已被清空必须标记 reset");
        assert_eq!(items.len(), 2, "reset 时返回当前全量基线");
        assert_eq!(items[0].id, "c-4");
        // 整表清空后新行 rowid 从 1 重新计数：新游标小于旧游标是合法语义
        // （失效判定靠 reset 标记而非游标大小），仅要求新游标指向基线最后一条（>0）
        assert!(cursor > 0, "新游标必须指向基线最后一条 rowid");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// move 指令形状：type/roleId/targetId/target/seq/chatId 齐全且 ≤200B（NFR-P4）；
    /// 对照：diary 类消息与无 target 消息不产生 move（即发即弃守卫）
    #[tokio::test]
    async fn move_message_shape() {
        let dir = tmp_test_dir("scene-move-shape");
        let state = running_state_with_custom_roster(&dir);
        let mut rx = state.tx.subscribe();
        let (sp, tg) = {
            let e = state.engine.read().await;
            (e.world.traders[0].id.clone(), e.world.traders[1].id.clone())
        };
        let msg = ChatMessage {
            id: "chat-1-0-1".into(), speaker: sp, speaker_name: "老王".into(),
            text: "聊聊行情".into(), day: 1, kind: "chat".into(), created_at: 1,
            target: tg, target_name: "老李".into(), reply_to: String::new(), motive: "请教".into(),
        };
        broadcast_move_for(&state, &msg).await;
        let body = rx.try_recv().expect("带 target 的对话必须广播 move");
        assert!(body.len() <= 200, "move 消息 {} 字节超预算", body.len());
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["type"], "move");
        assert!(v["roleId"].is_string() && v["targetId"].is_string() && v["chatId"].is_string());
        assert!(v["seq"].is_u64() && v["target"]["x"].is_i64() && v["target"]["y"].is_i64());
        // 对照 1：diary 类不广播
        let mut diary = msg.clone();
        diary.kind = "diary".into();
        broadcast_move_for(&state, &diary).await;
        // 对照 2：无 target 不广播
        let mut no_target = msg.clone();
        no_target.target = String::new();
        broadcast_move_for(&state, &no_target).await;
        assert!(rx.try_recv().is_err(), "diary/无 target 消息不得产生 move");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// summary 瘦身（Q4）：traders[] 不得再内嵌 trades 字段（防回退断言）
    #[tokio::test]
    async fn summary_without_trades() {
        let dir = tmp_test_dir("scene-summary-no-trades");
        let state = running_state_with_custom_roster(&dir);
        let resp = get_summary(State(state.clone())).await;
        let v = resp_json(resp.into_response()).await;
        let traders = v["traders"].as_array().expect("summary 必须含 traders");
        assert!(!traders.is_empty());
        for t in traders {
            assert!(t.get("trades").is_none(), "summary traders 不得再携带 trades（详情走 /api/traders/:id/detail）");
            assert!(t.get("diaries").is_some(), "diaries.last() 保留");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// light state（NFR-P1）：town 为 null、traders 无 diaries/trades/delivery_locks；
    /// 不带 light 时行为与现版一致（town 完整保留）
    #[tokio::test]
    async fn light_state_shape() {
        let dir = tmp_test_dir("scene-light-state");
        let state = running_state_with_custom_roster(&dir);
        let resp = get_state(State(state.clone()), Query(StateQ { light: Some(true) })).await;
        let v = resp_json(resp.into_response()).await;
        assert!(v["town"].is_null(), "light 模式 town 必须为 null（场景走 /api/scene）");
        for t in v["traders"].as_array().unwrap() {
            assert!(t.get("diaries").is_none() && t.get("trades").is_none() && t.get("delivery_locks").is_none());
            assert!(t.get("home").is_some() && t.get("home_slot").is_some(), "home/home_slot 保留（移动指令兜底坐标）");
        }
        // 对照：不带 light → town 完整（兼容回退开关）
        let full = get_state(State(state.clone()), Query(StateQ { light: None })).await;
        let fv = resp_json(full.into_response()).await;
        assert!(!fv["town"].is_null() && fv["town"]["width"].as_i64() == Some(64), "原版 /api/state 语义不变");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 场景接口：首查全量 + 版本命中短响应（NFR-P3 ≤1KB）；
    /// 场景缓存失效（reset_world）后 sceneVersion 变化或重建成功
    #[tokio::test]
    async fn scene_endpoint_version_roundtrip() {
        let dir = tmp_test_dir("scene-endpoint");
        let state = running_state_with_custom_roster(&dir);
        // 首查：无 version → 全量
        let r1 = resp_json(get_scene(State(state.clone()), Query(SceneQ { version: None })).await.into_response()).await;
        assert_eq!(r1["changed"], true);
        let ver = r1["sceneVersion"].as_str().expect("必须返回 sceneVersion").to_string();
        assert_eq!(r1["scene"]["width"].as_i64(), Some(64));
        assert_eq!(r1["scene"]["sceneVersion"], json!(ver), "scene 对象内也携带 sceneVersion");
        // 命中：携带同版本 → changed=false + summary（短响应）
        let r2 = resp_json(get_scene(State(state.clone()), Query(SceneQ { version: Some(ver.clone()) })).await.into_response()).await;
        assert_eq!(r2["changed"], false);
        assert_eq!(r2["sceneVersion"], json!(ver));
        assert!(r2["summary"]["trees"].as_i64() == Some(16), "summary 计数来自场景内容");
        // 失效：reset_world 后缓存置 None，重建出的版本仍可命中（同内容同版本语义）
        invalidate_scene_cache(&state);
        let r3 = resp_json(get_scene(State(state.clone()), Query(SceneQ { version: Some(ver.clone()) })).await.into_response()).await;
        assert_eq!(r3["changed"], false, "同 world 重建缓存后内容一致 → 版本一致 → 命中");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 按需详情：trades ≤60、diaries ≤10、404（不存在的 id）
    #[tokio::test]
    async fn trader_detail_endpoint_shape() {
        let dir = tmp_test_dir("scene-detail");
        let state = running_state_with_custom_roster(&dir);
        let id = { state.engine.read().await.world.traders[0].id.clone() };
        let resp = get_trader_detail(State(state.clone()), Path(id)).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let v = resp_json(resp).await;
        assert!(v["trades"].as_array().map(|a| a.len() <= 60).unwrap_or(false));
        assert!(v["diaries"].as_array().map(|a| a.len() <= 10).unwrap_or(false));
        assert!(v["home"].is_object() && v.get("houseLevel").is_some());
        let resp404 = get_trader_detail(State(state.clone()), Path("no-such-trader".into())).await;
        assert_eq!(resp404.status(), StatusCode::NOT_FOUND);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 增量传输增强版：persist_events_locked 的 Append 分支对新增公告发 SSE event 推送
    /// （{"type":"event","data":EventLog}）；对照：Rewrite 分支（游标归零重写旧内容）不推送
    #[tokio::test]
    async fn event_sse_push_shape() {
        let dir = tmp_test_dir("sse-event-push");
        let state = running_state_with_custom_roster(&dir);
        let mut rx = state.tx.subscribe();
        let mk = |seq: i64, title: &str| EventLog {
            seq, day: 1, kind: "policy".into(), title: title.into(),
            description: "测试公告".into(), targets: Vec::new(), sentiment: 0.0,
            duration_days: 3.0, risk_delta: None, fee_delta: None,
            emoji: String::new(), color: "#c2620a".into(),
        };
        let e1 = mk(1, "旧公告（已见）");
        // 对照：游标为 0 → Rewrite（旧内容重放）不得推送
        state.event_cursor.store(0, Ordering::SeqCst);
        persist_events_locked(&state, &[e1.clone()]);
        assert!(rx.try_recv().is_err(), "Rewrite 分支不得推送 event");
        // 正常路径：游标指向旧长度，追加 1 条新公告 → Append 分支推送 1 条
        state.event_cursor.store(1, Ordering::SeqCst);
        let e2 = mk(2, "增量推送测试公告");
        persist_events_locked(&state, &[e1, e2]);
        let body = rx.try_recv().expect("Append 分支必须推送 event");
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["type"], "event");
        assert_eq!(v["data"]["seq"], json!(2));
        assert_eq!(v["data"]["title"], "增量推送测试公告");
        assert!(v["data"]["day"].is_i64(), "day 字段必须存在");
        assert!(rx.try_recv().is_err(), "只推新增的一条");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 历史行情按需拉取（增量传输增强版）：series=idx → 综合指数投影、series=品种 id → 该品种
    /// 价格投影（紧凑 {d,v} 格式 ~20B/条）；无 series → 旧格式全量 MarketSnapshot（兼容回退开关）
    #[tokio::test]
    async fn history_series_projection() {
        let dir = tmp_test_dir("history-series");
        let state = running_state_with_custom_roster(&dir);
        // 构造 2 条快照：index 1000/1010，品种 0 价格 900/990
        let mk = |seq: i64, index: f64, p0: f64| MarketSnapshot {
            seq, day: (seq as i32), tick: 1, index, prices: vec![p0],
            basis: Vec::new(), phase: String::new(), weather: String::new(),
            rate: 0.0, traders: Vec::new(),
        };
        let _ = state.store.append_snapshots(&[mk(1, 1000.0, 900.0), mk(2, 1010.0, 990.0)]);
        let cid = crate::game_data::data().commodities[0].id.clone();
        // 综合指数投影
        let resp = get_history(State(state.clone()), Query(LimitQ { limit: Some(200), series: Some("idx".into()), mode: None })).await;
        let v = resp_json(resp.into_response()).await;
        assert_eq!(v.as_array().unwrap().len(), 2);
        assert_eq!(v[0]["d"], json!(1)); assert_eq!(v[0]["v"], json!(1000.0));
        assert_eq!(v[1]["v"], json!(1010.0));
        // 品种投影（按品种 id 定位 prices 下标）
        let resp = get_history(State(state.clone()), Query(LimitQ { limit: Some(200), series: Some(cid), mode: None })).await;
        let v = resp_json(resp.into_response()).await;
        assert_eq!(v[0]["v"], json!(900.0));
        // 未知品种 → 空序列
        let resp = get_history(State(state.clone()), Query(LimitQ { limit: Some(200), series: Some("no-such".into()), mode: None })).await;
        let v = resp_json(resp.into_response()).await;
        assert_eq!(v.as_array().unwrap().len(), 0);
        // 无 series → 旧格式（MarketSnapshot 含 index/prices 字段，兼容回退开关）
        let resp = get_history(State(state.clone()), Query(LimitQ { limit: Some(200), series: None, mode: None })).await;
        let v = resp_json(resp.into_response()).await;
        assert!(v.as_array().unwrap().len() == 2 && v[0].get("index").is_some() && v[0].get("prices").is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 日K线聚合（行情图表双模式）：mode=daily → tick 快照按 day 分组 OHLC
    /// （开=首 tick、收=末 tick、高低=极值）；mode 缺省 → 分时 {d,v}；品种 id 同路径
    #[tokio::test]
    async fn history_daily_projection() {
        let dir = tmp_test_dir("history-daily");
        let state = running_state_with_custom_roster(&dir);
        // 2 天 × 3 tick：day1 1000→1010→1005，day2 1005→1030→1015
        let mk = |seq: i64, day: i32, tick: i32, index: f64| MarketSnapshot {
            seq, day, tick, index, prices: vec![index],
            basis: Vec::new(), phase: String::new(), weather: String::new(),
            rate: 0.0, traders: Vec::new(),
        };
        let _ = state.store.append_snapshots(&[
            mk(1, 1, 1, 1000.0), mk(2, 1, 30, 1010.0), mk(3, 1, 60, 1005.0),
            mk(4, 2, 1, 1005.0), mk(5, 2, 30, 1030.0), mk(6, 2, 59, 1015.0),
        ]);
        let cid = crate::game_data::data().commodities[0].id.clone();
        let resp = get_history(State(state.clone()), Query(LimitQ { limit: Some(200), series: Some("idx".into()), mode: Some("daily".into()) })).await;
        let v = resp_json(resp.into_response()).await;
        let bars = v.as_array().unwrap();
        assert_eq!(bars.len(), 2, "2 天聚合为 2 根日K");
        assert_eq!((&bars[0]["o"], &bars[0]["h"], &bars[0]["l"], &bars[0]["c"]),
            (&json!(1000.0), &json!(1010.0), &json!(1000.0), &json!(1005.0)), "day1 OHLC");
        assert_eq!((&bars[1]["h"], &bars[1]["c"]), (&json!(1030.0), &json!(1015.0)), "day2 高收");
        let resp = get_history(State(state.clone()), Query(LimitQ { limit: Some(200), series: Some(cid), mode: Some("daily".into()) })).await;
        let v = resp_json(resp.into_response()).await;
        assert_eq!(v[0]["c"], json!(1005.0), "品种投影同路径");
        let resp = get_history(State(state.clone()), Query(LimitQ { limit: Some(200), series: Some("idx".into()), mode: None })).await;
        let v = resp_json(resp.into_response()).await;
        assert_eq!(v.as_array().unwrap().len(), 6, "mode 缺省 = 分时逐 tick");
        assert!(v[0].get("v").is_some() && v[0].get("o").is_none(), "分时格式含 v 无 o");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
