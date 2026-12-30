#include <stdio.h>
#include "ring.h"

int main(void) {
    ring rb;
    int value = 0;
    rb_init(&rb);
    if (!rb_push(&rb, 7) || !rb_pop(&rb, &value) || value != 7) {
        printf("FAIL: push then pop\n");
        return 1;
    }
    printf("ok\n");
    return 0;
}
