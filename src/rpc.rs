//! RPC client for Base chain queries.

use eyre::Result;
use serde::{Deserialize, Serialize};

/// Discord webhook notifications.
pub mod discord {
    use super::*;

    /// Swap alert data for Discord embed.
    pub struct SwapAlert<'a> {
        pub tx_hash: &'a str,
        pub from: &'a str,
        pub token: &'a str,
        pub value_eth: f64,
        pub mcap: Option<f64>,
    }

    /// Send a formatted embed to a Discord webhook.
    ///
    /// # Errors
    ///
    /// Returns error if webhook call fails.
    pub async fn send_swap_alert(client: &reqwest::Client, webhook_url: &str, alert: &SwapAlert<'_>) -> Result<()> {
        let mcap_str = alert.mcap
            .map(|m| format!("${:.0}", m))
            .unwrap_or_else(|| "Unknown".to_string());
        
        let short_token = if alert.token.len() > 10 {
            format!("{}...{}", &alert.token[..6], &alert.token[alert.token.len()-4..])
        } else {
            alert.token.to_string()
        };

        let payload = serde_json::json!({
            "embeds": [{
                "title": "🚨 Clanker Swap Detected",
                "color": 0x00FF00,
                "fields": [
                    {
                        "name": "💰 Value",
                        "value": format!("**{:.4} ETH**", alert.value_eth),
                        "inline": true
                    },
                    {
                        "name": "📊 Market Cap",
                        "value": mcap_str,
                        "inline": true
                    },
                    {
                        "name": "🪙 Token",
                        "value": format!("[{}](https://basescan.org/token/{})", short_token, alert.token),
                        "inline": false
                    },
                    {
                        "name": "👤 Buyer",
                        "value": format!("[{}...{}](https://basescan.org/address/{})", &alert.from[..6], &alert.from[alert.from.len()-4..], alert.from),
                        "inline": false
                    }
                ],
                "url": format!("https://basescan.org/tx/{}", alert.tx_hash),
                "footer": {
                    "text": "Base HFT Monitor"
                },
                "timestamp": chrono::Utc::now().to_rfc3339()
            }]
        });
        
        client
            .post(webhook_url)
            .json(&payload)
            .send()
            .await?;
        
        Ok(())
    }
}

/// DexScreener API for token market cap.
pub mod dexscreener {
    use super::*;

    const API_URL: &str = "https://api.dexscreener.com/token-pairs/v1/base";

    #[derive(Deserialize, Debug)]
    #[serde(rename_all = "camelCase")]
    struct TokenPair {
        market_cap: Option<f64>,
        fdv: Option<f64>,
    }

    /// Get market cap for a token from DexScreener.
    ///
    /// # Errors
    ///
    /// Returns error if API call fails.
    pub async fn get_market_cap(client: &reqwest::Client, token: &str) -> Result<Option<f64>> {
        let url = format!("{}/{}", API_URL, token);
        let resp = client.get(&url).send().await?;
        
        if !resp.status().is_success() {
            return Ok(None);
        }

        let pairs: Vec<TokenPair> = resp.json().await?;
        
        // Return mcap from first pair (usually the main pool)
        Ok(pairs.first().and_then(|p| p.market_cap.or(p.fdv)))
    }
}

/// Simple JSON-RPC client for Base chain.
pub struct RpcClient {
    url: String,
    client: reqwest::Client,
    request_id: std::sync::atomic::AtomicU64,
}

#[derive(Serialize)]
struct RpcRequest<'a> {
    jsonrpc: &'static str,
    id: u64,
    method: &'a str,
    params: serde_json::Value,
}

#[derive(Deserialize)]
struct RpcResponse {
    result: Option<serde_json::Value>,
    error: Option<RpcError>,
}

#[derive(Deserialize, Debug)]
struct RpcError {
    code: i64,
    message: String,
}

impl RpcClient {
    /// Create a new RPC client.
    pub fn new(url: &str) -> Self {
        Self {
            url: url.to_string(),
            client: reqwest::Client::new(),
            request_id: std::sync::atomic::AtomicU64::new(1),
        }
    }

    /// Get the HTTP client for external API calls.
    pub fn http_client(&self) -> &reqwest::Client {
        &self.client
    }

    /// Make an eth_call to a contract.
    ///
    /// # Errors
    ///
    /// Returns error if RPC call fails or returns an error.
    pub async fn eth_call(&self, to: &str, data: &str) -> Result<String> {
        let id = self.request_id.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        
        let params = serde_json::json!([
            {
                "to": to,
                "data": data
            },
            "latest"
        ]);

        let req = RpcRequest {
            jsonrpc: "2.0",
            id,
            method: "eth_call",
            params,
        };

        let resp = self.client
            .post(&self.url)
            .json(&req)
            .send()
            .await?
            .json::<RpcResponse>()
            .await?;

        if let Some(err) = resp.error {
            return Err(eyre::eyre!("RPC error {}: {}", err.code, err.message));
        }

        resp.result
            .and_then(|v| v.as_str().map(|s| s.to_string()))
            .ok_or_else(|| eyre::eyre!("No result from eth_call"))
    }

    /// Get current ETH price in USD from Chainlink oracle on Base.
    /// ETH/USD feed: 0x71041dddad3595F9CEd3DcCFBe3D1F4b0a16Bb70
    ///
    /// # Errors
    ///
    /// Returns error if RPC call fails.
    pub async fn get_eth_price_usd(&self) -> Result<f64> {
        const ETH_USD_FEED: &str = "0x71041dddad3595F9CEd3DcCFBe3D1F4b0a16Bb70";
        // latestRoundData() selector
        const LATEST_ROUND_DATA: &str = "0xfeaf968c";

        let result = self.eth_call(ETH_USD_FEED, LATEST_ROUND_DATA).await?;
        
        // Result is: (roundId, answer, startedAt, updatedAt, answeredInRound)
        // answer is at offset 32 bytes (after roundId), 8 decimals
        let hex = result.strip_prefix("0x").unwrap_or(&result);
        if hex.len() < 128 {
            return Err(eyre::eyre!("Invalid oracle response"));
        }
        
        // answer is bytes 32-64 (second 32-byte slot)
        let answer_hex = &hex[64..128];
        let answer = i128::from_str_radix(answer_hex, 16)?;
        
        // Chainlink ETH/USD has 8 decimals
        Ok(answer as f64 / 1e8)
    }
}

/// Uniswap V4 pool state query.
pub mod pool {
    use super::*;
    use crate::filter::{price_from_tick, CLANKER_TOTAL_SUPPLY};

    /// Pool Manager on Base.
    pub const POOL_MANAGER: &str = "0x498581ff718922c3f8e6a244956af099b2652b2b";

    /// Get the current tick for a pool.
    /// 
    /// PoolKey: (currency0, currency1, fee, tickSpacing, hooks)
    /// getSlot0(PoolId) returns (sqrtPriceX96, tick, protocolFee, lpFee)
    ///
    /// # Errors
    ///
    /// Returns error if RPC call fails or response is invalid.
    pub async fn get_pool_tick(
        rpc: &RpcClient,
        pool_id: &str,
    ) -> Result<i32> {
        // getSlot0(bytes32) selector = 0x3850c7bd... actually need to check
        // For V4, we use StateView: getSlot0(PoolId id)
        // Selector for getSlot0(bytes32): 0x3850c7bd
        let data = format!("0x3850c7bd{}", pool_id.strip_prefix("0x").unwrap_or(pool_id));
        
        let result = rpc.eth_call(POOL_MANAGER, &data).await?;
        let hex = result.strip_prefix("0x").unwrap_or(&result);
        
        if hex.len() < 128 {
            return Err(eyre::eyre!("Invalid slot0 response"));
        }
        
        // tick is second 32-byte slot (bytes 64-96), as int24
        let tick_hex = &hex[64..128];
        let tick_raw = i128::from_str_radix(tick_hex, 16)?;
        
        // Handle sign extension for negative ticks
        let tick = if tick_raw > 0x7fffff {
            (tick_raw as i32) - 0x1000000
        } else {
            tick_raw as i32
        };
        
        Ok(tick)
    }

    /// Calculate market cap in USD for a Clanker token.
    ///
    /// # Arguments
    ///
    /// * `tick` - Current pool tick
    /// * `token0_is_clanker` - True if token0 is the Clanker token
    /// * `eth_price_usd` - Current ETH price in USD
    pub fn calculate_mcap_usd(tick: i32, token0_is_clanker: bool, eth_price_usd: f64) -> f64 {
        let price_in_eth = price_from_tick(tick, token0_is_clanker);
        price_in_eth * CLANKER_TOTAL_SUPPLY * eth_price_usd
    }

    /// Market cap info for a token.
    #[derive(Debug, Clone)]
    pub struct McapInfo {
        /// Current tick.
        pub tick: i32,
        /// Price per token in ETH.
        pub price_eth: f64,
        /// Market cap in USD.
        pub mcap_usd: f64,
    }

    impl McapInfo {
        /// Create from tick and ETH price.
        pub fn from_tick(tick: i32, token0_is_clanker: bool, eth_price_usd: f64) -> Self {
            let price_eth = price_from_tick(tick, token0_is_clanker);
            let mcap_usd = price_eth * CLANKER_TOTAL_SUPPLY * eth_price_usd;
            Self {
                tick,
                price_eth,
                mcap_usd,
            }
        }
    }
}
