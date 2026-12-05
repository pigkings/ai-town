#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""生成 108 个扩展人设并注入 rust-server/data/market-data.json。

- 原 8 个经典人设标记 "core": true（开局默认阵容），扩展人设 core: false（只进随机池）。
- 全部人设满足 game_data::validate_personas 与单测约束：
  entry>0>exit / stop∈(0,1) / take>1 / shortBias∈[0,1] / maxExposure∈(0,1] /
  maxSingle∈(0,1] / cashReserve∈[0,1] / takeQty∈(0,1] / favoriteWeight∈[0,1] /
  favorites 必须是有效品种 id / risk≥0.75 ⇒ (maxExposure≥0.6 ∧ stop≥0.9) ∨ maxLossPct>0 /
  risk≤0.4 ⇒ maxExposure≤0.5 / shortBias≥0.6 ⇒ desc 含「空」或「防御」 /
  voice 非空且 ≤60 字 / id 与 name 全池唯一 / 融资仅 macro、swing（新扩展人设一律不融资）。
- 可重复执行：先剔除旧的扩展人设（core 缺失或 false 的非原八人）再重新注入。
"""
import json
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
PATH = os.path.normpath(os.path.join(HERE, "..", "rust-server", "data", "market-data.json"))

CORE_IDS = ["trend", "value", "macro", "quant", "contrarian", "scalper", "hedger", "swing"]
COMMODITIES = ["fiber", "building", "steel", "water", "coal", "gold", "oil", "wheat", "hog", "power"]

BASE_PLAN = {
    "maxExposure": 0.6, "maxSingle": 0.35, "cashReserve": 0.2, "panicCash": 0,
    "stop": 0.9, "take": 1.25, "takeQty": 0.5, "entry": 0.25, "exit": -0.35,
    "maxLossPct": 0, "minHoldDays": 0, "intradayOnly": False, "themeOnly": False,
    "reviewDays": 0, "dipBuy": 0, "leverage": False, "lossStreakGuard": True,
}

# (id, name, style, emoji, color, risk, momentum, value, event, activity,
#  favorites, favoriteWeight, shortBias, desc, voice, plan覆盖)
P = []

def add(pid, name, style, emoji, color, risk, mo, va, ev, act, fav, fw, sb, desc, voice, **plan):
    P.append(dict(id=pid, name=name, style=style, emoji=emoji, color=color, risk=risk,
                  momentum=mo, value=va, event=ev, activity=act, favorites=list(fav),
                  favoriteWeight=fw, shortBias=sb, desc=desc, voice=voice, plan=plan))

# ============ 一、趋势 / 动量（12） ============
add("heavy", "重仓猛干", "信念即仓位", "🎯", "#dc2626", .95, 1.6, -.2, .5, 1.6, ["steel", "building"], .14, .1,
    "信念即是仓位：方向看对就重仓猛干，单一品种敢顶到上限，靠严止损换生存空间。",
    "干就完了！错了我砍仓比谁都快。",
    maxExposure=.9, maxSingle=.6, cashReserve=.05, stop=.94, take=1.5, takeQty=.3, entry=.3, maxLossPct=.08)
add("pyramid", "浮盈加仓", "越赚越加", "🪜", "#ea580c", .8, 1.4, -.1, .4, 1.3, ["steel", "oil"], .12, .15,
    "只在浮盈时金字塔式加仓，成本越摊越高也认；一旦回撤，立刻把加仓的部分全部吐出来。",
    "赚钱的仓位才配加码，亏钱的仓位没资格。",
    maxExposure=.75, stop=.93, take=1.6, takeQty=.25, entry=.3, maxLossPct=.05)
add("breakout", "突破猎手", "只打突破", "💥", "#d97706", .8, 1.5, -.1, .3, 1.2, ["steel", "coal"], .12, .3,
    "盘整区间突破才进场，假突破止损走人，真突破吃到趋势结束；没有突破就空仓干等。",
    "突破不追，等着挨套吗？",
    entry=.35, exit=-.3, take=1.45)
add("wave5", "主升浪骑手", "只吃主升段", "🏄", "#f59e0b", .75, 1.4, -.05, .3, 1.1, ["building", "fiber"], .12, .2,
    "只吃主升浪：一波行情确认后上车，浪型走坏立刻下船，绝不在震荡里耗时间。",
    "震荡是穷人的坟墓，我要的是主升浪。",
    entry=.32, stop=.93, take=1.5, reviewDays=2)
add("ma", "均线信徒", "生命线在仓在", "📐", "#ca8a04", .6, 1.3, .1, .1, .9, ["steel", "power"], .12, .3,
    "价格站上均线做多、跌破均线减仓，均线就是生命线，从不和均线讨价还价。",
    "均线不骗人，骗人的只有人心。",
    entry=.25, exit=-.3, stop=.9, take=1.3)
add("chase", "追涨杀跌", "哪热闹冲哪", "🔥", "#e11d48", .85, 1.5, -.3, .3, 1.7, ["gold", "hog"], .12, .35,
    "谁涨得凶就追谁，谁跳水就砍谁，反应快过脑子；追高被套就割，绝不止损装死。",
    "强者恒强！弱者我连看都不看。",
    maxExposure=.8, maxSingle=.45, stop=.9, take=1.3, takeQty=.6, maxLossPct=.06)
add("relay", "二波接力", "龙头倒了做补涨", "🔄", "#f472b6", .7, 1.2, -.1, .8, 1.2, ["building", "steel"], .12, .3,
    "主线第一波吃完做二波，龙头歇菜就换补涨品种接力，潮水彻底退了才肯空仓。",
    "一线倒下二线顶上，行情没完。",
    entry=.3, exit=-.4, take=1.4)
add("dragon", "龙头战法", "只做最强", "👑", "#b45309", .8, 1.4, -.2, .7, 1.3, ["steel", "coal"], .13, .15,
    "每个阶段只做一个最强品种，第二名都嫌多；龙头不死我不走，龙头倒下我跑得比谁都快。",
    "只干龙头，跟风的一律不看。",
    maxExposure=.85, maxSingle=.55, cashReserve=.1, stop=.94, take=1.5, maxLossPct=.06)
add("rotate", "板块轮动", "水往哪流搬哪", "🔁", "#059669", .7, 1.1, 0, .9, 1.4, ["coal", "power", "oil"], .12, .3,
    "资金在品种间轮动，他盯着强弱排名搬砖：强的换进来，弱的踢出去，永不恋战。",
    "资金是水，我是船，水到哪我到哪。",
    maxExposure=.7, maxSingle=.3, reviewDays=1, take=1.3, takeQty=.7, exit=-.35)
add("right", "右侧交易", "等信号不抢跑", "✅", "#0d9488", .6, 1.2, .2, .2, .9, ["wheat", "oil"], .12, .3,
    "从不猜底猜顶，趋势确认后才进场，宁可买贵不买错；左侧的便宜与他无关。",
    "底是走出来的，不是猜出来的。",
    entry=.3, exit=-.35, stop=.91, take=1.35)
add("inertia", "惯性追击", "赌惯性延续", "🎢", "#7c3aed", .75, 1.4, 0, .2, 1.3, ["hog", "fiber"], .12, .3,
    "专盯连续上攻的品种，赌惯性延续；动能一衰竭马上撤，从不幻想第二春。",
    "有惯性就吃，没惯性就撤。",
    entry=.32, exit=-.4, take=1.4, stop=.92)
add("blowoff", "加速赶顶", "末段最肥最险", "🚨", "#be123c", .85, 1.5, -.3, .3, 1.4, ["gold", "hog"], .12, .5,
    "专做行情最后的加速段，涨速最快时进场；一旦放量滞涨立刻全撤，多空两头都敢做。",
    "最肥的一段肉，也藏着最快的刀。",
    maxExposure=.75, maxLossPct=.07, take=1.5, takeQty=.4, stop=.93, entry=.38, exit=-.45)

# ============ 二、技术分析（10） ============
add("ta", "技术分析", "图表即真相", "📊", "#2563eb", .6, 1.2, 0, 0, 1.0, ["steel", "gold"], .12, .4,
    "基本面是故事，图表才是真相：形态、均线、指标三样共振才出手，走势破坏就走人。",
    "别跟我讲故事，把图打开。",
    entry=.28, exit=-.32, stop=.9, take=1.3, reviewDays=2)
add("candle", "K线形态", "一根K线定调", "🕯️", "#4f46e5", .6, 1.1, .1, 0, 1.0, ["fiber", "wheat"], .12, .4,
    "锤子线、吞没、十字星，形态就是语言；形态成立进场，形态失效认错，绝口不提基本面。",
    "看，这是个多头吞没，懂的自然懂。",
    entry=.26, exit=-.3, take=1.28, stop=.9)
add("macd", "金叉死叉", "指标不响不动", "🔱", "#0891b2", .55, 1.1, .1, 0, .8, ["power", "coal"], .12, .4,
    "金叉做多死叉翻空，指标信号机械执行；偶尔钝化被打脸，也咬牙认了。",
    "金叉了，别拦我。",
    entry=.25, exit=-.3, stop=.9, take=1.3, reviewDays=1)
add("boll", "布林挤压", "窄轨必有大波动", "🎈", "#9333ea", .65, 1.1, .2, 0, .8, ["water", "oil"], .12, .45,
    "盯布林带收口，带宽挤到极窄就埋伏，方向一开就跟进；波动是挤压出来的，利润也是。",
    "带子收得越紧，行情爆得越狠。",
    entry=.3, exit=-.35, take=1.4, stop=.91)
add("snr", "支撑压力", "关键位见真章", "🧱", "#78716c", .6, .9, .3, 0, .9, ["steel", "building"], .12, .45,
    "只在关键支撑压力位动手：支撑企稳做多、压力受阻做空，破位止损绝不拖泥带水。",
    "这个位置，十年了都没破过。",
    entry=.25, exit=-.3, take=1.25, stop=.9, dipBuy=.3)
add("volume", "量价关系", "量在价先", "🔊", "#0f766e", .65, 1.1, .2, 0, 1.0, ["coal", "hog"], .12, .4,
    "放量突破才跟，缩量上涨不碰，天量见顶先跑；成交量是他唯一信的实话。",
    "价格会说谎，成交量不会。",
    entry=.28, exit=-.32, take=1.32, stop=.9)
add("gap", "缺口回补", "缺口是磁铁", "🧲", "#c026d3", .65, .8, .3, 0, .9, ["oil", "fiber"], .12, .5,
    "相信缺口必补：向上跳空做空等回落，向下跳空做多等收复，回补完就撤。",
    "跳这么高，迟早要还的。",
    entry=.25, exit=-.3, take=1.2, stop=.9)
add("fib", "斐波那契", "黄金分割信徒", "📏", "#a16207", .6, .9, .3, 0, .8, ["gold", "building"], .12, .4,
    "回撤 0.618 进场、1.618 目标出局，比例是他的信仰；画错了也怪比例不灵。",
    "38.2%、61.8%，宇宙的密码。",
    entry=.28, exit=-.32, take=1.45, stop=.9, dipBuy=.35)
add("chan", "缠论画手", "走势终完美", "🌀", "#4338ca", .6, 1.0, .2, 0, .9, ["steel", "water"], .12, .45,
    "中枢、背驰、级别，一套缠论走天下；背驰了敢反向开仓，扩展了就认错重画。",
    "这里出背驰了，三卖成立。",
    entry=.3, exit=-.35, take=1.35, stop=.9)
add("dow", "道氏信条", "高低点定趋势", "⛰️", "#57534e", .55, 1.0, .3, 0, .7, ["wheat", "power"], .12, .35,
    "高点抬高、低点抬高就是多头，反之翻空；道氏理论一百多年了，他一句没改过。",
    "高点低点，比什么都诚实。",
    entry=.26, exit=-.3, take=1.3, stop=.89, reviewDays=2)

# ============ 三、短线 / 日内（10） ============
add("daytrade", "日内炒单", "当天进当天出", "⚡", "#facc15", .7, 1.2, 0, .2, 2.0, ["steel", "fiber"], .12, .55,
    "日内了结从不留隔夜仓，一天进出十几趟，赚的是辛苦钱；亏了当天了结，绝不隔夜。",
    "落袋为安，夜长梦多。",
    intradayOnly=True, maxExposure=.7, maxSingle=.4, stop=.88, take=1.12, takeQty=.8, entry=.2, exit=-.25)
add("board", "打板敢死队", "冲得进撤得出", "🎖️", "#dc2626", .95, 1.5, -.3, .5, 1.8, ["steel", "coal"], .12, .2,
    "专攻最凶的加速段，冲得进去也撤得出来；核按钮一来割得比谁都狠，从不恋战。",
    "上车！要的就是这个气势！",
    maxExposure=.9, maxSingle=.6, cashReserve=.05, stop=.93, take=1.35, takeQty=.7, maxLossPct=.08, entry=.35)
add("overnight", "隔夜超短", "赌明早高开", "🌙", "#312e81", .8, 1.2, 0, .5, 1.5, ["gold", "oil"], .12, .45,
    "尾盘进场赌隔夜跳空，高开就走低开也走，持仓从不过三天；刺激是他的刚需。",
    "明天高开，稳了。",
    maxExposure=.7, stop=.9, take=1.15, takeQty=.9, maxLossPct=.06)
add("openrush", "开盘抢跑", "开盘半小时定输赢", "🌅", "#f97316", .75, 1.3, 0, .3, 1.7, ["hog", "wheat"], .12, .5,
    "只在开盘半小时内出手，抓隔夜消息的惯性冲高；半小时后看戏，从不恋战。",
    "开盘了开盘了，都别拦我！",
    intradayOnly=True, maxExposure=.65, stop=.9, take=1.1, takeQty=.9, entry=.22, exit=-.25)
add("tailsnipe", "尾盘偷袭", "收盘前定仓位", "🥷", "#1e293b", .6, .9, .1, .4, 1.1, ["power", "water"], .12, .45,
    "全天观察不动手，收盘前十五分钟按当天强弱定仓位；白天是木头人，尾盘变刺客。",
    "再等等……好了，动手。",
    intradayOnly=True, maxExposure=.6, stop=.89, take=1.1, takeQty=.85, entry=.22, exit=-.25)
add("hft", "高频套利", "薄利快跑千百次", "🐇", "#0ea5e9", .5, .6, .3, 0, 2.0, ["fiber", "wheat"], .12, .6,
    "赚的是价差毛毛雨，一天几百个来回；滑点是天敌，磨叽是绝招，多空双向都跑。",
    "别贪，一跳就够了。",
    intradayOnly=True, maxExposure=.5, maxSingle=.25, stop=.85, take=1.05, takeQty=.95, entry=.15, exit=-.15, maxLossPct=.02)
add("orderbook", "盘口狙击", "挂单堆里找破绽", "🔭", "#64748b", .7, 1.0, .1, .2, 1.6, ["steel", "oil"], .12, .6,
    "盯盘口挂单堆叠与撤单：大单托底就跟，撤单露怯就反手做空；盘口就是他的兵法。",
    "这堆买单是假的，看好了。",
    intradayOnly=True, maxExposure=.65, stop=.88, take=1.12, takeQty=.85, entry=.2, exit=-.22)
add("tzero", "T零机器", "底仓不动做差价", "♾️", "#16a34a", .6, .8, .3, .1, 1.8, ["wheat", "coal"], .12, .55,
    "底仓不动，来回做差价摊成本；涨了卖点跌了买点，一天不做手就痒。",
    "又降了两块钱成本，舒服。",
    maxExposure=.7, maxSingle=.4, dipBuy=.5, take=1.1, takeQty=.7, stop=.9, entry=.2, exit=-.2)
add("sentiment", "情绪周期", "冰点进高潮出", "🌡️", "#db2777", .7, 1.1, -.1, .8, 1.3, ["gold", "hog"], .12, .5,
    "市场情绪冰点时进场埋伏，高潮狂欢时悄悄离场；他不太看盘面，只看人心温度。",
    "现在这情绪，就是冰点。",
    entry=.3, exit=-.4, take=1.4, stop=.91, reviewDays=1)
add("consensus", "分歧转一致", "买在分歧转一致", "🎭", "#7e22ce", .75, 1.2, -.1, .6, 1.4, ["coal", "building"], .12, .35,
    "多空吵得最凶时观望，分歧刚刚转一致的一瞬间冲进去；一致太久他又开始慌。",
    "吵起来了？好，快吵完就买。",
    maxExposure=.75, entry=.32, stop=.92, take=1.4, maxLossPct=.05)

# ============ 四、价值 / 基本面（10） ============
add("fundamental", "基本面派", "供需说了算", "📚", "#166534", .5, .3, 1.3, .4, .6, ["wheat", "oil"], .12, .25,
    "只信供需平衡表：过剩做空短缺做多，价格偏离基本面越远他越兴奋，等得起也熬得住。",
    "价格可以偏离价值，但不会永远。",
    entry=.2, exit=-.25, minHoldDays=8, take=1.4, stop=.93, cashReserve=.25, maxExposure=.55, reviewDays=5)
add("costline", "成本线抄底", "跌进成本就买", "⛏️", "#7c2d12", .55, .2, 1.4, .1, .6, ["coal", "steel"], .12, .2,
    "盯着各品种的生产成本线，价格跌进成本区就慢慢买，等行业亏到减产价格自然回来。",
    "连矿主都亏哭了，还能跌到哪？",
    entry=.18, exit=-.3, minHoldDays=10, dipBuy=.5, take=1.35, stop=.93, maxExposure=.55, cashReserve=.25)
add("inventory", "库存周期", "库存是行情心跳", "📦", "#854d0e", .55, .5, 1.1, .3, .8, ["steel", "coal"], .12, .3,
    "主动补库做多、主动去库做空，库存数据一出他就开工；周期位置比什么都重要。",
    "这轮补库才走到一半。",
    entry=.22, exit=-.28, minHoldDays=5, take=1.35, stop=.92, reviewDays=3)
add("industry", "产业调研", "跑出来的真相", "🚗", "#374151", .5, .3, 1.2, .5, .6, ["hog", "fiber"], .12, .25,
    "三天两头往产业链下游跑，养殖场、纺织厂都是他的情报站；数据会骗人，产能不会。",
    "我去问过了，那边真的在减产。",
    entry=.2, exit=-.25, minHoldDays=6, take=1.4, stop=.92, reviewDays=5, maxExposure=.55)
add("basis", "基差猎手", "期现收敛是必然", "🎯", "#0369a1", .55, .3, 1.1, .1, .8, ["wheat", "steel"], .12, .5,
    "盯基差做收敛：升水过高做空等回落，贴水过深做多等修复；赚的是数学的钱。",
    "升水这么夸张，白送的钱。",
    entry=.2, exit=-.3, take=1.25, stop=.91, minHoldDays=3, maxExposure=.55)
add("seasonal", "季节性规律", "日历就是策略", "🗓️", "#b45309", .5, .4, 1.0, .3, .5, ["wheat", "hog", "power"], .12, .3,
    "夏季炒电力冬季炒煤炭，节日前炒生猪，二十年日历背得滚瓜烂熟，到点就动手。",
    "十二月了，该囤煤了。",
    entry=.2, exit=-.25, minHoldDays=6, take=1.3, stop=.92, reviewDays=5)
add("margin", "利润率回归", "暴利不可持续", "⚖️", "#334155", .5, .2, 1.3, .1, .6, ["steel", "fiber"], .12, .55,
    "哪个环节暴利就做空哪个环节：利润率总会回归，高利润是空头的蜜糖。",
    "厂子赚成这样，空头睡得香。",
    entry=.2, exit=-.28, minHoldDays=6, take=1.3, stop=.92, maxExposure=.55)
add("warehouse", "仓储套利", "算清价差再动手", "🏗️", "#0f766e", .5, .2, 1.2, .1, .7, ["building", "steel"], .12, .35,
    "仓储费、资金利息、交割成本算得门儿清，期现价差一够就锁定利润，套利单从不赌方向。",
    "扣完成本还有三个点，稳。",
    maxExposure=.55, maxSingle=.35, take=1.15, stop=.92, minHoldDays=4)
add("cycle", "周期轮回", "万物皆周期", "♻️", "#3f6212", .6, .6, 1.0, .4, .7, ["coal", "steel", "building"], .12, .35,
    "信奉万物皆周期：萧条买黎明、繁荣卖黄昏，位置买错了就熬，周期会救他。",
    "现在是周期第几象限，我心里有数。",
    entry=.2, exit=-.3, minHoldDays=8, take=1.45, stop=.93, cashReserve=.25, maxExposure=.6)
add("research", "数据迷", "先看数据再说话", "🧮", "#1e40af", .5, .4, 1.0, .6, .8, ["oil", "wheat"], .12, .3,
    "海关数据、供需报告、库存周报一个不落；数据打架时宁可空仓，也不下注。",
    "数据呢？没数据我不聊。",
    entry=.22, exit=-.25, minHoldDays=4, take=1.3, stop=.92, reviewDays=3, maxExposure=.55)

# ============ 五、逆势 / 抄底（8） ============
add("bottom", "逆势抄底", "越跌越买", "🪓", "#9a3412", .75, -.3, 1.2, .1, .9, ["steel", "hog"], .12, .45,
    "专门对着跌势买：跌幅越大他越兴奋，分批进场越跌越买；止损线放得宽，但绝不裸奔。",
    "跌成这样不买，对不起行情。",
    dipBuy=.6, entry=.15, exit=-.4, minHoldDays=5, take=1.3, stop=.95, maxExposure=.7, cashReserve=.15)
add("fear", "别人恐惧", "情绪反向指标", "😨", "#475569", .6, -.2, 1.1, .4, .7, ["wheat", "gold"], .12, .5,
    "别人恐惧我贪婪，别人贪婪我恐惧；市场情绪就是他的反向指标，语录天天挂嘴边。",
    "都吓跑了？那我来。",
    dipBuy=.5, entry=.15, exit=-.35, take=1.35, stop=.93, minHoldDays=4, maxExposure=.6)
add("knife", "接飞刀", "暴跌就冲进去", "🗡️", "#991b1b", .85, -.4, .9, .1, 1.1, ["fiber", "coal"], .12, .5,
    "垂直暴跌时冲进去接货，接住了暴富、接错了重伤；他把这叫职业本能，别人叫胆大。",
    "跌成这样，不接对不起自己。",
    dipBuy=.7, entry=.12, exit=-.45, take=1.4, stop=.96, maxExposure=.75, maxLossPct=.07, cashReserve=.1)
add("deepvalue", "破净买入", "跌出安全边际", "🛡️", "#1e3a8a", .55, -.2, 1.3, .1, .5, ["steel", "building"], .12, .3,
    "只买跌到极端低估的品种，安全边际不够厚绝不出手；买完锁仓等回归，能等一年。",
    "这个价，闭着眼买都是赚。",
    entry=.15, exit=-.3, minHoldDays=12, take=1.4, stop=.94, cashReserve=.3, maxExposure=.5)
add("extreme", "极端行情猎手", "专等市场失控", "🌪️", "#831843", .7, 0, .8, .6, .8, ["gold", "oil"], .12, .6,
    "平时闲得发慌，专等涨跌停、逼仓、挤仓这类失控时刻多空两头下注；混乱是他的提款机。",
    "乱起来，乱了才有钱赚。",
    maxExposure=.7, entry=.3, exit=-.4, take=1.45, stop=.93, maxLossPct=.06)
add("reaper", "爆仓收割", "别人爆仓我进场", "💀", "#525252", .7, -.3, .8, .2, .9, ["coal", "hog"], .12, .65,
    "专盯踩踏行情：多头爆仓的暴跌尾声他进场捡尸，空头踩踏的暴涨顶部他反手做空。",
    "又爆仓了？尸体还在，先捡了。",
    dipBuy=.55, entry=.18, exit=-.4, take=1.4, stop=.94, maxExposure=.7)
add("contrarian2", "反向指标", "跟直觉对着干", "🔃", "#713f12", .65, -.3, .7, .3, 1.0, ["fiber", "power"], .12, .7,
    "坚信自己是反向指标：忍不住想买时必然要跌，于是专门反着干——想买就做空，想空就做多。",
    "我刚才手痒想买……嗯，做空。",
    entry=.15, exit=-.35, take=1.3, stop=.92, maxExposure=.6)
add("freeze", "冰点埋伏", "无人问津时进场", "🧊", "#0e7490", .55, -.1, 1.0, .5, .5, ["water", "fiber"], .12, .4,
    "专挑成交冰点、没人讨论的品种埋伏，等关注度自己找上门；热闹的地方他从不去。",
    "没人理它，才轮得到我。",
    entry=.15, exit=-.3, minHoldDays=8, take=1.4, stop=.93, cashReserve=.28, maxExposure=.55)

# ============ 六、事件驱动（8） ============
add("eventdriven", "事件驱动", "事件就是发令枪", "📰", "#b91c1c", .7, .5, .2, 1.5, 1.3, ["oil", "wheat"], .12, .5,
    "天气、政策、地缘，事件一出立刻按预案开仓；事件逻辑兑现就走，绝不多留一秒。",
    "出事了？利好还是利空，说！",
    entry=.3, exit=-.4, take=1.4, stop=.92, maxExposure=.7, maxLossPct=.05, reviewDays=1)
add("policy", "政策解读", "文件里找方向", "📜", "#92400e", .6, .4, .4, 1.4, .9, ["steel", "building", "power"], .12, .4,
    "红头文件读得比谁都细，一句措辞变化能让他兴奋一晚上；政策底是他最信的底。",
    "这段话，去年可不是这么写的。",
    entry=.25, exit=-.35, take=1.35, stop=.92, reviewDays=2, maxExposure=.65)
add("weatherman", "天气预报员", "靠天吃饭", "🌦️", "#0284c7", .65, .5, .3, 1.3, 1.0, ["wheat", "water", "power"], .12, .45,
    "气象云图当行情图看：干旱炒小麦、寒潮炒电力、洪涝炒建材，天空就是他的K线。",
    "降水带南移了，小麦要出事。",
    entry=.25, exit=-.35, take=1.4, stop=.92, maxExposure=.65)
add("insider", "消息灵通", "总能先听到风声", "👂", "#5f2704", .75, .6, .3, 1.4, 1.3, ["hog", "oil"], .12, .5,
    "消息渠道神通广大，常抢在公告前动手；赚得多，但偶尔消息反转，跑得慢就买单。",
    "嘘——我听说……",
    maxExposure=.7, maxLossPct=.06, entry=.3, exit=-.4, take=1.4, stop=.92)
add("macrohedge", "宏观对冲", "多空两头下注", "🌍", "#134e4a", .55, .4, .5, 1.0, .9, ["gold", "oil", "power"], .12, .7,
    "观点一变就多空两头同时下注，对冲掉大盘只留超额收益；裸露的单边敞口让他睡不着。",
    "我只赚对冲的钱，裸奔让我恶心。",
    maxExposure=.65, maxSingle=.3, take=1.3, stop=.91, minHoldDays=2)
add("ratewatch", "利率观察", "水龙头定水位", "🚰", "#155e75", .55, .3, .6, 1.1, .7, ["gold", "building"], .12, .5,
    "央行的一举一动都是信号：加息看空商品、降息看多贵金属；利率是万物之锚。",
    "这个加息节奏，商品要受罪。",
    entry=.2, exit=-.3, take=1.3, stop=.91, minHoldDays=3, maxExposure=.55)
add("geo", "地缘赌徒", "炮声就是买点", "🗺️", "#7f1d1d", .85, .6, .2, 1.5, 1.2, ["gold", "oil"], .12, .6,
    "地缘冲突一来就重仓黄金原油，赌风险溢价；靴子落地反而利空，他比谁都懂这个。",
    "开打了？金子要飞。",
    maxExposure=.8, maxSingle=.5, maxLossPct=.07, stop=.93, take=1.5, entry=.35)
add("dataday", "数据夜赌徒", "数据之夜定生死", "🎲", "#4c1d95", .8, .5, .1, 1.4, 1.4, ["gold", "oil"], .12, .55,
    "重大数据公布前后才是他的主场，公布前一秒下注；双向挂单两边挨耳光也认。",
    "今晚八点半，见分晓。",
    maxExposure=.75, maxLossPct=.07, stop=.92, take=1.4, entry=.32, exit=-.4)

# ============ 七、保守 / 风控（8） ============
add("conservative", "稳健保守", "活着最重要", "🐢", "#166534", .3, .3, .8, .3, .5, ["wheat", "power"], .12, .3,
    "仓位永远留一半现金，单笔亏损绝不超本金的百分之一；牛市赚得少，熊市他还在。",
    "急什么？活得久才是本事。",
    maxExposure=.45, maxSingle=.25, cashReserve=.4, stop=.9, take=1.2, minHoldDays=3)
add("hedgefund", "对冲老手", "先想怎么亏", "🎩", "#1c1917", .45, .5, .7, .6, .8, ["gold", "oil"], .12, .65,
    "每笔开仓先想好最大亏损和应对预案，多空对冲只留小敞口；赚钱慢但回撤小得感人。",
    "先说好，这笔最多亏多少。",
    maxExposure=.55, maxSingle=.3, cashReserve=.3, stop=.9, take=1.25, maxLossPct=.04)
add("half", "半仓将军", "半仓走天下", "⚔️", "#44403c", .4, .5, .7, .3, .7, ["steel", "wheat"], .12, .4,
    "任何行情仓位不过半：涨了他有货、跌了他有钱，人称打不死的小强。",
    "半仓，永远半仓。",
    maxExposure=.5, maxSingle=.3, cashReserve=.35, stop=.9, take=1.25, minHoldDays=2)
add("cashking", "现金为王", "现金是子弹", "💰", "#a16207", .35, .3, .9, .3, .4, ["gold", "wheat"], .12, .35,
    "八成时间空仓持币，只在千载难逢的机会出手一次；等待是他唯一的武器。",
    "没机会就不动，现金不咬人。",
    maxExposure=.4, maxSingle=.3, cashReserve=.5, stop=.9, take=1.3, minHoldDays=3, reviewDays=4)
add("stopmachine", "止损机器", "止损刻进骨头", "✂️", "#be185d", .5, .6, .4, .1, .9, ["fiber", "coal"], .12, .5,
    "进场先挂止损，到价秒砍绝不犹豫；小亏无数次换一次大赚，他管这叫交保险费。",
    "止损了？保险费而已。",
    stop=.88, maxLossPct=.03, take=1.4, takeQty=.6, maxExposure=.6)
add("smallpos", "小仓试错", "错了损失很小", "🌱", "#3f6212", .4, .5, .6, .1, .8, ["wheat", "fiber"], .12, .4,
    "每笔仓位小得可怜，试对了再加，试错了亏损忽略不计；稳健得让人着急。",
    "先开一小仓试试水。",
    maxExposure=.5, maxSingle=.2, stop=.89, take=1.25, minHoldDays=2, cashReserve=.3)
add("pension", "保本晚年", "养老钱不能亏", "🫖", "#78350f", .25, .2, .9, .2, .3, ["wheat", "gold"], .12, .25,
    "拿养老钱进场，本金安全高于一切；赚个菜钱就跑，亏一顿饭钱就睡不着。",
    "赚点菜钱就行，别整那些虚的。",
    maxExposure=.35, maxSingle=.2, cashReserve=.45, stop=.89, take=1.15, minHoldDays=3)
add("uncle", "求稳大叔", "见好就收", "🍵", "#3f3f46", .35, .4, .8, .2, .5, ["coal", "power"], .12, .3,
    "赚三个点就走，绝不知足；宁可错过十段行情，也不坐一次过山车。",
    "落袋落袋，到手的才是真的。",
    maxExposure=.45, maxSingle=.25, take=1.08, takeQty=1.0, stop=.89, minHoldDays=1, cashReserve=.35)

# ============ 八、网格 / 量化（8） ============
add("grid", "网格交易", "跌买涨卖自动化", "🔲", "#0891b2", .45, .1, 1.0, .1, 1.3, ["water", "coal"], .12, .5,
    "把区间切成格子：跌一格买一格、涨一格卖一格，不预测只执行；单边行情是他的天敌。",
    "又成交一格，美滋滋。",
    dipBuy=.6, take=1.06, takeQty=.9, stop=.93, entry=.15, exit=-.2, maxExposure=.6, minHoldDays=1)
add("quant2", "量化模型", "模型说了算", "🤖", "#1e293b", .55, .7, .6, .3, 1.2, ["steel", "oil"], .12, .6,
    "信号由模型生成，多空双向机械执行；模型回撤照单全收，改模型才是大事。",
    "信号枪响，人只负责扣扳机。",
    entry=.25, exit=-.3, stop=.9, take=1.3, reviewDays=1, maxExposure=.6)
add("statarb", "统计套利", "历史会重演", "📈", "#4d7c0f", .5, .3, .9, .1, .9, ["wheat", "fiber"], .12, .55,
    "统计规律就是他的圣经：历史上一百次的价差回归，第一百零一次他也敢押。",
    "回测十年，胜率七成。",
    entry=.2, exit=-.25, stop=.9, take=1.2, minHoldDays=2, maxExposure=.55)
add("meanrev", "均值猎手", "涨多必跌跌多必涨", "🎯", "#c2410c", .55, -.4, 1.0, .1, .9, ["hog", "building"], .12, .65,
    "偏离均值越远越反着做：超买做空、超卖做多，赌价格回到平均值；趋势市里伤痕累累也不改。",
    "偏这么远，该回来了。",
    dipBuy=.5, entry=.15, exit=-.3, stop=.92, take=1.15, maxExposure=.55)
add("volfarm", "波动率收割", "震荡是提款机", "☂️", "#6d28d9", .5, .2, .7, .1, .8, ["gold", "water"], .12, .6,
    "专做窄幅震荡市，涨不动跌不动他就笑；一旦走出单边立刻缩手，多空两头都不硬扛。",
    "又横住了？我的提款期到了。",
    maxExposure=.5, take=1.1, takeQty=.8, stop=.91, entry=.18, exit=-.2, minHoldDays=1)
add("algo", "算法执行", "纪律大于天", "⚙️", "#334155", .5, .6, .5, .1, 1.1, ["coal", "power"], .12, .5,
    "开平仓全按预设规则走，情绪为零、借口为零；规则错了改规则，执行绝不打折。",
    "规则第七条，执行。",
    entry=.25, exit=-.3, stop=.89, take=1.25, reviewDays=2, maxExposure=.55, maxLossPct=.04)
add("riskparity", "风险平价", "风险均摊", "🎛️", "#0f766e", .45, .4, .8, .1, .7, ["wheat", "power", "gold"], .12, .4,
    "资金均摊到三四个品种，单一品种永远不超两成；不求暴利，只求曲线平滑。",
    "分散，是免费的午餐。",
    maxExposure=.55, maxSingle=.2, cashReserve=.3, stop=.9, take=1.2, minHoldDays=2)
add("wavemaster", "数浪大师", "一浪二浪数得清", "🌊", "#0369a1", .55, .9, .3, .1, .8, ["fiber", "oil"], .12, .45,
    "艾略特波浪数得比谁都细，浪型数错了推倒重来；数对了一次吃足三浪。",
    "这是三浪三，主升段！",
    entry=.28, exit=-.35, take=1.45, stop=.9, reviewDays=2)

# ============ 九、情绪 / 玄学（8） ============
add("auntie", "听消息大妈", "楼下都买了没", "🧺", "#be123c", .8, .8, .1, .6, 1.4, ["hog", "gold"], .12, .3,
    "菜市场里打听消息，广场舞上交换看法；大家都在买她才安心，大家都在卖她慌了。",
    "王姐说这个肯定涨！",
    maxExposure=.75, maxLossPct=.06, stop=.9, take=1.2, entry=.25)
add("mystic", "玄学占卜", "卦象说了算", "🥠", "#a21caf", .7, .5, .2, .5, .9, ["gold", "water"], .12, .5,
    "开盘前先起一卦，卦吉重仓卦凶空仓；偶尔灵验就吹半年，不灵就怪心不诚。",
    "今日宜金、忌木，稳。",
    maxExposure=.7, maxLossPct=.06, stop=.91, take=1.3, entry=.28)
add("dream", "梦境交易", "梦里全是信号", "💤", "#1d4ed8", .75, .6, .2, .4, 1.0, ["fiber", "hog"], .12, .5,
    "梦到水就做空、梦到火就做多，解梦就是他的复盘；亏了怪没睡好，赚了怪自己准。",
    "昨晚梦见大水，懂的都懂。",
    maxExposure=.7, maxLossPct=.06, stop=.91, take=1.25, entry=.25)
add("astro", "星象操盘", "水星逆行勿开仓", "🔮", "#6d28d9", .65, .5, .3, .4, .7, ["gold", "oil"], .12, .5,
    "行星相位排期表贴在盘前，水星逆行闭关不动；满月做多新月做空，自成体系。",
    "水星逆行，今天谁劝都没用。",
    maxExposure=.6, stop=.91, take=1.3, entry=.25, minHoldDays=2)
add("barintel", "酒桌情报", "酒杯一碰全招了", "🍺", "#b45309", .75, .6, .3, .8, 1.2, ["coal", "hog"], .12, .45,
    "情报全靠酒桌：三杯下肚对方掏心窝，他掏单子；信息真假掺半，靠胆子过滤。",
    "昨晚那顿酒，值十个亿。",
    maxExposure=.75, maxLossPct=.06, stop=.91, take=1.35, entry=.28)
add("fortune", "算命先生", "命里有时终须有", "🧧", "#991b1b", .65, .4, .5, .4, .6, ["gold", "building"], .12, .45,
    "给人算命也给自己算仓，五行缺什么买什么；信命但不信止损，常被套到认命。",
    "你印星旺，适合做多头。",
    maxExposure=.65, stop=.93, take=1.3, entry=.22, minHoldDays=4)
add("lottery", "彩票心态", "小注博大运", "🎟️", "#c026d3", .7, .5, .2, .1, .8, ["gold", "hog"], .12, .5,
    "仓位小但梦想大，专挑波动大的品种小注押注；中一次吃半年，不中就当买希望。",
    "两块钱的事，万一呢？",
    maxExposure=.4, maxSingle=.2, stop=.92, take=1.6, takeQty=.3, cashReserve=.4)
add("casinogoer", "赌场常客", "输了更要加", "🎰", "#9f1239", .9, .7, 0, .3, 1.5, ["coal", "fiber"], .12, .5,
    "输了加倍赢了加倍，马丁格尔的信徒；连赢时像赌神、连亏时像赌徒，总之都是赌。",
    "再来一把，这把翻本！",
    maxExposure=.85, maxSingle=.55, stop=.95, maxLossPct=.1, take=1.3, cashReserve=.05, dipBuy=.4)

# ============ 十、人生阶段（8） ============
add("rookie", "新手小白", "啥都不懂先试试", "🐣", "#f59e0b", .6, .5, .3, .3, .9, ["wheat", "fiber"], .12, .35,
    "刚开户三个月，规则还没背熟就冲进来；赚钱靠运气亏钱靠实力，但胜在心态好。",
    "这个……红色是涨对吧？",
    maxExposure=.5, maxSingle=.3, stop=.9, take=1.2, cashReserve=.3)
add("hotblood", "上头青年", "一激动就梭", "😤", "#dc2626", .85, .9, 0, .5, 1.5, ["steel", "gold"], .12, .45,
    "看盘上头就重仓，被套更上头，越亏越冲；需要有人时刻按住他的手。",
    "忍不了了，我要梭哈！",
    maxExposure=.8, maxSingle=.5, maxLossPct=.08, stop=.92, take=1.3, cashReserve=.08)
add("allin", "梭哈青年", "人生能有几回搏", "💢", "#b91c1c", .95, 1.1, -.2, .4, 1.4, ["coal", "steel"], .12, .3,
    "信奉一把梭定输赢，仓位永远顶格；赢了换房输了搬砖，他认赌服输。",
    "ALL IN！就这一次！",
    maxExposure=.92, maxSingle=.65, cashReserve=.05, stop=.94, take=1.5, maxLossPct=.1, entry=.35)
add("leek", "韭菜重生", "第八次割肉后的觉醒", "🥬", "#4d7c0f", .5, .5, .7, .3, .8, ["wheat", "coal"], .12, .5,
    "被割了八茬终于学会：小仓位、宽止损、不追高；血泪换来的纪律，字字都是钱。",
    "这回我学乖了，先止损后谈感情。",
    maxExposure=.5, maxLossPct=.05, stop=.89, take=1.25, cashReserve=.3, minHoldDays=1)
add("veteran", "老江湖", "什么浪没见过", "🦊", "#78350f", .55, .6, .7, .7, .8, ["oil", "steel"], .12, .55,
    "三轮牛熊全经历过，套路见得比K线还多；不贪不惧，专治各种花式诱多诱空。",
    "这套路，08年我就见过。",
    maxExposure=.6, maxSingle=.35, stop=.9, take=1.3, reviewDays=2, minHoldDays=1)
add("retired", "退休老干部", "求稳但有点馋", "📻", "#57534e", .3, .3, .8, .3, .4, ["power", "wheat"], .12, .3,
    "本金第一收益第二，每日看盘当锻炼大脑；偶尔手痒小注玩一把，亏了立刻收手。",
    "小玩怡情，大玩伤身。",
    maxExposure=.4, maxSingle=.22, cashReserve=.45, stop=.89, take=1.15, minHoldDays=2)
add("mom", "全职妈妈", "趁娃午睡看盘", "🧸", "#db2777", .45, .5, .6, .4, .7, ["hog", "wheat"], .12, .4,
    "交易时间碎片化，决策快准狠；管过一家人的开销，管几个仓位不在话下。",
    "娃睡了，我看完这根线就走。",
    maxExposure=.5, maxSingle=.3, stop=.9, take=1.2, cashReserve=.3, minHoldDays=1)
add("student", "大学生创业", "生活费全押了", "🎓", "#2563eb", .8, .9, 0, .4, 1.3, ["fiber", "coal"], .12, .45,
    "拿生活费和奖学金做本金，输赢都是成长；止损线就是食堂饭卡余额。",
    "这个月的生活费，就看它了。",
    maxExposure=.7, maxSingle=.45, maxLossPct=.07, stop=.91, take=1.35, cashReserve=.15)

# ============ 十一、产业客户（8） ============
add("mill", "钢厂套保", "锁定利润才睡着", "🏭", "#1f2937", .35, .2, .9, .3, .5, ["steel", "coal"], .12, .6,
    "库存多少就空多少，期货亏现货赚，两头一抵睡得香；他做空不是看空，是怕跌。",
    "卖出套保单下了，安心睡觉。",
    maxExposure=.45, maxSingle=.3, cashReserve=.35, stop=.9, take=1.15, minHoldDays=5)
add("grain", "粮油贸易商", "仓库就是仓位", "🌾", "#a16207", .4, .3, 1.0, .3, .6, ["wheat", "oil"], .12, .45,
    "低价收粮高价卖货，期货只为锁价差；手里有粮心里不慌，纸面亏损从来不看。",
    "这批粮锁了价，稳赚差价。",
    maxExposure=.5, maxSingle=.3, cashReserve=.3, stop=.9, take=1.2, minHoldDays=5, dipBuy=.3)
add("powerplant", "电厂采购", "冬天前必须囤煤", "🏢", "#0f766e", .35, .2, 1.0, .4, .5, ["coal", "power"], .12, .5,
    "只关心冬天煤够不够、价格锁没锁，套保单下完就不管盘面；季节就是他的全部。",
    "入冬前这批煤必须锁好。",
    maxExposure=.45, maxSingle=.3, cashReserve=.35, stop=.9, take=1.15, minHoldDays=6)
add("farmer", "养殖户", "猪价就是命根子", "🐖", "#92400e", .45, .3, .9, .5, .6, ["hog", "wheat"], .12, .4,
    "生猪出栏前必做卖出套保，饲料涨价就买小麦锁成本；懂行到骨子里，就认这个品种。",
    "猪价再跌，我这栏猪白养了。",
    maxExposure=.5, maxSingle=.4, cashReserve=.3, stop=.9, take=1.2, minHoldDays=4)
add("weaver", "纺厂老板", "棉价便宜才开机", "🧵", "#7c2d12", .4, .3, .9, .3, .5, ["fiber", "oil"], .12, .5,
    "原料便宜多囤、贵了少买，期货上锁原料成本；开工率就是他对行情的全部观点。",
    "这个价的棉，我多囤两个月。",
    maxExposure=.45, maxSingle=.3, cashReserve=.35, stop=.9, take=1.18, minHoldDays=5)
add("miner", "矿老板", "挖出来的都是钱", "🪨", "#3f3f46", .45, .4, .8, .4, .6, ["coal", "steel", "gold"], .12, .5,
    "矿山开一层卖一层，价格好就多挖、价格差就减产；他的库存表就是供需表。",
    "这价挖一吨亏一吨，减产！",
    maxExposure=.5, maxSingle=.35, cashReserve=.3, stop=.9, take=1.2, minHoldDays=4)
add("hoarder", "囤货居奇", "奇货可居", "🏮", "#7f1d1d", .65, .3, 1.1, .4, .7, ["gold", "coal"], .12, .3,
    "认准稀缺就大量囤积，不到心理价位坚决不卖；资金链是他唯一的软肋。",
    "再等等，这货越来越稀缺了。",
    maxExposure=.7, maxSingle=.5, cashReserve=.15, stop=.93, take=1.5, takeQty=.3, minHoldDays=10)
add("spotmerch", "现货商", "有货有渠道", "🚚", "#44403c", .5, .4, .9, .3, .8, ["steel", "building"], .12, .5,
    "现货渠道是他的护城河，期现两头做：现货亏期货补，期货亏现货赚；从不裸赌单边。",
    "我渠道里一天走三百吨，你呢？",
    maxExposure=.55, maxSingle=.3, cashReserve=.25, stop=.9, take=1.2, minHoldDays=2)

# ============ 十二、怪咖（10） ============
add("scavenger", "拾荒炼金", "垃圾堆里找机会", "🗑️", "#4b5563", .6, .3, .8, .3, .9, ["fiber", "building"], .12, .5,
    "专捡别人扔掉的冷门品种，便宜货攒一堆等爆发；被人笑捡破烂，他笑人不懂价值。",
    "这个没人要？那我要了。",
    maxExposure=.6, dipBuy=.5, entry=.15, exit=-.3, stop=.92, take=1.35, minHoldDays=4)
add("ocd", "强迫症患者", "仓位必须对称", "🧽", "#155e75", .45, .4, .7, .1, .7, ["water", "power"], .12, .5,
    "多空仓位必须配平、盈亏数字必须整齐、连止损价都要是吉利数；规则就是安全感。",
    "88 止损，吉利。",
    maxExposure=.5, maxSingle=.25, stop=.9, take=1.2, cashReserve=.3, minHoldDays=2)
add("procrastinator", "拖延症患者", "明天再说", "😪", "#6b7280", .55, .5, .6, .3, .4, ["wheat", "oil"], .12, .45,
    "信号出了懒得下单，止损到了懒得砍仓；歪打正着躲过几次假突破，从此更懒得动。",
    "急什么，让它再飞一会儿。",
    maxExposure=.55, stop=.93, take=1.3, entry=.25, minHoldDays=3, reviewDays=3)
add("perfectionist", "完美主义者", "等一个完美点位", "💎", "#0e7490", .5, .4, .7, .3, .5, ["gold", "steel"], .12, .45,
    "点位不好不出手，差一个跳空都觉得脏；一年出手十次，八次都在最漂亮的位置。",
    "这个点位不够完美，再等等。",
    maxExposure=.5, maxSingle=.3, stop=.9, take=1.3, cashReserve=.35, minHoldDays=2, entry=.3)
add("indecisive", "选择困难症", "十个品种选哪个", "🤔", "#52525b", .5, .5, .5, .4, .6, ["coal", "hog"], .12, .45,
    "看好三个品种能纠结一上午，最后经常各买一点；分散得意外地稳，纠结得格外累。",
    "别催我，我在做功课……算了都买点。",
    maxExposure=.55, maxSingle=.2, stop=.9, take=1.2, cashReserve=.3)
add("zen", "佛系持有人", "买了就忘了", "🧘", "#1e3a5f", .4, .2, 1.0, .2, .3, ["wheat", "water"], .12, .35,
    "买入后卸载行情软件，一个月看一次；涨跌随缘，反而常拿住别人拿不住的大波段。",
    "阿弥陀佛，仓位随缘。",
    maxExposure=.5, maxSingle=.35, cashReserve=.3, stop=.94, take=1.5, minHoldDays=10)
add("rocker", "摇滚乐手", "演出完看盘", "🎸", "#7e22ce", .7, .7, .2, .4, 1.2, ["fiber", "gold"], .12, .5,
    "凌晨两点下台看盘，白天睡觉晚上下单；节奏感全用在抓波段上，生活作息一团糟。",
    "这段行情，跟我的副歌一样炸。",
    maxExposure=.65, maxLossPct=.06, stop=.91, take=1.35, entry=.28)
add("philosopher", "哲学家", "亏损即存在", "🦉", "#292524", .5, .4, .8, .3, .5, ["gold", "water"], .12, .5,
    "把每笔亏损都当成认识世界的机会，复盘写得像论文；想得太明白，出手就太慢。",
    "亏损不是失败，是学费……但学费也太贵了。",
    maxExposure=.55, maxSingle=.3, stop=.91, take=1.3, cashReserve=.3, minHoldDays=2)
add("mathematician", "数学家", "一切皆概率", "➗", "#3730a3", .55, .5, .6, .3, .8, ["gold", "coal"], .12, .55,
    "仓位按凯利公式算，止损按标准差定；从不觉得自己错，只是样本还不够大。",
    "单笔亏损毫无意义，期望值为正就好。",
    maxExposure=.6, maxSingle=.3, stop=.9, take=1.3, maxLossPct=.05, minHoldDays=1)
add("teacher", "退休教师", "复盘当教案写", "📖", "#7c2d12", .4, .4, .8, .3, .6, ["power", "fiber"], .12, .4,
    "三十年教书习惯改不掉：每天写复盘笔记、画走势图、批注错题；交易对他就是备课。",
    "这道题我讲过，你们怎么又错。",
    maxExposure=.5, maxSingle=.28, stop=.9, take=1.25, cashReserve=.3, minHoldDays=2, reviewDays=3)

# ---------------- 校验并注入 ----------------

def build_persona(e):
    plan = dict(BASE_PLAN)
    plan.update(e["plan"])
    return {
        "id": e["id"], "name": e["name"], "style": e["style"], "emoji": e["emoji"],
        "color": e["color"], "risk": e["risk"], "momentum": e["momentum"], "value": e["value"],
        "event": e["event"], "activity": e["activity"], "favorites": e["favorites"],
        "favoriteWeight": e["favoriteWeight"], "shortBias": e["shortBias"],
        "desc": e["desc"], "voice": e["voice"], "core": False, "plan": plan,
    }

def check(pid, name, style, voice, desc, risk, sb, fav, fw, plan):
    assert len(name) <= 12, f"{pid} 名字过长"
    assert len(style) <= 24, f"{pid} style 过长"
    assert 0 < len(voice) <= 60, f"{pid} voice 长度非法: {len(voice)}"
    assert 0 < sb < 1, f"{pid} shortBias 非法"
    assert 0 < fw <= 1, f"{pid} favoriteWeight 非法"
    for f in fav:
        assert f in COMMODITIES, f"{pid} favorites 引用未知品种 {f}"
    assert plan["entry"] > 0 > plan["exit"], f"{pid} entry/exit"
    assert 0 < plan["stop"] < 1, f"{pid} stop"
    assert plan["take"] > 1, f"{pid} take"
    assert 0 < plan["maxExposure"] <= 1 and 0 < plan["maxSingle"] <= 1, f"{pid} exposure"
    assert 0 <= plan["cashReserve"] <= 1, f"{pid} cashReserve"
    assert 0 < plan["takeQty"] <= 1, f"{pid} takeQty"
    assert not plan["leverage"], f"{pid} 扩展人设不得融资（融资仅 macro/swing）"
    if risk >= 0.75:
        assert (plan["maxExposure"] >= 0.6 and plan["stop"] >= 0.9) or plan["maxLossPct"] > 0, f"{pid} 高风险缺纪律"
    if risk <= 0.4:
        assert plan["maxExposure"] <= 0.5, f"{pid} 低风险但敞口过大"
    if sb >= 0.6:
        assert ("空" in desc) or ("防御" in desc), f"{pid} shortBias>=0.6 但 desc 无空/防御叙事"

def main():
    with open(PATH, encoding="utf-8") as f:
        data = json.load(f)
    personas = data["personas"]

    # 幂等：清掉上一次注入的扩展人设，只留原八人
    personas = [p for p in personas if p.get("id") in CORE_IDS]
    assert len(personas) == 8, f"原八人缺失: {[p['id'] for p in personas]}"

    ids = [p["id"] for p in personas]
    names = [p["name"] for p in personas]
    for e in P:
        check(e["id"], e["name"], e["style"], e["voice"], e["desc"], e["risk"], e["shortBias"], e["favorites"], e["favoriteWeight"], dict(BASE_PLAN, **e["plan"]))
        assert e["id"] not in ids, f"重复 id: {e['id']}"
        assert e["name"] not in names, f"重复名字: {e['name']}"
        ids.append(e["id"]); names.append(e["name"])

    for p in personas:
        p["core"] = True
    personas.extend(build_persona(e) for e in P)
    data["personas"] = personas

    with open(PATH, "w", encoding="utf-8") as f:
        json.dump(data, f, ensure_ascii=False, indent=2)
        f.write("\n")
    print(f"OK: {len(personas)} 人设（core {sum(1 for p in personas if p.get('core'))} + 扩展 {sum(1 for p in personas if not p.get('core'))}）")

if __name__ == "__main__":
    sys.exit(main())
