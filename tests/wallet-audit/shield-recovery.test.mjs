// Mount the real card with an in-memory DOM, storage, lock manager and EIP-1193 provider.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mountPoolV2Card } from '../../dapp/pool-v2/card.js';
import { SEL } from '../../dapp/pool-v2/abi.js';
import { fakeChain } from './harness.mjs';

const pool = '0x' + '77'.repeat(20),
  from = '0x' + 'aa'.repeat(20),
  hash = '0x' + 'ef'.repeat(32);
const mined = { from, to: pool, transactionHash: hash, blockHash: '0x' + 'cc'.repeat(32), status: '0x1' };
const tick = () => new Promise(setImmediate);

function browser() {
  const chain = fakeChain(),
    memory = new Map(),
    calls = [],
    locks = new Set();
  const sim = { calls, memory, receipt: () => mined, send: () => hash, network: '0x1' };
  globalThis.localStorage = {
    getItem: (k) => memory.get(k) ?? null,
    setItem: (k, v) => {
      if (sim.full) throw Error('quota');
      memory.set(k, v);
    },
    removeItem: (k) => memory.delete(k),
  };
  Object.defineProperty(navigator, 'locks', {
    configurable: true,
    value: {
      async request(name, opts, fn) {
        assert.equal(opts.ifAvailable, true);
        if (locks.has(name)) return fn(null);
        locks.add(name);
        try {
          return await fn({ name });
        } finally {
          locks.delete(name);
        }
      },
    },
  });
  sim.listeners = new Map();
  const provider = {
    on: (event, fn) => sim.listeners.set(event, fn),
    removeListener: (event, fn) => { if (sim.listeners.get(event) === fn) sim.listeners.delete(event); },
    request: async ({ method, params }) => {
      if (method === 'eth_chainId') return sim.network;
      if (method === 'eth_accounts') { sim.onAccounts?.(); return sim.accounts ?? [from]; }
      if (method === 'eth_requestAccounts') return [from];
      if (method === 'eth_sendTransaction') {
        calls.push(params[0]);
        return sim.send();
      }
      if (method === 'eth_getTransactionReceipt') {
        assert.deepEqual(params, [hash]);
        return sim.receipt();
      }
      throw Error(method);
    },
  };
  sim.mount = async () => {
    const nodes = {};
    const buttons = [{ disabled: false }, { disabled: false }];
    const card = {
      setAttribute() {},
      querySelectorAll: () => buttons,
      querySelector: (s) =>
        (nodes[s.split('"')[1]] ??= {
          classList: { toggle() {} },
          addEventListener(type, f) {
            this[type] = f;
          },
          reset() {
            this.resetCount = (this.resetCount ?? 0) + 1;
          },
        }),
    };
    globalThis.document = { querySelector: () => true, createElement: () => card };
    const mounted = mountPoolV2Card(
      { append() {} },
      {
        config: { chainId: 1, pool, layout: 'bls', api: 'mock' },
        snarkjs: {},
        getRoot: () => new Uint8Array(32).fill(sim.identity ?? 5),
        getProvider: () => sim.replacement ?? provider,
        fetchRpc: async (_, i) => {
          if (sim.offline) throw Error('scan offline');
          const { method, params } = JSON.parse(i.body);
          const result = params[0]?.data?.startsWith('0x' + SEL.unitOf)
            ? '0x' + (10n ** 10n).toString(16).padStart(64, '0')
            : await chain.rpc(method, params);
          return { json: async () => ({ result }) };
        },
      },
    );
    const wallet = mounted.wallet();
    nodes.shield.amount = { value: '0.01' };
    for (let i = 0; i < 1000 && nodes.status.textContent === 'Reading pool v2…'; i++) await tick();
    return {
      wallet, card, refresh: mounted.refresh,
      nodes,
      status: () => nodes.status.textContent,
      submit: () => nodes.shield.submit({ target: nodes.shield }),
    };
  };
  return sim;
}

test('only explicit refusal releases the number', async () => {
  const s = browser(),
    a = await s.mount();
  s.send = () => {
    throw { code: 4001 };
  };
  await a.submit();
  assert.equal(a.wallet.nextDeposit(), 0);
  assert.match(a.status(), /cancelled/);
  s.send = () => hash;
  await a.submit();
  assert.equal(s.calls.length, 2);
  assert.match(a.status(), /Shielded 0.01/);
});

test('lost reply survives reload, blocks retry and needs explicit acknowledgement', async () => {
  const s = browser(),
    a = await s.mount();
  s.send = () => {
    throw { code: 4900 };
  };
  await a.submit();
  const b = await s.mount();
  assert.equal(b.nodes.previous.hidden, false);
  await b.submit();
  assert.equal(s.calls.length, 1);
  assert.equal(b.wallet.nextDeposit(), 1);
  await b.nodes.ack.click();
  b.nodes.keep.click();
  await b.submit();
  assert.equal(s.calls.length, 1);
  await b.nodes.ack.click();
  await b.nodes.clear.click();
  assert.equal(s.calls.length, 1);
  s.send = () => hash;
  await b.submit();
  assert.equal(s.calls.length, 2);
  assert.notEqual(s.calls[0].data, s.calls[1].data);
});

test('known hash survives reload encrypted, receipt checks never resend', async () => {
  const s = browser(),
    a = await s.mount();
  s.receipt = () => {
    throw Error('offline');
  };
  await a.submit();
  assert.match(a.status(), /unknown/);
  assert(!JSON.stringify([...s.memory]).includes(hash));
  const b = await s.mount();
  assert(b.nodes.detail.textContent.includes(hash));
  await b.submit();
  s.receipt = () => null;
  await b.nodes.check.click();
  assert.match(b.status(), /pending/);
  for (const change of [
    { transactionHash: 'wrong' },
    { from: pool },
    { to: from },
    { status: '0x2' },
    { blockHash: null },
  ]) {
    s.receipt = () => ({ ...mined, ...change });
    await b.nodes.check.click();
    assert.match(b.status(), /unknown/);
  }
  s.network = '0x2';
  s.receipt = () => mined;
  await b.nodes.check.click();
  assert.match(b.status(), /Switch.*unknown/);
  s.network = '0x1';
  await b.nodes.check.click();
  assert.match(b.status(), /Shielded/);
  assert.equal(b.nodes.previous.hidden, true);
  assert.equal(s.calls.length, 1);
});

test('confirmed receipt survives refresh error', async () => {
  const s = browser(),
    a = await s.mount();
  s.receipt = () => {
    s.offline = true;
    return mined;
  };
  await a.submit();
  assert.match(a.status(), /Shielded .*Balance refresh failed/);
  assert.equal(a.nodes.shield.resetCount, 1);
});

test('revert clears warning and does not report success', async () => {
  const s = browser(),
    a = await s.mount();
  s.receipt = () => ({ ...mined, status: '0x0' });
  await a.submit();
  assert.match(a.status(), /reverted/);
  assert.equal(a.nodes.previous.hidden, true);
});

test('no submission with unavailable or unreadable storage', async () => {
  const s = browser(),
    a = await s.mount();
  s.full = true;
  await a.submit();
  assert.match(a.status(), /history/);
  s.full = false;
  s.memory.set(a.wallet.shieldHistory.name, 'bad');
  await a.submit();
  assert.match(a.status(), /history/);
  assert.equal(s.calls.length, 0);
});

test('journal exists before handoff and a competing tab cannot submit', async () => {
  const s = browser(),
    a = await s.mount(),
    b = await s.mount();
  s.send = async () => {
    assert.equal((await b.wallet.shieldHistory.read()).deposit, 0);
    await b.submit();
    return hash;
  };
  await a.submit();
  assert.match(b.status(), /Another tab/);
  assert.match(a.status(), /Shielded/);
  assert.equal(s.calls.length, 1);
});

test('a changed account does not receive the receipt query', async () => {
  const s = browser(),
    a = await s.mount();
  let queried = 0;
  s.receipt = () => {
    queried++;
    throw Error('offline');
  };
  await a.submit();
  s.accounts = [pool];
  await a.nodes.check.click();
  assert.match(a.status(), /Reconnect/);
  assert.equal(queried, 1);
});

test('hash write fails after broadcast: preserve the marker and display the hash in this tab', async () => {
  const s = browser(),
    a = await s.mount();
  s.send = () => {
    s.full = true;
    return hash;
  };
  await a.submit();
  assert.match(a.status(), /Save the transaction hash/);
  await a.submit();
  assert(a.nodes.detail.textContent.includes(hash));
  const b = await s.mount();
  await b.submit();
  assert.equal(s.calls.length, 1);
  assert.equal(b.nodes.previous.hidden, false);
  s.full = false;
  await a.nodes.check.click();
  assert.match(a.status(), /Shielded/);
});

test('invalid submission response cannot silently reopen the form', async () => {
  const s = browser(),
    a = await s.mount();
  s.send = () => null;
  await a.submit();
  await a.submit();
  assert.match(a.status(), /unknown/);
  assert.equal(s.calls.length, 1);
});

test('bundled success needs the exact Shielded event for this reservation', async () => {
  const s = browser(),
    a = await s.mount();
  const outer = { ...mined, from: pool, to: from };
  s.receipt = () => outer;
  await a.submit();
  const data = s.calls[0].data;
  const chain = fakeChain();
  chain.shield(10n, 1000000n, BigInt('0x' + data.slice(138, 202)));
  const raw = chain.logs[0].raw;
  const event = {
    ...raw,
    address: pool,
    blockHash: mined.blockHash,
    transactionHash: hash,
    topics: [raw.topics[0], raw.topics[1], '0x' + '00'.repeat(12) + from.slice(2)],
  };
  for (const patch of [
    { removed: true },
    { address: from },
    { transactionHash: 'wrong' },
    { blockHash: 'wrong' },
    { topics: raw.topics },
    { data: raw.data.slice(0, 194) + '0'.repeat(64) + raw.data.slice(258) },
  ]) {
    s.receipt = () => ({ ...outer, logs: [{ ...event, ...patch }] });
    await a.nodes.check.click();
    assert.match(a.status(), /unknown/);
  }
  s.receipt = () => ({ ...outer, logs: [event] });
  await a.nodes.check.click();
  assert.match(a.status(), /Shielded/);
  assert.equal(s.calls.length, 1);
});

test('advancing the counter during approval still saves the hash', async () => {
  const s = browser(),
    a = await s.mount();
  s.send = () => {
    a.wallet.reserveInner();
    return hash;
  };
  s.receipt = () => {
    throw Error('offline');
  };
  await a.submit();
  const b = await s.mount();
  assert.equal(b.wallet.nextDeposit(), 2);
  assert(b.nodes.detail.textContent.includes(hash));
});

test('corrupt warning reset requires separate consent, retains counter and other data', async () => {
  const s = browser(),
    a = await s.mount();
  s.send = () => null;
  await a.submit();
  const key = a.wallet.shieldHistory.name;
  s.memory.set(key, 'bad');
  const b = await s.mount();
  assert.match(b.nodes.detail.textContent, /unreadable/);
  await b.nodes.clear.click();
  assert.equal(s.memory.get(key), 'bad');
  await b.nodes.ack.click();
  s.memory.set(key, 'different');
  await b.nodes.clear.click();
  assert.equal(s.memory.get(key), 'different');
  await b.nodes.ack.click();
  await b.nodes.clear.click();
  assert.equal(s.memory.has(key), false);
  assert.equal(b.wallet.nextDeposit(), 1);
  assert.equal(s.calls.length, 1);
});

test('refresh reflects changes from another tab and invalidates stale consent', async () => {
  const s = browser(),
    a = await s.mount(),
    b = await s.mount();
  s.send = () => null;
  await a.submit();
  await b.nodes.refresh.click();
  assert.equal(b.nodes.previous.hidden, false);
  await b.nodes.ack.click();
  await a.nodes.ack.click();
  await a.nodes.clear.click();
  await a.submit();
  await b.nodes.clear.click();
  assert.equal(b.nodes.previous.hidden, false);
  await a.nodes.ack.click();
  await a.nodes.clear.click();
  await b.nodes.refresh.click();
  assert.equal(b.nodes.previous.hidden, true);
  assert.equal(s.calls.length, 2);
});

test('failed current sync refuses to shield even after a successful scan', async () => {
  const s = browser(),
    a = await s.mount();
  s.offline = true;
  await a.submit();
  assert.match(a.status(), /scan offline/);
  assert.equal(s.calls.length, 0);
});

for (const change of ['account', 'chain', 'provider', 'identity', 'detached', 'accountsChanged', 'chainChanged', 'disconnect']) {
  test('shield abandons a stale reservation before handoff: ' + change, async () => {
    const s = browser(), a = await s.mount();
    s.onAccounts = () => {
      s.listeners.get(change)?.();
      if (change === 'account') s.accounts = [pool];
      if (change === 'chain') s.network = '0x2';
      if (change === 'provider') s.replacement = {};
      if (change === 'identity') s.identity = 6;
      if (change === 'detached') a.card.isConnected = false;
    };
    await a.submit();
    assert.match(a.status(), /changed/);
    assert.equal(s.listeners.size, 0);
    assert.equal(s.calls.length, 0);
    assert.equal(a.wallet.nextDeposit(), 0);
    assert.equal((await s.mount()).nodes.previous.hidden, true);
  });
}

test('external refresh skips an active payment and account drift releases the unsent call', async () => {
  const s = browser(), a = await s.mount();
  const releases = [];
  let scans = 0;
  a.wallet.sync = async () => { scans++; };
  a.wallet.withdraw = async () => {
    await a.refresh();
    s.accounts = [pool];
    return { call: { to: pool, data: '0x' }, release: (opts) => releases.push(opts) };
  };
  const form = a.nodes.withdraw;
  Object.assign(form, { self: { checked: true }, amount: { value: '0.01' }, to: { value: pool } });
  await form.submit({ target: form });
  assert.match(a.status(), /changed/);
  assert.equal(scans, 0);
  assert.equal(s.calls.length, 0);
  assert.deepEqual(releases, [{ unsent: true }]);
  await a.refresh();
  assert.equal(scans, 1);
});

test('only a definite provider refusal marks a prepared payment unsent after handoff', async () => {
  for (const code of [4001, 4900]) {
    const s = browser(), a = await s.mount(), released = [];
    s.send = () => { throw { code }; };
    a.wallet.withdraw = async () => ({ call: { to: pool, data: '0x' }, release: (opts) => released.push(opts) });
    const form = a.nodes.withdraw;
    Object.assign(form, { self: { checked: true }, amount: { value: '0.01' }, to: { value: pool } });
    await form.submit({ target: form });
    assert.equal(s.calls.length, 1);
    assert.deepEqual(released, [code === 4001 ? { unsent: true } : undefined]);
  }
});

test('handoff accepts equivalent chain quantities and keeps the canonical transaction chain', async () => {
  for (const network of [1, '1', '0x01']) {
    const s = browser(), a = await s.mount();
    s.network = network;
    await a.submit();
    assert.equal(s.calls.length, 1);
    assert.equal(s.calls[0].chainId, '0x1');
  }
});

test('handoff refuses a non-quantity even when BigInt would coerce it to the expected chain', async () => {
  const s = browser(), a = await s.mount();
  s.onAccounts = () => { s.network = true; };
  await a.submit();
  assert.match(a.status(), /changed/);
  assert.equal(s.calls.length, 0);
  assert.equal(a.wallet.nextDeposit(), 0);
});

test('host refresh visibly blocks payment and restores prior controls on success and failure', async () => {
  const s = browser(), a = await s.mount();
  const [submit, unavailable] = a.card.querySelectorAll('button');
  unavailable.disabled = true;
  a.nodes.status.textContent = 'Check your previous transaction.';
  for (const fail of [false, true]) {
    let finish;
    const wait = new Promise(resolve => { finish = resolve; });
    a.wallet.sync = async () => { await wait; if (fail) throw Error('offline'); };
    const reading = a.refresh();
    assert.equal(submit.disabled, true);
    assert.equal(a.nodes.reading.textContent, 'Reading pool v2…');
    await a.submit();
    assert.equal(s.calls.length, 0);
    finish();
    if (fail) await assert.rejects(reading, /offline/);
    else await reading;
    assert.equal(a.nodes.reading.textContent, '');
    assert.equal(a.status(), 'Check your previous transaction.');
    assert.equal(submit.disabled, false);
    assert.equal(unavailable.disabled, true);
    assert.equal(s.calls.length, 0);
  }
});
