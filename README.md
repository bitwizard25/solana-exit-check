# Exit Check

**The chart says your bag is worth $X. How much of that can you actually sell?**

Small Solana tokens often show a big market cap on top of a tiny pool. Holders find
out only when they try to sell and lose 30% to slippage. Exit Check answers the
question before you buy, or before you panic-sell:

- Paste a token mint and your position size.
- It pulls every pool for the token from the **CoinGecko onchain API**.
- It tells you what you'd actually receive, the biggest sell you can make at
  1% / 5% / 10% loss, and a plain verdict: **safe, caution, risky or trapped**.
- It shows how many dollars of "market value" sit on each dollar of real liquidity.

Built in Rust for the Long Tail hackathon (CoinGecko API x Superteam), Trading track.

## How the maths works

Each pool is treated as a constant-product (x*y=k) pool holding half its USD
reserve on each side. Selling `v` USD into a pool whose token side is worth `b`
loses `v / (b + v)` against spot. Splitting a sell across pools in proportion to
their depth makes the whole set act like one pool with `b = sum(b_i)`, so the
multi-pool result is exact for constant-product pools. Concentrated-liquidity
pools (Orca, Raydium CLMM, Meteora) follow a different curve, so when one is
present the app labels the figures as estimates. See `src/depth.rs`.

## Run it

```bash
export COINGECKO_API_KEY=your_key        # Analyst plan (pro-api.coingecko.com)
# export COINGECKO_PLAN=demo             # if you use a free Demo key instead
cargo run --release -- serve --port 8080 # web app on http://localhost:8080
cargo run --release -- check <MINT> --usd 1000   # terminal
cargo test
```

## API endpoints used

- `GET /onchain/networks/solana/tokens/{address}`: name, symbol, price, market cap
- `GET /onchain/networks/solana/tokens/{address}/pools`: pools, reserves, volume

Not financial advice.
