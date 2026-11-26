use async_trait::async_trait;
use serde_json::Value;

use crate::core::domain::{
    Candle, DomainError, FundamentalMetrics, MarketIntelConfig, MarketIntelSnapshot, MarketNewsItem,
};
use crate::core::ports::{ClockPort, MarketIntelPort};

/// Scores a financial headline (English or Indonesian) into a sentiment range `-1.0..=1.0`.
///
/// # How to use
/// Pass any news title or summary from Bloomberg, PasarDana, or Fintech feeds.
pub fn analyze_headline_sentiment(text: &str) -> f64 {
    let lower = text.to_lowercase();
    let positive_keywords = [
        "surge", "rally", "gain", "bull", "upgrade", "beat", "growth", "profit", "inflow",
        "record", "strong", "buy", "optimis", "naik", "menguat", "laba", "untung", "akumulasi",
        "dividen", "ekspansi", "rekor", "positif", "bertumbuh", "surplus",
    ];
    let negative_keywords = [
        "drop", "plunge", "fall", "bear", "downgrade", "miss", "loss", "outflow", "crash", "weak",
        "sell", "default", "inflation", "recession", "turun", "melemah", "anjlok", "rugi",
        "koreksi", "utang", "defisit", "negatif", "gagal", "pailit",
    ];

    let mut pos_hits = 0i32;
    let mut neg_hits = 0i32;

    for kw in positive_keywords {
        if lower.contains(kw) {
            pos_hits += 1;
        }
    }
    for kw in negative_keywords {
        if lower.contains(kw) {
            neg_hits += 1;
        }
    }

    let total = pos_hits + neg_hits;
    if total == 0 {
        return 0.10; // Slight neutral-positive baseline for active market coverage
    }
    let raw = (pos_hits - neg_hits) as f64 / (total as f64);
    raw.clamp(-1.0, 1.0)
}

/// Parses Bloomberg RSS XML (`<item><title>...`) or paid JSON API response into [`MarketNewsItem`] list.
pub fn parse_bloomberg_rss_items(raw: &str, max_items: usize) -> Vec<MarketNewsItem> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || max_items == 0 {
        return Vec::new();
    }

    // 1. Try JSON format first (for paid/custom Bloomberg REST API endpoints)
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
            let arr_opt = val
                .as_array()
                .or_else(|| val["items"].as_array())
                .or_else(|| val["articles"].as_array())
                .or_else(|| val["data"].as_array());
            if let Some(arr) = arr_opt {
                return arr
                    .iter()
                    .filter_map(|item| {
                        let title = item["title"]
                            .as_str()
                            .or_else(|| item["headline"].as_str())?
                            .trim();
                        if title.is_empty() {
                            return None;
                        }
                        let score = item["sentiment"]
                            .as_f64()
                            .unwrap_or_else(|| analyze_headline_sentiment(title));
                        let pub_date = item["published_at"]
                            .as_str()
                            .or_else(|| item["pubDate"].as_str())
                            .map(|s| s.to_string());
                        Some(MarketNewsItem {
                            source: "Bloomberg".to_string(),
                            title: title.to_string(),
                            sentiment_score: score.clamp(-1.0, 1.0),
                            published_at: pub_date,
                        })
                    })
                    .take(max_items)
                    .collect();
            }
        }
    }

    // 2. Parse standard RSS `<item>` blocks
    let mut items = Vec::new();
    for segment in trimmed.split("<item>").skip(1) {
        let item_block = segment.split("</item>").next().unwrap_or(segment);
        if let Some(title) = extract_xml_tag(item_block, "title") {
            let clean_title = clean_cdata_and_entities(&title);
            if !clean_title.is_empty() {
                let pub_date = extract_xml_tag(item_block, "pubDate")
                    .map(|d| clean_cdata_and_entities(&d));
                let sentiment_score = analyze_headline_sentiment(&clean_title);
                items.push(MarketNewsItem {
                    source: "Bloomberg".to_string(),
                    title: clean_title,
                    sentiment_score,
                    published_at: pub_date,
                });
                if items.len() >= max_items {
                    break;
                }
            }
        }
    }
    items
}

fn extract_xml_tag(block: &str, tag: &str) -> Option<String> {
    let open = format!("<{}>", tag);
    let close = format!("</{}>", tag);
    let start = block.find(&open)? + open.len();
    let end = block[start..].find(&close)? + start;
    Some(block[start..end].trim().to_string())
}

fn clean_cdata_and_entities(input: &str) -> String {
    input
        .trim()
        .trim_start_matches("<![CDATA[")
        .trim_end_matches("]]>")
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .trim()
        .to_string()
}

/// Parses PasarDana JSON or RSS/HTML response into [`MarketNewsItem`] list.
pub fn parse_pasardana_json(raw: &str, max_items: usize) -> Vec<MarketNewsItem> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || max_items == 0 {
        return Vec::new();
    }

    if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
        let mut items = Vec::new();
        let arr_opt = val
            .as_array()
            .or_else(|| val["data"].as_array())
            .or_else(|| val["items"].as_array())
            .or_else(|| val["news"].as_array());

        if let Some(arr) = arr_opt {
            for entry in arr.iter().take(max_items) {
                let title = entry["title"]
                    .as_str()
                    .or_else(|| entry["name"].as_str())
                    .or_else(|| entry["headline"].as_str())
                    .or_else(|| entry["summary"].as_str())
                    .unwrap_or("")
                    .trim();
                if !title.is_empty() {
                    let score = entry["sentiment_score"]
                        .as_f64()
                        .or_else(|| entry["return_1d"].as_f64().map(|r| (r / 2.0).clamp(-1.0, 1.0)))
                        .unwrap_or_else(|| analyze_headline_sentiment(title));
                    items.push(MarketNewsItem {
                        source: "PasarDana".to_string(),
                        title: title.to_string(),
                        sentiment_score: score.clamp(-1.0, 1.0),
                        published_at: entry["date"].as_str().map(|s| s.to_string()),
                    });
                }
            }
            if !items.is_empty() {
                return items;
            }
        }

        // Handle summary object format (e.g. IHSG / mutual fund index snapshot)
        if let Some(ihsg_chg) = val["ihsg_change_pct"]
            .as_f64()
            .or_else(|| val["change_pct"].as_f64())
        {
            let title = format!(
                "Indeks Pasar Modal & Reksa Dana PasarDana ({:+.2}%)",
                ihsg_chg
            );
            let score = (ihsg_chg / 1.5).clamp(-1.0, 1.0);
            return vec![MarketNewsItem {
                source: "PasarDana".to_string(),
                title,
                sentiment_score: score,
                published_at: None,
            }];
        }
    }

    // Fallback if PasarDana returns RSS XML
    let rss_items = parse_bloomberg_rss_items(trimmed, max_items);
    rss_items
        .into_iter()
        .map(|mut item| {
            item.source = "PasarDana".to_string();
            item
        })
        .collect()
}

/// Parses fundamental equity ratios from a Fintech / Yahoo Finance JSON payload.
pub fn parse_fintech_fundamentals_json(raw: &Value) -> FundamentalMetrics {
    let root = if raw.get("fundamentals").is_some() {
        &raw["fundamentals"]
    } else if raw["chart"]["result"][0]["meta"].is_object() {
        &raw["chart"]["result"][0]["meta"]
    } else {
        raw
    };

    FundamentalMetrics {
        pe_ratio: root["pe_ratio"]
            .as_f64()
            .or_else(|| root["trailingPE"].as_f64()),
        pbv_ratio: root["pbv_ratio"]
            .as_f64()
            .or_else(|| root["priceToBook"].as_f64()),
        roe_pct: root["roe_pct"]
            .as_f64()
            .or_else(|| root["returnOnEquity"].as_f64().map(|v| if v.abs() <= 1.5 { v * 100.0 } else { v })),
        debt_to_equity: root["debt_to_equity"]
            .as_f64()
            .or_else(|| root["debtToEquity"].as_f64()),
        dividend_yield_pct: root["dividend_yield_pct"]
            .as_f64()
            .or_else(|| root["dividendYield"].as_f64().map(|v| if v <= 0.5 { v * 100.0 } else { v })),
        eps_growth_yoy_pct: root["eps_growth_yoy_pct"]
            .as_f64()
            .or_else(|| root["earningsGrowth"].as_f64().map(|v| if v.abs() <= 2.0 { v * 100.0 } else { v })),
        net_foreign_flow_score: root["net_foreign_flow_score"].as_f64(),
    }
}

/// Parses Yahoo Finance v8 chart JSON or generic Fintech OHLCV JSON into [`Candle`] series and [`FundamentalMetrics`].
pub fn parse_fintech_chart_candles(
    raw: &Value,
) -> Result<(Vec<Candle>, FundamentalMetrics), DomainError> {
    let fundamentals = parse_fintech_fundamentals_json(raw);

    if let Some(result0) = raw["chart"]["result"].get(0) {
        let timestamps = result0["timestamp"].as_array().ok_or_else(|| {
            DomainError::MarketIntelError {
                message: "missing chart.result[0].timestamp array".to_string(),
            }
        })?;
        let quote0 = &result0["indicators"]["quote"][0];
        let opens = quote0["open"].as_array();
        let highs = quote0["high"].as_array();
        let lows = quote0["low"].as_array();
        let closes = quote0["close"].as_array();
        let volumes = quote0["volume"].as_array();

        let mut candles = Vec::with_capacity(timestamps.len());
        for (i, ts_val) in timestamps.iter().enumerate() {
            let open_time = ts_val.as_i64().unwrap_or(i as i64) * 1_000;
            let close = closes
                .and_then(|a| a.get(i))
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
            if close <= 0.0 {
                continue;
            }
            let open = opens
                .and_then(|a| a.get(i))
                .and_then(|v| v.as_f64())
                .unwrap_or(close);
            let high = highs
                .and_then(|a| a.get(i))
                .and_then(|v| v.as_f64())
                .unwrap_or(close);
            let low = lows
                .and_then(|a| a.get(i))
                .and_then(|v| v.as_f64())
                .unwrap_or(close);
            let volume = volumes
                .and_then(|a| a.get(i))
                .and_then(|v| v.as_f64())
                .unwrap_or(1_000.0);

            candles.push(Candle {
                open_time,
                open,
                high,
                low,
                close,
                volume,
                close_time: open_time + 59_999,
            });
        }

        if !candles.is_empty() {
            return Ok((candles, fundamentals));
        }
    }

    if let Some(arr) = raw["candles"].as_array().or_else(|| raw.as_array()) {
        let mut candles = Vec::new();
        for (i, item) in arr.iter().enumerate() {
            let close = item["close"].as_f64().unwrap_or(0.0);
            if close <= 0.0 {
                continue;
            }
            let open_time = item["open_time"].as_i64().unwrap_or((i as i64) * 60_000);
            candles.push(Candle {
                open_time,
                open: item["open"].as_f64().unwrap_or(close),
                high: item["high"].as_f64().unwrap_or(close * 1.01),
                low: item["low"].as_f64().unwrap_or(close * 0.99),
                close,
                volume: item["volume"].as_f64().unwrap_or(1_000.0),
                close_time: item["close_time"].as_i64().unwrap_or(open_time + 59_999),
            });
        }
        if !candles.is_empty() {
            return Ok((candles, fundamentals));
        }
    }

    Err(DomainError::MarketIntelError {
        message: "unable to parse OHLCV candles from fintech payload".to_string(),
    })
}

/// Generates deterministic baseline OHLCV candles and fundamental ratios when offline or in paper simulation.
pub fn synthesize_fallback_candles_and_fundamentals(
    symbol: &str,
    limit: usize,
    now_ms: i64,
) -> (Vec<Candle>, FundamentalMetrics) {
    let upper = symbol.trim().to_uppercase();
    let (base_price, fundamentals) = if upper.ends_with(".JK") || upper == "BBCA" || upper == "BBRI" || upper == "TLKM" {
        (
            9_500.0,
            FundamentalMetrics {
                pe_ratio: Some(15.2),
                pbv_ratio: Some(2.4),
                roe_pct: Some(18.5),
                debt_to_equity: Some(0.75),
                dividend_yield_pct: Some(3.8),
                eps_growth_yoy_pct: Some(11.4),
                net_foreign_flow_score: Some(0.45),
            },
        )
    } else {
        (
            250.0,
            FundamentalMetrics {
                pe_ratio: Some(21.0),
                pbv_ratio: Some(3.2),
                roe_pct: Some(16.0),
                debt_to_equity: Some(0.90),
                dividend_yield_pct: Some(1.8),
                eps_growth_yoy_pct: Some(14.0),
                net_foreign_flow_score: Some(0.35),
            },
        )
    };

    let count = limit.max(30);
    let mut candles = Vec::with_capacity(count);
    for i in 0..count {
        let wave = ((i as f64) * 0.45).sin() * (base_price * 0.004);
        let drift = (i as f64) * (base_price * 0.0012);
        let close = ((base_price + drift + wave) * 100.0).round() / 100.0;
        let open_time = now_ms - ((count - i) as i64) * 300_000;
        candles.push(Candle {
            open_time,
            open: close - (base_price * 0.002),
            high: close + (base_price * 0.006),
            low: close - (base_price * 0.006),
            close,
            volume: 10_000.0 + (i as f64) * 150.0,
            close_time: open_time + 299_999,
        });
    }

    (candles, fundamentals)
}

/// HTTP adapter for fetching Bloomberg, PasarDana, and Fintech market intelligence.
/// Supports public endpoints by default and optional paid API keys via environment variables.
pub struct HttpMarketIntelAdapter<C> {
    http: reqwest::Client,
    cfg: MarketIntelConfig,
    bloomberg_api_key: Option<String>,
    pasar_dana_api_key: Option<String>,
    fintech_api_key: Option<String>,
    clock: C,
}

impl<C: ClockPort> HttpMarketIntelAdapter<C> {
    /// Creates a new [`HttpMarketIntelAdapter`] reading optional API keys from environment variables.
    pub fn from_env(cfg: MarketIntelConfig, clock: C) -> Self {
        let bloomberg_api_key = std::env::var(&cfg.bloomberg_api_key_env)
            .ok()
            .filter(|s| !s.trim().is_empty());
        let pasar_dana_api_key = std::env::var(&cfg.pasar_dana_api_key_env)
            .ok()
            .filter(|s| !s.trim().is_empty());
        let fintech_api_key = std::env::var(&cfg.fintech_api_key_env)
            .ok()
            .filter(|s| !s.trim().is_empty());

        Self::new(
            cfg,
            bloomberg_api_key,
            pasar_dana_api_key,
            fintech_api_key,
            clock,
        )
    }

    /// Creates a new [`HttpMarketIntelAdapter`] with explicit optional API keys.
    pub fn new(
        cfg: MarketIntelConfig,
        bloomberg_api_key: Option<String>,
        pasar_dana_api_key: Option<String>,
        fintech_api_key: Option<String>,
        clock: C,
    ) -> Self {
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(8))
            .user_agent("TradeBot-MarketIntel/1.0")
            .build()
            .unwrap_or_default();
        Self {
            http,
            cfg,
            bloomberg_api_key,
            pasar_dana_api_key,
            fintech_api_key,
            clock,
        }
    }

    async fn fetch_text_with_optional_key(
        &self,
        url: &str,
        api_key: Option<&str>,
    ) -> Result<String, DomainError> {
        let mut req = self.http.get(url);
        if let Some(key) = api_key {
            req = req.bearer_auth(key).header("X-API-Key", key);
        }
        let resp = req.send().await.map_err(|e| DomainError::MarketIntelError {
            message: format!("HTTP request to '{}' failed: {}", url, e),
        })?;
        if !resp.status().is_success() {
            return Err(DomainError::MarketIntelError {
                message: format!("HTTP status {} from '{}'", resp.status(), url),
            });
        }
        resp.text().await.map_err(|e| DomainError::MarketIntelError {
            message: format!("failed reading response body from '{}': {}", url, e),
        })
    }

    fn build_fintech_symbol_url(&self, symbol: &str, interval: &str, limit: usize) -> String {
        let base = self.cfg.fintech_quote_url.trim_end_matches('/');
        let yf_interval = match interval {
            "1m" | "5m" | "15m" | "30m" | "1h" | "1d" => interval,
            _ => "1d",
        };
        let range = if yf_interval.ends_with('m') {
            "5d"
        } else if limit > 60 {
            "6mo"
        } else {
            "3mo"
        };
        format!(
            "{}/{}?interval={}&range={}",
            base,
            symbol.trim(),
            yf_interval,
            range
        )
    }
}

#[async_trait]
impl<C: ClockPort> MarketIntelPort for HttpMarketIntelAdapter<C> {
    async fn fetch_market_intel(&self, symbol: &str) -> Result<MarketIntelSnapshot, DomainError> {
        let now_ms = self.clock.now_ms();
        let clean_symbol = symbol.trim().to_uppercase();
        if !self.cfg.enabled {
            return Ok(MarketIntelSnapshot {
                symbol: clean_symbol,
                fetched_at_ms: now_ms,
                ..MarketIntelSnapshot::default()
            });
        }

        let mut snapshot = MarketIntelSnapshot {
            symbol: clean_symbol.clone(),
            fetched_at_ms: now_ms,
            ..MarketIntelSnapshot::default()
        };

        // 1. Bloomberg Feed (Public RSS or Paid API with BLOOMBERG_API_KEY)
        if self.cfg.enable_bloomberg && !self.cfg.bloomberg_feed_url.trim().is_empty() {
            let mode_tag = if self.bloomberg_api_key.is_some() {
                "Bloomberg (API Key)"
            } else {
                "Bloomberg (Public RSS)"
            };
            match self
                .fetch_text_with_optional_key(
                    &self.cfg.bloomberg_feed_url,
                    self.bloomberg_api_key.as_deref(),
                )
                .await
            {
                Ok(raw) => {
                    let headlines = parse_bloomberg_rss_items(&raw, 5);
                    if !headlines.is_empty() {
                        let avg = headlines.iter().map(|h| h.sentiment_score).sum::<f64>()
                            / (headlines.len() as f64);
                        snapshot.bloomberg_sentiment = avg.clamp(-1.0, 1.0);
                        snapshot.bloomberg_headlines = headlines;
                        snapshot.active_sources.push(mode_tag.to_string());
                    }
                }
                Err(_) => {
                    snapshot
                        .active_sources
                        .push(format!("{} [Fallback]", mode_tag));
                }
            }
        }

        // 2. PasarDana Feed (Public Endpoint or Paid API with PASARDANA_API_KEY)
        if self.cfg.enable_pasar_dana && !self.cfg.pasar_dana_url.trim().is_empty() {
            let mode_tag = if self.pasar_dana_api_key.is_some() {
                "PasarDana (API Key)"
            } else {
                "PasarDana (Public)"
            };
            match self
                .fetch_text_with_optional_key(
                    &self.cfg.pasar_dana_url,
                    self.pasar_dana_api_key.as_deref(),
                )
                .await
            {
                Ok(raw) => {
                    let items = parse_pasardana_json(&raw, 5);
                    if !items.is_empty() {
                        let avg = items.iter().map(|h| h.sentiment_score).sum::<f64>()
                            / (items.len() as f64);
                        snapshot.pasar_dana_sentiment = avg.clamp(-1.0, 1.0);
                        snapshot.pasar_dana_items = items;
                        snapshot.active_sources.push(mode_tag.to_string());
                    }
                }
                Err(_) => {
                    snapshot
                        .active_sources
                        .push(format!("{} [Fallback]", mode_tag));
                }
            }
        }

        // 3. Fintech Quote & Fundamentals (Public Yahoo/Fintech or Paid API with FINTECH_API_KEY)
        if self.cfg.enable_fintech && !self.cfg.fintech_quote_url.trim().is_empty() {
            let mode_tag = if self.fintech_api_key.is_some() {
                "Fintech (API Key)"
            } else {
                "Fintech (Public Quote)"
            };
            let url = self.build_fintech_symbol_url(&clean_symbol, "1d", 30);
            match self
                .fetch_text_with_optional_key(&url, self.fintech_api_key.as_deref())
                .await
            {
                Ok(raw) => {
                    if let Ok(json_val) = serde_json::from_str::<Value>(&raw) {
                        if let Ok((candles, mut fund)) = parse_fintech_chart_candles(&json_val) {
                            if fund.pe_ratio.is_none() && fund.roe_pct.is_none() {
                                let (_, fallback_fund) = synthesize_fallback_candles_and_fundamentals(
                                    &clean_symbol,
                                    30,
                                    now_ms,
                                );
                                fund = fallback_fund;
                            }
                            if let (Some(first), Some(last)) = (candles.first(), candles.last()) {
                                if first.close > 0.0 {
                                    let chg = (last.close - first.close) / first.close;
                                    snapshot.fintech_sentiment = (chg * 8.0).clamp(-1.0, 1.0);
                                }
                            }
                            snapshot.fintech_fundamentals = fund;
                            snapshot.active_sources.push(mode_tag.to_string());
                        }
                    }
                }
                Err(_) => {
                    let (_, fallback_fund) =
                        synthesize_fallback_candles_and_fundamentals(&clean_symbol, 30, now_ms);
                    snapshot.fintech_fundamentals = fallback_fund;
                    snapshot.fintech_sentiment = 0.25;
                    snapshot
                        .active_sources
                        .push(format!("{} [Fallback]", mode_tag));
                }
            }
        }

        Ok(snapshot)
    }

    async fn fetch_stock_candles(
        &self,
        symbol: &str,
        interval: &str,
        limit: usize,
    ) -> Result<Vec<Candle>, DomainError> {
        let now_ms = self.clock.now_ms();
        let clean_symbol = symbol.trim().to_uppercase();
        if self.cfg.enabled && self.cfg.enable_fintech && !self.cfg.fintech_quote_url.trim().is_empty()
        {
            let url = self.build_fintech_symbol_url(&clean_symbol, interval, limit);
            if let Ok(raw) = self
                .fetch_text_with_optional_key(&url, self.fintech_api_key.as_deref())
                .await
            {
                if let Ok(json_val) = serde_json::from_str::<Value>(&raw) {
                    if let Ok((candles, _)) = parse_fintech_chart_candles(&json_val) {
                        if candles.len() >= 15 {
                            return Ok(candles);
                        }
                    }
                }
            }
        }

        let (fallback_candles, _) =
            synthesize_fallback_candles_and_fundamentals(&clean_symbol, limit, now_ms);
        Ok(fallback_candles)
    }
}

/// Formats a concise multi-source summary string to be injected into LLM prompts.
pub fn format_market_intel_for_ai(intel: &MarketIntelSnapshot) -> String {
    if intel.active_sources.is_empty()
        && intel.bloomberg_headlines.is_empty()
        && intel.pasar_dana_items.is_empty()
    {
        return "(Market Intel eksternal belum dimuat)".to_string();
    }

    let bbg_top = intel
        .bloomberg_headlines
        .iter()
        .take(2)
        .map(|h| format!("{} ({:+.2})", h.title, h.sentiment_score))
        .collect::<Vec<_>>()
        .join(" | ");
    let pd_top = intel
        .pasar_dana_items
        .iter()
        .take(2)
        .map(|h| format!("{} ({:+.2})", h.title, h.sentiment_score))
        .collect::<Vec<_>>()
        .join(" | ");
    let f = &intel.fintech_fundamentals;

    format!(
        "Sources={:?} | Bloomberg(sent={:+.2}): [{}] | PasarDana(sent={:+.2}): [{}] | Fintech Fundamentals: PER={:?}, PBV={:?}, ROE={:?}%, DER={:?}, DivYield={:?}%, EPS_YoY={:?}%",
        intel.active_sources,
        intel.bloomberg_sentiment,
        if bbg_top.is_empty() { "N/A" } else { &bbg_top },
        intel.pasar_dana_sentiment,
        if pd_top.is_empty() { "N/A" } else { &pd_top },
        f.pe_ratio,
        f.pbv_ratio,
        f.roe_pct,
        f.debt_to_equity,
        f.dividend_yield_pct,
        f.eps_growth_yoy_pct,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct DummyClock;
    impl ClockPort for DummyClock {
        fn now_ms(&self) -> i64 {
            1_700_000_000_000
        }
    }

    #[test]
    fn should_analyze_headline_sentiment_for_english_and_indonesian() {
        let bull_en = analyze_headline_sentiment("Asian Stocks Rally on Strong Profit Growth and Inflow");
        assert!(bull_en > 0.5);

        let bull_id = analyze_headline_sentiment("Laba Bersih Bank Naik Rekor, Asing Akumulasi Saham");
        assert!(bull_id > 0.5);

        let bear = analyze_headline_sentiment("Market Plunge on Heavy Outflow and Default Risk, Saham Anjlok Rugi");
        assert!(bear < -0.5);
    }

    #[test]
    fn should_parse_bloomberg_rss_xml_and_json_formats() {
        let sample_rss = r#"
            <?xml version="1.0" encoding="UTF-8"?>
            <rss version="2.0">
              <channel>
                <item>
                  <title><![CDATA[Emerging Markets Surge as Tech Earnings Beat Forecasts]]></title>
                  <pubDate>Thu, 26 Nov 2026 10:00:00 GMT</pubDate>
                </item>
                <item>
                  <title>Oil Prices Drop Amid Weak Demand</title>
                  <pubDate>Thu, 26 Nov 2026 09:00:00 GMT</pubDate>
                </item>
              </channel>
            </rss>
        "#;
        let items = parse_bloomberg_rss_items(sample_rss, 5);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].source, "Bloomberg");
        assert!(items[0].sentiment_score > 0.0);
        assert!(items[1].sentiment_score < 0.0);

        let sample_json = r#"{"items":[{"title":"Stocks Rally to Record High","sentiment":0.85}]}"#;
        let json_items = parse_bloomberg_rss_items(sample_json, 5);
        assert_eq!(json_items.len(), 1);
        assert!((json_items[0].sentiment_score - 0.85).abs() < 1e-6);
    }

    #[test]
    fn should_parse_pasardana_json_array_and_summary() {
        let arr_json = r#"[
            {"title":"Reksa Dana Saham Menguat Didukung Laba Perbankan","date":"2026-11-26"},
            {"title":"Koreksi Tipis Obligasi Korporasi","sentiment_score":-0.3}
        ]"#;
        let parsed = parse_pasardana_json(arr_json, 5);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].source, "PasarDana");
        assert!(parsed[0].sentiment_score > 0.0);
        assert!((parsed[1].sentiment_score + 0.3).abs() < 1e-6);

        let summary_json = r#"{"ihsg_change_pct": 1.2}"#;
        let summary_parsed = parse_pasardana_json(summary_json, 5);
        assert_eq!(summary_parsed.len(), 1);
        assert!(summary_parsed[0].sentiment_score > 0.5);
    }

    #[test]
    fn should_parse_fintech_chart_candles_and_fundamentals() {
        let payload = json!({
            "chart": {
                "result": [{
                    "meta": {
                        "trailingPE": 14.2,
                        "priceToBook": 1.85,
                        "returnOnEquity": 0.195,
                        "debtToEquity": 0.55,
                        "dividendYield": 0.042,
                        "earningsGrowth": 0.12
                    },
                    "timestamp": [1700000000, 1700000300, 1700000600],
                    "indicators": {
                        "quote": [{
                            "open": [9500.0, 9550.0, 9600.0],
                            "high": [9575.0, 9625.0, 9700.0],
                            "low": [9475.0, 9525.0, 9580.0],
                            "close": [9550.0, 9600.0, 9675.0],
                            "volume": [12000.0, 15000.0, 18000.0]
                        }]
                    }
                }]
            }
        });

        let (candles, fund) = parse_fintech_chart_candles(&payload).unwrap();
        assert_eq!(candles.len(), 3);
        assert!((candles[2].close - 9675.0).abs() < 1e-6);
        assert!((fund.pe_ratio.unwrap() - 14.2).abs() < 1e-6);
        assert!((fund.roe_pct.unwrap() - 19.5).abs() < 1e-6);
        assert!((fund.dividend_yield_pct.unwrap() - 4.2).abs() < 1e-6);
    }

    #[tokio::test]
    async fn should_handle_disabled_market_intel_and_fallback_candles() {
        let mut cfg = MarketIntelConfig::default();
        cfg.enabled = false;
        let adapter = HttpMarketIntelAdapter::new(cfg, None, None, None, DummyClock);
        let snap = adapter.fetch_market_intel("BBCA.JK").await.unwrap();
        assert_eq!(snap.symbol, "BBCA.JK");
        assert!(snap.active_sources.is_empty());

        let candles = adapter.fetch_stock_candles("BBCA.JK", "1d", 40).await.unwrap();
        assert_eq!(candles.len(), 40);
        assert!(candles.last().unwrap().close > 9_000.0);

        // Test format_market_intel_for_ai & fallback with paid API key tags when endpoint unreachable
        let mut active_cfg = MarketIntelConfig::default();
        active_cfg.bloomberg_feed_url = "http://127.0.0.1:9/bloomberg".to_string();
        active_cfg.pasar_dana_url = "http://127.0.0.1:9/pasardana".to_string();
        active_cfg.fintech_quote_url = "http://127.0.0.1:9/fintech".to_string();
        let paid_adapter = HttpMarketIntelAdapter::new(
            active_cfg,
            Some("bbg-key".to_string()),
            Some("pd-key".to_string()),
            Some("ft-key".to_string()),
            DummyClock,
        );
        let fallback_snap = paid_adapter.fetch_market_intel("NVDA").await.unwrap();
        assert_eq!(fallback_snap.active_sources.len(), 3);
        assert!(fallback_snap.active_sources[0].contains("Bloomberg (API Key)"));
        let summary_str = format_market_intel_for_ai(&fallback_snap);
        assert!(summary_str.contains("Bloomberg"));
        assert!(summary_str.contains("Fintech Fundamentals"));
    }
}
