//! Common types for the HFT system.

use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize)]
pub struct JsonRpcRequest {
    pub jsonrpc: &'static str,
    pub id: u64,
    pub method: &'static str,
    pub params: Vec<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
pub struct JsonRpcResponse {
    #[allow(dead_code)]
    pub jsonrpc: String,
    pub id: Option<u64>,
    pub result: Option<serde_json::Value>,
    pub params: Option<SubscriptionParams>,
}

#[derive(Debug, Deserialize)]
pub struct SubscriptionParams {
    pub result: serde_json::Value,
    #[allow(dead_code)]
    pub subscription: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Transaction {
    pub hash: String,
    pub from: String,
    pub to: Option<String>,
    pub value: String,
    pub input: String,
    pub gas: String,
    pub gas_price: Option<String>,
    pub max_fee_per_gas: Option<String>,
    pub max_priority_fee_per_gas: Option<String>,
    pub nonce: String,
    #[serde(rename = "type")]
    pub tx_type: Option<String>,
    pub transaction_index: Option<String>,
}

impl Transaction {
    /// Parse value from hex string to u128 (wei).
    pub fn value_wei(&self) -> u128 {
        u128::from_str_radix(self.value.trim_start_matches("0x"), 16).unwrap_or(0)
    }

    /// Check if this is a contract call (has input data).
    pub fn is_contract_call(&self) -> bool {
        self.input.len() > 2 // More than just "0x"
    }

    /// Get the function selector (first 4 bytes of input).
    pub fn selector(&self) -> Option<&str> {
        if self.input.len() >= 10 {
            Some(&self.input[..10])
        } else {
            None
        }
    }

    /// Short hash for logging.
    pub fn hash_short(&self) -> &str {
        if self.hash.len() >= 10 {
            &self.hash[..10]
        } else {
            &self.hash
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlockHeader {
    pub number: String,
    pub hash: String,
    pub timestamp: String,
    #[serde(default)]
    pub transactions: Vec<serde_json::Value>,
}

impl BlockHeader {
    /// Parse block number from hex string.
    pub fn block_number(&self) -> i64 {
        i64::from_str_radix(self.number.trim_start_matches("0x"), 16).unwrap_or(0)
    }

    /// Parse timestamp from hex string (returns milliseconds).
    pub fn timestamp_ms(&self) -> i64 {
        i64::from_str_radix(self.timestamp.trim_start_matches("0x"), 16).unwrap_or(0) * 1000
    }

    /// Get short hash prefix for logging.
    pub fn hash_short(&self) -> &str {
        if self.hash.len() >= 10 {
            &self.hash[..10]
        } else {
            &self.hash
        }
    }

    /// Parse transactions from raw JSON values.
    pub fn parse_transactions(&self) -> Vec<Transaction> {
        self.transactions
            .iter()
            .filter_map(|v| serde_json::from_value(v.clone()).ok())
            .collect()
    }
}
