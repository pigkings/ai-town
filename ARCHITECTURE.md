# 架构设计（Rust + Web）

## 总览

期货小镇是一个单进程游戏服务：**Rust 承担全部计算与状态**，Web 前端只负责展示与交互。

```
浏览器 (web/)  ──HTTP/SSE──►  Rust 服务 (rust-server/)  ──SQL──►  SQLite (saves/*.db)
     │                              │
   Canvas 像素地图             Tokio 游戏循环
   SVG 图标 / 仪表盘           交易引擎 / 生活系统
   对话 / 日记 / 存档          互相对话 + OpenAI 协议客户端
```

## 后端模块

| 文件 | 职责 |
|---|---|
| `src/main.rs` | Axum 路由、自适应节拍循环（有人 60s / 无人 1s）、SSE 与在线人数守卫、增量落库与历史表修剪、存档管理 API |
| `src/engine.rs` | **核心引擎**：Market（价格/撮合/做市商/稳定机制/交割/央行）+ Trader（决策/风控/家务/租房/保姆/破产/自救）+ 双向交易（带符号持仓 `apply_fill`/`cover_short`/做空额度与风控）+ 每日对话配额与交易员互相对话。第二十三轮补齐：**交割净值守恒**（实物交割先按结算价变现、空头不重复收款）、**多空对称风控**（`liquidate`/破产清算/日内了结/最小持有期）、**事件机制调节真正落地**（`EventModifiers` 让预设的利率/风险偏好/费率/天气生效）、**基差可负**（下限 −6%）、活跃事件上限 4；`rule_tests` 覆盖这些不变量 |
| `src/game_data.rs` | 常量与数据结构，从 `data/market-data.json` 加载（规则数据唯一来源） |
| `src/models.rs` | 世界状态序列化结构（API 与存档契约）；`ChatMessage` 含 `target_name` / `reply_to`；`TradeLog` 记录历史持仓操作与平仓盈亏；`TraderState.is_player` 标记真人玩家 |
| `src/world_init.rs` | 8 位交易员的公平开局初始化（住宅取自预计算建房点） |
| `src/townmap.rs` | **小镇坐标单一数据源**：读 `data/terrain-grid.json`，一次性推导 16 棵环形树、水域/瀑布带、风车/篝火道具、**预计算建房点**（评分 + BFS 可达性），写入 `WorldState.town` 随存档持久化；`assign_home()` 给新居民取评分最高的空位 |
| `src/persistence.rs` | **多存档 SQLite**：`DATA_DIR/saves/*.db`、`current.txt` 当前指针、世界快照/行情/事件/对话 |
| `src/llm.rs` | 标准 OpenAI `/chat/completions` 客户端（支持 Ollama/vLLM/OpenAI）；**运行时可配置**：`LlmConfig` 用 `RwLock` 包裹，`set_config()` 立即生效并持久化到 `DATA_DIR/llm-config.json`；`list_models()` 拉 `/models`、`test_with()` 测连接、`chat_json()` 解析结构化输出；`LlmFeatures` 控制四类任务开关；`reasoning_effort` 透传给推理型模型（空=不发），开了它以后 `max_tokens` 下限抬到 600；**单次重试**（间隔 2 秒，两次都失败才计数）+ **熔断**：连续 3 次失败 → 停 2 分钟直接走兜底（`circuit_view()` 供设置界面展示，手动 test 可穿透）；单请求超时 90 秒 |

## 游戏循环

一个 `tick` = 一个市场 tick；60 tick = 1 个交易日；30 交易日 = 1 个合约月。节奏自适应：**玩家在局**（`world.traders` 里存在 `is_player=true` 的第 9 位交易员）时 `TICK_MS`（默认 60 秒）/tick、倍速生效、叙事 AI 正常调用；**没有玩家**时 `IDLE_TICK_MS`（默认 1 秒）/tick 快进、忽略倍速，且 `Engine.ai_enabled=false` 让 AI 走模板。主循环用 20~200ms 小步长累计时间，玩家加入/离开即时切换。浏览器连接只用于 `/api/health` 的在线信息，不参与节奏判断。

```
tick()
  ├─ update_prices()        价格漂移（周期/天气/事件/利率/均值回归/噪声/成交额）
  ├─ refresh_maker_quotes() 做市商双边报价
  ├─ trader.tick_trade()×8  AI 决策（信号/开仓/止损止盈/挂单/融资）
  ├─ auto_chat()            按关系挑候选对象与话题，产出对话任务（文本交给大模型，失败用模板）
  ├─ match_all()            订单簿撮合（价格优先、时间优先）
  ├─ update_index()         指数
  └─ [每 60 tick] end_day()
        ├─ trader.end_day()×8  消费/情绪/物业/补库/翻修/破产自救/救助站
        ├─ 民间借贷到期与撮合
        ├─ 投资日记（模板先落档，大模型结果晚到覆盖当天文本）
        ├─ [月末] 交割 + 央行例会 + 保姆月薪
        ├─ 保姆市场撮合
        ├─ 自动稳定机制（保证金/费率档位）
        ├─ 换日：天气/周期/利率/基差/随机事件 + 重置对话配额
        ├─ prepare_day_plans()  生成次日策略（现货入库/出库 + 期货限价挂单）并开盘执行
        └─ 记录快照
```

对话配额：每人每天 30 场（`MAX_TALKS_PER_DAY`），`ensure_talk_day` 在日终重置；引擎内自动闲聊与手动 `/api/chat` 共用同一配额，超限返回 429。对话内容含**说话对象与针对性回应**，带人设立场分歧，只影响叙事与情绪，不下单不改价。

### 大模型异步任务

引擎同步、模型异步，两者用「任务 + 回写」解耦：

1. 引擎在 tick/end_day 里产出 `AiJob`（`Dialog` / `Diary` / `Strategy` / `Event`），带完整的 prompt 与**兜底文案/参数**，放进 `Engine.ai_jobs`（每日预算：对话 8、日记 8、策略 8、事件 2）。
2. `main.rs` 每轮 tick 后 `take_ai_jobs()`，用 `Semaphore(2)` 限制并发，`tokio::spawn` 调模型。
3. 成功后 `apply_ai_dialog / apply_ai_diary / apply_ai_strategy / apply_ai_event` 回写引擎并落库；失败或关闭则立即用兜底（事件直接写入预设事件、日记保留模板、策略跳过）。
4. 策略 JSON 会做白名单校验（品种必须存在、动作只能是 buy/sell/none、数量夹紧），避免模型输出把账户打爆。
5. `LlmClient` 内置重试与熔断：单次失败先间隔 2 秒重试一次，两次都失败才计数；连续 3 次失败后 2 分钟内直接返回错误（引擎立即用兜底），避免供应商故障时任务把并发闸门堵满。
6. 任务排队顺序：次日策略用 `push_job_front()` 插到队首（有当天时间窗），日记与闲聊排后面；否则换日瞬间 8 份日记会占满闸门，策略全退回规则版。

### 真人玩家（第 9 位交易员）

- `TraderState.is_player=true` 的交易员由 API 创建：`join_player()` 复制一份标准开局（30 万现金 / Lv1 小屋 / 4 天口粮 / 预计算建房点），`leave_player()` 撤单 → 市价平仓 → 仓库按现货折现 → 释放建房点 → 从 `traders` 移除。
- 玩家参与撮合、月末交割、生活系统（消费/物业费/破产自救）与排行榜；但 **AI 不替玩家交易**：`tick_trade`、`prepare_day_plans`、`restock`、`maybe_upgrade`、自动对话、保姆与民间借贷撮合都跳过 `is_player`。
- 玩家下单走 `player_spot()`（现货入库/出库）与 `player_order()`（限价挂单），撤单 `player_cancel()`；失败会返回中文原因给界面。破产流浪后可用 `player_house()`（`POST /api/player/house`）自己买/租 1 级小屋，AI 的自动安置（家务降级、流浪买房/租房、救助站）一律跳过玩家。
- 节奏只看 `is_player` 是否存在，因此关闭网页仍按实时推进；离开游戏才回到快进。

### 现货与次日策略

`DayPlan` 含现货腿与期货腿：

- **现货**：`buy_spot()` 按现货价 + 手续费买入并占用住房库容（`house_info(level).capacity`），`sell_spot()` 把仓库物资卖回现金；成交记 `TradeLog{action:"spotBuy"/"spotSell"}`。
- **期货**：`place_limit()` 以指定限价挂单（限价夹在盘口 ±8%），由撮合引擎逐 tick 撮合。
- 日终 `prepare_day_plans()` 先跑规则版（补足 6 天口粮 / 卖出压货 + 按信号挂单）并立即执行，再把上下文交给大模型；模型结果当天有效、每人每天最多覆盖一次，UI 里标注「大模型 / 规则 生成」。

### 双向交易（做多 / 做空）

`Position.qty` 带符号（正多负空），同一品种只保留一个净头寸：

- `apply_fill(ti, id, signed_qty, price, day)`：带符号成交统一处理开多/加多/平多/开空/加空/平空/反手；盈亏统一 `(price − avg_cost) × qty`，反手先平再开。
- `execute_fill()`：卖方多头不足时超出部分开空、买方先平空；`sell_capacity()` = 多头持仓 + `short_room()`/price，挂单与市价单共用。
- 空头额度：`short_room()` = 净资产 × `MAX_SHORT_RATIO`(0.6) − 已有空头名义；单品种受 `max_single`、总敞口 30%、`MIN_SHORT_NOTIONAL`(2 万) 约束。
- 决策：`tick_trade()` 同时算 best/worst 信号；best 破 `entry` 开多，worst 破 `exit` 时按人设 `shortBias`（JSON 字段 camelCase）概率对**信号最差品种**开空。
- 风控：空头对称参与止损/止盈/基本面离场，`cover_short()` 买回平空；追保（`credit_line<0`）时空头纳入强平；`settle_delivery()` 交割费取持仓市值绝对值、空头现金结算移仓并补记 `deliverShort`。
- `shortBias` 八人设差异化：逆向 0.85 / 短线 0.75 / 量化 0.70 / 宏观 0.65 / 波浪 0.60 / 对冲 0.55 / 价值 0.25 / 趋势 0.15。
- 单测（`engine.rs` 的 `short_tests`）：带符号盈亏、开空净值守恒、反手平多开空、长跑自主产生空头。

## 存档系统

`DATA_DIR`（默认 `rust-server/data`）下：

- `saves/main.db`、`saves/<名字>.db`：每个存档独立 SQLite 文件
- `saves/current.txt`：当前存档名指针
- `POST /api/saves/create|switch|rename|delete`、`GET /api/saves`：完整 CRUD
- `GET /api/saves/export?name=`：当前存档先落盘，再以附件下载整库（`.db`）
- `POST /api/saves/import?name=&overwrite=`：请求体即 `.db` 字节；先写临时文件、校验 `world` 表能解析出 `WorldState`，通过后才落盘，同名默认拒绝
- 回放：`/api/replay/index|frames|logs` 用只读连接读取任意存档的 snapshots/events/chats（每 tick 一帧），前端按帧还原界面
- 切换存档时重载 `WorldState` 并把 `generation` 计数 +1，后台落库游标随之重置，避免把旧存档的增量写进新存档
- 存档本身包含**全部元素**：世界状态（含 `town` 地图坐标与建房点归属）、全部交易员状态/日记/成交、行情快照、事件、对话，因此导出即完整备份、回放即完整复盘
- 重命名当前存档时**复制原库内容**到新文件再切换，保证 day / 净资产 / 对话全部保留

## 前端：像素画面的复刻

原项目是 **32px 正交瓦片地图**（不是等距视角）。新前端用原生 Canvas 1:1 复刻，无第三方依赖：

- `web/assets/gentle-obj.png`（1440×1024，45×32 格图集）+ `web/data/gentle.js`（2 层地面 + 2 层建筑，**64(x)×48(y)** 瓦片，49 个动画精灵）
- **轴序关键**：`gentle.js` 的层数组是 `[x][y]`（列优先），必须按 `layer[x][y]` 遍历；按 `[y][x]` 会把整张图转置，树/帐篷等 sprite 因此错位
- `web/assets/32x32folk.png` + `web/data/folk.js`（8 人各 4 方向 × 3 帧）
- `web/data/animations/*.json` + `web/assets/spritesheets/*.png`（篝火/闪光/瀑布/风车）
- `web/assets/fonts/*.ttf` 像素字体；`ctx.imageSmoothingEnabled = false` 保证最近邻采样
- **动态标记**（移植自原项目 `WorldMarkers.tsx`，`drawMarkers()`）：16 棵树、按 `house_level` 画 1~5 级房子与流浪帐篷；**中央广场与四个彩色摊位均已删除**，镇中心只留树、其余为草地；绘制在动画层之后、人物之前
- **五级住宅精细绘制**（`drawHouse(cx, base, lv, t)` + `HOUSE_STYLES`）：5 级造型/材质/配色/门窗/附属物各不相同，视觉逐级升级——
  - Lv1 茅草棚：矮土坯墙（斑驳纹）+ 茅草三角顶（横向草纹），无窗
  - Lv2 木屋：原木横纹墙 + 绿瓦顶 + 烟囱 + 1 窗
  - Lv3 砖房：红砖错缝墙 + 蓝瓦放射纹顶 + 烟囱炊烟 + 双窗 + 门廊台阶
  - Lv4 大宅：两层米白墙（腰线）+ 紫瓦顶 + 中央老虎窗 + 双烟囱 + 四窗 + 双开门台阶
  - Lv5 庄园：三层象牙墙 + 金瓦重檐 + 左右塔楼尖顶 + 旗杆红旗 + 多窗 + 宽台阶 + 花园绿篱
  - 每级含像素风门窗（十字窗棂）、情绪指示灯；住宅标牌跟随 `drawHouse()` 返回的建筑最高点，避免被屋顶/塔楼遮挡。实测 5 级像素数 1890→4053、包围盒 59×47→75×76 单调递增，特征组合全部不同
- **住宅聚拢摆放**：不画道路、不画中央广场；8 家位置由交易员 id 经确定性伪随机（FNV-1a → mulberry32）生成，围绕镇中心外圈 3.6~6 格按方位均匀聚拢 + 轻微抖动。摆放前先从图集颜色分析生成 `web/data/terrain.js`（269 个草地瓦片白名单 + 15 个水域瓦片黑名单），建筑**占 2×2 瓦片（4 格）**，远大于占 1 格的人物：`drawMarkers()` 墙宽 `S*1.7`、屋顶挑檐合计约 `S*1.97`（≈2 格）、总高 `S*1.85`（≈2 格），是人物 sprite（32px=1 格）的约 1.97 倍。`isBuildableSpot()` 按中心 ±1 格（`BUILD_FOOT=1`，保守覆盖放大后的建筑）要求**全部落在草地/空地瓦片**，并避开镇中心空地、树（半径 2.2）与瀑布带（x21~29 竖带）——摊位与广场均已删除；`footprintsOverlap()` 要求任意两家中心轴距 ≥ `BUILD_GAP=2.0`，保证 2×2 建筑**不叠加**。新增**出入口约束**：镇中心 8 个正方位（每 45°、r=3~7）为进出通道，建筑不可走足迹左上 2×2 任一部分压到通道格即排除候选；理想方位从 `k×45°` 偏移到 `k×45°+22.5°` 让房子落在街区而非路口；新房 8 邻域被已放建筑占据不超过 2 格（门口开阔度）。候选按方位+距离打分取最优，兜底也取草地格。房子、人物、气泡、点击命中共用 `homeOf(t)`，刷新页面不跳变。
- **Lv5 预留布局**（第十一轮）：由于房屋可升级到 5 级庄园（屋顶半宽约 1.1 格），布局统一按最高级足迹预留，避免升级后叠加/压水/堵路。`RESERVE_FOOT` 定义 7 格足迹（上排3 + 中排3 + 门前1，`BUILD_GAP=2.4`）；`isBuildableSpot()`、8 通道检查、`footprintsOverlap()` 都改用 `RESERVE_FOOT` 而非旧的 2×2。因 3 格足迹 + 2.4 轴距在 8 格半径内放不下 8 家，候选搜索半径由 8 扩到 12 格（期望半径 4~7，打分权重 1.4/0.5），8 家最终散布在距镇中心 5.4~10.6 格。寻路障碍 `buildObstacleCells()` 也按 `RESERVE_FOOT` 记录（门口中心与门前台阶 `(0,1)` 保留可走，否则 agent 被自家围死）。无头浏览器实测：Lv5 零叠加、8 主方位全通、Lv5 足迹全草地、寻路 28/28 可达。
- **固定位置覆盖**（第十五~十六轮）：`HOME_OVERRIDES` 对交易员强制住宅坐标（覆盖算法结果）。第十六轮起 **8 家坐标全部锁定**，避免地形白名单/算法参数微调让已调好的房子乱跑：`t-trend(18,7)` / `t-value(14,17)` / `t-macro(8,15)` / `t-quant(13,7)` / `t-contrarian(9,4)` / `t-scalper(14,4)` / `t-hedger(18,4)` / `t-swing(18,22)`；本轮变更为猎豹速击与保守守拙各下移 2 格。配套的 `treePositions(plaza, avoidHomes)` 统一生成 16 棵环形树：`avoidHomes=true` 时把与固定住宅冲突的树沿径向外的树外推让位，供绘制与寻路障碍共用；布局避让传 `false` 用原始树坐标。`terrain.js` 的 `grass` 白名单补入瓦片 `874`（树荫暗草地，绿占比 0.40 曾被 0.45 阈值漏掉），保证下移后两处 Lv5 足迹全草地。实测：8 家全草地/零叠加/8 主方位全通/寻路 28/28 可达且零穿建筑
- **自动寻路与居民移动**（纯前端，`web/app.js`）：
  - **显式避障坐标**：`buildObstacleCells()` 先把所有障碍收集成可查看的坐标列表 `obstacleCells = { buildings, trees, waterfall, water }`——8 栋建筑各记 Lv5 预留足迹格（`RESERVE_FOOT`，门口中心与门前台阶除外）、16 棵树按 `treePositions(plaza,true)` 让位版坐标（与绘制一致）、瀑布带 189 格、水域瓦片 200 格（中央广场、水井与四个摊位均已删除，`fixtures` 字段已移除，不留隐形障碍）。`buildObstacleGrid()` 再由该列表统一生成 64×48 通行网格。**建筑足迹整块避让，但保留门口格可走**——若把门口也封死，起点会被自家围死导致寻路全失败。实测 28 对居民全部可达且零穿越建筑足迹
  - `findPath(start, goal)`：8 邻域 A*，对角代价 √2、octile 启发式、禁止贴角穿缝；起点/终点落在障碍上时强制放行；返回连续格点路径
  - **路径虚线**：`drawPaths()` 在 `drawMarkers()` 之后、`drawPeople()` 之前，为每个 `walking` agent 用 `setLineDash([4,4])` 的灰色细虚线画出剩余路径，线宽按 zoom 反比保持视觉细度，到达即消失
  - **草地渲染**：`drawLayers()` 按原项目方式逐格绘制 32px 瓦片（`[x][y]` 轴序），地面层与装饰层一视同仁。曾短暂把草地拆成 2×2 个 16px 子块提高精细度，后按需求撤销——`grassDetail` 与细分分支已删除；`terrain.js` 只保留布局/避障用的 `grass`（269）与 `water`（15）白名单
  - `agents` Map：每位居民一个运行时状态（浮点坐标、朝向、路径、idle/walking/talking、气泡）。`updateAgents(dt)` 每帧沿路径以 3.4 格/秒推进，按移动方向切换 4 向 sprite；到达后显示气泡再自动走回家
  - **对话气泡逐字显示**：`TYPE_CPS = 6` 字/秒，`drawBubbles()` 按 `(now - speechStart)` 截取 `speech.slice(0, 字数)`，`BUBBLE_TAIL_MS = 1600` 播完后再停留；气泡时长 `bubbleDuration(text) = 字数/6*1000 + 1600` 保证慢速也能播完；气泡按像素宽度折行显示完整对话（不再截断 16 字）。买卖等 `last_action` 不再显示在头顶，点居民看详情弹窗（含持仓/历史操作）
  - 对话联动：`loadChats()` 每 2.5 秒轮询，首次只建基线不调度历史；之后对新增的 `target_name` 对话调用 `scheduleChatWalk()`，说话者寻路走向听话者、听话者短程迎上，形成相向而行的交流；点击聊天条目可重播并把镜头对准说话者
- 相机：`setTransform` 实现拖拽平移与滚轮缩放（0.55×~4×）；点击逆变换命中居民
- 全屏模式：小镇实景标题栏的全屏按钮（`data-ic="fullscreen"`）给 `.town-panel` 切换 `.fullscreen` 类，以 `position:fixed; inset:0` 覆盖整个视口；`z-index:40` 低于详情弹窗（50），全屏时点击居民仍可查看。Canvas 尺寸由 `.town-wrap` 的 `clientWidth/Height` 驱动，`resizeIfNeeded()` 在切换后立即同步，相机按新 `W/2、H/2` 自动居中。图标在 `fullscreen` / `exitFullscreen` 间切换；ESC 键或再次点击按钮退出；`body.town-fullscreen` 锁定背景滚动。不依赖浏览器 Fullscreen API，预览面板内同样可用（`window.toggleTownFullscreen()` 可供脚本调用）
- 规则数据转换：原 `data/gentle.js` 与 `f1.ts~f8.ts` 去掉 ES module/TS 标注后包成浏览器全局对象（`window.GENTLE` / `window.FOLK_FRAMES`）

## 图标与界面

- `web/icons.js` 提供 `ic(name)` 返回内联 SVG；覆盖控制、面板、天气、稳定档位、状态、情绪、10 品种、8 人设
- **控制图标重绘**：单步 `step`（双三角＋终止竖线）、存档 `folder`（档案柜三层抽屉）、重置 `reset`（环形箭头＋中心刷新点）、全屏 `fullscreen`/`exitFullscreen`（四角＋对角实心箭头）、关闭 `close`（细框方块 X）——轮廓加粗、语义更明确；`mountIcons()` 自动填充所有 `[data-ic]`
- **图标不留白**：`ic()` 给所有路径套 `translate(12,12) scale(1.18) translate(-12,-12)` 围绕中心放大，图形更饱满；CSS 中 `.ctl .ic` 为 22px、`.ctl.small .ic`/`.modal-close .ic` 为 19px、`.save-actions .ctl.small .ic` 为 16px，同时把按钮 padding 收至 `2px 5px`（关闭键 `1px 5px`），**按钮外框尺寸不变**（顶栏按钮 36×30、关闭键 33×25）
- **SVG class 隔离**：`mountIcons()` 不再把宿主元素 class 传给 SVG（此前关闭按钮的 SVG 会带上 `modal-close` 而继承绝对定位与红底），现在所有图标挂载后 class 均为纯 `ic`
- **全站不用 emoji**：后端 emoji 字段仅作数据兼容，不用于展示
- 行情面板有 **综合指数 + 10 商品指数切换栏**（`#indexTabs`），点击栏目或价格行即切换上方走势图；综合指数取 `history[].index`，商品指数取 `history[].prices[i]`
- 详情弹窗：日记表层只显示**最新一篇**，点"查看全部日记"才展开历史；**历史持仓操作**列表展示开多/加多/平多/减多/多交割与开空/加空/平空/空交割，做空动作用紫色标签区分，平仓与交割条标注已实现盈亏并标色；持仓区分多头/空头分组显示；**今日对话**区默认折叠，点"查看今日对话（N 条）"展开可滚动列表（`todayTalks(t)` 按 `day===summary.day` 且 `speaker`/`target` 匹配该角色筛选，本人发言橙色加粗、他人发言浅绿底，点条目可 `replayChat()` 重播寻路），`loadChats()` 拉取 500 条以覆盖全天
- 对话区按 `speaker → target` 呈现互相对话关系；存档管理弹窗支持列表 / 新建 / 切换 / 重命名 / 删除

## 数据契约

- 引擎内部状态：`WorldState`（`models.rs`），整体存入当前存档 `world` 表（JSON）
- 前端主数据：`GET /api/summary`，返回行情、指数、8 位交易员快照、活跃事件，以及稳定档位/成交量/挂单数/做市库存/对话配额/银行与民间负债/租房与保姆状态等机制字段
- 历史数据：`GET /api/history`（快照）、`/api/events`（公告）、`/api/chats`（对话，含对话对象），均从 SQLite 读取；快照/事件/对话按游标增量落库
- 存档数据：`GET /api/saves` 列出全部存档；四个 POST 路由管理生命周期
- 实时推送：`GET /api/stream`（SSE），每 tick 广播摘要，前端每 3 条刷新一次

## API 一览

| 方法 | 路径 | 用途 |
|---|---|---|
| GET | `/api/health` | 健康检查 |
| GET | `/api/state` | 完整世界状态（含全部日记） |
| GET | `/api/summary` | 仪表盘摘要 |
| GET | `/api/history?limit=` | 指数历史快照 |
| GET | `/api/events` | 事件公告 |
| GET | `/api/chats?limit=` | 对话记录（含 `target_name` / `reply_to`） |
| GET | `/api/data` | 静态规则数据 |
| GET | `/api/saves` | 存档列表 |
| POST | `/api/saves/create` / `switch` / `rename` / `delete` | 存档管理 |
| POST | `/api/pause` / `speed` / `tick` / `reset` / `event` / `chat` | 控制与交互 |
| GET/POST | `/api/llm/config` | 读取 / 更新大模型配置（`base_url`/`api_key`/`model`），POST 即持久化并热生效 |
| GET | `/api/llm/models?base_url=&api_key=` | 从 OpenAI 兼容端点拉模型列表（可预览未保存配置） |
| POST | `/api/llm/test` | `{"config":{...}}` 测试连接，省略 config 用当前配置 |
| GET | `/api/stream` | SSE 实时推送 |

## AI 大模型设置

顶栏齿轮按钮或对话面板右上角的模型标签打开设置弹窗，可配置 API 地址 / API Key / 模型名，支持一键拉取模型列表（`datalist` 下拉）与测试连接。后端 `LlmClient` 的配置由 `RwLock<LlmConfig>` 持有，`set_config()` 更新内存并写入 `DATA_DIR/llm-config.json`，**无需重启**；启动时 `from_dir()` 优先读该文件，没有才回退到环境变量。环境变量仅作首次默认值。对话面板的 badge 实时显示当前模型名。大模型不可用时 `/api/chat` 自动降级为预设话术，不影响游戏。

## 与旧架构的对应

| 旧（TypeScript/Convex） | 新（Rust / Web） |
|---|---|
| `convex/aiTown/market.ts` Market/Trader 类 | `rust-server/src/engine.rs` Engine 的方法 |
| `data/market.ts` 常量与人设 | `rust-server/data/market-data.json` + `game_data.rs` |
| `convex/agent/conversation.ts` 对话配额 | `engine.rs` 的 `ensure_talk_day`/`can_talk`/`record_talk` + `ChatMessage.target_name` |
| `WorldMarkers.tsx` 房子/树/帐篷 | `web/app.js` 的 `drawMarkers()` |
| Convex mutations / engine tick | Tokio 后台任务 + Axum POST 路由 |
| Convex 表（marketTicks / marketEventLogs） | 多存档 SQLite（snapshots / events / chats） |
| Convex `useQuery` 订阅 | REST 轮询 + SSE |
| PixiJS 场景 + `gentle-obj.png` | 原生 Canvas 32px 正交瓦片地图（`web/assets/`） |
| `convex/util/llm.ts` Ollama 私有协议 | `llm.rs` 标准 OpenAI 协议 |
| 表情符号 UI | `web/icons.js` 内联 SVG 图标 |

旧 TypeScript 版本备份在工作区 `ai-town_backup/`，像素资源与地图数据即从此目录迁移。
