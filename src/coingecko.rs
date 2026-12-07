//! Minimal client for the CoinGecko onchain (GeckoTerminal) API.
//!
//! Key handling:
//! - `COINGECKO_API_KEY` set: sent as `x-cg-pro-api-key` to pro-api.coingecko.com
//!   (Analyst plan and above). Set `COINGECKO_PLAN=demo` to use a free Demo key
//!   against api.coingecko.com instead.
//! - Not set: requests go to pro-api.coingecko.com without a key header, for
//!   setups where a proxy adds the key.

use anyhow::{Context, Result, anyhow, bail};
use serde::Serialize;
use serde_json::Value;

use crate::depth::Pool;

const POOLS_PER_PAGE: usize = 20;
const MAX_POOL_PAGES: usize = 10;

pub struct Client {
    http: reqwest::Client,
    base: &'static str,
    key: Option<(&'static str, String)>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TokenInfo {
    pub address: String,
    pub name: String,
    pub symbol: String,
    pub price_usd: Option<f64>,
    pub fdv_usd: Option<f64>,
    pub market_cap_usd: Option<f64>,
}

impl Client {
    pub fn from_env() -> Result<Self> {
        let demo = std::env::var("COINGECKO_PLAN").is_ok_and(|p| p.eq_ignore_ascii_case("demo"));
        let (base, header) = if demo {
            ("https://api.coingecko.com/api/v3", "x-cg-demo-api-key")
        } else {
            ("https://pro-api.coingecko.com/api/v3", "x-cg-pro-api-key")
        };
        let key = std::env::var("COINGECKO_API_KEY")
            .ok()
            .filter(|k| !k.trim().is_empty())
            .map(|k| (header, k));
        let http = reqwest::Client::builder()
            .user_agent("exit-check/0.1")
            .timeout(std::time::Duration::from_secs(20))
            .build()?;
        Ok(Self { http, base, key })
    }

    async fn get(&self, path: &str) -> Result<Value> {
        let mut req = self.http.get(format!("{}{}", self.base, path));
        if let Some((h, k)) = &self.key {
            req = req.header(*h, k);
        }
        let resp = req.send().await.context("request to CoinGecko failed")?;
        let status = resp.status();
        let body: Value = resp.json().await.context("CoinGecko returned non-JSON")?;
        if !status.is_success() {
            let msg = body
                .pointer("/status/error_message")
                .or_else(|| body.pointer("/errors/0/title"))
                .and_then(Value::as_str)
                .unwrap_or("unknown error");
            bail!("CoinGecko returned HTTP {status}: {msg}");
        }
        Ok(body)
    }

    pub async fn token(&self, address: &str) -> Result<TokenInfo> {
        let v = self
            .get(&format!("/onchain/networks/solana/tokens/{address}"))
            .await?;
        let a = v
            .pointer("/data/attributes")
            .ok_or_else(|| anyhow!("token not found"))?;
        Ok(TokenInfo {
            address: address.to_string(),
            name: str_of(a, "name"),
            symbol: str_of(a, "symbol"),
            price_usd: num(a.get("price_usd")),
            fdv_usd: num(a.get("fdv_usd")),
            market_cap_usd: num(a.get("market_cap_usd")),
        })
    }

    /// Pools for the token. The API returns 20 per page and does not sort
    /// strictly by liquidity, so read pages until one comes back short.
    /// Capped at `MAX_POOL_PAGES` to bound API usage.
    pub async fn pools(&self, address: &str) -> Result<Vec<Pool>> {
        let mut out = Vec::new();
        for page in 1..=MAX_POOL_PAGES {
            let v = self
                .get(&format!(
                    "/onchain/networks/solana/tokens/{address}/pools?page={page}"
                ))
                .await?;
            let list = v
                .get("data")
                .and_then(Value::as_array)
                .ok_or_else(|| anyhow!("unexpected pools response"))?;
            out.extend(list.iter().filter_map(parse_pool));
            if list.len() < POOLS_PER_PAGE {
                break;
            }
        }
        Ok(out)
    }
}

fn parse_pool(p: &Value) -> Option<Pool> {
    let a = p.get("attributes")?;
    Some(Pool {
        name: str_of(a, "name"),
        address: str_of(a, "address"),
        dex: p
            .pointer("/relationships/dex/data/id")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string(),
        reserve_usd: num(a.get("reserve_in_usd"))?,
        volume_24h_usd: num(a.pointer("/volume_usd/h24")).unwrap_or(0.0),
    })
}

fn str_of(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

/// The API returns most numbers as strings.
fn num(v: Option<&Value>) -> Option<f64> {
    match v? {
        Value::String(s) => s.parse().ok(),
        Value::Number(n) => n.as_f64(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pool_shape() {
        // Shape follows the documented onchain pools response.
        let p: Value = serde_json::json!({
            "id": "solana_abc",
            "attributes": {
                "name": "FOO / SOL",
                "address": "abc",
                "reserve_in_usd": "12345.67",
                "volume_usd": { "h24": "890.1" }
            },
            "relationships": { "dex": { "data": { "id": "raydium", "type": "dex" } } }
        });
        let pool = parse_pool(&p).unwrap();
        assert_eq!(pool.dex, "raydium");
        assert!((pool.reserve_usd - 12345.67).abs() < 1e-6);
        assert!((pool.volume_24h_usd - 890.1).abs() < 1e-6);
    }

    #[test]
    fn pool_without_reserve_is_skipped() {
        let p: Value = serde_json::json!({ "attributes": { "name": "x", "reserve_in_usd": null } });
        assert!(parse_pool(&p).is_none());
    }
}
