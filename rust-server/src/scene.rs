//! 场景描述 JSON（town_json_scene）：TownMap 的只读投影 + 地形游程压缩 + FNV-1a 版本哈希。
//!
//! 静态实景（树/水/瀑布/道具/建房点/地形）以 SceneJson 形式经 GET /api/scene 一次性下发，
//! 前端按 tile 坐标绘制实景；携带本地 sceneVersion 再查时命中返回 ≤1KB 短响应。
//! 派生模型不进存档（零迁移），随 TownMap 重建（reset/setup/切档/建档）由缓存失效标记重建。
use crate::models::{Point, TilePos, TownProp, WorldState};
use serde::Serialize;

/// 地形游程压缩：按行优先展开 width×height 格的 [class, length] 序列。
/// class 语义与 terrain-grid.json 完全一致：0=草地 / 1=其他地面 / 2=水域 / 3=瀑布带。
#[derive(Debug, Clone, Serialize)]
pub struct TerrainRle {
    pub encoding: String,
    pub runs: Vec<(u8, i32)>,
}

/// 建房点 DTO：语义对齐 models.rs HouseSlot；不含 score/reach（后端选址内部量，省 ~1.5KB）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HouseSlotDto {
    /// TownMap.slots 数组下标（前端点击建房点定位后端索引用）
    pub idx: i32,
    pub x: i32,
    pub y: i32,
    pub occupied: bool,
    pub owner: String,
    /// 初始 8 家的历史调校位
    pub seed: bool,
}

/// 场景描述 JSON（camelCase 契约）。sceneVersion 由 scene_version_of 计算后由 handler 注入响应。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneJson {
    pub tile_size: i32,
    pub width: i32,
    pub height: i32,
    pub plaza: Point,
    pub terrain: TerrainRle,
    pub trees: Vec<TilePos>,
    pub props: Vec<TownProp>,
    /// 水域格：[x,y] 二元紧凑数组（135 格实测 ≈0.9KB）
    pub water: Vec<(i32, i32)>,
    /// 瀑布带格：同上
    pub waterfall: Vec<(i32, i32)>,
    pub house_slots: Vec<HouseSlotDto>,
}

/// 由 WorldState 构建 SceneJson：TownMap 投影 + terrain 按行优先游程压缩。
/// 纯函数：同 TownMap 同结果（townmap::build 同 seed 同结果）。
pub fn build_scene(w: &WorldState) -> SceneJson {
    let t = &w.town;
    let cells = crate::townmap::terrain_classes();
    let mut runs: Vec<(u8, i32)> = Vec::with_capacity(512);
    for row in cells.iter().take(t.height.max(0) as usize) {
        for &c in row.iter().take(t.width.max(0) as usize) {
            match runs.last_mut() {
                Some((cls, len)) if *cls == c => *len += 1,
                _ => runs.push((c, 1)),
            }
        }
    }
    SceneJson {
        tile_size: t.tile,
        width: t.width,
        height: t.height,
        plaza: t.plaza.clone(),
        terrain: TerrainRle { encoding: "rle".into(), runs },
        trees: t.trees.clone(),
        props: t.props.clone(),
        water: t.water.iter().map(|p| (p.x, p.y)).collect(),
        waterfall: t.waterfall.iter().map(|p| (p.x, p.y)).collect(),
        house_slots: t.slots.iter().enumerate()
            .map(|(i, s)| HouseSlotDto {
                idx: i as i32, x: s.x, y: s.y,
                occupied: s.occupied, owner: s.owner.clone(), seed: s.seed,
            }).collect(),
    }
}

/// FNV-1a 64bit（Q5 定案：内容哈希；~10 行手写实现，Cargo.toml 零新依赖）
fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// 场景版本：`v{townVersion}-{hash:016x}`。内容相同 → 版本相同（缓存命中绘制结果一致，语义正确）；
/// TownMap 任一坐标/建房归属变化 → 版本必变。
pub fn scene_version_of(sc: &SceneJson) -> String {
    let bytes = serde_json::to_vec(sc).unwrap_or_default();
    format!("v{}-{:016x}", crate::townmap::TOWN_VERSION, fnv1a(&bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world_init;

    /// 结构形状：width/height、16 棵树、建房点数量、水域非空、terrain.runs 覆盖 3072 格
    #[test]
    fn scene_json_shape() {
        let mut w = world_init::create_world();
        crate::townmap::ensure(&mut w, 7);
        let sc = build_scene(&w);
        assert_eq!(sc.width, 64);
        assert_eq!(sc.height, 48);
        assert_eq!(sc.tile_size, 32);
        assert_eq!(sc.trees.len(), 16);
        assert!(sc.house_slots.len() >= 12, "建房点太少：{}", sc.house_slots.len());
        assert!(!sc.water.is_empty() && !sc.waterfall.is_empty());
        assert_eq!(sc.terrain.encoding, "rle");
        let covered: i32 = sc.terrain.runs.iter().map(|(_, len)| *len).sum();
        assert_eq!(covered, 64 * 48, "terrain.runs 必须恰好覆盖 3072 格");
        // 建房点 DTO 不含选址内部量：序列化后不得出现 score/reach 键
        let v = serde_json::to_value(&sc).unwrap();
        let slot = &v["houseSlots"][0];
        assert!(slot.get("score").is_none() && slot.get("reach").is_none());
        assert!(slot.get("idx").is_some() && slot.get("occupied").is_some());
    }

    /// 版本稳定性：同内容两次构建版本相同；内容变化（树坐标）版本必变
    #[test]
    fn scene_version_stable() {
        let mut w1 = world_init::create_world();
        crate::townmap::ensure(&mut w1, 7);
        let v1 = scene_version_of(&build_scene(&w1));
        let v2 = scene_version_of(&build_scene(&w1));
        assert_eq!(v1, v2, "同内容版本必须相同");
        assert!(v1.starts_with("v2-") && v1.len() == 19, "格式 v2-<16位hash>（扩容地图 v2 保留），实际 {}", v1);
        let mut w2 = w1.clone();
        w2.town.trees[0].x += 1;
        let v3 = scene_version_of(&build_scene(&w2));
        assert_ne!(v1, v3, "内容变化版本必变");
    }

    /// 体积硬断言（NFR-P1 场景子项）：全量 SceneJson 序列化 < 20KB
    #[test]
    fn scene_json_compact() {
        let mut w = world_init::create_world();
        crate::townmap::ensure(&mut w, 7);
        let sc = build_scene(&w);
        let bytes = serde_json::to_vec(&sc).unwrap();
        assert!(bytes.len() < 20480, "SceneJson 体积 {} 字节超预算", bytes.len());
    }
}