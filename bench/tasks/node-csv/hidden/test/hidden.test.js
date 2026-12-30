'use strict';
const test = require('node:test');
const assert = require('node:assert');
const { parseCsv } = require('../csv.js');

test('final newline adds no row', () => {
  assert.deepStrictEqual(parseCsv('a,b\nc,d\n'), [['a', 'b'], ['c', 'd']]);
});

test('CRLF line ends', () => {
  assert.deepStrictEqual(parseCsv('a,b\r\nc,d\r\n'), [['a', 'b'], ['c', 'd']]);
});

test('quoted field with a comma', () => {
  assert.deepStrictEqual(parseCsv('name,city\n"Doe, Jane",Paris'), [['name', 'city'], ['Doe, Jane', 'Paris']]);
});

test('doubled quote inside a quoted field', () => {
  assert.deepStrictEqual(parseCsv('"say ""hi""",x'), [['say "hi"', 'x']]);
});

test('newline inside a quoted field', () => {
  assert.deepStrictEqual(parseCsv('"line1\nline2",b\nc,d'), [['line1\nline2', 'b'], ['c', 'd']]);
});

test('empty fields are kept', () => {
  assert.deepStrictEqual(parseCsv('a,,c\n,,\n'), [['a', '', 'c'], ['', '', '']]);
  assert.deepStrictEqual(parseCsv('"",x'), [['', 'x']]);
});

test('empty text gives no row', () => {
  assert.deepStrictEqual(parseCsv(''), []);
});

test('a quoted field at the end of the text', () => {
  assert.deepStrictEqual(parseCsv('a,"b"'), [['a', 'b']]);
});

test('unterminated quote throws', () => {
  assert.throws(() => parseCsv('a,"b\nc'), Error);
});

test('spaces are data', () => {
  assert.deepStrictEqual(parseCsv(' a , b '), [[' a ', ' b ']]);
});
