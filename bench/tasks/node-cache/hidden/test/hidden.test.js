'use strict';
const test = require('node:test');
const assert = require('node:assert');
const { Cache } = require('../cache.js');

function clock() {
  const state = { time: 1000 };
  return { now: () => state.time, advance: (ms) => { state.time += ms; } };
}

/** A loader whose promises are settled by hand, to control what is in flight. */
function manual() {
  const calls = [];
  const loader = (key) => new Promise((resolve, reject) => calls.push({ key, resolve, reject }));
  return { calls, loader };
}

const tick = () => new Promise((resolve) => setImmediate(resolve));

test('a fresh value is not loaded again', async () => {
  const { now, advance } = clock();
  const cache = new Cache({ ttlMs: 100, now });
  let loads = 0;
  const loader = async () => ++loads;
  assert.strictEqual(await cache.get('a', loader), 1);
  advance(99);
  assert.strictEqual(await cache.get('a', loader), 1);
  advance(1);
  assert.strictEqual(await cache.get('a', loader), 2);
  assert.deepStrictEqual(cache.stats(), { hits: 1, misses: 2, loads: 2, evictions: 0 });
});

test('simultaneous gets share one load', async () => {
  const cache = new Cache({ ttlMs: 100, now: clock().now });
  const { calls, loader } = manual();
  const all = [cache.get('a', loader), cache.get('a', loader), cache.get('b', loader), cache.get('a', loader)];
  await tick();
  assert.deepStrictEqual(calls.map((c) => c.key), ['a', 'b']);
  calls[0].resolve('A');
  calls[1].resolve('B');
  assert.deepStrictEqual(await Promise.all(all), ['A', 'A', 'B', 'A']);
  assert.deepStrictEqual(cache.stats(), { hits: 0, misses: 4, loads: 2, evictions: 0 });
});

test('a failed load reaches every waiter and is not cached', async () => {
  const cache = new Cache({ ttlMs: 100, now: clock().now });
  const { calls, loader } = manual();
  const first = cache.get('a', loader);
  const second = cache.get('a', loader);
  await tick();
  const boom = new Error('boom');
  calls[0].reject(boom);
  await assert.rejects(first, boom);
  await assert.rejects(second, boom);
  assert.strictEqual(await cache.get('a', async () => 'ok'), 'ok');
  assert.strictEqual(cache.stats().loads, 2);
});

test('a stale value is served at once while one reload runs', async () => {
  const { now, advance } = clock();
  const cache = new Cache({ ttlMs: 100, staleMs: 50, now });
  await cache.get('a', async () => 'old');
  advance(120);
  const { calls, loader } = manual();
  assert.strictEqual(await cache.get('a', loader), 'old');
  assert.strictEqual(await cache.get('a', loader), 'old');
  await tick();
  assert.strictEqual(calls.length, 1, 'one reload in the background');
  calls[0].resolve('new');
  await tick();
  assert.strictEqual(await cache.get('a', loader), 'new');
  assert.strictEqual(calls.length, 1);
  assert.deepStrictEqual(cache.stats(), { hits: 3, misses: 1, loads: 2, evictions: 0 });
});

test('a failed reload keeps the stale value until the stale period ends', async () => {
  const { now, advance } = clock();
  const cache = new Cache({ ttlMs: 100, staleMs: 50, now });
  await cache.get('a', async () => 'old');
  advance(110);
  const { calls, loader } = manual();
  assert.strictEqual(await cache.get('a', loader), 'old');
  await tick();
  calls[0].reject(new Error('down'));
  await tick();
  assert.strictEqual(await cache.get('a', async () => { throw new Error('still down'); }), 'old');
  await tick();
  advance(50);
  assert.strictEqual(await cache.get('a', async () => 'fresh'), 'fresh');
});

test('past the stale period a get waits for the load', async () => {
  const { now, advance } = clock();
  const cache = new Cache({ ttlMs: 100, staleMs: 50, now });
  await cache.get('a', async () => 'old');
  advance(150);
  assert.strictEqual(await cache.get('a', async () => 'new'), 'new');
  const noStale = new Cache({ ttlMs: 100, now });
  await noStale.get('a', async () => 'old');
  advance(100);
  assert.strictEqual(await noStale.get('a', async () => 'new'), 'new');
});

test('the least recently used value is evicted', async () => {
  const cache = new Cache({ ttlMs: 1000, maxEntries: 2, now: clock().now });
  let loads = 0;
  const loader = async (key) => `${key}${++loads}`;
  await cache.get('a', loader);
  await cache.get('b', loader);
  await cache.get('a', loader);          // a is now the most recent
  await cache.get('c', loader);          // evicts b
  assert.strictEqual(await cache.get('a', loader), 'a1');
  assert.strictEqual(await cache.get('c', loader), 'c3');
  assert.strictEqual(await cache.get('b', loader), 'b4');   // loaded again, evicts a
  assert.strictEqual(cache.stats().evictions, 2);
  assert.strictEqual(await cache.get('a', loader), 'a5');
});

test('invalidate and clear forget values', async () => {
  const cache = new Cache({ ttlMs: 1000, now: clock().now });
  let loads = 0;
  const loader = async () => ++loads;
  await cache.get('a', loader);
  await cache.get('b', loader);
  cache.invalidate('a');
  assert.strictEqual(await cache.get('a', loader), 3);
  assert.strictEqual(await cache.get('b', loader), 2);
  cache.clear();
  assert.strictEqual(await cache.get('b', loader), 4);
});

test('a load in flight for an invalidated key does not come back', async () => {
  const cache = new Cache({ ttlMs: 1000, now: clock().now });
  const { calls, loader } = manual();
  const waiting = cache.get('a', loader);
  await tick();
  cache.invalidate('a');
  calls[0].resolve('late');
  assert.strictEqual(await waiting, 'late', 'the waiter still gets its value');
  assert.strictEqual(await cache.get('a', async () => 'after'), 'after');
});

test('a loader that throws synchronously is a rejection', async () => {
  const cache = new Cache({ ttlMs: 100, now: clock().now });
  await assert.rejects(cache.get('a', () => { throw new Error('sync'); }), /sync/);
  assert.strictEqual(await cache.get('a', () => 'plain value'), 'plain value');
});
