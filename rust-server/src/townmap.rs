//! 小镇坐标系统一构建（单一数据源）
//!
//! 地形网格 `data/terrain-grid.json`（由 tools/gen-terrain-grid.mjs 从图集/白名单生成）
//! 是唯一输入，由此一次性推导出：
//!   * 16 棵环形树（并让开初始住宅）
//!   * 水域 / 瀑布带（不可通行）
//!   * 固定道具（风车、篝火）
//!   * **预计算建房点**（评分 + 到镇中心步数），新居民进来直接取最高分空位
//!
//! 结果写入 `WorldState.town` 并随存档持久化，前端渲染、寻路、回放全部读同一份数据，
//! 不再在前端临时算布局，避免刷新/换端导致坐标漂移。
use crate::game_data::clamp;
use crate::models::*;
use serde::Deserialize;
use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::OnceLock;

/// 地图版本：改动推导规则时 +1，旧存档会自动重建并重新分配住宅
/// v2（2026-12-05）：108 位居民扩容——SLOT_TARGET 48→120、候选半径/枚举区放宽、BUILD_GAP 2.4→2.0
pub const TOWN_VERSION: i32 = 2;

/// 镇中心参考点（原项目 (16.5,12.5)*32 取整）
pub const PLAZA: (i32, i32) = (16, 12);

/// Lv5 庄园预留足迹：上排 3 格 + 中排 3 格 + 门前 1 格。
/// 中心格 (0,0) 是门口，始终保留可通行。
pub const RESERVE_FOOT: [(i32, i32); 7] = [(-1, -1), (0, -1), (1, -1), (-1, 0), (0, 0), (1, 0), (0, 1)];

/// 初始 8 家的历史调校坐标（按 persona 索引）：保留手感，同时纳入预计算点位表
const LEGACY_HOMES: [(&str, i32, i32); 8] = [
    ("t-trend", 18, 7),
    ("t-value", 14, 17),
    ("t-macro", 8, 15),
    ("t-quant", 13, 7),
    ("t-contrarian", 9, 4),
    ("t-scalper", 14, 4),
    ("t-hedger", 18, 4),
    ("t-swing", 18, 22),
];

/// 初始居民的推荐住宅坐标（新世界创建时优先落在这里）
pub fn legacy_home_for(trader_id: &str) -> Option<(i32, i32)> {
    LEGACY_HOMES.iter().find(|(id, _, _)| *id == trader_id).map(|(_, x, y)| (*x, *y))
}

/// 按序号取历史调校位：自定义阵容（交易员数量/人设可改）前 8 位沿用这 8 个观感最好的位置
pub fn legacy_home_at(index: usize) -> Option<(i32, i32)> {
    LEGACY_HOMES.get(index).map(|(_, x, y)| (*x, *y))
}

/// 预计算候选点数量（含已占用的 8 个）：16 位居民 + 真人玩家 ≥17 个入住位，冗余留足
pub const SLOT_TARGET: usize = 120;
const BUILD_GAP: f64 = 2.0;
const TREE_COUNT: usize = 16;

#[derive(Deserialize)]
struct Terrain {
    width: i32,
    height: i32,
    tile: i32,
    /// 0=草地（可建/可走） 1=其他地面（可走不可建） 2=水域 3=瀑布带（均不可走）
    cells: Vec<Vec<u8>>,
}

fn terrain() -> &'static Terrain {
    static T: OnceLock<Terrain> = OnceLock::new();
    T.get_or_init(|| {
        let candidates = [
            PathBuf::from("rust-server/data/terrain-grid.json"),
            PathBuf::from("data/terrain-grid.json"),
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("data/terrain-grid.json"),
        ];
        for p in candidates {
            if let Ok(text) = std::fs::read_to_string(&p) {
                if let Ok(t) = serde_json::from_str::<Terrain>(&text) {
                    return t;
                }
            }
        }
        panic!("无法加载 terrain-grid.json（请先运行 node tools/gen-terrain-grid.mjs）");
    })
}

/// 场景 JSON（scene.rs）用：地形 class 网格只读视图（0=草地/1=其他地面/2=水域/3=瀑布带）。
/// 只读导出，build()/reach_map 等核心逻辑零改动。
pub fn terrain_classes() -> &'static Vec<Vec<u8>> {
    &terrain().cells
}

fn class_at(g: &Terrain, x: i32, y: i32) -> u8 {
    if x < 0 || y < 0 || x >= g.width || y >= g.height { return 1; }
    g.cells[y as usize][x as usize]
}
fn is_grass(g: &Terrain, x: i32, y: i32) -> bool { class_at(g, x, y) == 0 }
/// 静态地形可走：草地/其他地面可走，水域与瀑布不可走
fn is_ground(g: &Terrain, x: i32, y: i32) -> bool { matches!(class_at(g, x, y), 0 | 1) }

/// 由地形网格与初始住宅推导树的位置：环绕镇中心 16 棵，若与住宅冲突则沿径向外推。
fn build_trees(homes: &[(i32, i32)]) -> Vec<TilePos> {
    let (px, py) = PLAZA;
    let mut out = Vec::with_capacity(TREE_COUNT);
    for i in 0..TREE_COUNT {
        let a = std::f64::consts::TAU * i as f64 / TREE_COUNT as f64;
        let mut x = px as f64 + a.cos() * 5.2 * 1.9;
        let mut y = py as f64 + a.sin() * 5.2 * 1.5;
        for (hx, hy) in homes {
            if (x - *hx as f64).hypot(y - *hy as f64) < 2.6 {
                let ux = x - px as f64;
                let uy = y - py as f64;
                let mut k = 1.0;
                while k < 2.4
                    && (px as f64 + ux * k - *hx as f64).hypot(py as f64 + uy * k - *hy as f64) < 2.6
                {
                    k += 0.05;
                }
                x = px as f64 + ux * k;
                y = py as f64 + uy * k;
            }
        }
        out.push(TilePos { x: x.round() as i32, y: y.round() as i32 });
    }
    out
}

/// 镇中心 8 个正方位（每 45°、半径 3~7）是进出通道，建筑不得占用
fn corridor_cells() -> HashSet<(i32, i32)> {
    let mut set = HashSet::new();
    let (px, py) = PLAZA;
    for k in 0..8 {
        let a = std::f64::consts::TAU * k as f64 / 8.0;
        for r in 3..=7 {
            set.insert((
                (px as f64 + a.cos() * r as f64).round() as i32,
                (py as f64 + a.sin() * r as f64).round() as i32,
            ));
        }
    }
    set
}

/// 八邻域 BFS：返回每格到镇中心的步数（不可达 = -1）。
/// 与前端 A* 同口径（禁止贴角穿缝），保证"可达"结论一致。
fn reach_map(g: &Terrain, blocked: &HashSet<(i32, i32)>) -> Vec<i32> {
    let (w, h) = (g.width, g.height);
    let mut dist = vec![-1i32; (w * h) as usize];
    let idx = |x: i32, y: i32| (y * w + x) as usize;
    let (px, py) = PLAZA;
    let mut q = VecDeque::new();
    dist[idx(px, py)] = 0;
    q.push_back((px, py));
    let dirs = [(1, 0), (-1, 0), (0, 1), (0, -1), (1, 1), (1, -1), (-1, 1), (-1, -1)];
    while let Some((x, y)) = q.pop_front() {
        let d = dist[idx(x, y)];
        for (dx, dy) in dirs {
            let (nx, ny) = (x + dx, y + dy);
            if nx < 0 || ny < 0 || nx >= w || ny >= h { continue; }
            if !is_ground(g, nx, ny) || blocked.contains(&(nx, ny)) { continue; }
            if dx != 0 && dy != 0 {
                // 对角线不允许贴角穿过两个障碍之间
                if !is_ground(g, x + dx, y) || blocked.contains(&(x + dx, y)) { continue; }
                if !is_ground(g, x, y + dy) || blocked.contains(&(x, y + dy)) { continue; }
            }
            let i = idx(nx, ny);
            if dist[i] != -1 { continue; }
            dist[i] = d + 1;
            q.push_back((nx, ny));
        }
    }
    dist
}

/// 住宅足迹（Lv5 预留）是否全部落在草地上
fn footprint_grass(g: &Terrain, x: i32, y: i32) -> bool {
    RESERVE_FOOT.iter().all(|(dx, dy)| is_grass(g, x + dx, y + dy))
}

/// 生成一份完整小镇地图（纯函数：同 seed 同结果）
pub fn build(seed: u64) -> TownMap {
    let g = terrain();
    let legacy: Vec<(i32, i32)> = LEGACY_HOMES.iter().map(|(_, x, y)| (*x, *y)).collect();
    let trees = build_trees(&legacy);
    let corridor = corridor_cells();

    // ---- 固定道具（坐标为瓦片，尺寸为瓦片数）----
    let mut props = vec![
        TownProp { kind: "windmill".into(), name: "镇东风车".into(), x: 52, y: 18, w: 7, h: 7, blocking: true },
        TownProp { kind: "campfire".into(), name: "营地篝火".into(), x: 45, y: 11, w: 1, h: 1, blocking: true },
    ];
    // 瀑布带（从地形网格 class=3 聚合出包围盒，供渲染与说明使用）
    let mut water = Vec::new();
    let mut waterfall = Vec::new();
    for y in 0..g.height {
        for x in 0..g.width {
            match class_at(g, x, y) {
                2 => water.push(TilePos { x, y }),
                3 => waterfall.push(TilePos { x, y }),
                _ => {}
            }
        }
    }
    if !waterfall.is_empty() {
        let x0 = waterfall.iter().map(|p| p.x).min().unwrap();
        let x1 = waterfall.iter().map(|p| p.x).max().unwrap();
        let y0 = waterfall.iter().map(|p| p.y).min().unwrap();
        let y1 = waterfall.iter().map(|p| p.y).max().unwrap();
        props.push(TownProp {
            kind: "waterfall".into(), name: "北岭瀑布".into(),
            x: x0, y: y0, w: x1 - x0 + 1, h: y1 - y0 + 1, blocking: true,
        });
    }

    // ---- 静态阻挡（树/道具/水域/瀑布），用于可达性 BFS ----
    let mut blocked: HashSet<(i32, i32)> = HashSet::new();
    for t in &trees {
        for dx in -1..=1 {
            for dy in -1..=1 {
                if dx * dx + dy * dy <= 2 { blocked.insert((t.x + dx, t.y + dy)); }
            }
        }
    }
    for p in &props {
        if !p.blocking { continue; }
        for x in p.x..p.x + p.w {
            for y in p.y..p.y + p.h { blocked.insert((x, y)); }
        }
    }
    for p in water.iter().chain(waterfall.iter()) { blocked.insert((p.x, p.y)); }
    let reach = reach_map(g, &blocked);
    let reach_of = |x: i32, y: i32| -> i32 {
        if x < 0 || y < 0 || x >= g.width || y >= g.height { return -1; }
        reach[(y * g.width + x) as usize]
    };

    // ---- 建房点：先放 8 个历史调校位，再枚举候选格按评分挑选 ----
    let mut slots: Vec<HouseSlot> = Vec::new();
    for (_, x, y) in LEGACY_HOMES.iter() {
        if !footprint_grass(g, *x, *y) { continue; }
        let r = reach_of(*x, *y);
        slots.push(HouseSlot { x: *x, y: *y, score: 0.0, reach: r, owner: String::new(), occupied: false, seed: true });
    }

    let mut candidates: Vec<(f64, i32, i32, i32)> = Vec::new();
    for x in 2..=46 {
        for y in 2..=40 {
            let d = ((x - PLAZA.0) as f64).hypot((y - PLAZA.1) as f64);
            if !(3.2..=14.0).contains(&d) { continue; }
            if !footprint_grass(g, x, y) { continue; }
            if reach_of(x, y) < 0 { continue; }             // 走不到镇中心的点不要
            if trees.iter().any(|t| ((t.x - x) as f64).hypot((t.y - y) as f64) < 2.2) { continue; }
            if RESERVE_FOOT.iter().any(|(dx, dy)| corridor.contains(&(x + dx, y + dy))) { continue; }
            if slots.iter().any(|s| (s.x - x).abs() < BUILD_GAP as i32 && (s.y - y).abs() < BUILD_GAP as i32) { continue; }
            // 巷位评分：优先落在两条通道之间的街区（22.5° 处），距离 5.5 格最舒服
            let angle = ((y - PLAZA.1) as f64).atan2((x - PLAZA.0) as f64);
            let block_gap = ((angle - std::f64::consts::FRAC_PI_8).rem_euclid(std::f64::consts::FRAC_PI_4)
                - std::f64::consts::FRAC_PI_8).abs();
            let score = block_gap * 1.4 + (d - 5.5).abs() * 0.5;
            candidates.push((score, x, y, reach_of(x, y)));
        }
    }
    candidates.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap().then_with(|| a.1.cmp(&b.1)));

    for (score, x, y, r) in candidates {
        if slots.len() >= SLOT_TARGET { break; }
        // 与已有点位保持间距（避免两栋庄园贴在一起）
        if slots.iter().any(|s| (s.x - x).abs() < BUILD_GAP as i32 && (s.y - y).abs() < BUILD_GAP as i32) { continue; }
        // 门口 8 邻域被其他住宅占用的格数，避免围死自己
        let mut busy = 0;
        for ox in -1..=1 {
            for oy in -1..=1 {
                if ox == 0 && oy == 0 { continue; }
                let (nx, ny) = (x + ox, y + oy);
                if slots.iter().any(|s| RESERVE_FOOT.iter().any(|(fx, fy)| s.x + fx == nx && s.y + fy == ny)) {
                    busy += 1;
                }
            }
        }
        let score = score + clamp(busy as f64 * 0.15, 0.0, 0.9);
        slots.push(HouseSlot { x, y, score, reach: r, owner: String::new(), occupied: false, seed: false });
    }

    TownMap {
        version: TOWN_VERSION,
        width: g.width,
        height: g.height,
        tile: g.tile,
        seed,
        plaza: Point { x: PLAZA.0, y: PLAZA.1 },
        trees,
        props,
        waterfall,
        water,
        slots,
    }
}

/// 把某位交易员安置到评分最高的空位，返回是否成功
pub fn assign_home(world: &mut WorldState, ti: usize, prefer: Option<(i32, i32)>) -> bool {
    if world.town.slots.is_empty() { return false; }
    let tid = world.traders[ti].id.clone();
    // 已有归属：同步 home（存档被手工改过也能纠正）
    if let Some(idx) = world.town.slots.iter().position(|s| s.owner == tid && s.occupied) {
        world.traders[ti].home_slot = idx as i32;
        world.traders[ti].home = Point { x: world.town.slots[idx].x, y: world.town.slots[idx].y };
        return true;
    }
    let pick = prefer
        .and_then(|(x, y)| world.town.slots.iter().position(|s| !s.occupied && s.x == x && s.y == y))
        .or_else(|| {
            world.town.slots.iter().enumerate()
                .filter(|(_, s)| !s.occupied && s.reach >= 0)
                .min_by(|a, b| a.1.score.partial_cmp(&b.1.score).unwrap()
                    .then_with(|| a.1.reach.cmp(&b.1.reach)))
                .map(|(i, _)| i)
        });
    match pick {
        Some(idx) => {
            let s = &mut world.town.slots[idx];
            s.owner = tid;
            s.occupied = true;
            let (x, y) = (s.x, s.y);
            world.traders[ti].home_slot = idx as i32;
            world.traders[ti].home = Point { x, y };
            true
        }
        None => false,
    }
}

/// 释放某位交易员的建房点（破产卖房、迁移等场景）
pub fn release_home(world: &mut WorldState, ti: usize) {
    let tid = world.traders[ti].id.clone();
    for s in world.town.slots.iter_mut() {
        if s.owner == tid { s.owner.clear(); s.occupied = false; }
    }
    world.traders[ti].home_slot = -1;
}

/// 启动/读档时保证地图与住宅分配一致（旧存档自动补齐）
pub fn ensure(world: &mut WorldState, seed: u64) {
    if world.town.version != TOWN_VERSION || world.town.slots.is_empty() {
        world.town = build(seed);
        // 旧存档的 home 坐标若仍是空位就沿用，避免房子突然搬家
        let wanted: Vec<Option<(i32, i32)>> = world.traders.iter()
            .map(|t| Some((t.home.x, t.home.y))).collect();
        for (ti, w) in wanted.iter().enumerate() {
            if !assign_home(world, ti, *w) {
                // 极端兜底：取任意空位
                let _ = assign_home(world, ti, None);
            }
        }
    } else {
        for ti in 0..world.traders.len() {
            let slot_ok = {
                let s = world.traders[ti].home_slot;
                s >= 0 && (s as usize) < world.town.slots.len()
                    && world.town.slots[s as usize].owner == world.traders[ti].id
            };
            if !slot_ok {
                let h = world.traders[ti].home.clone();
                if !assign_home(world, ti, Some((h.x, h.y))) { assign_home(world, ti, None); }
            } else {
                let s = &world.town.slots[world.traders[ti].home_slot as usize];
                world.traders[ti].home = Point { x: s.x, y: s.y };
            }
        }
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn town_map_has_geometry() {
        let map = build(7);
        assert_eq!(map.version, TOWN_VERSION);
        assert_eq!(map.trees.len(), TREE_COUNT);
        assert!(map.slots.len() >= 12, "建房点太少：{}", map.slots.len());
        assert!(!map.water.is_empty() && !map.waterfall.is_empty());
        assert!(map.props.iter().any(|p| p.kind == "waterfall"));
    }

    #[test]
    fn legacy_homes_are_valid_slots() {
        let map = build(7);
        for (_, x, y) in LEGACY_HOMES.iter() {
            let s = map.slots.iter().find(|s| s.x == *x && s.y == *y)
                .unwrap_or_else(|| panic!("初始住宅 ({},{}) 未通过可达性/草地校验", x, y));
            assert_eq!(s.reach < 0, false);
        }
    }

    #[test]
    fn slots_do_not_overlap() {
        let map = build(7);
        for (i, a) in map.slots.iter().enumerate() {
            for b in map.slots.iter().skip(i + 1) {
                assert!(
                    (a.x - b.x).abs() >= BUILD_GAP as i32 || (a.y - b.y).abs() >= BUILD_GAP as i32,
                    "建房点 ({},{}) 与 ({},{}) 太近", a.x, a.y, b.x, b.y
                );
            }
        }
    }

    #[test]
    fn slots_are_on_grass_and_reachable() {
        let g = terrain();
        let map = build(7);
        for s in &map.slots {
            assert!(footprint_grass(g, s.x, s.y), "建房点 ({},{}) 压到非草地", s.x, s.y);
            assert!(s.reach >= 0, "建房点 ({},{}) 不可达", s.x, s.y);
            assert!(!map.trees.iter().any(|t| ((t.x - s.x) as f64).hypot((t.y - s.y) as f64) < 2.2));
        }
    }
}
