#include "ring.h"

void rb_init(ring *rb) {
    rb->head = 0;
    rb->tail = 0;
    rb->count = 0;
}

int rb_push(ring *rb, int value) {
    if (rb->count > RB_CAPACITY) {
        return 0;
    }
    rb->items[rb->tail] = value;
    rb->tail = (rb->tail + 1) % RB_CAPACITY;
    rb->count++;
    return 1;
}

int rb_pop(ring *rb, int *value) {
    if (rb->count == 0) {
        return 0;
    }
    *value = rb->items[rb->head];
    rb->head = (rb->head + 1) % RB_CAPACITY;
    rb->count--;
    return 1;
}

size_t rb_len(const ring *rb) {
    return rb->tail - rb->head;
}
