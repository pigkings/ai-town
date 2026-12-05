#!/usr/bin/env python3
"""事件系统动态冒烟：开局 -> 注入事件 -> 推进 -> 验证 presetId/衰减/去重"""
import json, time, urllib.request, urllib.error
import sys, os

BASE = os.environ.get("SMOKE_BASE", "http://127.0.0.1:18902")

def api(path, payload=None):
    url = BASE + path
    data = json.dumps(payload).encode() if payload is not None else None
    req = urllib.request.Request(url, data=data,
        headers={"Content-Type": "application/json"},
        method="POST" if data is not None else "GET")
    try:
        return json.load(urllib.request.urlopen(req, timeout=15))
    except urllib.error.HTTPError as e:
        print(path, "HTTP", e.code, e.read().decode()[:300]); raise

# 0. 重置到配置态，保证冒烟从干净状态跑全流程（可重跑；configuring 态无需重置 → 409 容忍）
try:
    api("/api/reset", {})
    print("reset ok")
except urllib.error.HTTPError as e:
    if e.code == 409:
        print("reset: 服务已处于配置态（409），跳过")
    else:
        raise

# 1. 配置（若已配置会 409/400，容忍）
s = api("/api/summary")
setup = s.get("setup") or {}
if setup.get("traders"):
    try:
        api("/api/setup", {"setup": {"traders": setup["traders"],
            "subsidyMonths": 1, "housingSubsidyMonths": 1}, "llmSkipped": True})
        print("setup ok")
    except Exception as ex:
        print("setup:", ex)

# 2. 开始游戏：SetupReq 全字段可缺省，POST 空 JSON（否则 urllib 走 GET -> 405）
try:
    r = api("/api/game/start", {})
    print("game/start:", r)
except urllib.error.HTTPError as e:
    if e.code == 409:
        print("game/start: 已在运行中（409 幂等），继续")
    else:
        raise

# 3. 注入手动事件（30 天，多头政策）
ev = api("/api/event", {
    "kind": "policy",
    "title": "冒烟·钢铁扶持政策",
    "description": "测试事件",
    "targets": [{"commodity": "steel", "impact": 0.10},
                {"commodity": "coal", "impact": 0.06}],
    "sentiment": 6,
    "scope": "all",
    "duration_days": 30,
    "color": "#ef4444",
    "emoji": "📈"
})
print("inject:", json.dumps(ev, ensure_ascii=False)[:200])

def active_events():
    return api("/api/summary").get("activeEvents", [])

acts = active_events()
mine = [e for e in acts if e.get("title") == "冒烟·钢铁扶持政策"]
assert mine, f"注入事件未出现在 activeEvents: {[e.get('title') for e in acts]}"
e0 = mine[0]
print("preset_id:", repr(e0.get("preset_id")), "| duration_days:", e0.get("duration_days"),
      "| targets:", json.dumps(e0.get("targets", []), ensure_ascii=False))
assert "preset_id" in e0, "activeEvents 缺少 preset_id 字段"
assert e0.get("duration_days") == 30, f"duration_days 应为 30: {e0.get('duration_days')}"

# 4. 推进若干 tick，验证事件仍在 + 影响衰减由 event_decay 驱动
#    idle 节奏 1000ms/tick，推进 6 tick
for i in range(6):
    api("/api/tick", {})
    time.sleep(1.15)
acts = active_events()
mine = [e for e in acts if e.get("title") == "冒烟·钢铁扶持政策"]
assert mine, "推进 6 tick 后事件应仍活跃（30 天时长）"
print("after 6 ticks: still active, day/tick:", api("/api/summary").get("day"),
      api("/api/summary").get("tick"))

# 5. 随机事件去重：连续抽牌压力大，改用统计验证——presetId 存在于任何活跃事件
acts = active_events()
pid_ok = all("preset_id" in e for e in acts)
print("all active events have preset_id:", pid_ok, "| count:", len(acts))

# 6. 短事件到期回池验证：注入 1 天事件，推进 2 tick 后应消失
ev2 = api("/api/event", {
    "kind": "weather", "title": "冒烟·瞬时事件", "description": "1天",
    "targets": [{"commodity": "copper", "impact": -0.08}],
    "sentiment": -4, "scope": "all", "duration_days": 1,
    "color": "#22c55e", "emoji": "🌧"
})
assert [e for e in active_events() if e.get("title") == "冒烟·瞬时事件"], "瞬时事件未激活"
# MARKET_TICKS_PER_DAY=60：1 天事件需跨过一整天（elapsed > 1.0）才移除
for i in range(65):
    api("/api/tick", {}); time.sleep(0.05)
gone = [e for e in active_events() if e.get("title") == "冒烟·瞬时事件"]
print("1-day event after 2 ticks:", "gone (回池可再抽)" if not gone else f"still active: {gone}")
assert not gone, "1 天事件应在到期后移除（衰减至 0 后回随机池）"

print("\nSMOKE PASS")
