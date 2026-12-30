'use strict';

class Cache {
  constructor(options = {}) {
    this.ttlMs = options.ttlMs ?? Infinity;
    this.staleMs = options.staleMs ?? 0;
    this.maxEntries = options.maxEntries ?? Infinity;
    this.now = options.now ?? Date.now;
    this.values = new Map();    // key -> { value, at }, in order of use
    this.flights = new Map();   // key -> { promise, token }
    this.counts = { hits: 0, misses: 0, loads: 0, evictions: 0 };
  }

  load(key, loader) {
    const running = this.flights.get(key);
    if (running) return running.promise;
    this.counts.loads++;
    const flight = {};
    flight.promise = new Promise((resolve) => resolve(loader(key))).then(
      (value) => {
        // Invalidated meanwhile: the flight is no longer the current one.
        if (this.flights.get(key) === flight) {
          this.flights.delete(key);
          this.values.delete(key);
          this.values.set(key, { value, at: this.now() });
          while (this.values.size > this.maxEntries) {
            this.values.delete(this.values.keys().next().value);
            this.counts.evictions++;
          }
        }
        return value;
      },
      (error) => {
        if (this.flights.get(key) === flight) this.flights.delete(key);
        throw error;
      },
    );
    this.flights.set(key, flight);
    return flight.promise;
  }

  async get(key, loader) {
    const entry = this.values.get(key);
    if (entry) {
      const age = this.now() - entry.at;
      if (age < this.ttlMs + this.staleMs) {
        this.counts.hits++;
        this.values.delete(key);
        this.values.set(key, entry);
        if (age >= this.ttlMs) this.load(key, loader).catch(() => {});
        return entry.value;
      }
    }
    this.counts.misses++;
    return this.load(key, loader);
  }

  invalidate(key) {
    this.values.delete(key);
    this.flights.delete(key);
  }

  clear() {
    this.values.clear();
    this.flights.clear();
  }

  stats() {
    return { ...this.counts };
  }
}

module.exports = { Cache };
