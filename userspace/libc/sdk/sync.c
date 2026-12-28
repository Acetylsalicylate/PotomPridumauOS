#include "../locks.h"
#include <errno.h>
#include <limits.h>
#include <pthread.h>
#include <string.h>
#include <time.h>

// Both SDK musl headers and host glibc reserve opaque inline storage.
// Zero is the static initializer for the default locks.
#define STORAGE(name, type, object) \
    _Static_assert(sizeof(type) <= sizeof(object) && _Alignof(type) <= _Alignof(object), #object); \
    static inline type *name(object *p) { return (type *)(void *)p; }

// WAIT_WORD queues are local to the calling process.
#define PRIVATE_ATTR(kind) \
    int pthread_##kind##attr_setpshared(pthread_##kind##attr_t *a, int value) { \
        if (value == PTHREAD_PROCESS_SHARED) return ENOTSUP; \
        return value == PTHREAD_PROCESS_PRIVATE ? 0 : EINVAL; \
    } \
    int pthread_##kind##attr_getpshared(const pthread_##kind##attr_t *a, int *value) { \
        *value = PTHREAD_PROCESS_PRIVATE; \
        return 0; \
    }
PRIVATE_ATTR(mutex)
PRIVATE_ATTR(cond)
PRIVATE_ATTR(rwlock)
PRIVATE_ATTR(barrier)

int pthread_rwlockattr_init(pthread_rwlockattr_t *a) { memset(a, 0, sizeof *a); return 0; }
int pthread_rwlockattr_destroy(pthread_rwlockattr_t *a) { return 0; }
int pthread_barrierattr_init(pthread_barrierattr_t *a) { memset(a, 0, sizeof *a); return 0; }
int pthread_barrierattr_destroy(pthread_barrierattr_t *a) { return 0; }

typedef struct __attribute__((may_alias)) { Recursive r; int type; } Mutex;
STORAGE(mutex_of, Mutex, pthread_mutex_t)

int pthread_mutexattr_init(pthread_mutexattr_t *attr) { memset(attr, 0, sizeof *attr); return 0; }
int pthread_mutexattr_destroy(pthread_mutexattr_t *attr) { return 0; }
int pthread_mutexattr_gettype(const pthread_mutexattr_t *attr, int *type)
{
    memcpy(type, attr, sizeof *type);
    return 0;
}
int pthread_mutexattr_settype(pthread_mutexattr_t *attr, int type)
{
    if (type != PTHREAD_MUTEX_NORMAL && type != PTHREAD_MUTEX_ERRORCHECK &&
        type != PTHREAD_MUTEX_RECURSIVE) return EINVAL;
    memcpy(attr, &type, sizeof type);
    return 0;
}

int pthread_mutex_init(pthread_mutex_t *mutex, const pthread_mutexattr_t *attr)
{
    memset(mutex, 0, sizeof *mutex);
    if (attr) pthread_mutexattr_gettype(attr, &mutex_of(mutex)->type);
    return 0;
}
static int take(Mutex *m, int wait)
{
    uint64_t owner = __atomic_load_n(&m->r.owner, __ATOMIC_RELAXED);
    if (owner && owner == current_tid()) {
        if (m->type != PTHREAD_MUTEX_RECURSIVE) return wait ? EDEADLK : EBUSY;
        if (m->r.depth == UINT_MAX) return EAGAIN;
    }
    return acquire(&m->r, wait) ? 0 : EBUSY;
}
int pthread_mutex_lock(pthread_mutex_t *m) { return take(mutex_of(m), 1); }
int pthread_mutex_trylock(pthread_mutex_t *m) { return take(mutex_of(m), 0); }
int pthread_mutex_unlock(pthread_mutex_t *m)
{
    Recursive *r = &mutex_of(m)->r;
    if (__atomic_load_n(&r->owner, __ATOMIC_RELAXED) != current_tid()) return EPERM;
    release(r);
    return 0;
}
int pthread_mutex_destroy(pthread_mutex_t *m)
{
    return __atomic_load_n(&mutex_of(m)->r.gate.word, __ATOMIC_RELAXED) ? EBUSY : 0;
}

int pthread_once(pthread_once_t *state, void (*initialize)(void))
{
    int empty = 0;
    if (__atomic_compare_exchange_n(state, &empty, 1, 0, __ATOMIC_ACQUIRE, __ATOMIC_ACQUIRE)) {
        initialize();
        __atomic_store_n(state, 2, __ATOMIC_RELEASE);
        potom_signal_word((uintptr_t)state, UINT_MAX, 0);
    } else {
        while (__atomic_load_n(state, __ATOMIC_ACQUIRE) != 2)
            potom_wait_word((uintptr_t)state, 1, UINT64_MAX);
    }
    return 0;
}

typedef struct Waiter { struct Waiter *next; unsigned ready; } Waiter;
typedef struct __attribute__((may_alias)) {
    Lock gate;
    clockid_t clock;
    Waiter *head;
} Cond;
STORAGE(cond_of, Cond, pthread_cond_t)

int pthread_condattr_init(pthread_condattr_t *attr) { memset(attr, 0, sizeof *attr); return 0; }
int pthread_condattr_destroy(pthread_condattr_t *attr) { return 0; }
int pthread_condattr_setclock(pthread_condattr_t *attr, clockid_t clock)
{
    if (clock != CLOCK_REALTIME && clock != CLOCK_MONOTONIC) return EINVAL;
    memcpy(attr, &clock, sizeof clock);
    return 0;
}
int pthread_condattr_getclock(const pthread_condattr_t *attr, clockid_t *clock)
{
    memcpy(clock, attr, sizeof *clock);
    return 0;
}
int pthread_cond_init(pthread_cond_t *cond, const pthread_condattr_t *attr)
{
    memset(cond, 0, sizeof *cond);
    if (attr) pthread_condattr_getclock(attr, &cond_of(cond)->clock);
    return 0;
}
int pthread_cond_destroy(pthread_cond_t *cond) { return cond_of(cond)->head ? EBUSY : 0; }

// Publish each waiter before dropping the caller's mutex. The gate also
// protects the stack node until signal and timeout agree on the outcome.
static int notify(Cond *c, int all)
{
    lock(&c->gate);
    while (c->head) {
        Waiter *w = c->head;
        c->head = w->next;
        __atomic_store_n(&w->ready, 1, __ATOMIC_RELEASE);
        potom_signal_word((uintptr_t)&w->ready, 1, 0);
        if (!all) break;
    }
    unlock(&c->gate);
    return 0;
}
int pthread_cond_signal(pthread_cond_t *cond) { return notify(cond_of(cond), 0); }
int pthread_cond_broadcast(pthread_cond_t *cond) { return notify(cond_of(cond), 1); }

static int wait_on(Cond *c, pthread_mutex_t *m, const struct timespec *until)
{
    uint64_t ns = UINT64_MAX;
    if (until) {
        if ((unsigned long)until->tv_nsec >= 1000000000) return EINVAL;
        struct timespec now;
        if (clock_gettime(c->clock, &now)) return EINVAL;
        __int128 delta = ((__int128)until->tv_sec - now.tv_sec) * 1000000000
                         + until->tv_nsec - now.tv_nsec;
        ns = delta <= 0 ? 0 : delta >= UINT64_MAX ? UINT64_MAX - 1 : (uint64_t)delta;
    }
    lock(&c->gate);
    Waiter w = {.next = c->head};
    int rc = pthread_mutex_unlock(m);
    if (rc) { unlock(&c->gate); return rc; }
    c->head = &w;
    unlock(&c->gate);
    int64_t result = potom_wait_word((uintptr_t)&w.ready, 0, ns);
    lock(&c->gate);
    if (!w.ready) {
        Waiter **p = &c->head;
        while (*p != &w) p = &(*p)->next;
        *p = w.next;
        rc = result < 0 ? -result : ETIMEDOUT;
    }
    unlock(&c->gate);
    int err = pthread_mutex_lock(m);
    return err ? err : rc;
}
int pthread_cond_wait(pthread_cond_t *c, pthread_mutex_t *m) { return wait_on(cond_of(c), m, NULL); }
int pthread_cond_timedwait(pthread_cond_t *c, pthread_mutex_t *m, const struct timespec *until)
{
    return wait_on(cond_of(c), m, until);
}

typedef struct __attribute__((may_alias)) { unsigned users; } RW;
STORAGE(rw_of, RW, pthread_rwlock_t)
int pthread_rwlock_init(pthread_rwlock_t *rw, const pthread_rwlockattr_t *attr)
{
    memset(rw, 0, sizeof *rw);
    return 0;
}
int pthread_rwlock_destroy(pthread_rwlock_t *rw) { return rw_of(rw)->users ? EBUSY : 0; }
static int rw_take(RW *rw, int write, int wait)
{
    for (;;) {
        unsigned n = __atomic_load_n(&rw->users, __ATOMIC_RELAXED);
        if (n == UINT_MAX || (write && n)) {
            if (!wait) return EBUSY;
            potom_wait_word((uintptr_t)&rw->users, n, UINT64_MAX);
        } else if (n == UINT_MAX - 1) return EAGAIN;
        else if (__atomic_compare_exchange_n(&rw->users, &n, write ? UINT_MAX : n + 1,
                                             0, __ATOMIC_ACQUIRE, __ATOMIC_RELAXED)) return 0;
    }
}
int pthread_rwlock_rdlock(pthread_rwlock_t *rw) { return rw_take(rw_of(rw), 0, 1); }
int pthread_rwlock_wrlock(pthread_rwlock_t *rw) { return rw_take(rw_of(rw), 1, 1); }
int pthread_rwlock_tryrdlock(pthread_rwlock_t *rw) { return rw_take(rw_of(rw), 0, 0); }
int pthread_rwlock_trywrlock(pthread_rwlock_t *rw) { return rw_take(rw_of(rw), 1, 0); }
int pthread_rwlock_unlock(pthread_rwlock_t *rw)
{
    unsigned *users = &rw_of(rw)->users;
    unsigned n = __atomic_load_n(users, __ATOMIC_RELAXED);
    do {
        if (!n) return EPERM;
    } while (!__atomic_compare_exchange_n(users, &n, n == UINT_MAX ? 0 : n - 1,
                                           0, __ATOMIC_RELEASE, __ATOMIC_RELAXED));
    if (n == 1 || n == UINT_MAX) potom_signal_word((uintptr_t)users, UINT_MAX, 0);
    return 0;
}

typedef struct __attribute__((may_alias)) { Lock gate; unsigned count, arrived, phase; } Barrier;
STORAGE(barrier_of, Barrier, pthread_barrier_t)
int pthread_barrier_init(pthread_barrier_t *barrier, const pthread_barrierattr_t *attr, unsigned count)
{
    if (!count) return EINVAL;
    *barrier_of(barrier) = (Barrier){.count = count};
    return 0;
}
int pthread_barrier_destroy(pthread_barrier_t *b) { return barrier_of(b)->arrived ? EBUSY : 0; }
int pthread_barrier_wait(pthread_barrier_t *barrier)
{
    Barrier *b = barrier_of(barrier);
    lock(&b->gate);
    unsigned phase = __atomic_load_n(&b->phase, __ATOMIC_RELAXED);
    if (++b->arrived == b->count) {
        b->arrived = 0;
        __atomic_store_n(&b->phase, phase + 1, __ATOMIC_RELEASE);
        potom_signal_word((uintptr_t)&b->phase, UINT_MAX, 0);
        unlock(&b->gate);
        return PTHREAD_BARRIER_SERIAL_THREAD;
    }
    unlock(&b->gate);
    while (__atomic_load_n(&b->phase, __ATOMIC_ACQUIRE) == phase)
        potom_wait_word((uintptr_t)&b->phase, phase, UINT64_MAX);
    return 0;
}
