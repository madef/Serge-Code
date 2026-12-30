'use strict';

/** Turns a title into a URL slug: lower case, words joined by dashes. */
function slugify(text) {
  return text
    .toLowerCase()
    .replace(/[^a-z0-9 ]/g, '')
    .replace(/ /g, '-');
}

module.exports = { slugify };
