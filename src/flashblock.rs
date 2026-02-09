//! Flashblock client for Base chain.

use crate::filter::{SwapInfo, TxFilter};
use crate::rpc::RpcClient;
use crate::types::{BlockHeader, JsonRpcRequest, JsonRpcResponse, Transaction};
use eyre::Result;
use futures_util::{SinkExt, StreamExt};
use std::sync::Arc;
use tokio::sync::mpsc;
use tokio_tungstenite::{connect_async, tungstenite::Message};

/// Known Clanker contract addresses and selectors on Base.
pub mod clanker {
    /// Clanker v4 main deployer contract.
    pub const CLANKER_V4: &str = "0xE85A59c628F7d27878ACeB4bf3b35733630083a9";
    /// Clanker hook dynamic fee v2.
    pub const HOOK_DYNAMIC_FEE_V2: &str = "0xd60D6B218116cFd801E28F78d011a203D2b068Cc";
    /// Clanker sniper auction v2.
    pub const SNIPER_AUCTION_V2: &str = "0xebB25BB797D82CB78E1bc70406b13233c0854413";

    /// deployToken function selector.
    pub const DEPLOY_TOKEN_SELECTOR: &str = "0xdf40224a";

    /// Check if calldata is a deployToken call.
    pub fn is_deploy_token(input: &str) -> bool {
        input.starts_with(DEPLOY_TOKEN_SELECTOR)
    }

    /// Token deployment info extracted from calldata.
    #[derive(Debug, Clone)]
    pub struct TokenDeployInfo {
        /// Token admin/creator address.
        pub token_admin: String,
        /// Token name.
        pub name: String,
        /// Token symbol.
        pub symbol: String,
        /// Salt used for deterministic address.
        pub salt: String,
        /// Token image URL.
        pub image: String,
        /// Token metadata JSON.
        pub metadata: String,
        /// Deployment context JSON (interface, platform, messageId).
        pub context: String,
        /// Originating chain ID.
        pub chain_id: u64,
    }

    /// Decode hex string to bytes.
    fn hex_to_bytes(hex: &str) -> Vec<u8> {
        (0..hex.len())
            .step_by(2)
            .filter_map(|i| {
                if i + 2 <= hex.len() {
                    u8::from_str_radix(&hex[i..i + 2], 16).ok()
                } else {
                    None
                }
            })
            .collect()
    }

    /// Read uint256 from bytes at offset.
    fn read_u256(data: &[u8], offset: usize) -> Option<usize> {
        if offset + 32 > data.len() {
            return None;
        }
        // Read last 8 bytes as usize (sufficient for offsets)
        Some(u64::from_be_bytes(data[offset + 24..offset + 32].try_into().ok()?) as usize)
    }

    /// Read address from bytes at offset.
    fn read_address(data: &[u8], offset: usize) -> Option<String> {
        if offset + 32 > data.len() {
            return None;
        }
        let addr_bytes = &data[offset + 12..offset + 32];
        Some(format!("0x{}", addr_bytes.iter().map(|b| format!("{:02x}", b)).collect::<String>()))
    }

    /// Read dynamic string from bytes at absolute offset.
    fn read_string(data: &[u8], offset: usize) -> Option<String> {
        let len = read_u256(data, offset)?;
        if len > 10000 || offset + 32 + len > data.len() {
            return None;
        }
        String::from_utf8(data[offset + 32..offset + 32 + len].to_vec()).ok()
    }

    /// Read bytes32 as hex string.
    fn read_bytes32(data: &[u8], offset: usize) -> Option<String> {
        if offset + 32 > data.len() {
            return None;
        }
        Some(format!("0x{}", data[offset..offset + 32].iter().map(|b| format!("{:02x}", b)).collect::<String>()))
    }

    /// Extract token info from deployToken calldata.
    /// 
    /// ABI structure:
    /// - selector (4 bytes)
    /// - offset to DeploymentConfig tuple
    /// - DeploymentConfig contains: tokenConfig, poolConfig, lockerConfig, mevModuleConfig, extensionConfigs
    /// - tokenConfig contains: tokenAdmin, name, symbol, salt, image, metadata, context, originatingChainId
    pub fn parse_deploy_token(input: &str) -> Option<TokenDeployInfo> {
        if !is_deploy_token(input) {
            return None;
        }

        let hex_data = input.strip_prefix("0x").unwrap_or(input);
        if hex_data.len() < 10 {
            return None;
        }
        
        let data = hex_to_bytes(&hex_data[8..]); // Skip selector
        if data.len() < 512 {
            return None;
        }

        // Slot 0: offset to DeploymentConfig (dynamic tuple)
        let deployment_config_offset = read_u256(&data, 0)?;

        // Inside DeploymentConfig, slot 0: offset to tokenConfig (dynamic tuple)
        let token_config_rel = read_u256(&data, deployment_config_offset)?;
        let token_config_offset = deployment_config_offset + token_config_rel;

        // Inside tokenConfig:
        // Slot 0: tokenAdmin (address)
        // Slot 1: offset to name (string)
        // Slot 2: offset to symbol (string)
        // Slot 3: salt (bytes32)
        // Slot 4: offset to image (string)
        // Slot 5: offset to metadata (string)
        // Slot 6: offset to context (string)
        // Slot 7: originatingChainId (uint256)

        let token_admin = read_address(&data, token_config_offset)?;
        
        let name_rel = read_u256(&data, token_config_offset + 32)?;
        let name = read_string(&data, token_config_offset + name_rel)?;

        let symbol_rel = read_u256(&data, token_config_offset + 64)?;
        let symbol = read_string(&data, token_config_offset + symbol_rel)?;

        let salt = read_bytes32(&data, token_config_offset + 96)?;

        let image_rel = read_u256(&data, token_config_offset + 128)?;
        let image = read_string(&data, token_config_offset + image_rel).unwrap_or_default();

        let metadata_rel = read_u256(&data, token_config_offset + 160)?;
        let metadata = read_string(&data, token_config_offset + metadata_rel).unwrap_or_default();

        let context_rel = read_u256(&data, token_config_offset + 192)?;
        let context = read_string(&data, token_config_offset + context_rel).unwrap_or_default();

        let chain_id = read_u256(&data, token_config_offset + 224)? as u64;

        Some(TokenDeployInfo {
            token_admin,
            name,
            symbol,
            salt,
            image,
            metadata,
            context,
            chain_id,
        })
    }
}

/// Filtered transaction with swap info.
#[derive(Debug, Clone)]
pub struct FilteredTx {
    /// Original transaction.
    pub tx: Transaction,
    /// Swap info if detected.
    pub swap: Option<SwapInfo>,
    /// Market cap in USD if queried.
    pub mcap_usd: Option<f64>,
}

/// Flashblock client for streaming pending block updates.
pub struct FlashblockClient {
    ws_url: String,
    poll_interval_ms: u64,
    watch_contracts: Vec<String>,
    filter: Option<TxFilter>,
    tx_sender: Option<mpsc::Sender<FilteredTx>>,
    rpc: Option<Arc<RpcClient>>,
    max_mcap_usd: Option<f64>,
    min_eth: Option<f64>,
    webhook_urls: Vec<String>,
    seen_txs: std::sync::Mutex<std::collections::HashSet<String>>,
}

impl FlashblockClient {
    /// Create a new flashblock client.
    pub fn new(ws_url: &str) -> Self {
        Self {
            ws_url: ws_url.to_string(),
            poll_interval_ms: 200,
            watch_contracts: Vec::new(),
            filter: None,
            tx_sender: None,
            rpc: None,
            max_mcap_usd: None,
            min_eth: None,
            webhook_urls: Vec::new(),
            seen_txs: std::sync::Mutex::new(std::collections::HashSet::new()),
        }
    }

    /// Set minimum ETH value filter.
    pub fn with_min_eth(mut self, min_eth: f64) -> Self {
        self.min_eth = Some(min_eth);
        self
    }

    /// Add a Discord webhook URL for notifications.
    pub fn with_webhook(mut self, url: &str) -> Self {
        self.webhook_urls.push(url.to_string());
        self
    }

    /// Set a transaction filter.
    pub fn with_filter(mut self, filter: TxFilter) -> Self {
        self.filter = Some(filter);
        self
    }

    /// Set an RPC client for market cap queries.
    pub fn with_rpc(mut self, rpc: RpcClient) -> Self {
        self.rpc = Some(Arc::new(rpc));
        self
    }

    /// Set maximum market cap filter in USD.
    pub fn with_max_mcap(mut self, max_mcap_usd: f64) -> Self {
        self.max_mcap_usd = Some(max_mcap_usd);
        self
    }

    /// Create a channel for receiving filtered transactions.
    /// Returns the receiver end of the channel.
    pub fn tx_channel(mut self, buffer: usize) -> (Self, mpsc::Receiver<FilteredTx>) {
        let (tx, rx) = mpsc::channel(buffer);
        self.tx_sender = Some(tx);
        (self, rx)
    }

    /// Set the polling interval in milliseconds.
    pub fn with_poll_interval(mut self, ms: u64) -> Self {
        self.poll_interval_ms = ms;
        self
    }

    /// Add a contract address to watch (case-insensitive).
    pub fn watch_contract(mut self, address: &str) -> Self {
        self.watch_contracts.push(address.to_lowercase());
        self
    }

    /// Watch all known Clanker contracts.
    pub fn watch_clanker(self) -> Self {
        self.watch_contract(clanker::CLANKER_V4)
            .watch_contract(clanker::HOOK_DYNAMIC_FEE_V2)
            .watch_contract(clanker::SNIPER_AUCTION_V2)
    }

    /// Check if a transaction targets a watched contract.
    fn is_watched(&self, tx: &Transaction) -> bool {
        if self.watch_contracts.is_empty() {
            return true;
        }
        if let Some(to) = &tx.to {
            self.watch_contracts.iter().any(|c| c.eq_ignore_ascii_case(to))
        } else {
            false
        }
    }

    /// Process a transaction - check ALL txs for Clanker swaps.
    async fn process_transaction(&self, tx: &Transaction) {
        // Deduplicate - skip if we've already processed this tx
        {
            let mut seen = self.seen_txs.lock().unwrap();
            if seen.contains(&tx.hash) {
                return;
            }
            seen.insert(tx.hash.clone());
        }

        // Check if calldata contains Clanker Hook - this means it's a Clanker swap
        let has_clanker_hook = tx.input.to_lowercase().contains("b429d62f8f3bffb98cdb9569533ea23bf0ba28cc");
        
        if !has_clanker_hook {
            return;
        }

        // Try to decode swap info (token + amount)
        let swap = crate::filter::decode_universal_router_swap(&tx.input);
        
        if swap.is_none() {
            return;
        }
        let swap = swap.unwrap();
        let token_addr = &swap.token;

        // Get ETH amount: prefer decoded amount, fallback to tx.value
        let amount_wei = swap.amount_wei.unwrap_or_else(|| tx.value_wei());
        let value_eth = amount_wei as f64 / 1e18;

        // Filter by min ETH
        if let Some(min_eth) = self.min_eth {
            if value_eth < min_eth {
                return;
            }
        }

        // Fetch market cap from DexScreener
        let mut mcap: Option<f64> = None;
        if let Some(ref rpc) = self.rpc {
            match crate::rpc::dexscreener::get_market_cap(rpc.http_client(), token_addr).await {
                Ok(m) => mcap = m,
                Err(e) => tracing::debug!("DexScreener error: {}", e),
            }
        }

        // Filter by max mcap
        if let (Some(max_mcap), Some(m)) = (self.max_mcap_usd, mcap) {
            if m > max_mcap {
                return;
            }
        }

        let mcap_str = mcap.map(|m| format!("${:.0}", m)).unwrap_or_else(|| "?".to_string());

        tracing::info!(
            hash = %tx.hash,
            from = %tx.from,
            token = %token_addr,
            value_eth = format!("{:.4}", value_eth),
            mcap = %mcap_str,
            "CLANKER SWAP"
        );

        // Send Discord webhooks
        if let Some(ref rpc) = self.rpc {
            let alert = crate::rpc::discord::SwapAlert {
                tx_hash: &tx.hash,
                from: &tx.from,
                token: token_addr,
                value_eth,
                mcap,
            };
            
            for webhook_url in &self.webhook_urls {
                if let Err(e) = crate::rpc::discord::send_swap_alert(rpc.http_client(), webhook_url, &alert).await {
                    tracing::debug!("Webhook error: {}", e);
                }
            }
        }
    }

    /// Run the flashblock listener.
    ///
    /// # Errors
    ///
    /// Returns error if WebSocket connection fails.
    pub async fn run(&self) -> Result<()> {
        tracing::info!("Connecting to WebSocket");

        let (ws_stream, _) = connect_async(&self.ws_url).await?;
        tracing::info!("Connected");

        let (mut write, mut read) = ws_stream.split();

        let subscribe_msg = JsonRpcRequest {
            jsonrpc: "2.0",
            id: 1,
            method: "eth_subscribe",
            params: vec![serde_json::json!("newHeads")],
        };
        write
            .send(Message::Text(serde_json::to_string(&subscribe_msg)?))
            .await?;

        if let Some(msg) = read.next().await {
            let msg = msg?;
            if let Message::Text(text) = msg {
                let resp: JsonRpcResponse = serde_json::from_str(&text)?;
                if let Some(result) = resp.result {
                    tracing::info!(subscription_id = %result, "Subscribed to newHeads");
                }
            }
        }

        let mut request_id = 100u64;
        let mut last_pending_hash: Option<String> = None;
        let mut flashblock_count = 0u64;
        let mut confirmed_count = 0u64;

        let poll_interval =
            tokio::time::interval(std::time::Duration::from_millis(self.poll_interval_ms));
        tokio::pin!(poll_interval);

        loop {
            tokio::select! {
                _ = poll_interval.tick() => {
                    request_id += 1;
                    let req = JsonRpcRequest {
                        jsonrpc: "2.0",
                        id: request_id,
                        method: "eth_getBlockByNumber",
                        params: vec![serde_json::json!("pending"), serde_json::json!(true)],
                    };
                    if let Err(e) = write.send(Message::Text(serde_json::to_string(&req)?)).await {
                        tracing::error!(error = %e, "Failed to send request");
                        break;
                    }
                }

                msg = read.next() => {
                    let receive_time = chrono::Utc::now().timestamp_millis();
                    match msg {
                        Some(Ok(Message::Text(text))) => {
                            if let Ok(resp) = serde_json::from_str::<JsonRpcResponse>(&text) {
                                if let Some(id) = resp.id {
                                    if id >= 100 {
                                        if let Some(result) = resp.result {
                                            if let Ok(header) = serde_json::from_value::<BlockHeader>(result) {
                                                if last_pending_hash.as_ref().map(|h| h != &header.hash).unwrap_or(true) {
                                                    flashblock_count += 1;
                                                    let txs = header.parse_transactions();
                                                    tracing::info!(
                                                        block = header.block_number(),
                                                        hash = %header.hash_short(),
                                                        txs = txs.len(),
                                                        flashblock = flashblock_count,
                                                        "Flashblock"
                                                    );

                                                    // Process all transactions
                                                    for tx in &txs {
                                                        self.process_transaction(tx).await;
                                                    }

                                                    last_pending_hash = Some(header.hash);
                                                }
                                            }
                                        }
                                    }
                                }

                                if let Some(params) = resp.params {
                                    if let Ok(header) = serde_json::from_value::<BlockHeader>(params.result) {
                                        let latency = receive_time - header.timestamp_ms();
                                        confirmed_count += 1;
                                        tracing::info!(
                                            block = header.block_number(),
                                            hash = %header.hash_short(),
                                            latency_ms = latency,
                                            "Confirmed"
                                        );
                                        last_pending_hash = None;
                                    }
                                }
                            }
                        }
                        Some(Ok(Message::Ping(data))) => {
                            if let Err(e) = write.send(Message::Pong(data)).await {
                                tracing::error!(error = %e, "Failed to send pong");
                                break;
                            }
                        }
                        Some(Err(e)) => {
                            tracing::error!(error = %e, "WebSocket error");
                            break;
                        }
                        None => {
                            tracing::warn!("WebSocket closed");
                            break;
                        }
                        _ => {}
                    }
                }

                _ = tokio::signal::ctrl_c() => {
                    tracing::info!(
                        confirmed = confirmed_count,
                        flashblocks = flashblock_count,
                        "Shutting down"
                    );
                    break;
                }
            }
        }

        Ok(())
    }
}
