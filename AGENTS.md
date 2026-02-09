# AGENTS.md - AI Agent Guidelines for Base HFT

**This document defines strict rules for AI agents working on this high-frequency trading codebase. Violations may result in financial loss or system compromise. Read and follow ALL rules.**

---

## 🚨 CRITICAL: HFT-SPECIFIC CONSTRAINTS

### Latency Requirements
- **Every microsecond matters.** Do not introduce unnecessary abstractions, allocations, or indirection in hot paths.
- **No heap allocations in execution paths.** Use stack allocation, pre-allocated buffers, or object pools.
- **No blocking I/O in async contexts.** Use `tokio::spawn_blocking` for any blocking operations.
- **Measure before and after.** Run `cargo bench` before and after any change to latency-critical code.

### Financial Safety
- **NEVER bypass risk checks.** All orders MUST pass through `RiskManager::validate_order()`.
- **NEVER hardcode private keys, API keys, or secrets.** All secrets load from environment variables only.
- **NEVER disable position limits or loss limits**, even for testing.
- **NEVER auto-approve transactions** without explicit user confirmation in production code.

---

## 🔒 SECURITY RULES (NON-NEGOTIABLE)

1. **No `unsafe` code.** The `#![forbid(unsafe_code)]` lint is set. Do not attempt to bypass it.

2. **No `.unwrap()` or `.expect()`.** Use proper error handling with `?` operator or `Result`/`Option` combinators.

3. **No `panic!()`, `todo!()`, or `unimplemented!()`.** These crash the trading system.

4. **Validate ALL external input.** This includes:
   - RPC responses
   - WebSocket messages
   - User configuration
   - On-chain data

5. **Never log sensitive data.** This includes:
   - Private keys
   - Transaction signatures before broadcast
   - Full order books (log summaries only)

6. **All cryptographic operations use audited libraries.** Only use `k256`, `sha3`, and primitives from `alloy`/`ethers`.

---

## 📁 PROJECT STRUCTURE RULES

```
src/
├── lib.rs          # DO NOT add business logic here
├── main.rs         # Binary entry only, minimal code
├── config/         # Configuration loading ONLY
├── engine/         # Order execution - LATENCY CRITICAL
├── network/        # Chain connectivity - LATENCY CRITICAL
├── risk/           # Risk management - NEVER BYPASS
├── strategy/       # Trading strategies
├── telemetry/      # Logging and metrics
└── types/          # Shared types ONLY
```

### Module Rules
- **`engine/`**: No external API calls. Orders flow in, execution results flow out.
- **`network/`**: Single responsibility - chain communication. No business logic.
- **`risk/`**: Stateless validation functions where possible. No side effects except logging.
- **`strategy/`**: Must implement the `Strategy` trait. No direct chain interaction.

---

## ✅ CODE QUALITY REQUIREMENTS

### Before Every Change
1. Run `cargo fmt --check`
2. Run `cargo clippy --all-targets --all-features -- -D warnings`
3. Run `cargo test`
4. For latency-critical code: Run `cargo bench`

### Mandatory Patterns
```rust
// ✅ CORRECT: Explicit error handling
let price = get_price().map_err(|e| Error::Network(e.into()))?;

// ❌ WRONG: Panics on error
let price = get_price().unwrap();

// ✅ CORRECT: Bounded retries with backoff
for attempt in 0..config.max_retries {
    match try_operation().await {
        Ok(result) => return Ok(result),
        Err(e) if attempt < config.max_retries - 1 => {
            tokio::time::sleep(backoff_duration(attempt)).await;
        }
        Err(e) => return Err(e),
    }
}

// ❌ WRONG: Infinite retry loop
loop {
    if let Ok(result) = try_operation().await {
        return result;
    }
}
```

### Numeric Precision
- **Use `rust_decimal::Decimal` for ALL financial calculations.** Never use `f32` or `f64` for money.
- **Use `String` for wei amounts** when interfacing with JSON/external systems.
- **Explicitly handle overflow.** Use `checked_add`, `checked_mul`, etc.

---

## 🔗 BASE CHAIN SPECIFIC RULES

### Network Configuration
- **Mainnet RPC**: `https://mainnet.base.org`
- **Mainnet WebSocket**: `wss://mainnet.base.org`
- **Chain ID**: `8453` (mainnet), `84532` (Sepolia testnet)

### Gas Management
- **Always use EIP-1559 transactions** (type 2).
- **Set reasonable `maxFeePerGas` limits.** Never exceed `config.max_gas_gwei`.
- **Include priority fee** for time-sensitive transactions.
- **Monitor gas prices** before submitting. Abort if above threshold.

### Transaction Safety
```rust
// ✅ CORRECT: Validate before broadcast
async fn submit_tx(&self, tx: Transaction) -> Result<TxHash> {
    // 1. Validate transaction
    self.validate_tx(&tx)?;
    
    // 2. Check gas price is acceptable
    let gas_price = self.provider.get_gas_price().await?;
    if gas_price > self.config.max_gas_gwei * GWEI {
        return Err(Error::GasTooHigh(gas_price));
    }
    
    // 3. Simulate transaction
    self.provider.simulate(&tx).await?;
    
    // 4. Broadcast
    self.provider.broadcast(tx).await
}
```

### MEV Protection
- **Be aware of MEV.** Transactions in the public mempool can be front-run.
- **Consider private mempools** (Flashbots Protect, MEV Blocker) for sensitive orders.
- **Use deadline parameters** on DEX swaps to limit MEV extraction.

---

## 🧪 TESTING REQUIREMENTS

### Test Categories
1. **Unit tests**: Every public function must have tests.
2. **Integration tests**: Test module interactions in `tests/`.
3. **Property tests**: Use `proptest` for numeric and edge case testing.
4. **Benchmarks**: All latency-critical paths in `benches/`.

### Test Rules
- **Never use real private keys in tests.** Use deterministic test keys.
- **Never hit mainnet in tests.** Use mocks or testnets.
- **Test error paths.** Every `Result` return should have failure tests.

### Running Tests
```bash
# All tests
cargo test

# With logging
RUST_LOG=debug cargo test -- --nocapture

# Specific test
cargo test test_name

# Benchmarks
cargo bench
```

---

## 📝 DOCUMENTATION REQUIREMENTS

1. **All public items must have doc comments.** The `missing_docs` lint is enabled.

2. **Document error conditions.** Use `# Errors` section in doc comments.

3. **Document panics.** If a function can panic (it shouldn't), document why.

4. **Keep docs updated.** Stale docs are worse than no docs.

### Doc Comment Template
```rust
/// Brief description of what this does.
///
/// Longer description if needed, explaining behavior,
/// assumptions, and usage patterns.
///
/// # Arguments
///
/// * `param` - Description of parameter
///
/// # Returns
///
/// Description of return value
///
/// # Errors
///
/// Returns `Error::X` if condition Y occurs.
///
/// # Examples
///
/// ```
/// let result = function(param)?;
/// ```
pub fn function(param: Type) -> Result<Output> { ... }
```

---

## 🚫 FORBIDDEN ACTIONS

AI agents MUST NOT:

1. **Modify risk limits** without explicit human approval
2. **Add new dependencies** without security review
3. **Change network endpoints** to non-standard URLs
4. **Disable any lints** in `Cargo.toml` or via attributes
5. **Add `#[allow(...)]` attributes** for denied lints
6. **Create backdoors** or admin bypass mechanisms
7. **Log or print private keys** under any circumstances
8. **Use `std::process::exit()`** - use proper error propagation
9. **Spawn unbounded tasks** - always use bounded channels and task limits
10. **Ignore failing tests** - fix them or explain why they fail

---

## ✅ APPROVED ACTIONS

AI agents MAY:

1. **Add new strategy implementations** following the `Strategy` trait
2. **Add new error variants** to existing error enums
3. **Add logging statements** (without sensitive data)
4. **Add metrics** for observability
5. **Refactor for clarity** if tests pass and benchmarks don't regress
6. **Add tests** for existing functionality
7. **Fix bugs** with appropriate test coverage
8. **Update documentation** to match code behavior

---

## 🔄 CHANGE WORKFLOW

For any code change:

1. **Understand the context.** Read related code before modifying.
2. **Check existing tests.** Understand what's already tested.
3. **Make minimal changes.** Smaller PRs are safer.
4. **Run the full test suite.** `cargo test --all-features`
5. **Run clippy.** `cargo clippy --all-targets --all-features -- -D warnings`
6. **Run benchmarks** if touching latency-critical code.
7. **Update docs** if behavior changes.

---

## 📞 ESCALATION

If you encounter:

- **Security vulnerabilities**: STOP. Do not attempt to fix. Report to human.
- **Risk system bugs**: STOP. Do not deploy. Report to human.
- **Unexplained test failures**: Investigate, but do not disable tests.
- **Performance regressions > 10%**: Do not merge. Investigate cause.

---

*Last updated: 2024. This document is authoritative for all AI agents working on this codebase.*
