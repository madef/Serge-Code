'use strict';
const test = require('node:test');
const assert = require('node:assert');
const { parseCsv } = require('../csv.js');

test('plain fields', () => {
  assert.deepStrictEqual(parseCsv('a,b\nc,d'), [['a', 'b'], ['c', 'd']]);
});
