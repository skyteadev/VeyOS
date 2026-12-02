CC ?= gcc
CFLAGS = -nostdlib -ffreestanding -fno-builtin -fno-stack-protector -fno-pie -mno-sse -mno-mmx -m64 -mcmodel=large -Os -Wall -Wextra
LINK = -nostdlib -static -no-pie -Wl,-n -Wl,--build-id=none -Wl,-s -T linker.ld
all: compat-test compat-native
start.o: start.S Makefile
	$(CC) $(CFLAGS) -c $< -o $@
test.o: test.c Makefile
	$(CC) $(CFLAGS) -c $< -o $@
start-native.o: start.S Makefile
	$(CC) $(CFLAGS) -DNATIVE -c $< -o $@
test-native.o: test.c Makefile
	$(CC) $(CFLAGS) -DNATIVE -c $< -o $@
compat-test: start.o test.o linker.ld
	$(CC) $(LINK) start.o test.o -o $@
compat-native: start-native.o test-native.o linker.ld
	$(CC) $(LINK) start-native.o test-native.o -o $@
	python3 -c "from pathlib import Path; p=Path('$@'); b=bytearray(p.read_bytes()); b[7]=0xfe; p.write_bytes(b)"
.PHONY: all
