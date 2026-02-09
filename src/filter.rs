//! Transaction filter system for streaming and filtering transactions.

use alloy::primitives::{keccak256, Address, B256, U256};
use crate::types::Transaction;

/// Uniswap V4 Pool Manager on Base.
pub const UNISWAP_V4_POOL_MANAGER: &str = "0x498581ff718922c3f8e6a244956af099b2652b2b";

/// WETH address on Base.
pub const WETH: &str = "0x4200000000000000000000000000000000000006";

/// Uniswap Universal Router on Base.
pub const UNIVERSAL_ROUTER: &str = "0x6ff5693b99212da76ad316178a184ab56d299b43";

/// Known swap routers on Base.
pub mod routers {
    /// Clanker Swap Router (execute with slippage tuple).
    pub const CLANKER_ROUTER: &str = "0x49fb9c16b9b2a19452633573603c837673fd7e04";
    
    /// Routers we decode for Clanker tokens.
    pub const CLANKER_ROUTERS: &[&str] = &[
        CLANKER_ROUTER,
    ];
}

/// Swap event signature (Uniswap V4 Pool Manager).
/// Swap(bytes32 indexed id, address indexed sender, int128 amount0, int128 amount1, uint160 sqrtPriceX96, uint128 liquidity, int24 tick, uint24 fee)
pub const SWAP_EVENT_TOPIC: &str = "0x40e9cecb9f5f1f1c5b9c97dec2917b7ee92e57ba5563708daca94dd84ad7112f";

/// Common swap function selectors.
pub mod selectors {
    /// execute(bytes,bytes[],uint256) - Universal Router
    pub const EXECUTE: &str = "0x3593564c";
    /// swap(PoolKey,SwapParams,bytes) - Pool Manager
    pub const SWAP: &str = "0xf3cd914c";
}

/// Filter criteria for transactions.
#[derive(Debug, Clone, Default)]
pub struct TxFilter {
    /// Minimum ETH value in wei.
    pub min_value_wei: Option<u128>,
    /// Maximum ETH value in wei.
    pub max_value_wei: Option<u128>,
    /// Target contract addresses (to field).
    pub to_addresses: Vec<String>,
    /// Function selectors to match.
    pub selectors: Vec<String>,
}

impl TxFilter {
    /// Create a new empty filter.
    pub fn new() -> Self {
        Self::default()
    }

    /// Filter for minimum ETH value.
    pub fn min_eth(mut self, eth: f64) -> Self {
        self.min_value_wei = Some((eth * 1e18) as u128);
        self
    }

    /// Filter for specific contract addresses.
    pub fn to_contract(mut self, addr: &str) -> Self {
        self.to_addresses.push(addr.to_lowercase());
        self
    }

    /// Filter for Clanker swap routers.
    pub fn to_any_router(mut self) -> Self {
        for router in routers::CLANKER_ROUTERS {
            self.to_addresses.push(router.to_lowercase());
        }
        self
    }

    /// Filter for specific function selector.
    pub fn with_selector(mut self, selector: &str) -> Self {
        self.selectors.push(selector.to_lowercase());
        self
    }

    /// Check if transaction matches this filter.
    pub fn matches(&self, tx: &Transaction) -> bool {
        // Check min value
        if let Some(min_wei) = self.min_value_wei {
            let tx_value = tx.value_wei();
            if tx_value < min_wei {
                return false;
            }
        }

        // Check max value
        if let Some(max_wei) = self.max_value_wei {
            let tx_value = tx.value_wei();
            if tx_value > max_wei {
                return false;
            }
        }

        // Check to addresses
        if !self.to_addresses.is_empty() {
            let to_match = tx.to.as_ref().map(|t| t.to_lowercase());
            if !self.to_addresses.iter().any(|addr| Some(addr.clone()) == to_match) {
                return false;
            }
        }

        // Check selectors
        if !self.selectors.is_empty() {
            let input_lower = tx.input.to_lowercase();
            if !self.selectors.iter().any(|s| input_lower.starts_with(s)) {
                return false;
            }
        }

        true
    }
}

/// Detected swap information.
#[derive(Debug, Clone)]
pub struct SwapInfo {
    /// Transaction hash.
    pub tx_hash: String,
    /// Sender address.
    pub from: String,
    /// ETH value sent with transaction.
    pub value_wei: u128,
    /// Target contract.
    pub to: String,
    /// Token address being swapped (if decoded from path).
    pub token: Option<String>,
    /// Fee tier (if decoded from path).
    pub fee: Option<u32>,
}

impl SwapInfo {
    /// Extract swap info from Clanker Router transaction.
    pub fn from_tx(tx: &Transaction) -> Option<Self> {
        let to = tx.to.as_ref()?;
        let value = tx.value_wei();
        
        // Must have some value
        if value == 0 {
            return None;
        }

        // Only Clanker Router
        let to_lower = to.to_lowercase();
        if to_lower != routers::CLANKER_ROUTER.to_lowercase() {
            return None;
        }

        // Decode token from slippage.buyToken
        let (token, fee) = decode_clanker_router(&tx.input);
        
        // Skip if we couldn't extract a valid token
        if token.is_none() {
            return None;
        }

        Some(Self {
            tx_hash: tx.hash.clone(),
            from: tx.from.clone(),
            value_wei: value,
            to: to.clone(),
            token,
            fee,
        })
    }

    /// Value in ETH.
    pub fn value_eth(&self) -> f64 {
        self.value_wei as f64 / 1e18
    }
}

/// Decode token from Clanker swap router calldata.
/// 
/// Function: execute((address recipient, address buyToken, uint256 minAmountOut), bytes[], bytes32)
/// Selector: 0x1fff991f
/// Token is at offset 32 (second field in tuple, after recipient).
fn decode_clanker_router(input: &str) -> (Option<String>, Option<u32>) {
    let hex = input.strip_prefix("0x").unwrap_or(input).to_lowercase();
    
    // Selector (4 bytes) + recipient (32 bytes) + buyToken (32 bytes)
    // Token starts at byte 36, but address is right-padded in 32-byte slot
    // So actual address is at bytes 4 + 32 + 12 = 48 to 48 + 40 = 88
    if hex.len() < 136 { // 4 + 32 + 32 + padding = at least 68 bytes
        return (None, None);
    }
    
    // Skip selector (8 hex chars) + recipient (64 hex chars) + padding (24 hex chars)
    // Address is 40 hex chars
    let token_start = 8 + 64 + 24; // = 96
    let token_end = token_start + 40; // = 136
    
    if hex.len() >= token_end {
        let token_hex = &hex[token_start..token_end];
        
        // Validate it's not zero address
        if token_hex.chars().any(|c| c != '0') {
            return (Some(format!("0x{}", token_hex)), None);
        }
    }
    
    (None, None)
}

/// Decoded swap info from Universal Router calldata.
#[derive(Debug, Clone)]
pub struct DecodedSwap {
    /// Token address being swapped.
    pub token: String,
    /// Amount in wei (if decoded).
    pub amount_wei: Option<u128>,
}

/// Decode token and amount from Universal Router V4 swap calldata.
/// 
/// Searches for the Clanker Hook address in calldata, then extracts the token nearby.
/// Also tries to find the swap amount.
/// 
/// Clanker Hook: 0xb429d62f8f3bFFb98CdB9569533eA23bF0Ba28CC
pub fn decode_universal_router_swap(input: &str) -> Option<DecodedSwap> {
    let token = decode_universal_router_token(input)?;
    let amount = decode_swap_amount(input);
    
    Some(DecodedSwap {
        token,
        amount_wei: amount,
    })
}

/// Try to decode swap amount from calldata.
/// 
/// Scans calldata for 32-byte values that look like ETH amounts.
/// Returns the largest valid amount found (likely the swap amount).
fn decode_swap_amount(input: &str) -> Option<u128> {
    let hex = input.strip_prefix("0x").unwrap_or(input).to_lowercase();
    
    // Skip if too short
    if hex.len() < 64 {
        return None;
    }
    
    let mut best_amount: Option<u128> = None;
    
    // Scan through calldata in 64-char (32-byte) chunks
    for i in (0..hex.len().saturating_sub(64)).step_by(64) {
        let chunk = &hex[i..i + 64];
        
        // Try to parse as u128
        if let Ok(amount) = u128::from_str_radix(chunk, 16) {
            // Valid ETH amount: 0.01 ETH to 100 ETH
            let min_wei = 10_000_000_000_000_000u128;      // 0.01 ETH
            let max_wei = 100_000_000_000_000_000_000u128; // 100 ETH
            
            if amount >= min_wei && amount <= max_wei {
                // Take the largest valid amount (usually the swap amount)
                if best_amount.is_none() || amount > best_amount.unwrap() {
                    best_amount = Some(amount);
                }
            }
        }
    }
    
    best_amount
}

/// Decode token from Universal Router V4 swap calldata.
/// 
/// Searches for the Clanker Hook address in calldata, then extracts the token nearby.
/// Clanker Hook: 0xb429d62f8f3bFFb98CdB9569533eA23bF0Ba28CC
/// 
/// Pool key structure: (currency0, currency1, fee, tickSpacing, hooks)
/// - currency0: WETH (32 bytes)
/// - currency1: token (32 bytes) <- we want this
/// - fee: 32 bytes
/// - tickSpacing: 32 bytes  
/// - hooks: Clanker Hook (40 hex chars)
/// 
/// Token is 128 hex chars before the hook address.
pub fn decode_universal_router_token(input: &str) -> Option<String> {
    let hex = input.strip_prefix("0x").unwrap_or(input).to_lowercase();
    
    // Clanker Hook address (lowercase, no 0x)
    let clanker_hook = "b429d62f8f3bffb98cdb9569533ea23bf0ba28cc";
    // WETH address
    let weth = "4200000000000000000000000000000000000006";
    
    // Find Clanker Hook in calldata
    if let Some(hook_pos) = hex.find(clanker_hook) {
        // Token (currency1) is 128 hex chars before hook (fee + tickSpacing = 64 each)
        // But hook is padded to 32 bytes, so we look at position: hook_pos - 24 - 64 - 64 = hook_pos - 152
        // Actually: hook is right-aligned in 32-byte slot, so 24 zeros + 40 addr
        // Go back: 24 (hook padding) + 64 (tickSpacing) + 64 (fee) + 64 (currency1 slot) = 216
        // Token address is in last 40 chars of that slot, so: hook_pos - 24 - 64 - 64 - 64 + 24 = hook_pos - 128
        
        // The token is at hook_pos - 128 (skipping fee and tickSpacing slots)
        if hook_pos >= 192 {
            // currency1 slot ends at hook_pos - 24 (hook padding) - 64 (tickSpacing) - 64 (fee) = hook_pos - 152
            // currency1 address is last 40 chars of its 64-char slot
            let token_end = hook_pos - 24 - 64 - 64;  // End of fee slot = start of currency1 slot end
            let token_start = token_end.saturating_sub(40);
            
            if token_start < token_end && token_end <= hex.len() {
                let token_hex = &hex[token_start..token_end];
                
                // Validate: not WETH, not zero, looks like address
                if token_hex != weth 
                    && token_hex.chars().any(|c| c != '0')
                    && !token_hex.starts_with("0000000000000000")
                {
                    return Some(format!("0x{}", token_hex));
                }
            }
        }
        
        // Fallback: try different offset if first didn't work
        // Some encodings have hook at different position
        if hook_pos >= 128 {
            let token_end = hook_pos - 64 - 24;  // Just skip tickSpacing + hook padding
            let token_start = token_end - 40;
            
            if token_start < token_end && token_end <= hex.len() {
                let token_hex = &hex[token_start..token_end];
                
                if token_hex != weth 
                    && token_hex.chars().any(|c| c != '0')
                    && !token_hex.starts_with("0000000000000000")
                {
                    return Some(format!("0x{}", token_hex));
                }
            }
        }
    }
    
    None
}

/// Calculate market cap from price and supply.
/// 
/// For Clanker tokens:
/// - Total supply is typically 100 billion (100_000_000_000)
/// - Price is in ETH per token
/// - Returns market cap in USD (requires ETH price)
pub fn calc_market_cap_usd(token_price_eth: f64, total_supply: f64, eth_price_usd: f64) -> f64 {
    token_price_eth * total_supply * eth_price_usd
}

/// Estimate token price from Uniswap V4 tick.
/// 
/// For a tick, price = 1.0001^tick
/// This gives the price ratio between token0 and token1.
pub fn price_from_tick(tick: i32, token0_is_clanker: bool) -> f64 {
    let price = 1.0001_f64.powi(tick);
    if token0_is_clanker {
        price // price of token0 in terms of token1 (WETH)
    } else {
        1.0 / price // invert if WETH is token0
    }
}

/// Standard Clanker token supply (100 billion).
pub const CLANKER_TOTAL_SUPPLY: f64 = 100_000_000_000.0;

/// Clanker Hook address on Base (for pool ID calculation).
pub const CLANKER_HOOK: &str = "0xb429d62f8f3bFFb98CdB9569533eA23bF0Ba28CC";

/// Calculate Uniswap V4 pool ID from token, fee, and hook.
/// 
/// Pool ID = keccak256(abi.encode(currency0, currency1, fee, tickSpacing, hooks))
/// 
/// For Clanker pools:
/// - currency0/currency1: sorted addresses (WETH < token typically)
/// - tickSpacing: derived from fee (fee=100 -> tickSpacing=1)
/// - hooks: Clanker Hook address
pub fn calculate_pool_id(token: &str, fee: u32) -> Option<B256> {
    let weth: Address = WETH.parse().ok()?;
    let token_addr: Address = token.parse().ok()?;
    let hook: Address = CLANKER_HOOK.parse().ok()?;
    
    // Sort addresses (currency0 < currency1)
    let (currency0, currency1) = if weth < token_addr {
        (weth, token_addr)
    } else {
        (token_addr, weth)
    };
    
    // Tick spacing from fee tier
    // fee=100 (0.01%) -> tickSpacing=1
    // fee=500 (0.05%) -> tickSpacing=10
    // fee=3000 (0.30%) -> tickSpacing=60
    // fee=10000 (1.00%) -> tickSpacing=200
    let tick_spacing: i32 = match fee {
        100 => 1,
        500 => 10,
        3000 => 60,
        10000 => 200,
        _ => 1, // default to 1 for unknown fees
    };
    
    // ABI encode: (address, address, uint24, int24, address)
    // Each field is padded to 32 bytes
    let mut data = Vec::with_capacity(160);
    
    // currency0 (address padded to 32 bytes)
    data.extend_from_slice(&[0u8; 12]);
    data.extend_from_slice(currency0.as_slice());
    
    // currency1 (address padded to 32 bytes)
    data.extend_from_slice(&[0u8; 12]);
    data.extend_from_slice(currency1.as_slice());
    
    // fee (uint24 padded to 32 bytes)
    let fee_bytes = U256::from(fee).to_be_bytes::<32>();
    data.extend_from_slice(&fee_bytes);
    
    // tickSpacing (int24 padded to 32 bytes, sign extended)
    let tick_bytes = if tick_spacing >= 0 {
        U256::from(tick_spacing as u32).to_be_bytes::<32>()
    } else {
        // Sign extend negative values
        let mut bytes = [0xffu8; 32];
        let abs = (-tick_spacing) as u32;
        let neg = (!abs).wrapping_add(1);
        bytes[28..32].copy_from_slice(&neg.to_be_bytes());
        bytes
    };
    data.extend_from_slice(&tick_bytes);
    
    // hooks (address padded to 32 bytes)
    data.extend_from_slice(&[0u8; 12]);
    data.extend_from_slice(hook.as_slice());
    
    Some(keccak256(&data))
}
