#ifndef RING_H
#define RING_H

#include <stddef.h>

#define RB_CAPACITY 4

/* A fixed-size queue of ints: first in, first out. */
typedef struct {
    int items[RB_CAPACITY];
    size_t head;  /* index of the oldest item */
    size_t tail;  /* index where the next item goes */
    size_t count; /* number of items stored */
} ring;

void rb_init(ring *rb);
/* Returns 1 if the item was stored, 0 if the buffer is full. */
int rb_push(ring *rb, int value);
/* Returns 1 and writes the oldest item to *value, or 0 if the buffer is empty. */
int rb_pop(ring *rb, int *value);
size_t rb_len(const ring *rb);

#endif
