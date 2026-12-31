// Build with -pthread -fno-builtin. Run in a managed desktop session.
#define _GNU_SOURCE
#ifndef _REENTRANT
#error Compile the pthread test with -pthread
#endif
#include <errno.h>
#include <math.h>
#include <pthread.h>
#include <sched.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define CHECK(x) do { if (!(x)) { printf("FAIL line %d: %s\n", __LINE__, #x); exit(1); } } while (0)
enum { N = 12, ROUNDS = 32 };
static pthread_mutex_t mutex = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t cond = PTHREAD_COND_INITIALIZER;
static pthread_rwlock_t rw = PTHREAD_RWLOCK_INITIALIZER;
static pthread_once_t once = PTHREAD_ONCE_INIT;
static pthread_barrier_t barrier;
static pthread_key_t key;
static int calls, ready, go, total;
static atomic_int destructors, leaders, detached;
static FILE *stream;
static long last_clock;

// Check raw return values before libc translates negative errno numbers.
enum { MONOTONIC_NS = 2, SLEEP = 5, WAIT_WORD = 70 };
static long call(long nr, long a, long b, long c)
{
    __asm__ volatile("int $0x80" : "+a"(nr) : "D"(a), "S"(b), "d"(c) : "memory");
    return nr;
}

static long now(void) { return call(MONOTONIC_NS, 0, 0, 0); }

static void check_waits(void)
{
    uint32_t word = 7;
    CHECK(call(-1, 0, 0, 0) == -ENOSYS);
    CHECK(call(SLEEP, 0, 1000000000, 0) == -EINVAL);
    CHECK(call(SLEEP, 0, 0, 0) == 0);
    CHECK(call(WAIT_WORD, (long)&word + 1, 7, 0) == -EFAULT);
    CHECK(call(WAIT_WORD, (long)&word, 8, -1) == 1);
    CHECK(call(WAIT_WORD, (long)&word, 7, 0) == 0);
    long start = now();
    CHECK(call(SLEEP, 0, 1000000, 0) == 0);
    long middle = now();
    CHECK(middle - start >= 1000000);
    CHECK(call(WAIT_WORD, (long)&word, 7, 1500000) == 0);
    last_clock = now();
    CHECK(last_clock - middle >= 1500000);
    printf("waits: PASS (sleep %ld ns, word %ld ns)\n", middle - start, last_clock - middle);
}

static void init(void) { ++calls; }
static void destroy(void *value)
{
    CHECK(!pthread_getspecific(key));
    if (value != &key) CHECK(!pthread_setspecific(key, &key));
    atomic_fetch_add(&destructors, 1);
}

static void *worker(void *arg)
{
    int id = (uintptr_t)arg;
    CHECK(!pthread_setspecific(key, arg));
    CHECK(!pthread_once(&once, init));
    CHECK(!pthread_mutex_lock(&mutex));
    ++ready;
    CHECK(!pthread_cond_broadcast(&cond));
    while (!go) CHECK(!pthread_cond_wait(&cond, &mutex));
    CHECK(!pthread_mutex_unlock(&mutex));
    // Overlap timed waits of different lengths while other threads run.
    long duration = (id + 1) * 250000L;
    long start = now();
    if (id & 1) {
        CHECK(call(SLEEP, 0, duration, 0) == 0);
    } else {
        uint32_t word = 0;
        CHECK(call(WAIT_WORD, (long)&word, 0, duration) == 0);
    }
    CHECK(now() - start >= duration);
    errno = 100 + id;
    for (int i = 0; i < ROUNDS; ++i) {
        int rc = pthread_barrier_wait(&barrier);
        CHECK(!rc || rc == PTHREAD_BARRIER_SERIAL_THREAD);
        if (rc) atomic_fetch_add(&leaders, 1);
        CHECK(errno == 100 + id && pthread_getspecific(key) == arg);
        unsigned char *p = malloc(64);
        CHECK(p);
        memset(p, id, 64);
        sched_yield();
        p = realloc(p, 256 + id);
        CHECK(p && p[0] == id && p[63] == id);
        free(p);
        if (!(i % 8)) {
            void *aligned;
            CHECK(!posix_memalign(&aligned, 64, 4096));
            CHECK(!((uintptr_t)aligned & 63));
            memset(aligned, id, 4096);
            free(aligned);
        }
        CHECK(!pthread_rwlock_wrlock(&rw));
        // Ordered samples from different threads must share a time base.
        long sample = now();
        CHECK(sample >= last_clock);
        last_clock = sample;
        ++total;
        CHECK(!pthread_rwlock_unlock(&rw));
        CHECK(!pthread_rwlock_rdlock(&rw));
        CHECK(total > i * N);
        CHECK(!pthread_rwlock_unlock(&rw));
        flockfile(stream);
        CHECK(fputc(id, stream) == id);
        CHECK(fputc(id, stream) == id);
        funlockfile(stream);
    }
    void *result = (void *)(UINT64_C(0x1234567800000000) + id);
    if (id & 1) pthread_exit(result);
    return result;
}

static void *finish(void *arg)
{
    atomic_fetch_add(&detached, 1);
    return arg;
}

int main(void)
{
    check_waits();
    CHECK(lrint(2.5) == 2 && llrint(-3.5) == -4);
    CHECK(lrintf(-2.5f) == -2 && llrintf(3.5f) == 4);
    CHECK(lround(2.5) == 3 && llround(-2.5) == -3);
    CHECK(lroundf(-2.5f) == -3 && llroundf(2.5f) == 3);
    CHECK(logb(0x1p-1074) == -1074 && scalblnf(1, 3) == 8);
    CHECK(ceilf(-0.5f) == 0 && signbit(ceilf(-0.5f)));
    CHECK(isinf(logbf(0)) && isnan(logb(NAN)));
    unsigned mxcsr, down;
    __asm__ volatile ("stmxcsr %0" : "=m"(mxcsr));
    down = (mxcsr & ~0x6020u) | 0x2000u;
    __asm__ volatile ("ldmxcsr %0" :: "m"(down));
    CHECK(nearbyint(-1.1) == -2 && nearbyintf(1.9f) == 1);
    unsigned after;
    __asm__ volatile ("stmxcsr %0" : "=m"(after));
    CHECK(!(after & 0x20));
    CHECK(lrint(-1.1) == -2 && lround(-1.1) == -1);
    __asm__ volatile ("ldmxcsr %0" :: "m"(mxcsr));
    int q;
    CHECK(remquo(7, 2, &q) == -1 && q == 4);
    CHECK(fabs(sin(0.5) - 0.479425538604203) < 1e-14);
    puts("math: PASS");

    // Exercise the mmap-backed allocator path before and after enabling SMP.
    void *arena = malloc(2 * 1024 * 1024);
    CHECK(arena);
    free(arena);
    pthread_mutexattr_t ma;
    pthread_mutex_t rec;
    CHECK(!pthread_mutexattr_init(&ma));
    CHECK(!pthread_mutexattr_settype(&ma, PTHREAD_MUTEX_RECURSIVE));
    CHECK(!pthread_mutex_init(&rec, &ma));
    CHECK(!pthread_mutex_lock(&rec) && !pthread_mutex_trylock(&rec));
    CHECK(!pthread_mutex_unlock(&rec) && !pthread_mutex_unlock(&rec));
    CHECK(!pthread_mutex_destroy(&rec));
    CHECK(!pthread_mutexattr_settype(&ma, PTHREAD_MUTEX_ERRORCHECK));
    CHECK(!pthread_mutex_init(&rec, &ma));
    CHECK(!pthread_mutex_lock(&rec));
    CHECK(pthread_mutex_lock(&rec) == EDEADLK && pthread_mutex_trylock(&rec) == EBUSY);
    CHECK(!pthread_mutex_unlock(&rec) && pthread_mutex_unlock(&rec) == EPERM);
    CHECK(!pthread_mutex_destroy(&rec));
    CHECK(!pthread_mutexattr_destroy(&ma));
    CHECK(!pthread_mutex_lock(&mutex));
    struct timespec expired = {0};
    CHECK(pthread_cond_timedwait(&cond, &mutex, &expired) == ETIMEDOUT);
    pthread_condattr_t ca;
    pthread_cond_t timed;
    CHECK(!pthread_condattr_init(&ca));
    CHECK(!pthread_condattr_setclock(&ca, CLOCK_MONOTONIC));
    CHECK(!pthread_cond_init(&timed, &ca));
    struct timespec deadline;
    CHECK(!clock_gettime(CLOCK_MONOTONIC, &deadline));
    deadline.tv_nsec += 10000000;
    if (deadline.tv_nsec >= 1000000000) {
        deadline.tv_nsec -= 1000000000;
        ++deadline.tv_sec;
    }
    CHECK(pthread_cond_timedwait(&timed, &mutex, &deadline) == ETIMEDOUT);
    CHECK(!pthread_cond_destroy(&timed) && !pthread_condattr_destroy(&ca));
    CHECK(!pthread_mutex_unlock(&mutex));

    char *bytes;
    size_t length;
    stream = open_memstream(&bytes, &length);
    CHECK(stream);
    CHECK(!pthread_key_create(&key, destroy));
    CHECK(!pthread_barrier_init(&barrier, NULL, N));
    pthread_t threads[N];
    errno = 42;
    for (uintptr_t i = 0; i < N; ++i)
        CHECK(!pthread_create(&threads[i], NULL, worker, (void *)(i + 1)));
    CHECK(!pthread_mutex_lock(&mutex));
    while (ready != N) CHECK(!pthread_cond_wait(&cond, &mutex));
    go = 1;
    CHECK(!pthread_cond_broadcast(&cond));
    CHECK(!pthread_mutex_unlock(&mutex));
    for (int i = 0; i < N; ++i) {
        void *result;
        CHECK(!pthread_join(threads[i], &result));
        CHECK((uintptr_t)result == UINT64_C(0x1234567800000001) + i);
    }
    CHECK(errno == 42 && calls == 1 && total == N * ROUNDS);
    arena = malloc(2 * 1024 * 1024);
    CHECK(arena);
    free(arena);
    CHECK(errno == 42);
    CHECK(destructors == 2 * N && leaders == ROUNDS);
    CHECK(!pthread_key_delete(key) && !pthread_barrier_destroy(&barrier));
    CHECK(!fclose(stream) && length == 2 * N * ROUNDS);
    for (size_t i = 0; i < length; i += 2) CHECK(bytes[i] == bytes[i + 1]);
    free(bytes);
    pthread_attr_t attr;
    CHECK(!pthread_attr_init(&attr));
    CHECK(!pthread_attr_setstacksize(&attr, 128 * 1024));
    CHECK(!pthread_attr_setdetachstate(&attr, PTHREAD_CREATE_DETACHED));
    CHECK(!pthread_create(&threads[0], &attr, finish, NULL));
    CHECK(!pthread_attr_destroy(&attr));
    CHECK(!pthread_create(&threads[1], NULL, finish, NULL));
    CHECK(!pthread_detach(threads[1]));
    while (atomic_load(&detached) < 2) sched_yield();
    puts("pthreads: PASS");
    return 0;
}
