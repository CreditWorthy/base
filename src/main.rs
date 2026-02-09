use base_hft::{FlashblockClient, RpcClient};
use eyre::Result;
use tracing_subscriber::EnvFilter;

const WS_URL: &str = "wss://cold-fragrant-voice.base-mainnet.quiknode.pro/f5d4ab65f6c40576420645825e04128f30298330/";
const RPC_URL: &str = "https://cold-fragrant-voice.base-mainnet.quiknode.pro/f5d4ab65f6c40576420645825e04128f30298330/";

/// Minimum ETH value to trigger market cap lookup.
const MIN_ETH: f64 = 1.5;

/// Maximum market cap to log (filter out large caps).
const MAX_MCAP: f64 = 100_000.0;

/// Discord webhook URLs for notifications.
const WEBHOOK_URL_1: &str = "https://discord.com/api/webhooks/1469762577746886960/gADoWru68p0NY1bAiIbWTFFDAPtYfqJNAb1eoXbglRaBC55maIaOANyfvmUGV873ZuKG";
const WEBHOOK_URL_2: &str = "https://discord.com/api/webhooks/1469855225568563253/K46S4eLj8CeoZU9qicSbzwxINLLScPGnxw1NswLsHGbUpehRwK1CghIFcIyyUs1Bm5Kj";

#[tokio::main]
async fn main() -> Result<()> {
    dotenvy::dotenv().ok();
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::from_default_env()
                .add_directive("base_hft=info".parse()?)
        )
        .init();

    let rpc = RpcClient::new(RPC_URL);

    // Scan ALL transactions for Clanker swaps, filter by min ETH and max mcap
    let client = FlashblockClient::new(WS_URL)
        .with_rpc(rpc)
        .with_min_eth(MIN_ETH)
        .with_max_mcap(MAX_MCAP)
        .with_webhook(WEBHOOK_URL_1)
        .with_webhook(WEBHOOK_URL_2);

    client.run().await
}
