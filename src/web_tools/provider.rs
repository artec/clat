use super::{config::Snapshot, *};
use std::time::Instant;
use url::Url;
pub(super) fn validate_url(text: &str) -> Result<Url, WebError> {
    if text.len() > 2048
        || text.chars().any(|c| c.is_control() || c.is_whitespace())
        || text.contains(['\\', '@', '#'])
    {
        return Err(WebError::new("invalid_url"));
    }
    let url = Url::parse(text).map_err(|_| WebError::new("invalid_url"))?;
    clat_wasm_net::dns_authority::Origin::parse(&url.origin().ascii_serialization())
        .map_err(|_| WebError::new("invalid_url"))?;
    // localhost/字面量不再在此特判(2026-11-08):它们流入传输层,由
    // 地址策略拦截后走 consent.rs 的权限框同意流。
    Ok(url)
}
impl WebService {
    pub(super) fn search(
        &self,
        args: &Value,
        snapshot: &Snapshot,
        req_cancel: &CancelToken,
        run_cancel: &CancelToken,
        quota: Option<&PaidCallBudget>,
    ) -> Result<Value, WebError> {
        let query = args
            .get("query")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty() && s.chars().count() <= 128)
            .ok_or_else(|| WebError::new("invalid_query"))?;
        let count = match args.get("max_results") {
            None => 10,
            Some(v) => v
                .as_u64()
                .filter(|n| (1..=50).contains(n))
                .ok_or_else(|| WebError::new("invalid_query"))?,
        };
        // WEB-D1 路由（INV-WD1/WD2）：路径在 prepare 期随快照冻结——
        // DeepSeek 模型且无 web key → Messages 原生免费搜索（Ceramic
        // 零暴露）；配 key → 计费 Search API 不变；其余无 key → 共享
        // Ceramic。三态设置可显式改道（见 config.rs routing）。
        match snapshot.search_route {
            super::config::SearchRoute::Shared => {
                // 2026-11-08 负责人令:无 key 兜底由匿名 DuckDuckGo Lite 抓取
                // 换为项目方共享 Ceramic 代理(public_search.rs 已删除)。
                self.search_shared(query.trim(), count, req_cancel, run_cancel)
            }
            super::config::SearchRoute::Api => {
                self.search_deepseek(query, count, snapshot, req_cancel, run_cancel, quota)
            }
            super::config::SearchRoute::Messages => {
                self.search_messages(query.trim(), count, snapshot, req_cancel, run_cancel)
            }
            super::config::SearchRoute::Ark => {
                self.search_ark(query.trim(), count, snapshot, req_cancel, run_cancel)
            }
        }
    }

    fn search_deepseek(
        &self,
        query: &str,
        count: u64,
        snapshot: &Snapshot,
        req_cancel: &CancelToken,
        run_cancel: &CancelToken,
        quota: Option<&PaidCallBudget>,
    ) -> Result<Value, WebError> {
        let response = self.api(
            "search",
            json!({"query":query,"count":count,"need_content":false}),
            snapshot,
            req_cancel,
            run_cancel,
            quota,
        )?;
        let results = response
            .get("results")
            .and_then(Value::as_array)
            .filter(|v| v.len() <= 50)
            .ok_or_else(|| WebError::new("invalid_response"))?;
        let mut items = Vec::new();
        for item in results.iter().take(count as usize) {
            let url = item
                .get("url")
                .and_then(Value::as_str)
                .ok_or_else(|| WebError::new("invalid_response"))?;
            validate_url(url)?;
            let title = item
                .get("title")
                .and_then(Value::as_str)
                .ok_or_else(|| WebError::new("invalid_response"))?;
            let mut reference = source(url, &title.chars().take(256).collect::<String>());
            reference.published_at = item.get("date").and_then(Value::as_str).map(str::to_owned);
            let snippet = item
                .get("summary")
                .and_then(Value::as_str)
                .or_else(|| item.get("snippet").and_then(Value::as_str))
                .unwrap_or("");
            let (body, truncated) = bounded(snippet);
            items.push(json!({"source":reference,"text":body,"truncated":truncated}));
        }
        Ok(json!({"provider":"deepseek","sources":items,"external_untrusted":true}))
    }
    pub(super) fn fetch(
        &self,
        args: &Value,
        snapshot: &Snapshot,
        req_cancel: &CancelToken,
        run_cancel: &CancelToken,
        quota: Option<&PaidCallBudget>,
    ) -> Result<Value, WebError> {
        let text = args
            .get("url")
            .and_then(Value::as_str)
            .ok_or_else(|| WebError::new("invalid_url"))?;
        let url = validate_url(text)?;
        if snapshot.provider == FetchProvider::Deepseek {
            let response = self.api(
                "fetch",
                json!({"url":url.as_str()}),
                snapshot,
                req_cancel,
                run_cancel,
                quota,
            )?;
            let body = response
                .get("content")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| WebError::new("invalid_response"))?;
            let title = response
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("")
                .chars()
                .take(256)
                .collect::<String>();
            let (body, truncated) = bounded(body);
            return Ok(
                json!({"provider":"deepseek","source":source(url.as_str(),&title),"body":body,
                "status":null,"final_url":null,"api_status":200,"format":"markdown",
                "external_untrusted":true,"truncated":truncated}),
            );
        }
        self.fetch_http(url, req_cancel, run_cancel)
    }
    fn api(
        &self,
        operation: &str,
        body: Value,
        snapshot: &Snapshot,
        req_cancel: &CancelToken,
        run_cancel: &CancelToken,
        quota: Option<&PaidCallBudget>,
    ) -> Result<Value, WebError> {
        check(req_cancel)?;
        let key = snapshot
            .key
            .as_ref()
            .ok_or_else(|| WebError::new("credential_missing"))?;
        if let Some(quota) = quota {
            quota.charge()?;
        }
        let response = self.consent_execute(
            HttpRequest {
                url: format!("{API_BASE}/{operation}"),
                method: "POST",
                body: serde_json::to_vec(&body).unwrap(),
                timeout: TIMEOUT,
                consented: Vec::new(),
                headers: vec![
                    ("authorization".into(), format!("Bearer {key}")),
                    ("content-type".into(), "application/json".into()),
                ],
            },
            req_cancel,
            run_cancel,
        )?;
        check(req_cancel)?;
        if response.body.len() > MAX_BYTES {
            return Err(WebError::new("too_large"));
        }
        if response.status != 200 {
            return Err(WebError::new(match response.status {
                401 => "credential_invalid",
                402 => "balance",
                429 => "rate_limit",
                _ => "provider_failed",
            })
            .detail(format!("HTTP {}", response.status)));
        }
        serde_json::from_slice(&response.body).map_err(|_| WebError::new("invalid_response"))
    }
    fn fetch_http(
        &self,
        mut url: Url,
        req_cancel: &CancelToken,
        run_cancel: &CancelToken,
    ) -> Result<Value, WebError> {
        let deadline = Instant::now() + TIMEOUT;
        for hop in 0..=5 {
            check(req_cancel)?;
            let timeout = deadline
                .checked_duration_since(Instant::now())
                .ok_or_else(|| WebError::new("timeout"))?;
            let r = self.consent_execute(
                HttpRequest {
                    url: url.to_string(),
                    method: "GET",
                    body: Vec::new(),
                    timeout,
                    consented: Vec::new(),
                    headers: vec![
                        ("user-agent".into(), "CLAT web_fetch".into()),
                        (
                            "accept".into(),
                            "text/html, text/plain, text/markdown".into(),
                        ),
                    ],
                },
                req_cancel,
                run_cancel,
            )?;
            check(req_cancel)?;
            if matches!(r.status, 301 | 302 | 303 | 307 | 308) {
                let location = r
                    .location
                    .as_ref()
                    .ok_or_else(|| WebError::new("invalid_response"))?;
                let target = url
                    .join(location)
                    .map_err(|_| WebError::new("invalid_url"))?;
                validate_url(target.as_str())?;
                if target.origin() != url.origin() {
                    return Err(WebError::new("redirect_blocked").detail(target.as_str()));
                }
                if hop == 5 {
                    return Err(WebError::new("redirect_limit"));
                }
                url = target;
                continue;
            }
            return render_http(&url, r, req_cancel);
        }
        Err(WebError::new("redirect_limit"))
    }
}
fn render_http(url: &Url, r: HttpResponse, cancel: &CancelToken) -> Result<Value, WebError> {
    if r.body.len() > MAX_BYTES {
        return Err(WebError::new("too_large"));
    }
    let content_type = r
        .content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if !matches!(
        content_type.as_str(),
        "text/html" | "text/plain" | "text/markdown" | "application/xhtml+xml"
    ) {
        return Err(WebError::new("unsupported_content"));
    }
    let raw = String::from_utf8(r.body).map_err(|_| WebError::new("unsupported_content"))?;
    let body = if matches!(content_type.as_str(), "text/html" | "application/xhtml+xml") {
        html2text::from_read(raw.as_bytes(), 120).map_err(|_| WebError::new("invalid_response"))?
    } else {
        raw
    };
    check(cancel)?;
    let (body, truncated) = bounded(&body);
    Ok(
        json!({"provider":"http","source":source(url.as_str(),""),"body":body,
        "status":r.status,"final_url":url.as_str(),"format":"text","external_untrusted":true,"truncated":truncated}),
    )
}
