/* Single-threaded QEMU runtime; no scheduler or timer interrupts in measurements. */
#include <stddef.h>
#include <stdint.h>
#include <errno.h>

extern uint8_t __data_start[], __data_end[], __data_load[];
extern uint8_t __bss_start[], __bss_end[], __tls_start[], __heap_start[], __heap_end[];
extern uint8_t __stack_top[];
extern void (*__init_array_start[])(void), (*__init_array_end[])(void);
extern int main(void);

static int semi(int operation, const void *argument) {
    register int r0 __asm__("r0") = operation;
    register const void *r1 __asm__("r1") = argument;
    __asm__ volatile("bkpt 0xab" : "+r"(r0) : "r"(r1) : "memory");
    return r0;
}

void bench_write(const char *text) {
    semi(4, text);
}

__attribute__((noreturn)) void _exit(int status) {
    const uint32_t arguments[] = {0x20026, (uint32_t)status};
    semi(0x20, arguments);
    for (;;) {
    }
}

__attribute__((noreturn)) void bench_fail(const char *message) {
    bench_write("BENCH_ERROR: ");
    bench_write(message);
    bench_write("\n");
    _exit(1);
}

void abort(void) {
    bench_fail("abort");
}

void *__aeabi_read_tp(void) {
    return __tls_start - 8;
}

void *sbrk(ptrdiff_t amount) {
    static uint8_t *current;
    if (!current)
        current = __heap_start;
    if (amount < 0 || (size_t)amount > (size_t)(__heap_end - current)) {
        errno = ENOMEM;
        return (void *)-1;
    }
    void *previous = current;
    current += amount;
    return previous;
}

/* TLS objects live until this one-thread guest exits. */
int __cxa_thread_atexit_impl(void (*destructor)(void *), void *object, void *dso) {
    (void)destructor;
    (void)object;
    (void)dso;
    return 0;
}

/* CMSDK timer0: 25 MHz on AN385, 20 MHz on AN505. No IRQ is enabled. */
#ifdef BENCH_M33
#define TIMER_BASE 0x50000000u
#else
#define TIMER_BASE 0x40000000u
#endif
static volatile uint32_t *const timer = (volatile uint32_t *)TIMER_BASE;

__attribute__((noinline)) uint32_t bench_ticks(void) {
    __asm__ volatile("" ::: "memory");
    return timer[1];
}

static void fault(void) {
    bench_fail("CPU fault");
}

__attribute__((naked, noinline)) static void calibration_nops(void) {
    __asm__ volatile(".rept 10000\nnop\n.endr\nbx lr");
}

static void calibrate(void) {
    uint32_t start = bench_ticks();
    calibration_nops();
    uint32_t elapsed = start - bench_ticks();
#ifdef BENCH_M33
    const uint32_t expected = 200;
#else
    const uint32_t expected = 250;
#endif
    /* Fixed icount shift=0 assigns one virtual ns per guest instruction. */
    if (elapsed < expected || elapsed > expected + 3)
        bench_fail("timer calibration failed");
    bench_write("{\"type\":\"calibration\",\"passed\":true}\n");
}

void Reset_Handler(void) {
    __asm__ volatile("cpsid i" ::: "memory");
#ifdef BENCH_M33
    *(volatile uint32_t *)0xe000ed88 |= 0xfu << 20; /* CP10/CP11 access. */
    __asm__ volatile("dsb\nisb" ::: "memory");
#endif
    for (uint8_t *to = __data_start, *from = __data_load; to < __data_end;)
        *to++ = *from++;
    for (uint8_t *to = __bss_start; to < __bss_end;)
        *to++ = 0;
    timer[0] = 0;
    timer[2] = UINT32_MAX;
    timer[0] = 1;
    for (void (**init)(void) = __init_array_start; init < __init_array_end; ++init)
        (*init)();
    bench_write("{\"type\":\"boot\"}\n");
    calibrate();
    _exit(main());
}

__attribute__((section(".vectors"), used)) const uintptr_t vectors[] = {
    (uintptr_t)__stack_top,
    (uintptr_t)Reset_Handler,
    (uintptr_t)fault,
    (uintptr_t)fault,
    (uintptr_t)fault,
    (uintptr_t)fault,
    (uintptr_t)fault,
    (uintptr_t)fault,
    0,
    0,
    0,
    (uintptr_t)fault,
    (uintptr_t)fault,
    0,
    (uintptr_t)fault,
    (uintptr_t)fault,
};
