//! Exit-depth maths.
//!
//! Model: every pool is treated as a constant-product (x*y=k) pool holding
//! half its USD reserve on each side. Selling a token worth `v` USD at the spot
//! price into a pool whose token side is worth `b` USD returns
//! `b * v / (b + v)`, so the loss against the spot price is `v / (b + v)`.
//!
//! When a sell is split across several pools at the same spot price, the best
//! split is in proportion to each pool's depth, and the whole set behaves like
//! one pool with `b = sum(b_i)`. That makes the multi-pool maths exact for
//! constant-product pools.
//!
//! Concentrated-liquidity pools (Orca Whirlpools, Raydium CLMM, Meteora DLMM)
//! do not follow this curve, so for them the figures are an estimate. The app
//! always labels them that way.

use serde::Serialize;

/// Pools below this USD reserve are ignored: they are dust and their prices
/// are usually stale.
pub const MIN_POOL_RESERVE_USD: f64 = 100.0;

/// A pool counts only if it traded in the last 24h. Dead pools keep a stale
/// price, so their USD reserve can be wildly wrong ("ghost liquidity"): one
/// dead BONK pool reported $25M with zero volume. Nobody can sell into it.
pub fn is_live(p: &Pool) -> bool {
    p.reserve_usd >= MIN_POOL_RESERVE_USD && p.volume_24h_usd > 0.0
}

#[derive(Debug, Clone, Serialize)]
pub struct Pool {
    pub name: String,
    pub address: String,
    pub dex: String,
    pub reserve_usd: f64,
    pub volume_24h_usd: f64,
}

impl Pool {
    /// USD value of the token side of the pool (half the reserve).
    pub fn token_side_usd(&self) -> f64 {
        self.reserve_usd / 2.0
    }
}

/// Sum of the token sides of every pool worth counting.
pub fn total_token_side_usd(pools: &[Pool]) -> f64 {
    pools
        .iter()
        .filter(|p| is_live(p))
        .map(Pool::token_side_usd)
        .sum()
}

/// Largest sell, in USD at spot price, that loses at most `slippage`
/// (0.05 = 5%) against the spot price.
pub fn max_sell_usd(pools: &[Pool], slippage: f64) -> f64 {
    assert!((0.0..1.0).contains(&slippage), "slippage must be in [0, 1)");
    total_token_side_usd(pools) * slippage / (1.0 - slippage)
}

/// Fraction lost against the spot price when selling `amount_usd` worth.
pub fn sell_loss(pools: &[Pool], amount_usd: f64) -> f64 {
    let b = total_token_side_usd(pools);
    if amount_usd <= 0.0 {
        return 0.0;
    }
    if b <= 0.0 {
        return 1.0;
    }
    amount_usd / (b + amount_usd)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    /// Loses under 1%.
    Safe,
    /// Loses 1% to 5%.
    Caution,
    /// Loses 5% to 15%.
    Risky,
    /// Loses 15% or more, or there is no usable liquidity.
    Trapped,
}

impl Verdict {
    pub fn from_loss(loss: f64) -> Self {
        match loss {
            l if l < 0.01 => Verdict::Safe,
            l if l < 0.05 => Verdict::Caution,
            l if l < 0.15 => Verdict::Risky,
            _ => Verdict::Trapped,
        }
    }

    pub fn explain(self) -> &'static str {
        match self {
            Verdict::Safe => "You can exit this position with under 1% lost to slippage.",
            Verdict::Caution => "Exiting in one go costs 1-5%. Consider splitting the sell.",
            Verdict::Risky => "Exiting in one go costs 5-15%. The chart price overstates what you can get.",
            Verdict::Trapped => "There is not enough liquidity: selling this amount loses 15% or more.",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pool(reserve: f64) -> Pool {
        Pool {
            name: "T / SOL".into(),
            address: "x".into(),
            dex: "raydium".into(),
            reserve_usd: reserve,
            volume_24h_usd: 1.0,
        }
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9 * b.abs().max(1.0)
    }

    #[test]
    fn matches_constant_product_swap() {
        // $20k reserve -> $10k on each side. Swap $1k of token in:
        // out = 10000 * 1000 / 11000 = 909.09, loss = 1 - 0.90909 = 1/11.
        let p = [pool(20_000.0)];
        assert!(close(sell_loss(&p, 1_000.0), 1.0 / 11.0));
    }

    #[test]
    fn max_sell_is_inverse_of_loss() {
        let p = [pool(50_000.0), pool(8_000.0)];
        for s in [0.01, 0.05, 0.10] {
            let v = max_sell_usd(&p, s);
            assert!(close(sell_loss(&p, v), s));
        }
    }

    #[test]
    fn splitting_across_pools_equals_one_big_pool() {
        let split = [pool(30_000.0), pool(10_000.0)];
        let single = [pool(40_000.0)];
        assert!(close(sell_loss(&split, 2_500.0), sell_loss(&single, 2_500.0)));
    }

    #[test]
    fn dust_pools_are_ignored() {
        let p = [pool(50.0)];
        assert_eq!(max_sell_usd(&p, 0.05), 0.0);
        assert_eq!(sell_loss(&p, 10.0), 1.0);
        assert_eq!(Verdict::from_loss(sell_loss(&p, 10.0)), Verdict::Trapped);
    }

    #[test]
    fn ghost_pools_are_ignored() {
        let mut ghost = pool(25_000_000.0);
        ghost.volume_24h_usd = 0.0;
        let p = [pool(20_000.0), ghost];
        assert!(close(sell_loss(&p, 1_000.0), 1.0 / 11.0));
    }

    #[test]
    fn verdict_bands() {
        assert_eq!(Verdict::from_loss(0.005), Verdict::Safe);
        assert_eq!(Verdict::from_loss(0.03), Verdict::Caution);
        assert_eq!(Verdict::from_loss(0.10), Verdict::Risky);
        assert_eq!(Verdict::from_loss(0.40), Verdict::Trapped);
    }
}
