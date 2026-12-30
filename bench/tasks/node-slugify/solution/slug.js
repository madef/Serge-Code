'use strict';

/** Turns a title into a URL slug: lower case, words joined by dashes. */
function slugify(text, options = {}) {
  let slug = text
    .normalize('NFD')
    .replace(/[̀-ͯ]/g, '')
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-+|-+$/g, '');
  const max = options.maxLength;
  if (max !== undefined && slug.length > max) {
    const cut = slug.slice(0, max);
    const boundary = slug[max] === '-' ? max : cut.lastIndexOf('-');
    slug = (boundary > 0 ? cut.slice(0, boundary) : cut).replace(/-+$/g, '');
  }
  return slug;
}

module.exports = { slugify };
