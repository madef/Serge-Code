'use strict';
const test = require('node:test');
const assert = require('node:assert');
const { slugify } = require('../slug.js');

test('accents become plain letters', () => {
  assert.strictEqual(slugify('Été à Paris'), 'ete-a-paris');
  assert.strictEqual(slugify('Crème brûlée, façon Noël'), 'creme-brulee-facon-noel');
});

test('runs of separators give one dash', () => {
  assert.strictEqual(slugify('a  b --- c__d'), 'a-b-c-d');
  assert.strictEqual(slugify('rock & roll'), 'rock-roll');
});

test('no dash at the ends', () => {
  assert.strictEqual(slugify('  -- Hello! -- '), 'hello');
  assert.strictEqual(slugify('¿Qué?'), 'que');
});

test('digits are kept', () => {
  assert.strictEqual(slugify('Top 10 of 2026'), 'top-10-of-2026');
});

test('empty and symbol-only input', () => {
  assert.strictEqual(slugify(''), '');
  assert.strictEqual(slugify('!!!'), '');
});

test('maxLength cuts at a word boundary', () => {
  assert.strictEqual(slugify('the quick brown fox jumps', { maxLength: 15 }), 'the-quick-brown');
  assert.strictEqual(slugify('the quick brown fox jumps', { maxLength: 14 }), 'the-quick');
  assert.strictEqual(slugify('the quick brown fox jumps', { maxLength: 100 }), 'the-quick-brown-fox-jumps');
});

test('maxLength cuts inside a single long word', () => {
  assert.strictEqual(slugify('anticonstitutionnellement', { maxLength: 8 }), 'anticons');
});

test('maxLength never leaves a trailing dash', () => {
  assert.strictEqual(slugify('ab cd', { maxLength: 3 }), 'ab');
});
