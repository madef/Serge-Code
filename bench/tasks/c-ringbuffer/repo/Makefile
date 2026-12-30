CFLAGS = -Wall -Wextra -Werror -O1 -fsanitize=address,undefined

test: test_ring
	./test_ring

test_ring: test_ring.c ring.c ring.h
	$(CC) $(CFLAGS) -o test_ring test_ring.c ring.c

clean:
	rm -f test_ring

.PHONY: test clean
