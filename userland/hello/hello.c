// Freestanding C userland binary for VeyOS VCL runtime testing.

typedef unsigned long long uint64_t;
typedef long long int64_t;

static inline int64_t syscall3(uint64_t num, uint64_t arg1, uint64_t arg2, uint64_t arg3) {
    int64_t ret;
    __asm__ volatile (
        "syscall"
        : "=a" (ret)
        : "a" (num), "D" (arg1), "S" (arg2), "d" (arg3)
        : "rcx", "r11", "memory"
    );
    return ret;
}

static inline void sys_exit(int code) {
    __asm__ volatile (
        "syscall"
        :
        : "a" (60), "D" (code)
        : "rcx", "r11", "memory"
    );
}

int main(int argc, char** argv) {
    (void)argc;
    (void)argv;

    const char msg[] = "Hello from VeyOS userland!\n";
    syscall3(1, 1, (uint64_t)msg, sizeof(msg) - 1); // SYS_write(1, msg, 27)

    sys_exit(0);
    return 0;
}
