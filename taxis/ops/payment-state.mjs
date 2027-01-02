// TaxisSeatGate inherits deposit, finalize and expire from TaxisWeGate.
// All values are static ABI words. Keep uint256s out of JS Number and shell arithmetic.
import { execFileSync } from 'node:child_process';
import { realpathSync } from 'node:fs';
import { pathToFileURL } from 'node:url';

function check(ok, message) {
  if (!ok) throw Error(message);
}
const word = n => n.toString(16).padStart(64, '0');
const hex = n => '0x' + word(n);
const address = n => '0x' + word(n).slice(24);
const remaining = (target, current) => target > current ? target - current : 0n;
function parse(value, digits, name) {
  check(typeof value === 'string' && new RegExp('^0x[0-9a-fA-F]{' + digits + '}$').test(value)
    && BigInt(value) !== 0n, 'invalid ' + name);
  return BigInt(value);
}
function quantity(value) {
  check(typeof value === 'string' && /^0x(?:0|[1-9a-fA-F][0-9a-fA-F]{0,63})$/.test(value), 'invalid RPC quantity');
  return BigInt(value);
}
function hash(data) {
  const out = execFileSync('cast', ['keccak', data], {
    encoding: 'utf8', timeout: 5000, env: { PATH: process.env.PATH }, stdio: ['ignore', 'pipe', 'ignore'],
  });
  return parse(out.trim(), 64, 'cast keccak output');
}
function outpoint(txid, vout) {
  return Buffer.from(word(txid), 'hex').reverse().toString('hex') + ':' + vout;
}

export function reader(url, request = fetch) {
  check(typeof url === 'string' && /^https?:\/\//.test(url), 'set ETH_RPC_URL to an HTTP(S) endpoint');
  let seq = 0;
  return async (method, params) => {
    const id = ++seq;
    let response;
    try {
      response = await request(url, {
        method: 'POST', redirect: 'error', signal: AbortSignal.timeout(15000),
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ jsonrpc: '2.0', id, method, params }),
      });
    } catch {
      // The transport error may include credentials from the endpoint.
      throw Error('RPC request failed for ' + method);
    }
    check(response.ok, 'RPC HTTP failure');
    const r = await response.json().catch(() => null);
    check(r?.jsonrpc === '2.0' && r.id === id && !('error' in r) && r.result != null, 'invalid or failed ' + method);
    return r.result;
  };
}

export async function report(rpc, gateAddress, paymentId, outputKey) {
  const gate = parse(gateAddress, 40, 'GATE');
  const id = parse(paymentId, 64, 'payment id');
  let key = outputKey === undefined ? null : parse(outputKey, 64, 'output key');
  const chain = quantity(await rpc('eth_chainId', []));
  const header = await rpc('eth_getBlockByNumber', ['finalized', false]);
  const blockHash = hex(parse(header.hash, 64, 'finalized hash'));
  const block = quantity(header.number), now = quantity(header.timestamp);
  check(chain && block && now, 'invalid chain or block');
  const lines = [
    'chain ' + chain + ' gate ' + address(gate),
    'finalized block ' + block + ' ' + blockHash + ' timestamp ' + now,
    'payment ' + hex(id),
  ];

  async function read(to, signature, args = [], widths = [256]) {
    check(to > 0n && to < 1n << 160n, 'invalid contract address');
    const data = hex(hash(signature)).slice(0, 10) + args.map(word).join('');
    const raw = await rpc('eth_call', [{ to: address(to), data }, { blockHash, requireCanonical: true }]);
    check(typeof raw === 'string' && /^0x[0-9a-fA-F]+$/.test(raw) && raw.length === 2 + 64 * widths.length,
      'invalid result for ' + signature);
    return widths.map((bits, i) => {
      const n = BigInt('0x' + raw.slice(2 + i * 64, 66 + i * 64));
      check(n < 1n << BigInt(bits), 'invalid word for ' + signature);
      return n;
    });
  }
  const get = async (...args) => (await read(...args))[0];
  const locks = await get(gate, 'locks()');
  check(await get(locks, 'RESERVER()') === gate, 'wrong gate for locks');
  const pending = await read(gate, 'pendingOf(bytes32)', [id], [160,48,64,64,32,64,256,256,256,256]);
  const issued = await read(gate, 'paymentOf(bytes32)', [id], [160,64,256]);
  const shown = await get(locks, 'shown(bytes32)', [id], [1]);
  const [to, at, height, since, vout, sats, output, bitcoinBlock, ref, txid] = pending;
  check((to || !pending.some(Boolean)) && (issued[0] || !issued.some(Boolean)) &&
    !(to && issued[0]) && Boolean(shown) === Boolean(to || issued[0]), 'conflicting payment records');
  if (to) {
    check(at && at <= now && since && output && bitcoinBlock && txid &&
      hash(hex(txid) + word(vout)) === id, 'invalid pending payment');
    // Zero-delay test locks can show a block dated to the end of a quarantine.
    if (since > block) check(chain !== 1n && await get(locks, 'DELAY()') === 0n, 'invalid future relay date');
    check(!key || key === output, 'payment belongs to another lock');
    key = output;
    lines.push('outpoint ' + outpoint(txid, vout) + ' shown at ' + at);
  }
  if (issued[0]) check(issued[1], 'invalid issued amount');
  const absent = 'No current record. Never shown and expired cannot be distinguished. A newer showing may not be finalized yet.';
  if (!key) {
    if (issued[0]) return [...lines, 'issued to ' + address(issued[0]) + ' sats ' + issued[1] +
      ' reference ' + hex(issued[2]), 'Supply the output key to check the NFT record.'];
    return [...lines, absent];
  }

  const reservation = await read(gate, 'reservationOf(bytes32)', [key], [160,64,256]);
  const nft = await get(gate, 'nftOf(bytes32)', [key]);
  check(reservation[0] && reservation[1], 'no nonzero reservation for output key');
  lines.push('output key ' + hex(key), 'reserved for ' + address(reservation[0]) +
    ' sats ' + reservation[1] + ' reference ' + hex(reservation[2]));
  if (!to && !issued[0]) {
    lines.push(absent,
      'Supplied lock is unlinked to this payment. Lock NFT id ' + nft + ' (0 if none).');
    return lines;
  }
  const expected = to ? [to, sats, ref] : issued;
  check(reservation.every((n, i) => n === expected[i]), 'reservation mismatch');
  if (issued[0]) {
    check(nft, 'missing NFT id');
    const lock = await get(gate, 'lock()');
    const [tx, index, amount, , seed, k, , kind] = await read(lock, 'record(uint256)', [nft],
      [256,32,64,64,256,256,256,256]);
    check(tx && seed && kind && k === key && amount === issued[1] && hash(hex(tx) + word(index)) === id &&
      await get(lock, 'idOf(bytes32,uint32)', [tx, index]) === nft &&
      await get(gate, 'seedOf(bytes32)', [key]) === seed && await get(gate, 'CLASS()') === kind,
      'NFT record mismatch');
    return [...lines, 'issued NFT ' + nft + ' outpoint ' + outpoint(tx, index) + ' (record survives burn)'];
  }
  if (nft) return [...lines, 'Blocked: lock already issued NFT ' + nft + ' for a different payment.'];

  const relay = await get(locks, 'relay()');
  const current = await get(relay, 'canonicalSince(bytes32)', [bitcoinBlock]);
  const tip = await get(relay, 'tip()');
  const tipSince = await get(relay, 'canonicalSince(bytes32)', [tip]);
  const top = await get(relay, 'tipHeight()');
  const wait = await get(gate, 'MINT_WAIT()');
  const depth = await get(gate, 'MINT_CONFIRMATIONS()');
  const limit = await get(gate, 'perDay()');
  const count = await get(gate, 'depositCount()');
  check(tip && tipSince && limit && depth && (!current || (height <= top && current <= tipSince)) &&
    (tip === bitcoinBlock ? height === top && current === tipSince : !current || height < top), 'inconsistent relay or gate');
  const oldest = count >= limit ? await get(gate, 'depositTime(uint256)', [count % limit]) : null;
  check(oldest === null || (oldest && oldest <= now), 'invalid deposit time');
  const timeLeft = remaining(at + wait, now);
  const blocks = remaining(height + depth, top);
  const quarantine = remaining(tipSince, block);
  const cap = oldest === null ? 0n : remaining(oldest + 86400n, now);
  lines.push('payment block ' + height + ' canonical since (ETH block): recorded ' + since + ', current ' + current,
    'mint wait ends ' + (at + wait) + ', seconds left ' + timeLeft,
    'relay height ' + top + ', required ' + (height + depth) + ', Bitcoin blocks left ' + blocks,
    'tip quarantine: Ethereum blocks left ' + quarantine,
    'rolling 24h limit ' + limit + ', seconds until next slot ' + cap);
  if (current !== since) lines.push('Interrupted: this showing cannot finalize. Review expiry and the original outpoint.');
  else if (timeLeft || blocks || quarantine || cap) lines.push('Pending: waiting for the conditions above.');
  else lines.push('Observed wait, depth, continuity, quarantine and capacity checks pass. Issuance is not guaranteed.');
  return lines;
}

if (import.meta.main ?? (process.argv[1] && import.meta.url === pathToFileURL(realpathSync(process.argv[1])).href)) {
  try {
    check(process.argv.length === 3 || process.argv.length === 4, 'usage: payment-state.sh <payment id> [output key]');
    const lines = await report(reader(process.env.ETH_RPC_URL), process.env.GATE, ...process.argv.slice(2));
    console.log(lines.join('\n'));
  } catch (error) {
    console.error('Payment state unknown:', error.message);
    process.exitCode = 1;
  }
}
