'use strict';
const test = require('node:test');
const assert = require('node:assert');
const { Cache } = require('../cache.js');

test('get returns what the loader gives', async () => {
  const cache = new Cache({ ttlMs: 1000 });
  assert.strictEqual(await cache.get('a', async () => 42), 42);
});
