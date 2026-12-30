'use strict';

class Cache {
  constructor(options = {}) {
    this.options = options;
  }

  async get(key, loader) {
    return loader(key);
  }
}

module.exports = { Cache };
