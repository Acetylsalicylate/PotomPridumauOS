#pragma once
#include "platform.h"

// Single-threaded tools never need a syscall on the uncontended path.
extern unsigned potom_multithreaded;
static inline uint64_t current_tid(void)
{
    if (!__atomic_load_n(&potom_multithreaded, __ATOMIC_ACQUIRE)) return 1;
    return potom_thread_id(0, 0, 0);
}

typedef struct { unsigned word; } Lock;

static inline int try_lock(Lock *l)
{
    unsigned empty = 0;
    return __atomic_compare_exchange_n(&l->word, &empty, 1, 0, __ATOMIC_ACQUIRE, __ATOMIC_RELAXED);
}

static inline void lock(Lock *l)
{
    if (try_lock(l)) return;
    // 2 means there may be sleepers. Each successor passes on the wakeup.
    while (__atomic_exchange_n(&l->word, 2, __ATOMIC_ACQUIRE))
        potom_wait_word((uintptr_t)&l->word, 2, UINT64_MAX);
}

static inline void unlock(Lock *l)
{
    if (__atomic_exchange_n(&l->word, 0, __ATOMIC_RELEASE) == 2)
        potom_signal_word((uintptr_t)&l->word, 1, 0);
}

typedef struct { Lock gate; unsigned depth; uint64_t owner; } Recursive;

static inline int acquire(Recursive *l, int wait)
{
    uint64_t tid = current_tid();
    if (__atomic_load_n(&l->owner, __ATOMIC_RELAXED) != tid) {
        if (wait) lock(&l->gate);
        else if (!try_lock(&l->gate)) return 0;
        __atomic_store_n(&l->owner, tid, __ATOMIC_RELAXED);
    }
    ++l->depth;
    return 1;
}

static inline void release(Recursive *l)
{
    if (--l->depth) return;
    __atomic_store_n(&l->owner, 0, __ATOMIC_RELAXED);
    unlock(&l->gate);
}

static inline void release_guard(Recursive **l) { release(*l); }
#define GUARD(m) Recursive *guard __attribute__((cleanup(release_guard))) = (m); acquire(guard, 1)

static inline void unlock_guard(Lock **l) { unlock(*l); }
#define LOCK_GUARD(m) Lock *guard __attribute__((cleanup(unlock_guard))) = (m); lock(guard)
