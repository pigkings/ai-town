//! 技术指标计算（2026-12-04）：基于每品种 price_history（≤60 tick 收盘价）现算，
//! 供 AI 信号融合（signal_for 多周期共振 + RSI 修正）与策略提示词快照注入；
//! 纯函数无状态、不持久化（每 tick 由 Engine 刷新缓存）。
//! 数据不足时降级计算（均线用全部可得数据、RSI/MACD 中性值），保证永不 panic。

/// 单品种技术指标快照（f64 直存， NaN 不外泄：数据不足用中性值兜底）。
/// macd_dif/dea/boll_mid 为指标完整性保留字段（当前消费方只用 hist 与上下轨）
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, Default)]
pub struct Indicators {
    /// MA5 / MA20 / MA40：短中长期均线（多周期共振判趋势）
    pub ma5: f64,
    pub ma20: f64,
    pub ma40: f64,
    /// RSI14（0~100，50 中轴；<30 超卖、>70 超买）
    pub rsi14: f64,
    /// MACD(12,26,9)：DIF=EMA12−EMA26、DEA=EMA9(DIF)、柱=DIF−DEA
    pub macd_dif: f64,
    pub macd_dea: f64,
    pub macd_hist: f64,
    /// 布林带(20,2)：中轨=MA20、上下轨=中轨 ± 2×标准差
    pub boll_mid: f64,
    pub boll_upper: f64,
    pub boll_lower: f64,
}

fn ma_of(closes: &[f64], n: usize) -> f64 {
    if closes.is_empty() { return 0.0; }
    let take = n.min(closes.len());
    let win = &closes[closes.len() - take..];
    win.iter().sum::<f64>() / take as f64
}

fn ema_of(closes: &[f64], n: usize) -> f64 {
    if closes.is_empty() { return 0.0; }
    let k = 2.0 / (n as f64 + 1.0);
    let mut e = closes[0];
    for &v in &closes[1..] { e = v * k + e * (1.0 - k); }
    e
}

fn std_of(win: &[f64]) -> f64 {
    if win.len() < 2 { return 0.0; }
    let m = win.iter().sum::<f64>() / win.len() as f64;
    let var = win.iter().map(|v| (v - m) * (v - m)).sum::<f64>() / win.len() as f64;
    var.sqrt()
}

/// RSI14（SMA 版）：14 周期涨均/跌均之比；无跌 → 100、无涨 → 0、无波动 → 50
fn rsi_of(closes: &[f64], n: usize) -> f64 {
    if closes.len() < 2 { return 50.0; }
    let take = n.min(closes.len() - 1);
    let win = &closes[closes.len() - 1 - take..];
    let mut gains = 0.0; let mut losses = 0.0;
    for pair in win.windows(2) {
        let d = pair[1] - pair[0];
        if d > 0.0 { gains += d; } else { losses -= d; }
    }
    let periods = take as f64;
    let avg_gain = gains / periods;
    let avg_loss = losses / periods;
    if avg_loss <= 1e-12 { return if avg_gain <= 1e-12 { 50.0 } else { 100.0 }; }
    let rs = avg_gain / avg_loss;
    (100.0 - 100.0 / (1.0 + rs)).clamp(0.0, 100.0)
}

/// MACD(12,26,9)：需要分别求 EMA12/EMA26 序列再对 DIF 序列求 EMA9
fn macd_of(closes: &[f64]) -> (f64, f64, f64) {
    if closes.len() < 2 { return (0.0, 0.0, 0.0); }
    let ema = |n: usize| -> Vec<f64> {
        let k = 2.0 / (n as f64 + 1.0);
        let mut out = vec![closes[0]];
        for &v in &closes[1..] { out.push(v * k + out.last().unwrap() * (1.0 - k)); }
        out
    };
    let e12 = ema(12); let e26 = ema(26);
    let dif: Vec<f64> = e12.iter().zip(e26.iter()).map(|(a, b)| a - b).collect();
    let dea_all = ema_of(&dif, 9);
    let dea = *dif.last().unwrap_or(&0.0) * 0.0 + dea_all;   // DEA 取 EMA9(DIF) 末值
    let dif_now = *dif.last().unwrap_or(&0.0);
    (dif_now, dea, dif_now - dea)
}

/// 计算单品种技术指标（closes = price_history 的收盘价序列，升序、≤60 点）
pub fn compute(closes: &[f64]) -> Indicators {
    let ma5 = ma_of(closes, 5);
    let ma20 = ma_of(closes, 20);
    let ma40 = ma_of(closes, 40);
    let rsi14 = rsi_of(closes, 14);
    let (macd_dif, macd_dea, macd_hist) = macd_of(closes);
    let boll_mid = ma_of(closes, 20);
    let take = 20.min(closes.len());
    let sd = if closes.is_empty() { 0.0 } else { std_of(&closes[closes.len() - take..]) };
    Indicators {
        ma5, ma20, ma40, rsi14, macd_dif, macd_dea, macd_hist,
        boll_mid,
        boll_upper: boll_mid + 2.0 * sd,
        boll_lower: boll_mid - 2.0 * sd,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 均线：线性递增序列 MA5 = 末 5 点均值；MA 数据不足时用全部可得数据
    #[test]
    fn ma_linear_series() {
        let closes: Vec<f64> = (1..=60).map(|k| k as f64 * 10.0).collect();   // 10,20,...,600
        let ind = compute(&closes);
        assert!((ind.ma5 - 580.0).abs() < 1e-9, "MA5 = 末5点均值 (560..600 均值 580)：{}", ind.ma5);
        assert!((ind.ma20 - 505.0).abs() < 1e-9, "MA20 = 末20点均值 (410..600 均值 505)：{}", ind.ma20);
        assert!((ind.ma40 - 405.0).abs() < 1e-9, "MA40 = 末40点均值 (210..600 均值 405)：{}", ind.ma40);
        // 数据不足降级：3 点时 MA20 = 全均值
        let ind3 = compute(&[100.0, 200.0, 300.0]);
        assert!((ind3.ma20 - 200.0).abs() < 1e-9, "数据不足 MA20 降级全均值");
    }

    /// RSI：全涨序列 = 100、全跌 = 0、横盘 = 50
    #[test]
    fn rsi_extremes() {
        let up: Vec<f64> = (0..30).map(|k| 100.0 + k as f64).collect();
        assert!((compute(&up).rsi14 - 100.0).abs() < 1e-9, "全涨 RSI=100");
        let down: Vec<f64> = (0..30).map(|k| 100.0 - k as f64).collect();
        assert!((compute(&down).rsi14 - 0.0).abs() < 1e-9, "全跌 RSI=0");
        let flat: Vec<f64> = vec![100.0; 30];
        assert!((compute(&flat).rsi14 - 50.0).abs() < 1e-9, "横盘 RSI=50");
    }

    /// MACD：上升序列 DIF > 0 且 柱 > 0；BOLL 上下轨关于中轨对称
    #[test]
    fn macd_and_boll() {
        let up: Vec<f64> = (1..=60).map(|k| 100.0 + k as f64).collect();
        let ind = compute(&up);
        assert!(ind.macd_dif > 0.0 && ind.macd_hist > 0.0, "上升序列 MACD 多头");
        assert!((ind.boll_upper + ind.boll_lower) / 2.0 - ind.boll_mid < 1e-9, "BOLL 对称");
        assert!(ind.boll_upper > ind.boll_mid && ind.boll_lower < ind.boll_mid, "BOLL 上下轨包络");
        // 线性序列标准差已知：60 点等差 1 → 末20点 sd = sqrt((20²−1)/12) ≈ 5.766
        assert!((ind.boll_upper - ind.boll_mid - 2.0 * 5.766).abs() < 0.01, "BOLL 宽度 = 2×std");
    }

    /// 空数据与单点：永不 panic、中性兜底
    #[test]
    fn degenerate_inputs() {
        let e = compute(&[]);
        assert!(e.ma5 == 0.0 && e.rsi14 == 50.0);
        let one = compute(&[100.0]);
        assert!((one.ma5 - 100.0).abs() < 1e-9 && one.rsi14 == 50.0);
    }
}