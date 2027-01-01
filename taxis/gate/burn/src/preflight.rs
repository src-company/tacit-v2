//! Execution RPC capability at one light-client checkpoint. No burn secret or prover.
use super::*;
use alloy_trie::{proof::verify_proof, Nibbles, TrieAccount};
use taxis_gate_core::alloy_rlp::encode;

#[derive(Debug, PartialEq, Eq)]
pub enum SlotState {
    Empty,
    Recorded,
}

pub async fn check(
    execution: &str,
    block: u64,
    state_root: B256,
    pool: Address,
    seed: B256,
) -> Result<SlotState> {
    // Require explicit versioned getters here. A missing getter must not silently
    // select the legacy flat-pool fallback for a seat gate.
    let PoolKind::V2 { .. } = pool_kind(execution, pool, block).await? else {
        bail!("preflight requires a versioned gate");
    };
    let slot = redeem_key_slot(seed);
    let reply = rpc(
        execution,
        "eth_getProof",
        json!([
            pool.to_string(),
            [format!("{slot:#x}")],
            format!("0x{block:x}")
        ]),
    )
    .await?;
    if let Some(error) = reply.get("error") {
        bail!("eth_getProof at block {block}: {error}");
    }
    let p = &reply["result"];
    let field = |k: &str| {
        p[k].as_str()
            .with_context(|| format!("eth_getProof: missing {k}"))
    };
    ensure!(Address::from_str(field("address")?)? == pool, "wrong gate");
    let [sp] = p["storageProof"]
        .as_array()
        .context("missing storageProof")?
        .as_slice()
    else {
        bail!("expected exactly one storage proof");
    };
    let key = U256::from_str(sp["key"].as_str().context("missing slot")?)?;
    ensure!(key == U256::from_be_bytes(slot.0), "wrong slot");
    let value = U256::from_str(sp["value"].as_str().context("missing value")?)?;
    let account = TrieAccount {
        nonce: u64::from_str_radix(field("nonce")?.trim_start_matches("0x"), 16)?,
        balance: U256::from_str(field("balance")?)?,
        storage_root: B256::from_str(field("storageHash")?)?,
        code_hash: B256::from_str(field("codeHash")?)?,
    };
    ensure!(account.code_hash != keccak256([]), "gate has no code");
    let nodes = |v: &Value| -> Result<Vec<Bytes>> {
        let list = v.as_array().context("missing proof nodes")?;
        ensure!(!list.is_empty(), "empty proof");
        list.iter()
            .map(|n| Ok(Bytes::from_str(n.as_str().context("proof node")?)?))
            .collect()
    };
    verify_proof(
        state_root,
        Nibbles::unpack(keccak256(pool)),
        Some(encode(&account)),
        &nodes(&p["accountProof"])?,
    )
    .map_err(|_| anyhow!("invalid gate account proof"))?;
    // A zero JSON value is only a claim. Verify exclusion at the authenticated storage root.
    let expected = (!value.is_zero()).then(|| encode(value));
    verify_proof(
        account.storage_root,
        Nibbles::unpack(keccak256(slot)),
        expected,
        &nodes(&sp["proof"])?,
    )
    .map_err(|_| anyhow!("invalid redemption slot proof"))?;
    Ok(if value.is_zero() {
        SlotState::Empty
    } else {
        SlotState::Recorded
    })
}
