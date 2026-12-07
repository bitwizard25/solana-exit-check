mod coingecko;
mod depth;

use anyhow::Result;
use axum::{
    Json, Router,
    extract::{Query, State},
    http::StatusCode,
    response::{Html, IntoResponse},
    routing::get,
};
use clap::{Parser, Subcommand};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

use coingecko::{Client, TokenInfo};
use depth::{Pool, Verdict};

const CLMM_DEXES: &[&str] = &["orca", "raydium-clmm", "meteora", "meteora-dlmm"];

#[derive(Parser)]
#[command(about = "How much of a Solana token can you actually sell?")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Check one token from the terminal.
    Check {
        /// Token mint address.
        token: String,
        /// Position size in USD at the current price.
        #[arg(long, default_value_t = 1000.0)]
        usd: f64,
    },
    /// Run the web app.
    Serve {
        /// Port to listen on. Hosting platforms set PORT; that wins if present.
        #[arg(long, env = "PORT", default_value_t = 8080)]
        port: u16,
    },
}

#[derive(Serialize)]
struct Report {
    token: TokenInfo,
    position_usd: f64,
    loss_pct: f64,
    receive_usd: f64,
    verdict: Verdict,
    verdict_text: &'static str,
    max_sell_1pct_usd: f64,
    max_sell_5pct_usd: f64,
    max_sell_10pct_usd: f64,
    total_liquidity_usd: f64,
    /// Market cap (or FDV) divided by liquidity: how many dollars of "value"
    /// sit on each dollar you could actually exit into.
    value_to_liquidity: Option<f64>,
    estimate_only: bool,
    /// Reserve sitting in pools with no trades in 24h; excluded from the maths.
    ghost_liquidity_usd: f64,
    pools: Vec<Pool>,
}

async fn build_report(client: &Client, token: &str, usd: f64) -> Result<Report> {
    let (info, mut pools) = tokio::try_join!(client.token(token), client.pools(token))?;
    let ghost_liquidity_usd: f64 = pools
        .iter()
        .filter(|p| p.reserve_usd >= depth::MIN_POOL_RESERVE_USD && !depth::is_live(p))
        .map(|p| p.reserve_usd)
        .sum();
    pools.retain(depth::is_live);
    pools.sort_by(|a, b| b.reserve_usd.total_cmp(&a.reserve_usd));

    let loss = depth::sell_loss(&pools, usd);
    let verdict = Verdict::from_loss(loss);
    let total: f64 = pools.iter().map(|p| p.reserve_usd).sum();
    let value = info.market_cap_usd.or(info.fdv_usd);
    let estimate_only = pools
        .iter()
        .any(|p| CLMM_DEXES.iter().any(|d| p.dex.starts_with(d)));

    Ok(Report {
        position_usd: usd,
        loss_pct: loss * 100.0,
        receive_usd: usd * (1.0 - loss),
        verdict,
        verdict_text: verdict.explain(),
        max_sell_1pct_usd: depth::max_sell_usd(&pools, 0.01),
        max_sell_5pct_usd: depth::max_sell_usd(&pools, 0.05),
        max_sell_10pct_usd: depth::max_sell_usd(&pools, 0.10),
        total_liquidity_usd: total,
        value_to_liquidity: value.filter(|_| total > 0.0).map(|v| v / total),
        estimate_only,
        ghost_liquidity_usd,
        token: info,
        pools,
    })
}

fn is_mint(s: &str) -> bool {
    (32..=44).contains(&s.len())
        && s.chars().all(|c| c.is_ascii_alphanumeric() && !"0OIl".contains(c))
}

#[derive(Deserialize)]
struct CheckQuery {
    token: String,
    usd: Option<f64>,
}

async fn api_check(
    State(client): State<Arc<Client>>,
    Query(q): Query<CheckQuery>,
) -> impl IntoResponse {
    let token = q.token.trim();
    let usd = q.usd.unwrap_or(1000.0);
    if !is_mint(token) {
        return (StatusCode::BAD_REQUEST, "Not a valid Solana mint address.").into_response();
    }
    if !(usd > 0.0 && usd < 1e12) {
        return (StatusCode::BAD_REQUEST, "Amount must be a positive number.").into_response();
    }
    match build_report(&client, token, usd).await {
        Ok(r) => Json(r).into_response(),
        Err(e) => (StatusCode::BAD_GATEWAY, e.to_string()).into_response(),
    }
}

fn money(v: f64) -> String {
    match v {
        v if v >= 1e9 => format!("${:.2}B", v / 1e9),
        v if v >= 1e6 => format!("${:.2}M", v / 1e6),
        v if v >= 1e3 => format!("${:.1}k", v / 1e3),
        v => format!("${v:.2}"),
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let client = Client::from_env()?;
    match cli.cmd {
        Cmd::Check { token, usd } => {
            anyhow::ensure!(is_mint(&token), "not a valid Solana mint address");
            let r = build_report(&client, &token, usd).await?;
            println!("{} ({})", r.token.name, r.token.symbol);
            println!("Selling {} -> you get ~{} ({:.2}% lost)", money(usd), money(r.receive_usd), r.loss_pct);
            println!("Verdict: {:?}. {}", r.verdict, r.verdict_text);
            println!("Max sell at 1% / 5% / 10% loss: {} / {} / {}",
                money(r.max_sell_1pct_usd), money(r.max_sell_5pct_usd), money(r.max_sell_10pct_usd));
            println!("Live liquidity across {} pools: {}", r.pools.len(), money(r.total_liquidity_usd));
            if r.ghost_liquidity_usd > 0.0 {
                println!("Ignored ghost liquidity (no trades in 24h): {}", money(r.ghost_liquidity_usd));
            }
            if let Some(x) = r.value_to_liquidity {
                println!("Market value per $1 of liquidity: {x:.1}x");
            }
            if r.estimate_only {
                println!("Note: includes concentrated-liquidity pools, so figures are estimates.");
            }
        }
        Cmd::Serve { port } => {
            let app = Router::new()
                .route("/", get(|| async { Html(include_str!("../static/index.html")) }))
                .route("/api/check", get(api_check))
                .with_state(Arc::new(client));
            let addr = format!("0.0.0.0:{port}");
            println!("Exit Check running on http://localhost:{port}");
            axum::serve(tokio::net::TcpListener::bind(&addr).await?, app).await?;
        }
    }
    Ok(())
}
