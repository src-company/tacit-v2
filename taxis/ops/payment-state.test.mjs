// Offline RPC transcript. Only cast keccak runs locally.
import assert from 'node:assert/strict';
import test from 'node:test';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, symlinkSync, unlinkSync, rmdirSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { reader, report } from './payment-state.mjs';

const word = n => BigInt(n).toString(16).padStart(64, '0');
const hex = n => '0x' + word(n);
const addr = n => '0x' + word(n).slice(-40);
const id = '0xfc111d09a6e2f0958402cbe16a5aef32c9d8ddb9a4df7271140de57bfed6525a'; // txid 17, vout 3
const pending = [5, 78400, 100, 30, 3, 100000, 7, 8, 9, 17];
const empty = Array(10).fill(0);
const issued = { pending: empty, payment: [5, 100000, 9], nft: 24 };
const absent = { pending: empty, shown: 0 };
const endpoint = 'https://offline.invalid';
async function run(x = {}, key = hex(7)) {
  const calls = new Map();
  function add(to, selector, args, ...values) {
    calls.set(addr(to) + ':0x' + selector + args.map(word).join(''), '0x' + values.map(word).join(''));
  }
  add(1, 'f557ab03', [], 2);
  add(2, '06198f6a', [], x.reserver ?? 1);
  add(2, '69b41170', [], x.delay ?? 300);
  add(1, '60794c54', [id], ...(x.pending ?? pending));
  add(1, 'f25a0a89', [id], ...(x.payment ?? [0,0,0]));
  add(2, '4f2779ac', [id], x.shown ?? 1);
  add(1, '1c15d11f', [7], x.recipient ?? 5, x.sats ?? 100000, x.ref ?? 9);
  add(1, '2c85f1cb', [7], x.nft ?? 0);
  add(1, 'f83d08ba', [], 4);
  add(4, '2c16cd8a', [24], 17, x.index ?? 3, x.amount ?? 100000, 99999, 21, x.output ?? 7, 22, 23);
  add(4, '1eb2c555', [17,3], x.receipt ?? 24);
  add(1, '6deec857', [7], x.seed ?? 21);
  add(1, 'e44e131c', [], x.kind ?? 23);
  add(2, 'b59589d1', [], 3);
  add(3, '01ee8d9c', [8], x.since ?? 30);
  add(3, '2755cd2d', [], 10);
  add(3, '01ee8d9c', [10], x.tipSince ?? 50);
  add(3, '1fd4827a', [], x.top ?? 112);
  add(1, '62cac763', [], x.wait ?? 21600);
  add(1, 'abe623d5', [], 12);
  add(1, '959cf2ac', [], 3);
  add(1, '2dfdf0b5', [], x.count ?? 7);
  if (x.count !== 2) add(1, '3ff2fa71', [x.count === 3 ? 0 : 1], x.oldest ?? 13600);

  const rpc = reader(endpoint, async (url, options) => {
    assert.equal(url, endpoint);
    assert.equal(options.redirect, 'error');
    const { method, params, id } = JSON.parse(options.body);
    let result;
    if (method === 'eth_chainId') result = x.chain ?? '0x1';
    else if (method === 'eth_getBlockByNumber') {
      assert.deepEqual(params, ['finalized', false]);
      result = { hash: hex(42), number: '0x32', timestamp: '0x186a0' };
    } else {
      assert.equal(method, 'eth_call');
      const [{ to, data }, pin] = params;
      assert.deepEqual(pin, { blockHash: hex(42), requireCanonical: true });
      result = calls.get(to + ':' + data);
      assert.ok(result, 'unexpected call ' + data);
      if (x.fault && data.startsWith('0x60794c54')) return { ok: true, json: async () => x.fault({ jsonrpc: '2.0', id, result }) };
    }
    return { ok: !x.httpFailure, json: async () => ({ jsonrpc: '2.0', id, result }) };
  });
  return (await report(rpc, addr(1), id, key || undefined)).join('\n');
}

test('exact boundaries pass, including a gate below capacity and a derived key', async () => {
  assert.match(await run(), /checks pass/);
  assert.match(await run({ count: 3, oldest: 13601 }), /until next slot 1/);
  assert.match(await run({ count: 2 }, null), /checks pass/);
});
test('independent blockers and rolling slot, all shown together', async () => {
  for (const [change, reason] of [
    [{ wait: 21601 }, 'seconds left 1'], [{ top: 111 }, 'Bitcoin blocks left 1'],
    [{ tipSince: 51 }, 'Ethereum blocks left 1'], [{ oldest: 13601 }, 'until next slot 1'],
  ]) {
    const text = await run(change);
    assert.ok(text.includes(reason));
    assert.match(text, /Pending:/);
  }
  assert.match(await run({ wait: 21601, top: 111, tipSince: 51, oldest: 13601 }),
    /seconds left 1.*Bitcoin blocks left 1.*Ethereum blocks left 1.*until next slot 1/s);
});
test('interruption takes precedence even after return or before wait ends', async () => {
  for (const since of [0,31]) assert.match(await run({ since, wait: 21601 }), /Interrupted:/);
});
test('expiry leaves the same empty state as never shown', async () => {
  assert.match(await run(absent, null), /Never shown and expired/);
  assert.match(await run({ ...absent, nft: 24 }), /unlinked/);
  assert.match(await run({ nft: 24 }), /different payment/);
});
test('issuance after restart or burn checks the permanent receipt when given a key', async () => {
  assert.match(await run(issued, null), /Supply the output key/);
  assert.match(await run(issued), /issued NFT 24 outpoint 110{62}:3/);
  for (const change of [{ index: 4 }, { amount: 1 }, { output: 8 }, { seed: 9 }, { kind: 10 }, { receipt: 25 }])
    await assert.rejects(run({ ...issued, ...change }), /NFT record mismatch/);
  await assert.rejects(run({ ...issued, nft: 0 }), /missing NFT id/);
});
test('inconsistent records and malformed ABI fail closed', async () => {
  for (const change of [
    { payment: issued.payment }, { shown: 0 }, { sats: 1 }, { tipSince: 0 }, { oldest: 0 },
    { pending: pending.slice(1) }, { pending: [...pending.slice(0,9), 18] },
    { pending: [1n << 160n, ...pending.slice(1)] }, { pending: [0, ...pending.slice(1)] },
  ]) await assert.rejects(run(change), /conflicting|mismatch|inconsistent|invalid/);
  await assert.rejects(run({}, hex(123)), /another lock/);
});
test('RPC errors, empty data and crossed responses never produce a status', async () => {
  await assert.rejects(run({ httpFailure: true }), /HTTP failure/);
  for (const fault of [r => ({ ...r, error: {} }), r => ({ ...r, id: 0 }), r => ({ ...r, result: '0x' })])
    await assert.rejects(run({ fault }), /invalid/);
});

test('transport errors do not echo the endpoint', async () => {
  const rpc = reader(endpoint, async () => { throw Error(endpoint); });
  await assert.rejects(rpc('eth_chainId', []), { message: 'RPC request failed for eth_chainId' });
});

test('wrong gate, conflicting reservation and future timestamps fail closed', async () => {
  await assert.rejects(run({ reserver: 7 }), /wrong gate/);
  for (const change of [{ recipient: 6 }, { ref: 8 }])
    await assert.rejects(run(change), /reservation mismatch/);
  await assert.rejects(run({ oldest: 100001 }), /invalid deposit time/);
  await assert.rejects(run({ pending: [5, 100001, ...pending.slice(2)] }), /invalid pending/);
});

test('only zero-delay test locks can show a block still in quarantine', async () => {
  const future = { pending: [5, 78400, 100, 51, ...pending.slice(4)], since: 51, tipSince: 51 };
  await assert.rejects(run(future), /invalid future/);
  await assert.rejects(run({ ...future, chain: '0xaa36a7' }), /invalid future/);
  assert.match(await run({ ...future, chain: '0xaa36a7', delay: 0 }), /Ethereum blocks left 1/);
});

test('a symlinked directory still runs the CLI and rejects bad arguments', () => {
  const dir = mkdtempSync(join(tmpdir(), 'payment-state-'));
  const link = join(dir, 'ops');
  symlinkSync(fileURLToPath(new URL('.', import.meta.url)), link, 'dir');
  try {
    const result = spawnSync('bash', [join(link, 'payment-state.sh'), '0x00', 'bogus', 'extra'],
      { encoding: 'utf8', env: { PATH: process.env.PATH, NODE_OPTIONS: process.env.NODE_OPTIONS || '' } });
    assert.equal(result.status, 1);
    assert.equal(result.stdout, '');
    assert.match(result.stderr, /usage: payment-state/);
  } finally {
    unlinkSync(link);
    rmdirSync(dir);
  }
});
