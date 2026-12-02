CC ?= gcc
CFLAGS = -nostdlib -ffreestanding -fno-builtin -fno-stack-protector -fno-pie -no-pie -mno-sse -mno-mmx -Wall -Wextra -O2 -m64 -mcmodel=large
LDFLAGS = -nostdlib -static -no-pie -Wl,-n -Wl,-s -Wl,--build-id=none -T linker.ld

all: sched-test

start.o: start.S Makefile
	$(CC) $(CFLAGS) -c start.S -o start.o

sched_test.o: sched_test.c Makefile
	$(CC) $(CFLAGS) -c sched_test.c -o sched_test.o

sched-test: start.o sched_test.o linker.ld
	$(CC) $(LDFLAGS) start.o sched_test.o -o sched-test

clean:
	rm -f *.o sched-test

.PHONY: all clean
