// Freestanding C userland binary for VeyOS scheduler testing.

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

    const char msg1[] = "[SCHED-TEST] Multi-tasking Ring 3 process active!\n";
    syscall3(1, 1, (uint64_t)msg1, sizeof(msg1) - 1);

    // Register integrity check: Canary value & RBP consistency
    volatile uint64_t canary = 0xCAFEBABE01234567ULL;
    volatile uint64_t rbp_val = 0;
    __asm__ volatile ("mov %%rbp, %0" : "=r" (rbp_val));

    // Busy-loop to trigger multiple timer interrupt preemptions without explicit yield
    volatile uint64_t count = 0;
    for (volatile uint64_t i = 0; i < 2000000; i++) {
        count += 1;
    }

    // Verify stack / local variables after timer preemption
    volatile uint64_t rbp_val_after = 0;
    __asm__ volatile ("mov %%rbp, %0" : "=r" (rbp_val_after));

    if (canary != 0xCAFEBABE01234567ULL || rbp_val != rbp_val_after || count == 0) {
        const char err_msg[] = "[SCHED-TEST] ERROR: Register corruption detected!\n";
        syscall3(1, 1, (uint64_t)err_msg, sizeof(err_msg) - 1);
        sys_exit(1);
    }

    const char msg2[] = "[SCHED-TEST] Preemptive execution verified successfully, terminating cleanly.\n";
    syscall3(1, 1, (uint64_t)msg2, sizeof(msg2) - 1);

    sys_exit(0);
    return 0;
}
