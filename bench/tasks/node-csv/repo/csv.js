'use strict';

/** Parses CSV text into an array of rows, each an array of strings. */
function parseCsv(text) {
  return text.split('\n').map((line) => line.split(','));
}

module.exports = { parseCsv };
