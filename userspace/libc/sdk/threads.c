#include "../locks.h"
#include <errno.h>
#include <pthread.h>
#include <stdlib.h>
#include <string.h>

enum { KEY_COUNT = 128, DTOR_PASSES = 4 };
typedef struct Thread Thread;
struct Thread {
    Thread *next;
    uint64_t id;
    void *(*entry)(void *);
    void *arg, *result;
    int error, done, detached;
    void *values[KEY_COUNT];
};

// Kernel IDs never repeat. Keep pointer-sized results here because THREAD_END
// carries a 32-bit exit code. Detached records live until both sides finish.
static Thread initial = {.id = 1};
static Thread *threads = &initial;
static Lock registry;
static struct { int used; void (*destroy)(void *); } keys[KEY_COUNT];
extern int potom_main_errno;
extern int *(*potom_errno_hook)(void);

static Thread **lookup(uint64_t id)
{
    Thread **p = &threads;
    while (*p && (*p)->id != id) p = &(*p)->next;
    return p;
}

static int *thread_errno(void)
{
    uint64_t id = current_tid();
    if (id == 1) return &potom_main_errno;
    lock(&registry);
    Thread *t = *lookup(id);
    unlock(&registry);
    return &t->error;
}

pthread_t pthread_self(void) { return (pthread_t)current_tid(); }
#undef pthread_equal
int pthread_equal(pthread_t a, pthread_t b) { return a == b; }
int sched_yield(void) { potom_thread_yield(0, 0, 0); return 0; }

int pthread_key_create(pthread_key_t *key, void (*destroy)(void *))
{
    lock(&registry);
    for (unsigned i = 0; i < KEY_COUNT; ++i) {
        if (keys[i].used) continue;
        keys[i].used = 1;
        keys[i].destroy = destroy;
        *key = i;
        unlock(&registry);
        return 0;
    }
    unlock(&registry);
    return EAGAIN;
}

int pthread_key_delete(pthread_key_t key)
{
    lock(&registry);
    int valid = key < KEY_COUNT && keys[key].used;
    if (valid) {
        keys[key].used = 0;
        for (Thread *t = threads; t; t = t->next) t->values[key] = NULL;
    }
    unlock(&registry);
    return valid ? 0 : EINVAL;
}

void *pthread_getspecific(pthread_key_t key)
{
    lock(&registry);
    void *value = key < KEY_COUNT && keys[key].used
        ? (*lookup(current_tid()))->values[key] : NULL;
    unlock(&registry);
    return value;
}

int pthread_setspecific(pthread_key_t key, const void *value)
{
    lock(&registry);
    int valid = key < KEY_COUNT && keys[key].used;
    if (valid) (*lookup(current_tid()))->values[key] = (void *)value;
    unlock(&registry);
    return valid ? 0 : EINVAL;
}

_Noreturn void pthread_exit(void *value)
{
    uint64_t id = current_tid();
    lock(&registry);
    Thread *t = *lookup(id);
    for (int pass = 0; pass < DTOR_PASSES; ++pass) {
        int called = 0;
        for (int i = 0; i < KEY_COUNT; ++i) {
            void *arg = t->values[i];
            void (*destroy)(void *) = keys[i].destroy;
            if (!arg || !destroy) continue;
            t->values[i] = NULL;
            unlock(&registry);
            destroy(arg);
            called = 1;
            lock(&registry);
        }
        if (!called) break;
    }
    t->result = value;
    t->done = 1;
    int discard = t->detached;
    if (discard) *lookup(id) = t->next;
    unlock(&registry);
    if (discard && t != &initial) free(t);
    potom_thread_end(0, 0, 0);
    potom_exit(0);
}

static _Noreturn void start(Thread *t)
{
    // Wait for the parent to publish the ID and detach state.
    lock(&registry);
    unlock(&registry);
    pthread_exit(t->entry(t->arg));
}

typedef struct { size_t stack; int detached; } Attr;
_Static_assert(sizeof(Attr) <= sizeof(pthread_attr_t), "pthread_attr_t");

static Attr attributes(const pthread_attr_t *attr)
{
    Attr a = {.stack = 2 * 1024 * 1024};
    if (attr) memcpy(&a, attr, sizeof a);
    return a;
}

int pthread_attr_init(pthread_attr_t *attr)
{
    Attr a = attributes(NULL);
    memset(attr, 0, sizeof *attr);
    memcpy(attr, &a, sizeof a);
    return 0;
}
int pthread_attr_destroy(pthread_attr_t *attr) { return 0; }
int pthread_attr_setstacksize(pthread_attr_t *attr, size_t size)
{
    // The guest musl headers define PTHREAD_STACK_MIN as 2048.
    if (size < 2048) return EINVAL;
    Attr a = attributes(attr);
    a.stack = size;
    memcpy(attr, &a, sizeof a);
    return 0;
}
int pthread_attr_getstacksize(const pthread_attr_t *attr, size_t *size)
{
    *size = attributes(attr).stack;
    return 0;
}
int pthread_attr_setdetachstate(pthread_attr_t *attr, int state)
{
    if (state != PTHREAD_CREATE_JOINABLE && state != PTHREAD_CREATE_DETACHED) return EINVAL;
    Attr a = attributes(attr);
    a.detached = state;
    memcpy(attr, &a, sizeof a);
    return 0;
}
int pthread_attr_getdetachstate(const pthread_attr_t *attr, int *state)
{
    *state = attributes(attr).detached;
    return 0;
}

int pthread_create(pthread_t *thread, const pthread_attr_t *attr,
                   void *(*entry)(void *), void *arg)
{
    Attr a = attributes(attr);
    int saved = errno;
    Thread *t = calloc(1, sizeof *t);
    if (!t) {
        errno = saved;
        return EAGAIN;
    }
    t->entry = entry;
    t->arg = arg;
    t->detached = a.detached == PTHREAD_CREATE_DETACHED;
    lock(&registry);
    int64_t id = potom_thread_start((uintptr_t)start, (uintptr_t)t,
                                    a.stack < 16384 ? 16384 : a.stack);
    if (id > 0) {
        if (!__atomic_load_n(&potom_multithreaded, __ATOMIC_RELAXED)) {
            potom_errno_hook = thread_errno;
            __atomic_store_n(&potom_multithreaded, 1, __ATOMIC_RELEASE);
        }
        t->id = id;
        t->next = threads;
        threads = t;
        *thread = (pthread_t)id;
        if (t->detached) potom_thread_release(id, 0, 0);
    }
    unlock(&registry);
    if (id > 0) return 0;
    free(t);
    return id == -ENOMEM ? EAGAIN : -id;
}

int pthread_join(pthread_t thread, void **value)
{
    int64_t rc = potom_thread_join((uintptr_t)thread, 0, 0);
    if (rc < 0) return -rc;
    lock(&registry);
    Thread **p = lookup((uintptr_t)thread);
    Thread *t = *p;
    if (t) *p = t->next;
    unlock(&registry);
    if (!t) return ESRCH;
    if (value) *value = t->result;
    if (t != &initial) free(t);
    return 0;
}

int pthread_detach(pthread_t thread)
{
    lock(&registry);
    Thread **p = lookup((uintptr_t)thread);
    Thread *t = *p;
    int64_t rc = t ? potom_thread_release(t->id, 0, 0) : -ESRCH;
    int discard = !rc && t->done;
    if (!rc) t->detached = 1;
    if (discard) *p = t->next;
    unlock(&registry);
    if (discard && t != &initial) free(t);
    return -rc;
}
