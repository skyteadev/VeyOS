CC ?= gcc
CFLAGS = -nostdlib -ffreestanding -fno-builtin -fno-stack-protector -fno-pie -mno-sse -mno-mmx -m64 -mcmodel=large -Os -Wall -Wextra
all: isolation-test
start.o: start.S Makefile
	$(CC) $(CFLAGS) -c $< -o $@
test.o: test.c Makefile
	$(CC) $(CFLAGS) -c $< -o $@
isolation-test: start.o test.o linker.ld
	$(CC) -nostdlib -static -no-pie -Wl,-n -Wl,--build-id=none -Wl,-s -T linker.ld start.o test.o -o $@
.PHONY: all
