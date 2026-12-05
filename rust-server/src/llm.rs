//! 大模型客户端：标准 OpenAI /chat/completions 协议（可对接 Ollama / vLLM / OpenAI 等）
//! 配置可在运行时通过 API 修改并持久化到 data_dir/llm-config.json，无需重启服务。
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicU32, Ordering};
use tokio::sync::RwLock;

/// 连续失败多少次后打开熔断
const BREAKER_FAILS: u32 = 3;
/// 熔断持续时间（毫秒）
const BREAKER_OPEN_MS: i64 = 120_000;
/// 熔断中仍允许"手动测试连接"穿透
fn now_ms() -> i64 { chrono::Utc::now().timestamp_millis() }

/// 大模型负责的四件事，可单独开关（关掉就用引擎里的规则/模板兜底）
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LlmFeatures {
    /// 角色间对话：聊什么、找谁聊
    #[serde(default = "yes")]
    pub dialog: bool,
    /// 每日投资日记
    #[serde(default = "yes")]
    pub diary: bool,
    /// 次日交易策略：现货入库/出库 + 期货挂单
    #[serde(default = "yes")]
    pub strategy: bool,
    /// 小镇随机事件
    #[serde(default = "yes")]
    pub event: bool,
}

fn yes() -> bool { true }

/// 缺陷 5：base_url 格式校验。url crate 不在直接依赖里（避免为此新增），
/// 用等价的轻量校验：必须以 http:// 或 https:// 开头、剩余主机部分非空且不含空白。
/// "abc"、"ftp://x"、带空格的串一律拒绝。
pub fn valid_base_url(s: &str) -> bool {
    let rest = s.strip_prefix("https://").or_else(|| s.strip_prefix("http://"));
    match rest {
        Some(rest) => !rest.is_empty() && !rest.contains(char::is_whitespace),
        None => false,
    }
}

impl Default for LlmFeatures {
    fn default() -> Self { LlmFeatures { dialog: true, diary: true, strategy: true, event: true } }
}

/// 可运行时修改的 LLM 配置
/// 缺陷 7：三字段加 serde(default)——前端/旧配置文件里残缺的 llm 对象不再整体反序列化失败，
/// 缺省为空串后由 set_config 的"空串跳过语义"沿用已存值
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LlmConfig {
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub features: LlmFeatures,
    /// 推理强度（"minimal"/"low"/"medium"/"high"）。空字符串 = 不发送该字段。
    /// 对推理型模型（gpt-6.x-sol 这类）设为 low 能显著降低延迟与思考 token。
    #[serde(default)]
    pub reasoning_effort: String,
}

impl Default for LlmConfig {
    fn default() -> Self {
        LlmConfig {
            base_url: std::env::var("OPENAI_BASE_URL")
                .unwrap_or_else(|_| "http://127.0.0.1:11434/v1".into()),
            api_key: std::env::var("OPENAI_API_KEY").unwrap_or_else(|_| "ollama".into()),
            model: std::env::var("OPENAI_MODEL").unwrap_or_else(|_| "qwen3:8b".into()),
            features: LlmFeatures::default(),
            reasoning_effort: std::env::var("OPENAI_REASONING_EFFORT").unwrap_or_default(),
        }
    }
}

#[derive(Clone)]
pub struct LlmClient {
    config: Arc<RwLock<LlmConfig>>,
    config_path: Arc<PathBuf>,
    pub client: reqwest::Client,
    /// 连续失败次数与熔断截止时间：供应商挂掉时不必让 26 个任务各等 30 秒
    fail_streak: Arc<AtomicU32>,
    open_until_ms: Arc<AtomicI64>,
}

#[derive(Debug, Serialize, Deserialize)]
struct ChatResponse {
    choices: Vec<Choice>,
}
#[derive(Debug, Serialize, Deserialize)]
struct Choice {
    message: Msg,
}
#[derive(Debug, Serialize, Deserialize)]
struct Msg {
    /// 部分推理型模型在思考 token 用尽预算时会返回 null
    #[serde(default)]
    content: Option<String>,
}
#[derive(Debug, Deserialize)]
struct ModelsResponse {
    data: Vec<ModelItem>,
}
#[derive(Debug, Deserialize)]
struct ModelItem {
    id: String,
}

impl LlmClient {
    /// 从环境变量构造默认配置；若 data_dir/llm-config.json 存在则用持久化配置覆盖
    pub fn from_dir(data_dir: &str) -> Self {
        let config_path = PathBuf::from(data_dir).join("llm-config.json");
        let mut cfg = LlmConfig::default();
        if let Ok(text) = std::fs::read_to_string(&config_path) {
            if let Ok(saved) = serde_json::from_str::<LlmConfig>(&text) {
                cfg = saved;
                tracing::info!("已加载 LLM 配置：{} / {}", cfg.base_url, cfg.model);
            }
        }
        LlmClient {
            config: Arc::new(RwLock::new(cfg)),
            config_path: Arc::new(config_path),
            client: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(90))
                .build()
                .unwrap(),
            fail_streak: Arc::new(AtomicU32::new(0)),
            open_until_ms: Arc::new(AtomicI64::new(0)),
        }
    }


    /// 当前配置（供 API 读取）
    pub async fn config(&self) -> LlmConfig {
        self.config.read().await.clone()
    }

    /// 四类任务开关（大模型不可用/关闭时由引擎兜底）
    pub async fn features(&self) -> LlmFeatures {
        self.config.read().await.features.clone()
    }

    /// 熔断是否打开（供应商连续失败期间直接走兜底，不占用并发闸门）
    pub fn circuit_open(&self) -> bool { now_ms() < self.open_until_ms.load(Ordering::SeqCst) }

    fn note_failure(&self) {
        let n = self.fail_streak.fetch_add(1, Ordering::SeqCst) + 1;
        if n >= BREAKER_FAILS {
            self.open_until_ms.store(now_ms() + BREAKER_OPEN_MS, Ordering::SeqCst);
            tracing::warn!("大模型连续失败 {} 次，熔断 {} 秒后再试（期间使用兜底）", n, BREAKER_OPEN_MS / 1000);
        }
    }

    fn note_success(&self) {
        self.fail_streak.store(0, Ordering::SeqCst);
        self.open_until_ms.store(0, Ordering::SeqCst);
    }

    /// 熔断状态摘要（供设置界面显示）
    pub fn circuit_view(&self) -> Value {
        let until = self.open_until_ms.load(Ordering::SeqCst);
        json!({
            "open": now_ms() < until,
            "retryInMs": (until - now_ms()).max(0),
            "failStreak": self.fail_streak.load(Ordering::SeqCst),
        })
    }

    /// 更新配置并持久化，返回最终生效的配置
    pub async fn set_config(&self, new: LlmConfig) -> anyhow::Result<LlmConfig> {
        let mut cfg = new;
        // 缺陷 15：前端回显的是掩码密钥——含 **** 的提交视为"未修改"，保留已存真实 key；
        // 复查 A5：空串提交（表单未加载完的竞态）同语义视为"未修改"，不得清空已存 key
        //（产品上无"主动清空 key"入口：不用密钥的合法路径是 llmSkipped 跳过走规则版）
        if cfg.api_key.contains("****") || cfg.api_key.trim().is_empty() {
            cfg.api_key = self.config.read().await.api_key.clone();
        }
        // 界面只提交地址/密钥/模型/开关，不带推理强度 → 沿用旧值，避免被清空
        if cfg.reasoning_effort.trim().is_empty() {
            cfg.reasoning_effort = self.config.read().await.reasoning_effort.clone();
        }
        cfg.base_url = cfg.base_url.trim().trim_end_matches('/').to_string();
        cfg.model = cfg.model.trim().to_string();
        if cfg.base_url.is_empty() || cfg.model.is_empty() {
            return Err(anyhow::anyhow!("API 地址与模型名不能为空"));
        }
        // 缺陷 5：格式校验——"abc"、"ftp://x" 等非法地址在此拦截，避免拼出畸形请求 URL
        if !valid_base_url(&cfg.base_url) {
            return Err(anyhow::anyhow!("API 地址必须是 http:// 或 https:// 开头的有效 URL"));
        }
        if let Some(parent) = self.config_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&*self.config_path, serde_json::to_string_pretty(&cfg)?)?;
        *self.config.write().await = cfg.clone();
        Ok(cfg)
    }

    /// 用给定配置拉取模型列表（OpenAI 兼容 /models 端点；Ollama/vLLM/OpenAI 均支持；供未保存时预览）
    pub async fn list_models_with(&self, cfg: &LlmConfig) -> anyhow::Result<Vec<String>> {
        let url = format!("{}/models", cfg.base_url.trim_end_matches('/'));
        let resp = self.client
            .get(&url)
            .header("Authorization", format!("Bearer {}", cfg.api_key))
            .send().await?;
        if !resp.status().is_success() {
            let txt = resp.text().await.unwrap_or_default();
            return Err(anyhow::anyhow!("获取模型列表失败: {}", txt));
        }
        let parsed: ModelsResponse = resp.json().await?;
        let mut ids: Vec<String> = parsed.data.into_iter().map(|m| m.id).collect();
        ids.sort();
        Ok(ids)
    }

    /// 用给定配置做一次最小对话测试，返回模型回复
    pub async fn test_with(&self, cfg: &LlmConfig) -> anyhow::Result<String> {
        // 手动测试允许穿透熔断：用户就是想确认供应商是否恢复
        // 缺陷 6：手动测试失败不计入共享熔断（note_failure）——设置页里测一个错地址
        // 不能把游戏内的 chat_with 熔断计数打满、诱发全局停摆暂停；测试成功仍 note_success 解除熔断
        let url = format!("{}/chat/completions", cfg.base_url.trim_end_matches('/'));
        let effort = cfg.reasoning_effort.trim().to_string();
        let mut body = json!({
            "model": cfg.model,
            "messages": [
                {"role": "system", "content": "你是一个测试助手。"},
                {"role": "user", "content": "只回复两个字：正常"}
            ],
            "temperature": 0,
            // 推理型模型会先烧思考 token，16 太小会拿回空内容；600 只是上限，不会变长
            "max_tokens": 600
        });
        if !effort.is_empty() {
            body["reasoning_effort"] = json!(effort);
        }
        let resp = match self.client.post(&url)
            .header("Authorization", format!("Bearer {}", cfg.api_key))
            .json(&body).send().await {
            Ok(r) => r,
            Err(e) => { return Err(e.into()); }
        };
        if !resp.status().is_success() {
            let txt = resp.text().await.unwrap_or_default();
            return Err(anyhow::anyhow!("LLM HTTP 错误: {}", txt));
        }
        let parsed: ChatResponse = match resp.json().await {
            Ok(p) => p,
            Err(e) => { return Err(e.into()); }
        };
        let text = parsed.choices.first()
            .and_then(|c| c.message.content.clone())
            .unwrap_or_default()
            .trim().to_string();
        if text.is_empty() {
            return Err(anyhow::anyhow!("模型返回空内容"));
        }
        self.note_success();
        Ok(text)
    }

    /// 生成一段交易员发言（标准 OpenAI 协议）
    pub async fn chat(&self, system: &str, user: &str) -> anyhow::Result<String> {
        self.chat_with(system, user, 160, 0.8).await
    }

    /// 带采样参数的对话（max_tokens 可按用途放宽，例如结构化策略）。
    /// 供应商偶发超时/连接重置很常见，这里做一次重试（间隔 2 秒），
    /// 失败计数只在两次都失败后累加，避免单个任务把熔断器打穿。
    pub async fn chat_with(&self, system: &str, user: &str, max_tokens: u32, temperature: f64) -> anyhow::Result<String> {
        if self.circuit_open() {
            return Err(anyhow::anyhow!("大模型连续失败，熔断中（{} 秒后自动重试）", self.circuit_view()["retryInMs"].as_i64().unwrap_or(0) / 1000));
        }
        let mut last: Option<anyhow::Error> = None;
        for attempt in 0..2 {
            match self.chat_once(system, user, max_tokens, temperature).await {
                Ok(t) if !t.trim().is_empty() => { self.note_success(); return Ok(t); }
                Ok(_) => last = Some(anyhow::anyhow!("模型返回空内容")),
                Err(e) => last = Some(e),
            }
            if attempt == 0 { tokio::time::sleep(std::time::Duration::from_millis(2000)).await; }
        }
        self.note_failure();
        Err(last.unwrap_or_else(|| anyhow::anyhow!("大模型调用失败")))
    }

    /// 单次请求（不做重试/熔断记账）
    async fn chat_once(&self, system: &str, user: &str, max_tokens: u32, temperature: f64) -> anyhow::Result<String> {
        let cfg = self.config.read().await.clone();
        let url = format!("{}/chat/completions", cfg.base_url.trim_end_matches('/'));
        let effort = cfg.reasoning_effort.trim().to_string();
        // 推理型模型会先花掉一部分预算"思考"，若仍按 160 这类小上限，
        // 思考完就没额度写正文了（content 为空）。开了推理就抬高下限。
        let budget = if effort.is_empty() { max_tokens } else { max_tokens.max(600) };
        let mut body = json!({
            "model": cfg.model,
            "messages": [
                {"role": "system", "content": system},
                {"role": "user", "content": user}
            ],
            "temperature": temperature,
            "max_tokens": budget
        });
        if !effort.is_empty() {
            body["reasoning_effort"] = json!(effort);
        }
        let resp = self.client.post(&url)
            .header("Authorization", format!("Bearer {}", cfg.api_key))
            .json(&body).send().await?;
        if !resp.status().is_success() {
            let txt = resp.text().await.unwrap_or_default();
            return Err(anyhow::anyhow!("LLM HTTP 错误: {}", txt));
        }
        let parsed: ChatResponse = resp.json().await?;
        Ok(parsed.choices.first()
            .and_then(|c| c.message.content.clone())
            .unwrap_or_default()
            .trim().to_string())
    }

    /// 要求模型输出 JSON 的对话（自动剥离 ```json 围栏和前后废话）。
    /// task（T9）：任务类型标识（dialog/strategy/event），仅用于失败日志分类，不进请求。
    pub async fn chat_json(&self, task: &str, system: &str, user: &str, max_tokens: u32) -> anyhow::Result<Value> {
        let text = self.chat_with(system, user, max_tokens, 0.7).await?;
        match parse_json_loose(&text) {
            Some(v) => Ok(v),
            None => {
                let head: String = text.chars().take(160).collect();
                if json_looks_truncated(&text) {
                    // 截断：通常是 max_tokens 用尽，正文被拦腰砍断（抢救失败才走到这）
                    tracing::warn!("模型返回 JSON 被截断（任务 {}，max_tokens={}）：{}", task, max_tokens, head);
                    Err(anyhow::anyhow!("模型返回的 JSON 被截断（任务 {}，可尝试调大 max_tokens）：{}", task, head))
                } else {
                    // 非法 JSON：完整返回但语法坏（模型输出废话/半截思维链）
                    tracing::warn!("模型返回非法 JSON（任务 {}）：{}", task, head);
                    Err(anyhow::anyhow!("模型未返回可解析的 JSON（任务 {}）：{}", task, head))
                }
            }
        }
    }

    /// 生成一句话总结（带超时降级）
    pub async fn chat_or(&self, system: &str, user: &str, fallback: &str) -> String {
        match self.chat(system, user).await {
            Ok(s) if !s.is_empty() => s,
            _ => fallback.to_string(),
        }
    }

    /// 配置摘要（供 UI 显示状态）。缺陷 15：api_key 只回显掩码，不返回明文
    pub async fn config_view(&self) -> Value {
        let cfg = self.config.read().await;
        json!({
            "base_url": cfg.base_url,
            "model": cfg.model,
            "has_api_key": !cfg.api_key.is_empty(),
            "api_key": mask_key(&cfg.api_key),
            "features": cfg.features,
            "reasoning_effort": cfg.reasoning_effort,
            "circuit": self.circuit_view(),
            "protocol": "OpenAI /chat/completions",
            "config_path": self.config_path.to_string_lossy()
        })
    }

    /// 缺陷 15：掩码密钥（含 ****）视为"未修改"，替换为已存真实 key——
    /// 供测试连接/拉模型列表使用，避免前端把回显的掩码当真实 key 提交导致测不通
    pub async fn resolve_masked(&self, mut cfg: LlmConfig) -> LlmConfig {
        // 缺陷 6：空串 api_key 与 set_config 同语义视为"未修改"，回填已存真实 key
        if cfg.api_key.contains("****") || cfg.api_key.trim().is_empty() {
            cfg.api_key = self.config.read().await.api_key.clone();
        }
        cfg
    }
}

/// 缺陷 15：密钥掩码（前 4 + 后 4 位，中间固定 ****）；短密钥全掩码
fn mask_key(k: &str) -> String {
    let c: Vec<char> = k.chars().collect();
    if c.is_empty() { return String::new(); }
    if c.len() <= 8 { return "*".repeat(c.len()); }
    let head: String = c[..4].iter().collect();
    let tail: String = c[c.len() - 4..].iter().collect();
    format!("{}****{}", head, tail)
}

/// 是否疑似"截断"而非"彻底非法"：有 JSON 开头但括号配不齐（T9 日志分类用）
fn json_looks_truncated(text: &str) -> bool {
    let s = text.trim();
    match s.find('{') {
        Some(start) => {
            let mut stack: Vec<char> = Vec::new();
            let mut in_str = false;
            let mut esc = false;
            for ch in s[start..].chars() {
                if esc { esc = false; continue; }
                if in_str {
                    if ch == '\\' { esc = true; }
                    else if ch == '"' { in_str = false; }
                    continue;
                }
                match ch {
                    '"' => in_str = true,
                    '{' => stack.push('}'),
                    '[' => stack.push(']'),
                    '}' | ']' if stack.last() == Some(&ch) => { stack.pop(); }
                    _ => {}
                }
            }
            !stack.is_empty()
        }
        None => false,
    }
}

/// 宽松解析模型输出：截取第一个 { 到最后一个 } 之间的内容；
/// T9：尾部括号不配平（max_tokens 截断）时按栈补齐 `}`/`]` 抢救后再解析，
/// 截断发生在字符串中间时先补引号；正常/非法 JSON 的行为不变。
pub fn parse_json_loose(text: &str) -> Option<Value> {
    let s = text.trim();
    let start = s.find('{')?;
    let end = s.rfind('}');
    if let Some(end) = end {
        if end > start {
            if let Ok(v) = serde_json::from_str::<Value>(&s[start..=end]) { return Some(v); }
        }
    }
    // 截断抢救：从第一个 { 开始扫描，维护未闭合括号栈
    let seg = &s[start..];
    let mut stack: Vec<char> = Vec::new();
    let mut in_str = false;
    let mut esc = false;
    for ch in seg.chars() {
        if esc { esc = false; continue; }
        if in_str {
            if ch == '\\' { esc = true; }
            else if ch == '"' { in_str = false; }
            continue;
        }
        match ch {
            '"' => in_str = true,
            '{' => stack.push('}'),
            '[' => stack.push(']'),
            '}' | ']' if stack.last() == Some(&ch) => { stack.pop(); }
            _ => {}
        }
    }
    if stack.is_empty() { return None; } // 括号已配平还解析失败 = 非法 JSON，不抢救
    let mut repaired = seg.to_string();
    if in_str { repaired.push('"'); } // 截在字符串中间：先闭合字符串
    for c in stack.iter().rev() { repaired.push(*c); }
    serde_json::from_str::<Value>(&repaired).ok()
}
#[cfg(test)]
mod tests {
    use super::*;

    /// 缺陷 15：掩码格式 = 前 4 + **** + 后 4（短密钥全掩码），中间明文不得泄露
    #[test]
    fn mask_key_hides_secret() {
        assert_eq!(mask_key(""), "");
        assert_eq!(mask_key("short"), "*****");
        let m = mask_key("sk-real1234567890abcdef");
        assert_eq!(m, "sk-r****cdef");
        assert!(!m.contains("1234567890"), "掩码不得泄露中间明文");
    }

    /// 缺陷 15：config_view 只回显掩码；set_config 提交掩码视为"未修改"保留真实 key；
    /// resolve_masked 把掩码替换回已存真实 key（测试/拉模型列表用），明文原样通过
    #[tokio::test]
    async fn masked_api_key_preserves_saved_secret() {
        let dir = std::env::temp_dir().join(format!(
            "ai-town-llm-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&dir).unwrap();
        let client = LlmClient::from_dir(dir.to_str().unwrap());
        let mk_cfg = |base: &str, key: String| LlmConfig {
            base_url: base.into(), api_key: key, model: "test-model".into(),
            features: LlmFeatures::default(), reasoning_effort: String::new(),
        };
        let saved = client.set_config(mk_cfg("http://localhost:1", "sk-real1234567890abcdef".into())).await.unwrap();
        assert_eq!(saved.api_key, "sk-real1234567890abcdef");
        let view = client.config_view().await;
        assert_eq!(view["has_api_key"], serde_json::json!(true));
        assert!(!view["api_key"].as_str().unwrap().contains("1234567890"), "config_view 不得返回明文 key");
        // 前端把回显的掩码原样提交 → 保留真实 key，其余字段照常更新
        let masked = mask_key("sk-real1234567890abcdef");
        let again = client.set_config(mk_cfg("http://localhost:2", masked.clone())).await.unwrap();
        assert_eq!(again.api_key, "sk-real1234567890abcdef", "掩码提交必须保留已存真实 key");
        assert_eq!(again.base_url, "http://localhost:2");
        let resolved = client.resolve_masked(mk_cfg("http://localhost:2", masked)).await;
        assert_eq!(resolved.api_key, "sk-real1234567890abcdef", "resolve_masked 应替换回真实 key");
        let plain = client.resolve_masked(mk_cfg("http://localhost:2", "sk-plain".into())).await;
        assert_eq!(plain.api_key, "sk-plain", "明文 key 原样通过");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 复查 A5：空串 api_key 提交视为"未修改"，保留已存 key（前端表单竞态不得清空密钥）
    #[tokio::test]
    async fn empty_api_key_submission_preserves_saved_secret() {
        let dir = std::env::temp_dir().join(format!(
            "ai-town-llm-empty-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&dir).unwrap();
        let client = LlmClient::from_dir(dir.to_str().unwrap());
        let mk_cfg = |key: String| LlmConfig {
            base_url: "http://localhost:1".into(), api_key: key, model: "test-model".into(),
            features: LlmFeatures::default(), reasoning_effort: String::new(),
        };
        client.set_config(mk_cfg("sk-real1234567890abcdef".into())).await.unwrap();
        // 表单未加载完（llmCfg 为空、输入框空白）提交空串 → 已存 key 必须保留，其余字段照常更新
        let saved = client.set_config(mk_cfg(String::new())).await.unwrap();
        assert_eq!(saved.api_key, "sk-real1234567890abcdef", "空串 api_key 不得清空已存 key");
        assert_eq!(client.config().await.api_key, "sk-real1234567890abcdef", "持久化配置中的 key 必须保留");
        assert_eq!(saved.model, "test-model");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 缺陷 5：非法 base_url（缺协议/协议错误）set_config 必须 Err；合法 http(s) 通过；
    /// resolve_masked 对空串 api_key 也回填已存真实 key（与 set_config 空串语义一致）
    #[tokio::test]
    async fn invalid_base_url_rejected_and_resolve_masked_fills_empty_key() {
        assert!(!valid_base_url("abc"));
        assert!(!valid_base_url("ftp://x"));
        assert!(!valid_base_url("http://a b"));
        assert!(!valid_base_url("https://"));
        assert!(valid_base_url("http://localhost:11434/v1"));
        assert!(valid_base_url("https://api.openai.com/v1"));
        let dir = std::env::temp_dir().join(format!(
            "ai-town-llm-url-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&dir).unwrap();
        let client = LlmClient::from_dir(dir.to_str().unwrap());
        let mk_cfg = |base: &str| LlmConfig {
            base_url: base.into(), api_key: "k".into(), model: "m".into(),
            features: LlmFeatures::default(), reasoning_effort: String::new(),
        };
        for bad in ["abc", "ftp://x", "http://a b"] {
            assert!(client.set_config(mk_cfg(bad)).await.is_err(), "非法地址 {} 必须被拒绝", bad);
        }
        assert!(client.set_config(mk_cfg("https://api.example.com/v1")).await.is_ok(), "合法 https 地址应通过");
        // resolve_masked：空串 api_key 回填已存 key
        client.set_config(mk_cfg("http://localhost:1")).await.unwrap(); // 重置已存 key = "k"
        let resolved = client.resolve_masked(LlmConfig {
            base_url: "http://localhost:2".into(), api_key: String::new(), model: "m".into(),
            features: LlmFeatures::default(), reasoning_effort: String::new(),
        }).await;
        assert_eq!(resolved.api_key, "k", "resolve_masked 空串 api_key 必须回填已存 key");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 缺陷 6：test_with 失败不调用 note_failure——连测 3 次（达到熔断阈值）后
    /// 共享熔断不得打开，游戏内 chat_with 的计数不受手动测试影响
    #[tokio::test]
    async fn test_with_failure_does_not_trip_shared_breaker() {
        let dir = std::env::temp_dir().join(format!(
            "ai-town-llm-testbrk-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&dir).unwrap();
        let client = LlmClient::from_dir(dir.to_str().unwrap());
        // 端口 1 立即拒绝连接：test_with 快速失败
        let cfg = LlmConfig {
            base_url: "http://127.0.0.1:1".into(), api_key: "k".into(), model: "m".into(),
            features: LlmFeatures::default(), reasoning_effort: String::new(),
        };
        for _ in 0..3 {
            assert!(client.test_with(&cfg).await.is_err());
        }
        assert!(!client.circuit_open(), "手动测试失败 3 次不得打开共享熔断");
        assert_eq!(client.circuit_view()["failStreak"], serde_json::json!(0),
            "手动测试失败不得累计游戏熔断计数");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 缺陷 7：LlmConfig 三字段 serde default——残缺 llm 对象（缺 api_key/model）不再整体反序列化失败，
    /// 缺省空串交由 set_config 的"空串跳过"语义沿用已存值
    #[test]
    fn llm_config_partial_json_deserializes() {
        let only_base: LlmConfig = serde_json::from_str(r#"{"base_url":"http://x"}"#).unwrap();
        assert_eq!(only_base.api_key, "");
        assert_eq!(only_base.model, "");
        assert_eq!(only_base.features.dialog, true, "features 缺省全开");
        let empty: LlmConfig = serde_json::from_str(r#"{}"#).unwrap();
        assert_eq!(empty.base_url, "");
        assert!(empty.reasoning_effort.is_empty());
    }

    /// T9：截断 JSON 抢救——尾部括号不配平时按栈补齐 `}`/`]` 再解析；
    /// 正常 JSON 与彻底非法 JSON 的行为不变；截断/非法两类日志分类正确
    #[test]
    fn parse_json_loose_repairs_truncated_json() {
        // 截断抢救：嵌套对象截断
        let v = parse_json_loose(r#"{"a":{"b":1"#).expect("截断 JSON 必须被补齐解析");
        assert_eq!(v["a"]["b"], 1);
        // 截断抢救：数组截断
        let v2 = parse_json_loose(r#"{"targets":[{"commodity":"wheat","impact":0.0"#).expect("数组截断必须抢救");
        assert_eq!(v2["targets"][0]["commodity"], "wheat");
        // 截断抢救：截在字符串中间（先补引号再补括号）
        let v3 = parse_json_loose(r#"{"title":"小麦减产"#).expect("字符串截断必须抢救");
        assert_eq!(v3["title"], "小麦减产");
        // 正常 JSON 行为不变（含围栏/前后废话的宽松截取）
        let ok = parse_json_loose("废话```json\n{\"a\":1}\n```废话").unwrap();
        assert_eq!(ok["a"], 1);
        // 非法 JSON 行为不变：括号配平但语法坏
        assert!(parse_json_loose("{\"a\":}").is_none());
        assert!(parse_json_loose("没有花括号的文本").is_none());
        assert!(parse_json_loose("").is_none());
        // 日志分类：截断 vs 非法
        assert!(json_looks_truncated("{\"a\":{\"b\":1"));
        assert!(!json_looks_truncated("{\"a\":1}"));
        assert!(!json_looks_truncated("{\"a\":}"), "括号配平的坏 JSON 不算截断");
        assert!(!json_looks_truncated("没有花括号"));
    }
}
