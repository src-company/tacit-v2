//! `read_burn` and `pool_kind` against a mock execution RPC that serves the real `eth_getProof` answers the core's tests
//! use (`core/tests/fixtures/burn.json`, kind 1, and `burn2.json`, kind 2), and answers `KIND()`, `LOCK_VERSION()` and
//! `HORIZON()` the way a pool of each kind does: a kind 1 pool without `KIND()` reverts, a kind 2 pool answers.
use alloy_primitives::{keccak256, Address, B256};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::str::FromStr;
use std::sync::{Arc, Mutex};
use taxis_gate_burn::{parse_secret, placeholder, pool_kind, read_burn, PoolKind};
use taxis_gate_core::*;

const BLOCK: u64 = 0x2a;
const VERSION: u16 = 1;
const HORIZON: u64 = 1_893_456_000;

/// the secrets the core's tests make: kind 1's BIP-340 key and kind 2's `r`
fn schnorr_secret_hex() -> String {
    hex::encode(Sha256::digest(b"tacit-taxis gate test redeemer"))
}

fn preimage_hex() -> String {
    hex::encode(Sha256::digest(b"tacit-taxis gate test redeemer v2 secret"))
}

struct Fixture {
    json: Value,
    chain: u64,
    root: B256,
    pool: Address,
    seed: B256,
}

fn fixture(text: &str) -> Fixture {
    let json: Value = serde_json::from_str(text).unwrap();
    Fixture {
        chain: json["chainId"].as_u64().unwrap(),
        root: B256::from_str(json["stateRoot"].as_str().unwrap()).unwrap(),
        pool: Address::from_str(json["pool"].as_str().unwrap()).unwrap(),
        seed: B256::from_str(json["seed"].as_str().unwrap()).unwrap(),
        json,
    }
}

fn kind1() -> Fixture {
    fixture(include_str!("../../core/tests/fixtures/burn.json"))
}

fn kind2() -> Fixture {
    fixture(include_str!("../../core/tests/fixtures/burn2.json"))
}

// ─────────── a mock node: JSON-RPC over HTTP, one request a connection, every request logged ───────────

type Log = Arc<Mutex<Vec<(String, Value)>>>;

struct Mock {
    url: String,
    log: Log,
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn serve(s: &mut TcpStream, handler: &(dyn Fn(&str, &Value) -> Value + Send + Sync), log: &Log) {
    let (mut buf, mut tmp) = (Vec::new(), [0u8; 4096]);
    let header_end = loop {
        let n = s.read(&mut tmp).unwrap_or(0);
        if n == 0 {
            return;
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(i) = find(&buf, b"\r\n\r\n") {
            break i + 4;
        }
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).to_lowercase();
    let len: usize = head.lines().find_map(|l| l.strip_prefix("content-length:")).map(|v| v.trim().parse().unwrap()).unwrap_or(0);
    while buf.len() < header_end + len {
        let n = s.read(&mut tmp).unwrap_or(0);
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&tmp[..n]);
    }
    let req: Value = serde_json::from_slice(&buf[header_end..header_end + len]).unwrap();
    let method = req["method"].as_str().unwrap().to_string();
    log.lock().unwrap().push((method.clone(), req["params"].clone()));
    let mut resp = handler(&method, &req["params"]);
    resp["jsonrpc"] = json!("2.0");
    resp["id"] = req["id"].clone();
    let body = serde_json::to_vec(&resp).unwrap();
    let head = format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", body.len());
    let _ = s.write_all(head.as_bytes());
    let _ = s.write_all(&body);
}

fn mock(handler: impl Fn(&str, &Value) -> Value + Send + Sync + 'static) -> Mock {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let log: Log = Arc::new(Mutex::new(Vec::new()));
    let (log2, handler) = (log.clone(), Arc::new(handler));
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let (log3, handler2) = (log2.clone(), handler.clone());
            std::thread::spawn(move || serve(&mut stream, &*handler2, &log3));
        }
    });
    Mock { url, log }
}

fn selector(sig: &str) -> String {
    format!("0x{}", hex::encode(&keccak256(sig.as_bytes())[..4]))
}

fn word(n: u64) -> Value {
    json!({"result": format!("0x{n:064x}")})
}

/// what a node answers when the contract has no such function
fn reverted() -> Value {
    json!({"error": {"code": 3, "message": "execution reverted", "data": "0x"}})
}

/// a node that serves `f`'s `eth_getProof` answer and the pool's getters as `getters` has them
fn node(f: &Fixture, getters: impl Fn(&str) -> Value + Send + Sync + 'static) -> Mock {
    let proof = f.json["proof"].clone();
    mock(move |method, params| match method {
        "eth_call" => getters(params[0]["data"].as_str().unwrap()),
        "eth_getProof" => json!({"result": proof.clone()}),
        m => panic!("the host asked the node for {m}"),
    })
}

/// a kind 1 pool: no `KIND()`, every getter reverts
fn kind1_node(f: &Fixture) -> Mock {
    node(f, |_| reverted())
}

/// a kind 2 pool: `KIND() == 2`, with its version and horizon
fn kind2_node(f: &Fixture) -> Mock {
    let (kind, version, horizon) = (selector("KIND()"), selector("LOCK_VERSION()"), selector("HORIZON()"));
    node(f, move |data| {
        if data == kind {
            word(2)
        } else if data == version {
            word(VERSION as u64)
        } else if data == horizon {
            word(HORIZON)
        } else {
            panic!("an unexpected call {data}")
        }
    })
}

fn blocks_asked(m: &Mock) -> Vec<String> {
    m.log
        .lock()
        .unwrap()
        .iter()
        .map(|(method, params)| match method.as_str() {
            "eth_call" => params[1].as_str().unwrap().to_string(),
            "eth_getProof" => params[2].as_str().unwrap().to_string(),
            m => panic!("{m}"),
        })
        .collect()
}

// ─────────── the kinds ───────────

#[tokio::test]
async fn a_pool_with_no_kind_getter_is_kind_1() {
    let f = kind1();
    let n = kind1_node(&f);
    assert_eq!(pool_kind(&n.url, f.pool, BLOCK).await.unwrap(), PoolKind::V1);
}

#[tokio::test]
async fn a_pool_that_answers_kind_1_is_kind_1() {
    let f = kind1();
    let n = node(&f, |data| if data == selector("KIND()") { word(1) } else { reverted() });
    assert_eq!(pool_kind(&n.url, f.pool, BLOCK).await.unwrap(), PoolKind::V1);
}

#[tokio::test]
async fn a_kind_2_pool_names_its_version_and_horizon() {
    let f = kind2();
    let n = kind2_node(&f);
    assert_eq!(pool_kind(&n.url, f.pool, BLOCK).await.unwrap(), PoolKind::V2 { lock_version: VERSION, horizon: HORIZON });
}

#[tokio::test]
async fn a_pool_of_another_kind_is_refused() {
    let f = kind2();
    for kind in [0u64, 3, 255, u32::MAX as u64 + 1] {
        let n = node(&f, move |data| if data == selector("KIND()") { word(kind) } else { reverted() });
        let e = pool_kind(&n.url, f.pool, BLOCK).await.unwrap_err().to_string();
        assert!(e.contains("opens kinds 1 and 2"), "kind {kind}: {e}");
    }
}

#[tokio::test]
async fn a_kind_2_pool_without_its_version_or_horizon_is_refused() {
    let f = kind2();
    let kind = selector("KIND()");
    let k = kind.clone();
    let no_version = node(&f, move |data| if data == k { word(2) } else if data == selector("HORIZON()") { word(HORIZON) } else { reverted() });
    let e = pool_kind(&no_version.url, f.pool, BLOCK).await.unwrap_err().to_string();
    assert!(e.contains("no LOCK_VERSION()"), "{e}");
    let no_horizon = node(&f, move |data| if data == kind { word(2) } else if data == selector("LOCK_VERSION()") { word(1) } else { reverted() });
    let e = pool_kind(&no_horizon.url, f.pool, BLOCK).await.unwrap_err().to_string();
    assert!(e.contains("no HORIZON()"), "{e}");
}

#[tokio::test]
async fn a_version_or_horizon_out_of_range_is_refused() {
    let f = kind2();
    let (kind, version) = (selector("KIND()"), selector("LOCK_VERSION()"));
    let big_version = node(&f, move |data| if data == kind { word(2) } else if data == version { word(65_536) } else { word(HORIZON) });
    assert!(pool_kind(&big_version.url, f.pool, BLOCK).await.unwrap_err().to_string().contains("not a u16"));
}

/// a node that is down or limiting requests is not a pool without a `KIND()`: it must not turn a kind 2 pool into kind 1
#[tokio::test]
async fn an_error_that_is_not_a_revert_is_not_taken_for_kind_1() {
    let f = kind2();
    let n = node(&f, |_| json!({"error": {"code": -32005, "message": "rate limit exceeded"}}));
    let e = pool_kind(&n.url, f.pool, BLOCK).await.unwrap_err().to_string();
    assert!(e.contains("rate limit"), "{e}");
    let down = pool_kind("http://127.0.0.1:1", f.pool, BLOCK).await;
    assert!(down.is_err());
}

#[tokio::test]
async fn a_revert_in_the_other_wording_is_still_a_revert() {
    let f = kind1();
    // some providers use code -32000 and name the revert only in the message
    let n = node(&f, |_| json!({"error": {"code": -32000, "message": "VM Exception while processing transaction: revert"}}));
    assert_eq!(pool_kind(&n.url, f.pool, BLOCK).await.unwrap(), PoolKind::V1);
    // code 3 alone is a revert, and so is a revert named only in the data
    let code3 = node(&f, |_| json!({"error": {"code": 3, "message": "VM error", "data": "0x"}}));
    assert_eq!(pool_kind(&code3.url, f.pool, BLOCK).await.unwrap(), PoolKind::V1);
    let in_data = node(&f, |_| json!({"error": {"code": -32015, "message": "VM execution error.", "data": "Reverted 0x"}}));
    assert_eq!(pool_kind(&in_data.url, f.pool, BLOCK).await.unwrap(), PoolKind::V1);
    // and a call to an address with no code answers 0x: no getter either
    let empty = node(&f, |_| json!({"result": "0x"}));
    assert_eq!(pool_kind(&empty.url, f.pool, BLOCK).await.unwrap(), PoolKind::V1);
}

// ─────────── the burns ───────────

#[tokio::test]
async fn a_kind_1_burn_is_read_and_checked() {
    let f = kind1();
    let n = kind1_node(&f);
    let (burn, s) = read_burn(&n.url, f.chain, BLOCK, f.root, f.pool, f.seed, &schnorr_secret_hex()).await.unwrap();
    assert!(matches!(burn, Burn::V1(_)));
    assert_eq!(s, statement(f.chain, f.pool, f.seed));
    assert_eq!(burn.check(f.root, f.chain), Ok(s));
    // everything was asked at the one block the proof is for
    let asked = blocks_asked(&n);
    assert!(asked.len() >= 2 && asked.iter().all(|b| b == "0x2a"), "{asked:?}");
}

#[tokio::test]
async fn a_kind_2_burn_is_read_and_checked() {
    let f = kind2();
    let n = kind2_node(&f);
    let (burn, s) = read_burn(&n.url, f.chain, BLOCK, f.root, f.pool, f.seed, &preimage_hex()).await.unwrap();
    let Burn::V2(b) = &burn else { panic!("a kind 2 pool gives a kind 2 burn") };
    assert_eq!((b.lock_version, b.horizon), (VERSION, HORIZON));
    assert_eq!(s, statement_v2(f.chain, f.pool, f.seed, VERSION, HORIZON));
    assert_eq!(burn.check(f.root, f.chain), Ok(s.clone()));
    // the slot's value is the hash of this statement and this secret, as the core makes it
    let r: [u8; 32] = parse_secret(&preimage_hex()).unwrap();
    assert_eq!(b.redeem_key, redeem_key_v2(&s, &r));
    // the kind, the version, the horizon and the proof: all at the one block
    let asked = blocks_asked(&n);
    assert_eq!(asked.len(), 4, "KIND, LOCK_VERSION, HORIZON and the proof");
    assert!(asked.iter().all(|b| b == "0x2a"), "{asked:?}");
}

#[tokio::test]
async fn the_proof_asked_for_is_the_pools_slot_for_the_seed() {
    let f = kind2();
    let n = kind2_node(&f);
    read_burn(&n.url, f.chain, BLOCK, f.root, f.pool, f.seed, &preimage_hex()).await.unwrap();
    let log = n.log.lock().unwrap();
    let (_, params) = log.iter().find(|(m, _)| m == "eth_getProof").unwrap();
    assert_eq!(params[0].as_str().unwrap().to_lowercase(), f.pool.to_string().to_lowercase());
    assert_eq!(params[1][0].as_str().unwrap(), format!("{:#x}", redeem_key_slot(f.seed)));
}

#[tokio::test]
async fn a_secret_that_is_not_the_burns_is_refused_by_either_kind() {
    let f1 = kind1();
    let n1 = kind1_node(&f1);
    let other = hex::encode(Sha256::digest(b"another redeemer"));
    let e = read_burn(&n1.url, f1.chain, BLOCK, f1.root, f1.pool, f1.seed, &other).await.unwrap_err().to_string();
    assert!(e.contains("not this key"), "{e}");
    let f2 = kind2();
    let n2 = kind2_node(&f2);
    let e = read_burn(&n2.url, f2.chain, BLOCK, f2.root, f2.pool, f2.seed, &other).await.unwrap_err().to_string();
    assert!(e.contains("not the hash of this secret"), "{e}");
}

/// kind 1's secret opens no kind 2 lock and the other way: each secret is checked against the slot the pool's kind has
#[tokio::test]
async fn one_kinds_secret_opens_nothing_of_the_others() {
    let f2 = kind2();
    let n2 = kind2_node(&f2);
    assert!(read_burn(&n2.url, f2.chain, BLOCK, f2.root, f2.pool, f2.seed, &schnorr_secret_hex()).await.is_err());
    let f1 = kind1();
    let n1 = kind1_node(&f1);
    assert!(read_burn(&n1.url, f1.chain, BLOCK, f1.root, f1.pool, f1.seed, &preimage_hex()).await.is_err());
}

#[tokio::test]
async fn an_empty_slot_is_no_burn_yet() {
    for (f, secret) in [(kind1(), schnorr_secret_hex()), (kind2(), preimage_hex())] {
        let mut proof = f.json["proof"].clone();
        proof["storageProof"][0]["value"] = json!("0x0");
        let kind2_pool = f.json.get("lockVersion").is_some();
        let n = mock(move |method, params| match method {
            "eth_call" if kind2_pool => {
                let data = params[0]["data"].as_str().unwrap();
                if data == selector("KIND()") {
                    word(2)
                } else if data == selector("LOCK_VERSION()") {
                    word(VERSION as u64)
                } else {
                    word(HORIZON)
                }
            }
            "eth_call" => reverted(),
            _ => json!({"result": proof.clone()}),
        });
        let e = read_burn(&n.url, f.chain, BLOCK, f.root, f.pool, f.seed, &secret).await.unwrap_err().to_string();
        assert!(e.contains("no burn there yet"), "{e}");
    }
}

/// a proof for another state is refused by the program's own check, here, before anything is proven
#[tokio::test]
async fn a_proof_that_is_not_in_the_state_root_is_refused() {
    let f = kind2();
    let n = kind2_node(&f);
    let e = read_burn(&n.url, f.chain, BLOCK, B256::repeat_byte(7), f.pool, f.seed, &preimage_hex()).await.unwrap_err().to_string();
    assert!(e.contains("does not check") && e.contains("Account"), "{e}");
}

#[test]
fn secrets_are_hex_with_or_without_the_prefix_and_a_newline() {
    let plain = schnorr_secret_hex();
    let bytes = parse_secret(&plain).unwrap();
    assert_eq!(parse_secret(&format!("0x{plain}\n")).unwrap(), bytes);
    assert_eq!(parse_secret(&format!("  {plain}  ")).unwrap(), bytes);
    assert!(parse_secret("abcd").is_err(), "not 32 bytes");
    assert!(parse_secret("zz").is_err(), "not hex");
    assert!(parse_secret(&format!("{plain}00")).is_err(), "33 bytes");
}

#[test]
fn the_placeholder_is_an_empty_kind_1_burn() {
    let Burn::V1(b) = placeholder() else { panic!("kind 1") };
    assert_eq!((b.pool, b.seed, b.nonce), (Address::ZERO, B256::ZERO, 0));
    assert!(b.account_proof.is_empty() && b.storage_proof.is_empty());
    assert_eq!(b.signature, vec![0u8; 64]);
}

use taxis_gate_burn::preflight::{check, SlotState};

#[tokio::test]
async fn preflight_checks_absence_at_the_requested_block() {
    let mut f = kind2();
    // The real root branch has no child on this other seed's path.
    let seed = B256::repeat_byte(2);
    let slot = redeem_key_slot(seed);
    let sp = &mut f.json["proof"]["storageProof"][0];
    sp["key"] = json!(format!("{slot:#x}"));
    sp["value"] = json!("0x0");
    sp["proof"].as_array_mut().unwrap().truncate(1);
    let n = kind2_node(&f);
    assert_eq!(check(&n.url, BLOCK, f.root, f.pool, seed).await.unwrap(), SlotState::Empty);
    assert_eq!(blocks_asked(&n), vec!["0x2a"; 4]);
    let log = n.log.lock().unwrap();
    assert_eq!(log[3], ("eth_getProof".into(), json!([f.pool.to_string(), [format!("{slot:#x}")], "0x2a"])));
}

#[tokio::test]
async fn preflight_distinguishes_recorded_from_unverified() {
    let f = kind2();
    let n = kind2_node(&f);
    assert_eq!(check(&n.url, BLOCK, f.root, f.pool, f.seed).await.unwrap(), SlotState::Recorded);
    assert!(check(&n.url, BLOCK, B256::ZERO, f.pool, f.seed).await.is_err());
    assert!(check(&n.url, BLOCK, f.root, Address::ZERO, f.seed).await.is_err());
    assert!(check(&n.url, BLOCK, f.root, f.pool, B256::ZERO).await.is_err());
    let legacy = kind1_node(&f);
    assert!(check(&legacy.url, BLOCK, f.root, f.pool, f.seed).await.is_err());
}

#[tokio::test]
async fn preflight_refuses_false_zero_truncation_and_missing_nodes() {
    for case in 0..5 {
        let mut f = kind2();
        let p = &mut f.json["proof"];
        let sp = &mut p["storageProof"][0];
        sp["value"] = json!("0x0");
        match case {
            0 => (), // a complete inclusion proof with a false zero
            1 => sp["proof"].as_array_mut().unwrap().truncate(1),
            2 => sp["proof"] = json!([]),
            3 => p["accountProof"] = Value::Null,
            _ => p["storageProof"] = json!([]),
        }
        let n = kind2_node(&f);
        assert!(check(&n.url, BLOCK, f.root, f.pool, f.seed).await.is_err(), "case {case}");
    }
}

#[tokio::test]
async fn preflight_never_falls_back_to_latest() {
    let f = kind2();
    let n = mock(|method, params| match method {
        "eth_call" if params[0]["data"] == selector("KIND()") => word(2),
        "eth_call" => word(1),
        "eth_getProof" => json!({"error":{"code":-32603,"message":"maximum proof window"}}),
        _ => panic!("unexpected call"),
    });
    let e = check(&n.url, BLOCK, f.root, f.pool, f.seed).await.unwrap_err();
    assert!(e.to_string().contains("maximum proof window"));
    assert_eq!(blocks_asked(&n), vec!["0x2a"; 4]);
}

#[tokio::test]
async fn preflight_checks_returned_address_and_slot_even_when_the_nodes_match() {
    for (field, expected) in [("address", "wrong gate"), ("key", "wrong slot")] {
        let mut f = kind2();
        let proof = &mut f.json["proof"];
        if field == "address" {
            proof["address"] = json!(Address::ZERO.to_string());
        } else {
            proof["storageProof"][0]["key"] = json!("0x0");
        }
        let n = kind2_node(&f);
        let err = check(&n.url, BLOCK, f.root, f.pool, f.seed).await.unwrap_err();
        assert_eq!(err.to_string(), expected);
    }
}

#[tokio::test]
async fn preflight_refuses_a_proven_account_without_code_despite_getter_replies() {
    use alloy_trie::{proof::ProofRetainer, HashBuilder, Nibbles, TrieAccount};

    let mut f = kind2();
    let p = &mut f.json["proof"];
    // Keep the fixture's real storage proof but authenticate a no-code account
    // in a single-leaf state trie, so an account proof mismatch cannot mask this guard.
    let account = TrieAccount {
        storage_root: B256::from_str(p["storageHash"].as_str().unwrap()).unwrap(),
        code_hash: keccak256([]),
        ..Default::default()
    };
    let path = Nibbles::unpack(keccak256(f.pool));
    let mut trie = HashBuilder::default().with_proof_retainer(ProofRetainer::from_iter([path]));
    trie.add_leaf(path, &alloy_rlp::encode(account));
    f.root = trie.root();
    let nodes = trie.take_proof_nodes().into_nodes_sorted();
    p["accountProof"] = json!([format!("{:#x}", nodes[0].1)]);
    p["nonce"] = json!("0x0");
    p["balance"] = json!("0x0");
    p["codeHash"] = json!(account.code_hash.to_string());
    let n = kind2_node(&f);
    let err = check(&n.url, BLOCK, f.root, f.pool, f.seed).await.unwrap_err();
    assert_eq!(err.to_string(), "gate has no code");
}
