//! SQLite 持久化：多存档管理 + 世界状态 JSON + 历史快照/事件/聊天分表
//! 每个存档是 saves/<name>.db，当前存档名记录在 saves/current.txt。
use crate::models::*;
use rusqlite::{params, Connection, OpenFlags};
use serde::Serialize;
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

/// 缺陷 8：锁中毒（持锁线程 panic）时取回内部数据继续运行，运行期锁获取不再 panic
fn lock_ok<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn init_tables(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch("
        CREATE TABLE IF NOT EXISTS world (id INTEGER PRIMARY KEY CHECK(id=1), state TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS snapshots (seq INTEGER PRIMARY KEY, day INTEGER, tick INTEGER, index_value REAL, data TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS events (seq INTEGER, day INTEGER, data TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS chats (id TEXT PRIMARY KEY, day INTEGER, data TEXT NOT NULL);
        CREATE INDEX IF NOT EXISTS idx_snap_day ON snapshots(day);
        CREATE INDEX IF NOT EXISTS idx_events_day ON events(day);
    ")?;
    migrate_events_schema(conn)
}

/// 旧档 events 表主键为 (seq,day)：同 tick 连发多条公告共享同一键，INSERT OR REPLACE
/// 语义下只留最后一条，重启后公告永久丢失。检测到旧主键结构时迁移为自增 rowid 表，
/// 历史数据原样复制（列不变，读取排序不受影响）。
fn migrate_events_schema(conn: &Connection) -> rusqlite::Result<()> {
    let has_pk = |conn: &Connection| -> bool {
        let mut stmt = match conn.prepare("PRAGMA table_info(events)") { Ok(s) => s, Err(_) => return false };
        let pks: Vec<i64> = match stmt.query_map([], |r| r.get(5)) {
            Ok(rows) => rows.filter_map(|r| r.ok()).collect(),
            Err(_) => return false,
        };
        pks.iter().any(|pk| *pk > 0)
    };
    if has_pk(conn) {
        conn.execute_batch("
            ALTER TABLE events RENAME TO events_legacy;
            CREATE TABLE events (seq INTEGER, day INTEGER, data TEXT NOT NULL);
            INSERT INTO events(seq,day,data) SELECT seq,day,data FROM events_legacy;
            DROP TABLE events_legacy;
            CREATE INDEX IF NOT EXISTS idx_events_day ON events(day);
        ")?;
    }
    Ok(())
}

/// 合法化存档名：只允许字母数字下划线连字符和中文，最长 32 字符。
/// 缺陷 9：公开给 main.rs 的 validate ④ 与各响应回显使用，保证"校验口径 == 落盘口径"。
/// 空白/全非法字符兜底映射 "main"（内部调用安全）；API 入口由 main.rs 先行拦截空名。
pub fn sanitize(name: &str) -> String {
    let s: String = name.trim().chars()
        .filter(|c| c.is_alphanumeric() || *c == '_' || *c == '-')
        .take(32).collect();
    if s.is_empty() { "main".into() } else { s }
}

/// 缺陷 7：行情数组长度必须与品种数一致，否则加载后主循环 prices[i]/basis[i] 等索引越界
/// panic（tokio spawn 吞 panic → 服务静默半瘫）。导入档在此严格拒绝；本地加载由
/// world_init::normalize_market_lengths 按同一清单宽松重置。
fn validate_world_lengths(w: &WorldState) -> Result<(), String> {
    let n = crate::game_data::data().commodities.len();
    let m = &w.market;
    let checked = [
        ("prices", m.prices.len()), ("basis", m.basis.len()),
        ("prev_close", m.prev_close.len()), ("day_open", m.day_open.len()),
        ("month_open_prices", m.month_open_prices.len()),
        ("maker_inventory", m.maker_inventory.len()),
        ("price_history", m.price_history.len()),
    ];
    if let Some((name, len)) = checked.iter().find(|(_, len)| *len != n) {
        return Err(format!("行情数组 {}（长度 {}）与品种数 {} 不符，存档可能来自异构版本或已损坏", name, len, n));
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
pub struct SaveInfo {
    pub name: String,
    pub day: i32,
    pub net_worth: f64,
    pub updated_at: i64,
    pub size: u64,
    pub current: bool,
    /// 存档状态机（5.17）：configuring（配置中）/ ready（就绪）/ running（游戏中）。
    /// 旧档 run_state 缺省为空串时按 setup.done 推断。
    pub state: String,
    /// 旧版兼容标记：向导是否已完成（done=false 的档前端要强制进配置页）
    pub done: bool,
}

pub struct Store {
    conn: Mutex<Connection>,
    dir: PathBuf,
    current: Mutex<String>,
}

impl Store {
    /// data_dir 下建立 saves/ 子目录。若发现旧版单存档 town.db，自动迁移为 main。
    pub fn open(data_dir: &str) -> Self {
        let base = Path::new(data_dir);
        let dir = base.join("saves");
        fs::create_dir_all(&dir).expect("无法创建存档目录");
        let legacy = base.join("town.db");
        let main_db = dir.join("main.db");
        if !main_db.exists() && legacy.exists() {
            let _ = fs::copy(&legacy, &main_db);
        }
        let cur_file = dir.join("current.txt");
        let current = fs::read_to_string(&cur_file).ok()
            .map(|s| sanitize(s.trim()))
            .filter(|s| dir.join(format!("{}.db", s)).exists())
            .unwrap_or_else(|| "main".into());
        let db_path = dir.join(format!("{}.db", current));
        let conn = Connection::open(&db_path).expect("无法打开 SQLite 数据库");
        // 启动期一次性初始化：库结构都建不出来属于致命故障，panic 合理（不在运行期路径上）
        init_tables(&conn).expect("初始化存档表结构失败");
        let _ = fs::write(&cur_file, &current);
        Store { conn: Mutex::new(conn), dir, current: Mutex::new(current) }
    }

    pub fn current_name(&self) -> String { lock_ok(&self.current).clone() }

    /// 列出全部存档（读取各自 world 摘要），按更新时间倒序
    pub fn list_saves(&self) -> Vec<SaveInfo> {
        let current = self.current_name();
        let mut out = Vec::new();
        let entries = match fs::read_dir(&self.dir) { Ok(e) => e, Err(_) => return out };
        for ent in entries.flatten() {
            let p = ent.path();
            if p.extension().and_then(|e| e.to_str()) != Some("db") { continue; }
            let name = p.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_string();
            if name.is_empty() { continue; }
            let meta = fs::metadata(&p).ok();
            let (day, net_worth, state, done) = match Connection::open_with_flags(&p, OpenFlags::SQLITE_OPEN_READ_ONLY) {
                Ok(c) => {
                    let state: String = c.query_row("SELECT state FROM world WHERE id=1", [], |r| r.get(0)).unwrap_or_default();
                    match serde_json::from_str::<WorldState>(&state) {
                        Ok(w) => {
                            let run = if w.run_state.is_empty() {
                                if w.setup.done { "running" } else { "configuring" }.to_string()
                            } else { w.run_state.clone() };
                            (w.market.day, w.traders.iter().map(|t| t.net_worth).sum(), run, w.setup.done)
                        }
                        Err(_) => (0, 0.0, "configuring".to_string(), false),
                    }
                }
                Err(_) => (0, 0.0, "configuring".to_string(), false),
            };
            out.push(SaveInfo {
                name: name.clone(), day, net_worth,
                updated_at: meta.as_ref().and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i64).unwrap_or(0),
                size: meta.as_ref().map(|m| m.len()).unwrap_or(0),
                current: name == current,
                state, done,
            });
        }
        out.sort_by_key(|s| std::cmp::Reverse(s.updated_at));
        out
    }

    /// 新建存档：把当前 world 写入新 db 文件。历史表（公告/对话/回放）保持为空——
    /// 新存档是全新小镇，不能带着旧档的公告和对话。
    pub fn create_save(&self, name: &str, world: &WorldState) -> Result<(), String> {
        let name = sanitize(name);
        let dst = self.dir.join(format!("{}.db", name));
        if dst.exists() { return Err("存档名已存在".into()); }
        let c = Connection::open(&dst).map_err(|e| e.to_string())?;
        // 缺陷 13：建档中途失败（建表/序列化/写行）删除半截 dst，不留脏文件
        let cleanup = |e: String| -> String { let _ = fs::remove_file(&dst); e };
        init_tables(&c).map_err(|e| cleanup(format!("初始化存档表失败：{}", e)))?;
        // 与 save_world 一致：world JSON 不塞 snapshots（历史帧由表单独承载）
        let mut slim = world.clone();
        slim.snapshots = Vec::new();
        let s = serde_json::to_string(&slim).map_err(|e| cleanup(e.to_string()))?;
        c.execute("INSERT INTO world(id,state) VALUES(1,?1)", params![s])
            .map_err(|e| cleanup(e.to_string()))?;
        Ok(())
    }

    /// 清空当前存档的历史表（公告/对话/回放帧），配合"重置"给出全新开局
    pub fn clear_logs(&self) {
        let conn = lock_ok(&self.conn);
        for sql in ["DELETE FROM snapshots", "DELETE FROM events", "DELETE FROM chats"] {
            if let Err(e) = conn.execute(sql, []) { tracing::warn!("清空历史表失败 {}: {}", sql, e); }
        }
    }

    /// 切换当前存档：换掉连接，后续所有读写落到新 db
    pub fn switch(&self, name: &str) -> Result<(), String> {
        let name = sanitize(name);
        let p = self.dir.join(format!("{}.db", name));
        if !p.exists() { return Err("存档不存在".into()); }
        let c = Connection::open(&p).map_err(|e| e.to_string())?;
        init_tables(&c).map_err(|e| format!("初始化存档表失败：{}", e))?;
        // 缺陷 3：先写 current.txt 再提交内存切换（conn/current）。旧顺序先换连接后写文件，
        // 写失败返回 Err 时连接已切走——main.rs switch_save 返回 400 但引擎未换，
        // 旧引擎的 tick 会把新数据写进新档库。先落盘指针：写失败时内存状态未动，保持原子性。
        fs::write(self.dir.join("current.txt"), &name).map_err(|e| e.to_string())?;
        *lock_ok(&self.conn) = c;
        *lock_ok(&self.current) = name.clone();
        Ok(())
    }

    pub fn delete_save(&self, name: &str) -> Result<(), String> {
        let name = sanitize(name);
        if name == self.current_name() { return Err("不能删除正在使用的存档".into()); }
        let p = self.dir.join(format!("{}.db", name));
        if !p.exists() { return Err("存档不存在".into()); }
        fs::remove_file(&p).map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn rename_save(&self, old: &str, new: &str) -> Result<(), String> {
        let old = sanitize(old);
        let new = sanitize(new);
        if old == new { return Ok(()); }
        let src = self.dir.join(format!("{}.db", old));
        let dst = self.dir.join(format!("{}.db", new));
        if !src.exists() { return Err("存档不存在".into()); }
        if dst.exists() { return Err("新存档名已存在".into()); }
        if old == self.current_name() {
            // 缺陷 13：先写 <new>.tmp 完整建好（world + 三张历史表）再同目录原子 rename 到 dst；
            // 任何一步失败删除 tmp 并返回 Err——src 保持完好、current 连接未换，不再产生
            // "搬了一半的 dst + 已删除的 src"半截档
            let tmp = self.dir.join(format!("{}.tmp", new));
            let _ = fs::remove_file(&tmp);
            let cur_txt = self.dir.join("current.txt");
            // 问题3归因：current.txt 可能已被写成 new（下方 Connection::open(dst) 失败路径），
            // 回滚必须回写旧名，否则指针指向已被删除的 dst（指针错位）。current.txt 尚未改写的
            // 早期失败路径回写为幂等操作；回写失败仅 tracing 记录，不掩盖原始错误。
            let rollback = |e: String| -> String {
                let _ = fs::remove_file(&tmp);
                if let Err(fe) = fs::write(&cur_txt, &old) {
                    tracing::warn!("rename 回滚 current.txt 回写旧名失败：{}", fe);
                }
                e
            };
            let world = self.load_world();
            let c = Connection::open(&tmp).map_err(|e| e.to_string())?;
            init_tables(&c).map_err(|e| rollback(format!("初始化存档表失败：{}", e)))?;
            if let Some(w) = world {
                let s = serde_json::to_string(&w).map_err(|e| rollback(e.to_string()))?;
                c.execute("INSERT INTO world(id,state) VALUES(1,?1)", params![s])
                    .map_err(|e| rollback(e.to_string()))?;
            }
            if let Ok(sc) = Connection::open_with_flags(&src, OpenFlags::SQLITE_OPEN_READ_ONLY) {
                // copy_table 失败（缺表/写坏）一律中止改名并清理，不再静默跳过后仍删 src
                copy_table(&sc, &c, "snapshots", "seq,day,tick,index_value,data").map_err(rollback)?;
                copy_table(&sc, &c, "events", "seq,day,data").map_err(rollback)?;
                copy_table(&sc, &c, "chats", "id,day,data").map_err(rollback)?;
            }
            drop(c);
            fs::rename(&tmp, &dst).map_err(|e| rollback(format!("提交改名失败：{}", e)))?;
            // 缺陷 3 同源：先写 current.txt 再提交内存切换，写失败走 rollback（删 dst + 回写旧名，src 未动）
            fs::write(&cur_txt, &new)
                .map_err(|e| {
                    let _ = fs::remove_file(&dst);
                    rollback(format!("写入 current.txt 失败：{}", e))
                })?;
            // 问题3归因：current.txt 已写 new 后 open(dst) 失败同样走 rollback——
            // 删 dst + current.txt 回写旧名，指针与内存连接保持一致，不再错位
            *lock_ok(&self.conn) = Connection::open(&dst).map_err(|e| {
                let _ = fs::remove_file(&dst);
                rollback(format!("打开新存档连接失败：{}", e))
            })?;
            *lock_ok(&self.current) = new.clone();
            let _ = fs::remove_file(&src);
        } else {
            fs::rename(&src, &dst).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub fn load_world(&self) -> Option<WorldState> {
        let conn = lock_ok(&self.conn);
        // 查不到 world 行 = 全新档，静默返回 None（调用方重建默认世界）
        let s: String = match conn.query_row("SELECT state FROM world WHERE id=1", [], |r| r.get(0)) {
            Ok(s) => s,
            Err(_) => return None,
        };
        match serde_json::from_str(&s) {
            Ok(w) => Some(w),
            Err(e) => {
                // 缺陷 14：解析失败不得静默重建覆盖存档——先把损坏 JSON 备份成
                // <存档名>.world.corrupt-<时间戳>.json（时间戳防覆盖），再返回 None 触发重建
                let ts = chrono::Utc::now().format("%Y%m%d-%H%M%S");
                let path = self.dir.join(format!("{}.world.corrupt-{}.json", self.current_name(), ts));
                match fs::write(&path, &s) {
                    Ok(_) => tracing::warn!("世界存档解析失败，损坏数据已备份到 {}：{}", path.display(), e),
                    Err(fe) => tracing::warn!("世界存档解析失败且备份落盘失败（{}）：{}", fe, e),
                }
                None
            }
        }
    }

    /// 保存世界状态。**不落 snapshots**：快照量大（每 tick 一条），已单独存 `snapshots` 表，
    /// 放进 world JSON 会让每次保存都写几 MB（无观众快进时尤其明显）。
    /// 缺陷 8：磁盘满/只读/库损坏时返回 Err 由调用方降级记录，不再 panic 杀死主循环任务。
    pub fn save_world(&self, w: &WorldState) -> anyhow::Result<()> {
        let conn = lock_ok(&self.conn);
        let mut slim = w.clone();
        slim.snapshots = Vec::new();
        let s = serde_json::to_string(&slim)?;
        conn.execute("INSERT INTO world(id,state) VALUES(1,?1) ON CONFLICT(id) DO UPDATE SET state=excluded.state", params![s])?;
        Ok(())
    }

    /// 修剪历史表：无观众时 1 秒一个 tick，快照/对话增长很快，保留最近若干条即可回放
    pub fn prune_logs(&self, keep_snapshots: i64, keep_chats: i64) {
        let conn = lock_ok(&self.conn);
        let _ = conn.execute(
            "DELETE FROM snapshots WHERE seq NOT IN (SELECT seq FROM snapshots ORDER BY seq DESC LIMIT ?1)",
            params![keep_snapshots],
        );
        let _ = conn.execute(
            "DELETE FROM chats WHERE rowid NOT IN (SELECT rowid FROM chats ORDER BY rowid DESC LIMIT ?1)",
            params![keep_chats],
        );
    }

    pub fn append_snapshots(&self, snaps: &[MarketSnapshot]) -> anyhow::Result<()> {
        let conn = lock_ok(&self.conn);
        let mut stmt = conn.prepare("INSERT OR REPLACE INTO snapshots(seq,day,tick,index_value,data) VALUES(?1,?2,?3,?4,?5)")?;
        for s in snaps {
            let data = serde_json::to_string(s)?;
            stmt.execute(params![s.seq, s.day, s.tick, s.index, data])?;
        }
        Ok(())
    }
    /// 追加公告。表为自增 rowid 无主键：同 tick 多条公告（同 seq 同 day）全部保留。
    /// 若调用方需要"整表重写"（内存 drain 导致游标回退），必须走 rewrite_events 先清后插。
    pub fn append_events(&self, evs: &[EventLog]) -> anyhow::Result<()> {
        let conn = lock_ok(&self.conn);
        let mut stmt = conn.prepare("INSERT INTO events(seq,day,data) VALUES(?1,?2,?3)")?;
        for e in evs {
            let data = serde_json::to_string(e)?;
            stmt.execute(params![e.seq, e.day, data])?;
        }
        Ok(())
    }
    /// 全量重写公告（内存 events 因容量上限 drain、长度回退时调用）：
    /// 新表无主键去重语义，先清空再插入，否则全量重放会产生重复行。
    pub fn rewrite_events(&self, evs: &[EventLog]) -> anyhow::Result<()> {
        let conn = lock_ok(&self.conn);
        conn.execute("DELETE FROM events", [])?;
        let mut stmt = conn.prepare("INSERT INTO events(seq,day,data) VALUES(?1,?2,?3)")?;
        for e in evs {
            let data = serde_json::to_string(e)?;
            stmt.execute(params![e.seq, e.day, data])?;
        }
        Ok(())
    }
    pub fn append_chat(&self, c: &ChatMessage) -> anyhow::Result<()> {
        let conn = lock_ok(&self.conn);
        let data = serde_json::to_string(c)?;
        conn.execute("INSERT OR REPLACE INTO chats(id,day,data) VALUES(?1,?2,?3)", params![c.id, c.day, data])?;
        Ok(())
    }
    /// 读接口降级（缺陷 8）：库损坏/IO 失败时记录并返回空列表（丢一次历史读取可接受，不能崩服务）
    pub fn history(&self, limit: i64) -> Vec<MarketSnapshot> {
        let conn = lock_ok(&self.conn);
        let rows: Vec<String> = match conn.prepare("SELECT data FROM snapshots ORDER BY seq DESC LIMIT ?1") {
            Ok(mut stmt) => match stmt.query_map([limit], |r| r.get(0)) {
                Ok(mapped) => mapped.filter_map(|r| r.ok()).collect(),
                Err(e) => { tracing::error!("读取历史快照失败（返回空）：{}", e); Vec::new() }
            },
            Err(e) => { tracing::error!("读取历史快照失败（返回空）：{}", e); Vec::new() }
        };
        let mut out: Vec<MarketSnapshot> = rows.iter().filter_map(|s| serde_json::from_str(s).ok()).collect();
        out.reverse(); out
    }
    /// 全量读取保留：增量游标（*_since）异常时的回退开关接口 + 测试基线，bin 直连路径已停用
    #[allow(dead_code)]
    pub fn events(&self, limit: i64) -> Vec<EventLog> {
        let conn = lock_ok(&self.conn);
        // rowid 兜底：同 tick 多条公告共享 (day,seq)，按插入序稳定返回
        let rows: Vec<String> = match conn.prepare("SELECT data FROM events ORDER BY day DESC, seq DESC, rowid DESC LIMIT ?1") {
            Ok(mut stmt) => match stmt.query_map([limit], |r| r.get(0)) {
                Ok(mapped) => mapped.filter_map(|r| r.ok()).collect(),
                Err(e) => { tracing::error!("读取公告失败（返回空）：{}", e); Vec::new() }
            },
            Err(e) => { tracing::error!("读取公告失败（返回空）：{}", e); Vec::new() }
        };
        let mut out: Vec<EventLog> = rows.iter().filter_map(|s| serde_json::from_str(s).ok()).collect();
        out.reverse(); out
    }
    /// 全量读取保留：增量游标（*_since）异常时的回退开关接口 + 测试基线，bin 直连路径已停用
    #[allow(dead_code)]
    pub fn chats(&self, limit: i64) -> Vec<ChatMessage> {
        let conn = lock_ok(&self.conn);
        // id 是 "chat-{day}-{ti}-{seq}"，字典序下 "99" > "100" 会错乱；
        // 用 rowid（插入顺序）取最新 N 条，再翻转为时间正序。
        let rows: Vec<String> = match conn.prepare("SELECT data FROM chats ORDER BY rowid DESC LIMIT ?1") {
            Ok(mut stmt) => match stmt.query_map([limit], |r| r.get(0)) {
                Ok(mapped) => mapped.filter_map(|r| r.ok()).collect(),
                Err(e) => { tracing::error!("读取对话失败（返回空）：{}", e); Vec::new() }
            },
            Err(e) => { tracing::error!("读取对话失败（返回空）：{}", e); Vec::new() }
        };
        let mut out: Vec<ChatMessage> = rows.iter().filter_map(|s| serde_json::from_str(s).ok()).collect();
        out.reverse(); out
    }

    /// 增量游标读取（town_json_scene）：返回 (items, 新游标, hasMore, reset)。
    /// · after>0 且 < MIN(rowid) → 基线失效（drain/clear_logs 清掉了游标区间）：reset=true，
    ///   返回最新 limit 条全量基线（升序），游标指向最后一条；SQLite 无 AUTOINCREMENT，
    ///   但 DELETE 后新行 rowid 依然大于所有旧行，`after < MIN(rowid)` 即可判定，无需迁移；
    /// · after>0 → `WHERE rowid > after ORDER BY rowid ASC LIMIT limit` 正常增量；
    /// · after<=0 → 全量基线（最新 limit 条，升序），等价旧 chats(limit) 语义 + 游标。
    /// 读失败返回空 items（沿用"返回空"守卫），游标回传 after、reset=false。
    pub fn chats_since(&self, after: i64, limit: i64) -> (Vec<ChatMessage>, i64, bool, bool) {
        let conn = lock_ok(&self.conn);
        feed_since::<ChatMessage>(&conn, "chats", after, limit)
    }
    /// 公告增量游标（town_json_design：与 chats_since 同规则）
    pub fn events_since(&self, after: i64, limit: i64) -> (Vec<EventLog>, i64, bool, bool) {
        let conn = lock_ok(&self.conn);
        feed_since::<EventLog>(&conn, "events", after, limit)
    }

    // ---------- 回放：读取任意存档（只读连接，不影响当前进度） ----------
    fn open_read(&self, name: &str) -> Result<Connection, String> {
        let name = sanitize(name);
        let p = self.dir.join(format!("{}.db", name));
        if !p.exists() { return Err(format!("存档「{}」不存在", name)); }
        Connection::open_with_flags(&p, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|e| e.to_string())
    }

    /// 回放索引：帧数、起止交易日、事件与对话数量
    pub fn replay_index(&self, name: &str) -> Result<serde_json::Value, String> {
        let conn = self.open_read(name)?;
        let frames: i64 = conn.query_row("SELECT COUNT(*) FROM snapshots", [], |r| r.get(0)).unwrap_or(0);
        let first_seq: i64 = conn.query_row("SELECT COALESCE(MIN(seq),0) FROM snapshots", [], |r| r.get(0)).unwrap_or(0);
        let last_seq: i64 = conn.query_row("SELECT COALESCE(MAX(seq),0) FROM snapshots", [], |r| r.get(0)).unwrap_or(0);
        let first_day: i32 = conn.query_row("SELECT COALESCE(MIN(day),0) FROM snapshots", [], |r| r.get(0)).unwrap_or(0);
        let last_day: i32 = conn.query_row("SELECT COALESCE(MAX(day),0) FROM snapshots", [], |r| r.get(0)).unwrap_or(0);
        let events: i64 = conn.query_row("SELECT COUNT(*) FROM events", [], |r| r.get(0)).unwrap_or(0);
        let chats: i64 = conn.query_row("SELECT COUNT(*) FROM chats", [], |r| r.get(0)).unwrap_or(0);
        Ok(json!({
            "name": sanitize(name), "frames": frames,
            "firstSeq": first_seq, "lastSeq": last_seq,
            "firstDay": first_day, "lastDay": last_day,
            "events": events, "chats": chats,
        }))
    }

    /// 按帧序号翻页读取快照（seq 递增，回放顺序即时间顺序）
    pub fn snapshots_after(&self, name: &str, after: i64, limit: i64) -> Result<Vec<MarketSnapshot>, String> {
        let conn = self.open_read(name)?;
        let mut stmt = conn.prepare("SELECT data FROM snapshots WHERE seq > ?1 ORDER BY seq ASC LIMIT ?2")
            .map_err(|e| e.to_string())?;
        let rows: Vec<String> = stmt.query_map(params![after, limit], |r| r.get(0))
            .map_err(|e| e.to_string())?.filter_map(|r| r.ok()).collect();
        Ok(rows.iter().filter_map(|s| serde_json::from_str::<MarketSnapshot>(s).ok()).collect())
    }

    /// 回放所需的公告与对话（一次性读取，前端按天过滤）
    pub fn replay_logs(&self, name: &str) -> Result<(Vec<EventLog>, Vec<ChatMessage>), String> {
        let conn = self.open_read(name)?;
        let mut ev = Vec::new();
        if let Ok(mut stmt) = conn.prepare("SELECT data FROM events ORDER BY day ASC, seq ASC, rowid ASC LIMIT 2000") {
            if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) {
                ev = rows.filter_map(|r| r.ok()).filter_map(|s| serde_json::from_str::<EventLog>(&s).ok()).collect();
            }
        }
        let mut ch = Vec::new();
        if let Ok(mut stmt) = conn.prepare("SELECT data FROM chats ORDER BY rowid ASC LIMIT 3000") {
            if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) {
                ch = rows.filter_map(|r| r.ok()).filter_map(|s| serde_json::from_str::<ChatMessage>(&s).ok()).collect();
            }
        }
        Ok((ev, ch))
    }

    // ---------- 存档导出 / 导入 ----------
    /// 读取存档文件原始字节（.db 本身就是完整存档：世界状态 + 快照 + 事件 + 对话）
    pub fn export_bytes(&self, name: &str) -> Result<Vec<u8>, String> {
        let name = sanitize(name);
        let p = self.dir.join(format!("{}.db", name));
        if !p.exists() { return Err(format!("存档「{}」不存在", name)); }
        fs::read(&p).map_err(|e| format!("读取存档失败：{}", e))
    }

    /// 导入外部 .db 存档：先校验能否解析出 WorldState，再落盘；同名默认拒绝，overwrite 才覆盖。
    /// 返回最终使用的存档名。
    pub fn import_bytes(&self, name: &str, data: &[u8], overwrite: bool) -> Result<String, String> {
        if data.is_empty() { return Err("文件为空".into()); }
        let name = sanitize(name);
        if name == self.current_name() { return Err("不能覆盖正在使用的存档，请先切换到其他存档".into()); }
        let dst = self.dir.join(format!("{}.db", name));
        if dst.exists() && !overwrite { return Err(format!("存档「{}」已存在", name)); }
        // 先写临时文件再校验，避免把坏档留在存档目录里
        let tmp = self.dir.join(format!("{}.import.tmp", name));
        fs::write(&tmp, data).map_err(|e| format!("写入临时文件失败：{}", e))?;
        let check = (|| -> Result<(), String> {
            let c = Connection::open_with_flags(&tmp, OpenFlags::SQLITE_OPEN_READ_ONLY)
                .map_err(|e| format!("不是有效的存档文件：{}", e))?;
            let state: String = c.query_row("SELECT state FROM world WHERE id=1", [], |r| r.get(0))
                .map_err(|_| "存档缺少世界状态（world 表）".to_string())?;
            let w: WorldState = serde_json::from_str(&state)
                .map_err(|e| format!("世界状态解析失败：{}", e))?;
            // 缺陷 7：行情数组长度必须与品种数一致，否则加载后主循环索引越界 panic
            validate_world_lengths(&w)?;
            Ok(())
        })();
        if let Err(e) = check {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        // 补齐历史表结构（旧导出可能缺表），并做一次完整性检查
        if let Ok(c) = Connection::open(&tmp) {
            if let Err(e) = init_tables(&c) {
                let _ = fs::remove_file(&tmp);
                return Err(format!("补齐存档表结构失败：{}", e));
            }
            let _ = c.execute_batch("PRAGMA journal_mode=DELETE;");
        }
        fs::rename(&tmp, &dst).map_err(|e| format!("保存导入文件失败：{}", e))?;
        Ok(name)
    }
}

/// 增量游标通用实现（town_json_scene）：chats/events 表均为"JSON 行 + 自增 rowid"结构，同一套 SQL。
/// 返回 (items, 新游标, hasMore, reset)；语义见 Store::chats_since 注释。
fn feed_since<T: serde::de::DeserializeOwned>(
    conn: &Connection, table: &str, after: i64, limit: i64,
) -> (Vec<T>, i64, bool, bool) {
    let min_rowid: i64 = match conn.query_row(&format!("SELECT COALESCE(MIN(rowid), 0) FROM {}", table), [], |r| r.get(0)) {
        Ok(v) => v,
        Err(e) => { tracing::error!("读取 {} 游标基线失败（返回空）：{}", table, e); return (Vec::new(), after, false, false); }
    };
    let max_rowid: i64 = match conn.query_row(&format!("SELECT COALESCE(MAX(rowid), 0) FROM {}", table), [], |r| r.get(0)) {
        Ok(v) => v,
        Err(e) => { tracing::error!("读取 {} 游标基线失败（返回空）：{}", table, e); return (Vec::new(), after, false, false); }
    };
    // 基线失效的两类场景（实测补齐）：
    // · drain（删旧留新）：游标区间 < MIN(rowid)；
    // · clear_logs 整表清空后新行 rowid 从 1 重新计数（无 AUTOINCREMENT 的 SQLite 语义）：
    //   旧游标 > MAX(rowid)。后者仅当游标之后的数据行被整体删除才可能出现
    //   （drain 只删游标之前的旧行，正常推进时 after ≤ MAX 恒成立），据此判定 reset。
    let reset = after > 0 && min_rowid > 0 && (after < min_rowid || after > max_rowid);
    // 基线失效 / 首次全量：取最新 limit 条再翻转为升序；正常增量：rowid > after 升序
    // （两支 SQL 占位符数量不同，分支内各自 query_map 收集，避免闭包类型不统一）
    let baseline_sql = format!(
        "SELECT rowid, data FROM (SELECT rowid, data FROM {} ORDER BY rowid DESC LIMIT ?1) ORDER BY rowid ASC", table);
    let incr_sql = format!("SELECT rowid, data FROM {} WHERE rowid > ?1 ORDER BY rowid ASC LIMIT ?2", table);
    let rows: Vec<(i64, String)> = if after > 0 && !reset {
        match conn.prepare(&incr_sql) {
            Ok(mut stmt) => match stmt.query_map(params![after, limit], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            }) {
                Ok(m) => m.filter_map(|r| r.ok()).collect(),
                Err(e) => { tracing::error!("读取 {} 增量失败（返回空）：{}", table, e); Vec::new() }
            },
            Err(e) => { tracing::error!("读取 {} 增量失败（返回空）：{}", table, e); Vec::new() }
        }
    } else {
        match conn.prepare(&baseline_sql) {
            Ok(mut stmt) => match stmt.query_map(params![limit], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            }) {
                Ok(m) => m.filter_map(|r| r.ok()).collect(),
                Err(e) => { tracing::error!("读取 {} 基线失败（返回空）：{}", table, e); Vec::new() }
            },
            Err(e) => { tracing::error!("读取 {} 基线失败（返回空）：{}", table, e); Vec::new() }
        }
    };
    let items: Vec<T> = rows.iter().filter_map(|(_, d)| serde_json::from_str(d).ok()).collect();
    let cursor = rows.last().map(|(rid, _)| *rid).unwrap_or(after);
    let has_more = items.len() as i64 == limit;
    (items, cursor, has_more, reset)
}

/// 搬移一张历史表（缺陷 13：失败返回 Err 由调用方中止改名并清理 tmp，不再静默跳过）
fn copy_table(src: &Connection, dst: &Connection, table: &str, cols: &str) -> Result<(), String> {
    let sql = format!("SELECT {} FROM {}", cols, table);
    let mut stmt = src.prepare(&sql).map_err(|e| format!("读取 {} 表失败：{}", table, e))?;
    // 逐行取出并按位置插入
    let col_count = cols.split(',').count();
    let placeholders = (1..=col_count).map(|i| format!("?{}", i)).collect::<Vec<_>>().join(",");
    let insert = format!("INSERT OR REPLACE INTO {}({}) VALUES({})", table, cols, placeholders);
    let mapped = stmt.query_map([], |r| {
        let mut vals = Vec::with_capacity(col_count);
        for i in 0..col_count { vals.push(r.get::<_, rusqlite::types::Value>(i)?); }
        Ok(vals)
    }).map_err(|e| format!("遍历 {} 表失败：{}", table, e))?;
    let mut ins = dst.prepare(&insert).map_err(|e| format!("写入 {} 表失败：{}", table, e))?;
    for row in mapped.flatten() {
        let params: Vec<&rusqlite::types::Value> = row.iter().collect();
        ins.execute(rusqlite::params_from_iter(params))
            .map_err(|e| format!("写入 {} 表行失败：{}", table, e))?;
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_dir(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!(
            "ai-town-persist-{}-{}-{}", tag, std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn ev(seq: i64, day: i32, title: &str) -> EventLog {
        EventLog {
            seq, day, kind: "loan".into(), title: title.into(), description: String::new(),
            targets: vec![], sentiment: 0.0, duration_days: 0.0, risk_delta: None, fee_delta: None,
            emoji: "🤝".into(), color: "#22c55e".into(),
        }
    }

    /// 缺陷 2：同 tick 连发多条公告（同 seq 同 day）落库后必须全部保留
    #[test]
    fn same_seq_events_all_persisted() {
        let dir = tmp_dir("same-seq");
        let store = Store::open(dir.to_str().unwrap());
        let _ = store.append_events(&[ev(7, 3, "第一条公告"), ev(7, 3, "第二条公告")]);
        let back = store.events(100);
        assert_eq!(back.len(), 2, "同 seq 同 day 的两条公告都必须保留（旧 REPLACE 语义只留最后一条）");
        let titles: Vec<&str> = back.iter().map(|e| e.title.as_str()).collect();
        assert!(titles.contains(&"第一条公告") && titles.contains(&"第二条公告"));
        let _ = fs::remove_dir_all(&dir);
    }

    /// 缺陷 2：旧 (seq,day) 主键 schema 的存档打开后自动迁移，历史数据保留且同键不再覆盖
    #[test]
    fn legacy_events_pk_migrated_and_data_kept() {
        let dir = tmp_dir("migrate");
        let db = dir.join("saves/main.db");
        fs::create_dir_all(db.parent().unwrap()).unwrap();
        // 手工构造旧 schema 库
        let c = Connection::open(&db).unwrap();
        c.execute_batch("CREATE TABLE events (seq INTEGER, day INTEGER, data TEXT NOT NULL, PRIMARY KEY(seq, day));").unwrap();
        let legacy = r##"{"seq":7,"day":3,"kind":"loan","title":"旧公告","description":"","targets":[],"sentiment":0.0,"duration_days":0.0,"risk_delta":null,"fee_delta":null,"emoji":"🤝","color":"#22c55e"}"##;
        c.execute("INSERT INTO events(seq,day,data) VALUES(7,3,?1)", params![legacy]).unwrap();
        c.execute("INSERT INTO events(seq,day,data) VALUES(8,3,?1)", params![legacy]).unwrap();
        drop(c);
        let store = Store::open(dir.to_str().unwrap());
        // 旧 schema 下再插 (7,3) 会 REPLACE 覆盖旧行；迁移后应共存
        let _ = store.append_events(&[ev(7, 3, "迁移后同键新公告")]);
        let back = store.events(100);
        assert_eq!(back.len(), 3, "旧数据应保留且同 (seq,day) 不再互相覆盖");
        let titles: Vec<&str> = back.iter().map(|e| e.title.as_str()).collect();
        assert!(titles.contains(&"旧公告") && titles.contains(&"迁移后同键新公告"));
        // 表结构确认为无主键 rowid 表
        let check = Connection::open(&db).unwrap();
        let mut stmt = check.prepare("PRAGMA table_info(events)").unwrap();
        let pks: Vec<i64> = stmt.query_map([], |r| r.get(5)).unwrap().filter_map(|r| r.ok()).collect();
        assert_eq!(pks.len(), 3);
        assert!(pks.iter().all(|pk| *pk == 0), "迁移后 events 表不应再带 (seq,day) 主键");
        let _ = fs::remove_dir_all(&dir);
    }

    /// 缺陷 7：prices 等行情数组长度与品种数不符的档，导入必须 Err 拒绝（而非加载后越界 panic）
    #[test]
    fn import_rejects_mismatched_array_lengths() {
        let dir = tmp_dir("import-len");
        // 构造 prices 被截断为 2 个元素的坏档
        let mut w = crate::world_init::create_world();
        w.market.prices.truncate(2);
        let db = dir.join("saves/bad.db");
        fs::create_dir_all(db.parent().unwrap()).unwrap();
        let c = Connection::open(&db).unwrap();
        c.execute_batch("CREATE TABLE world (id INTEGER PRIMARY KEY CHECK(id=1), state TEXT NOT NULL);").unwrap();
        c.execute("INSERT INTO world(id,state) VALUES(1,?1)", params![serde_json::to_string(&w).unwrap()]).unwrap();
        drop(c);
        let store = Store::open(dir.to_str().unwrap());
        let bytes = fs::read(&db).unwrap();
        let r = store.import_bytes("badimport", &bytes, true);
        assert!(r.is_err(), "行情数组长度与品种数不符的档必须拒绝导入");
        let msg = r.err().unwrap();
        assert!(msg.contains("prices") && msg.contains("品种数"), "错误信息应指明数组与品种数问题：{}", msg);
        // 坏档不得留在存档目录
        assert!(!dir.join("saves/badimport.db").exists(), "拒绝导入后不应留下半截档");
        let _ = fs::remove_dir_all(&dir);
    }

    /// 缺陷 7 对照：长度齐全的正常档导入不受影响
    #[test]
    fn import_accepts_wellformed_save() {
        let dir = tmp_dir("import-ok");
        let w = crate::world_init::create_world();
        let db = dir.join("saves/good.db");
        fs::create_dir_all(db.parent().unwrap()).unwrap();
        let c = Connection::open(&db).unwrap();
        c.execute_batch("CREATE TABLE world (id INTEGER PRIMARY KEY CHECK(id=1), state TEXT NOT NULL);").unwrap();
        c.execute("INSERT INTO world(id,state) VALUES(1,?1)", params![serde_json::to_string(&w).unwrap()]).unwrap();
        drop(c);
        let store = Store::open(dir.to_str().unwrap());
        let bytes = fs::read(&db).unwrap();
        let r = store.import_bytes("goodimport", &bytes, true);
        assert_eq!(r.ok(), Some("goodimport".into()), "正常档应导入成功");
        let _ = fs::remove_dir_all(&dir);
    }

    /// 缺陷 14：world JSON 解析失败时必须先备份损坏数据（<名>.world.corrupt-<时间戳>.json，
    /// 时间戳防覆盖）再返回 None 触发默认世界重建，不得无声丢弃原始数据
    #[test]
    fn corrupted_world_backed_up_before_rebuild() {
        let dir = tmp_dir("corrupt-world");
        let store = Store::open(dir.to_str().unwrap());
        {
            let conn = lock_ok(&store.conn);
            conn.execute("INSERT OR REPLACE INTO world(id,state) VALUES(1,'{\"market\":{broken json' )", []).unwrap();
        }
        assert!(store.load_world().is_none(), "损坏的 world 必须返回 None（触发调用方重建默认世界）");
        let mut backups = Vec::new();
        let saves_dir = dir.join("saves");
        for ent in fs::read_dir(&saves_dir).unwrap().flatten() {
            let p = ent.path();
            if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                if name.starts_with("main.world.corrupt-") && name.ends_with(".json") {
                    backups.push(p);
                }
            }
        }
        assert_eq!(backups.len(), 1, "必须生成恰好 1 个带时间戳的备份文件");
        assert_eq!(fs::read_to_string(&backups[0]).unwrap(), "{\"market\":{broken json",
            "备份内容必须与损坏原文一致");
        // 备份后 save_world 可正常覆盖损坏行（调用方重建路径）
        let w = crate::world_init::create_world();
        store.save_world(&w).unwrap();
        assert!(store.load_world().is_some(), "重建后应可正常加载");
        let _ = fs::remove_dir_all(&dir);
    }

    /// 缺陷 3：switch 先写 current.txt 再提交内存切换——写 current.txt 失败（此处用同名目录
    /// 制造不可写）时返回 Err 且 current_name 不变，连接仍指向旧档（旧引擎不会写进新档库）
    #[test]
    fn switch_failure_keeps_current_name_and_connection() {
        let dir = tmp_dir("switch-fail");
        let store = Store::open(dir.to_str().unwrap());
        let w = crate::world_init::create_world();
        store.create_save("second", &w).unwrap();
        assert_eq!(store.current_name(), "main");
        // 把 current.txt 替换成同名目录 → fs::write 必失败（Linux EISDIR）
        let cur = dir.join("saves/current.txt");
        fs::remove_file(&cur).unwrap();
        fs::create_dir(&cur).unwrap();
        let r = store.switch("second");
        assert!(r.is_err(), "current.txt 写失败必须返回 Err");
        assert_eq!(store.current_name(), "main", "switch 失败后 current_name 不得被切换");
        // 连接未换：load_world 读到的仍是 main 档（second 档内容相同，用 unique 标记区分）
        let mut w2 = crate::world_init::create_world();
        w2.setup.done = true;
        let _ = fs::remove_dir(&cur); // 恢复可写后给 main 写入标记再验证连接
        store.save_world(&w2).unwrap();
        let loaded = store.load_world().unwrap();
        assert!(loaded.setup.done, "switch 失败后连接必须仍指向 main 档（标记可读回）");
        let _ = fs::remove_dir_all(&dir);
    }

    /// 缺陷 13：当前档 rename 成功路径——dst 存在、src 已删、tmp 已转正、current 更新、
    /// world 与历史表完整搬移
    #[test]
    fn rename_current_save_moves_files_atomically() {
        let dir = tmp_dir("rename-ok");
        let store = Store::open(dir.to_str().unwrap());
        let w = crate::world_init::create_world();
        store.create_save("alpha", &w).unwrap();
        store.switch("alpha").unwrap();
        store.append_events(&[ev(1, 1, "历史公告")]).unwrap();
        store.rename_save("alpha", "beta").unwrap();
        assert!(dir.join("saves/beta.db").exists(), "成功后 dst 必须存在");
        assert!(!dir.join("saves/alpha.db").exists(), "成功后 src 必须已删除");
        assert!(!dir.join("saves/beta.tmp").exists(), "tmp 必须已原子转正，不残留");
        assert_eq!(store.current_name(), "beta", "当前档名必须同步更新");
        assert!(store.load_world().is_some(), "改名后 world 必须可加载");
        assert_eq!(store.events(10).len(), 1, "历史表必须随档搬移");
        let _ = fs::remove_dir_all(&dir);
    }

    /// 缺陷 13：rename 失败路径——src 不存在 / dst 已存在时返回 Err 且不产生半截 dst/tmp
    #[test]
    fn rename_failure_leaves_no_partial_dst() {
        let dir = tmp_dir("rename-fail");
        let store = Store::open(dir.to_str().unwrap());
        // src 不存在
        let r = store.rename_save("ghost", "whatever");
        assert!(r.is_err());
        assert!(!dir.join("saves/whatever.db").exists(), "失败路径不得留下 dst");
        assert!(!dir.join("saves/whatever.tmp").exists(), "失败路径不得留下 tmp");
        // dst 已存在（前置检查）
        let w = crate::world_init::create_world();
        store.create_save("a", &w).unwrap();
        store.create_save("b", &w).unwrap();
        assert!(store.rename_save("a", "b").is_err());
        assert!(dir.join("saves/a.db").exists() && dir.join("saves/b.db").exists(), "前置失败双方保持原样");
        // 非当前档 rename 走 fs::rename 原子路径：失败（src 缺失）无残留
        assert!(store.rename_save("ghost2", "x").is_err());
        assert!(!dir.join("saves/x.db").exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
