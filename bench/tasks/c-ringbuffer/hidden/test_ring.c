#include <stdio.h>
#include "ring.h"

static int failures = 0;
#define CHECK(cond, name) do { if (!(cond)) { printf("FAIL: %s\n", name); failures++; } } while (0)

int main(void) {
    ring rb;
    int value = 0;
    rb_init(&rb);
    CHECK(rb_len(&rb) == 0, "empty length");
    CHECK(rb_pop(&rb, &value) == 0, "pop on empty");

    for (int i = 1; i <= RB_CAPACITY; i++) {
        CHECK(rb_push(&rb, i) == 1, "push until full");
    }
    CHECK(rb_len(&rb) == RB_CAPACITY, "length when full");
    CHECK(rb_push(&rb, 99) == 0, "push on full is refused");
    CHECK(rb_len(&rb) == RB_CAPACITY, "length unchanged after refused push");
    CHECK(rb_pop(&rb, &value) == 1 && value == 1, "oldest item survives a refused push");

    /* Wrap the indices around several times. */
    for (int round = 0; round < 10; round++) {
        CHECK(rb_push(&rb, 100 + round) == 1, "push after pop");
        CHECK(rb_len(&rb) == RB_CAPACITY, "length after wrap");
        CHECK(rb_pop(&rb, &value) == 1, "pop after wrap");
        CHECK(rb_len(&rb) == RB_CAPACITY - 1, "length after wrap and pop");
    }
    size_t left = 0;
    int last = -1;
    while (rb_pop(&rb, &value)) {
        CHECK(value > last, "order is kept");
        last = value;
        left++;
    }
    CHECK(left == RB_CAPACITY - 1, "items left");
    CHECK(last == 109, "last item");
    CHECK(rb_len(&rb) == 0, "empty at the end");

    if (failures == 0) {
        printf("ok\n");
    }
    return failures != 0;
}
