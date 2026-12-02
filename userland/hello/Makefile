CC ?= gcc
CFLAGS = -nostdlib -ffreestanding -fno-builtin -fno-stack-protector -fno-pie -no-pie -mno-sse -mno-mmx -Wall -Wextra -O2 -m64 -mcmodel=large
LDFLAGS = -nostdlib -static -no-pie -Wl,-n -Wl,-s -Wl,--build-id=none -T linker.ld

all: hello

start.o: start.S Makefile
	$(CC) $(CFLAGS) -c start.S -o start.o

hello.o: hello.c Makefile
	$(CC) $(CFLAGS) -c hello.c -o hello.o

hello: start.o hello.o linker.ld
	$(CC) $(LDFLAGS) start.o hello.o -o hello

clean:
	rm -f *.o hello

.PHONY: all clean
