/* libc++ uses these operations even with LLVM_ENABLE_THREADS=OFF. Mutexes
   track ownership by the only execution context in a process. */
#include <errno.h>
#include <limits.h>
#include <pthread.h>
#include <string.h>

typedef struct { unsigned count; int type; } State;
_Static_assert(sizeof(State) <= sizeof(pthread_mutex_t), "mutex storage");
_Static_assert(sizeof(int) <= sizeof(pthread_mutexattr_t), "attribute storage");

pthread_t pthread_self(void) { return (pthread_t)1; }

int pthread_mutexattr_init(pthread_mutexattr_t *attr)
{
    memset(attr, 0, sizeof *attr);
    return 0;
}

int pthread_mutexattr_settype(pthread_mutexattr_t *attr, int type)
{
    if (type != PTHREAD_MUTEX_NORMAL && type != PTHREAD_MUTEX_ERRORCHECK &&
        type != PTHREAD_MUTEX_RECURSIVE) return EINVAL;
    memcpy(attr, &type, sizeof type);
    return 0;
}

int pthread_mutexattr_destroy(pthread_mutexattr_t *attr) { return 0; }

int pthread_mutex_init(pthread_mutex_t *mutex, const pthread_mutexattr_t *attr)
{
    State state = {0};
    if (attr) memcpy(&state.type, attr, sizeof state.type);
    memset(mutex, 0, sizeof *mutex);
    memcpy(mutex, &state, sizeof state);
    return 0;
}

int pthread_mutex_trylock(pthread_mutex_t *mutex)
{
    State state;
    memcpy(&state, mutex, sizeof state);
    if (state.count && state.type != PTHREAD_MUTEX_RECURSIVE) return EBUSY;
    if (state.count == UINT_MAX) return EAGAIN;
    ++state.count;
    memcpy(mutex, &state, sizeof state);
    return 0;
}

int pthread_mutex_lock(pthread_mutex_t *mutex)
{
    int result = pthread_mutex_trylock(mutex);
    return result == EBUSY ? EDEADLK : result;
}

int pthread_mutex_unlock(pthread_mutex_t *mutex)
{
    State state;
    memcpy(&state, mutex, sizeof state);
    if (!state.count) return EPERM;
    --state.count;
    memcpy(mutex, &state, sizeof state);
    return 0;
}

int pthread_mutex_destroy(pthread_mutex_t *mutex)
{
    State state;
    memcpy(&state, mutex, sizeof state);
    return state.count ? EBUSY : 0;
}

int pthread_once(pthread_once_t *state, void (*initialize)(void))
{
    if (*state == 1) return EDEADLK;
    if (!*state) {
        *state = 1;
        initialize();
        *state = 2;
    }
    return 0;
}

int pthread_cond_broadcast(pthread_cond_t *cond) { return 0; }
int pthread_cond_signal(pthread_cond_t *cond) { return 0; }
int pthread_cond_init(pthread_cond_t *cond, const pthread_condattr_t *attr)
{
    memset(cond, 0, sizeof *cond);
    return 0;
}
int pthread_cond_destroy(pthread_cond_t *cond) { return 0; }
int pthread_cond_wait(pthread_cond_t *cond, pthread_mutex_t *mutex) { return ENOTSUP; }
int pthread_cond_timedwait(pthread_cond_t *cond, pthread_mutex_t *mutex,
                           const struct timespec *deadline) { return ENOTSUP; }

// libc++ can instantiate both branches of std::async even for deferred
// work. Never report a successful thread launch in a single-thread guest.
int pthread_create(pthread_t *thread, const pthread_attr_t *attr,
                   void *(*start)(void *), void *arg) { return ENOSYS; }
int pthread_join(pthread_t thread, void **value) { return ENOSYS; }
int pthread_detach(pthread_t thread) { return ENOSYS; }

// The main thread's key slots live until process exit. Returning from main
// (as opposed to pthread_exit) does not run TSD destructors.
enum { KEY_COUNT = 128 };
static struct { int used; const void *value; } keys[KEY_COUNT];
int pthread_key_create(pthread_key_t *key, void (*destroy)(void *))
{
    for (unsigned i = 0; i < KEY_COUNT; ++i) {
        if (keys[i].used) continue;
        keys[i].used = 1;
        *key = i;
        return 0;
    }
    return EAGAIN;
}

int pthread_key_delete(pthread_key_t key)
{
    if (key >= KEY_COUNT || !keys[key].used) return EINVAL;
    keys[key].used = 0;
    keys[key].value = NULL;
    return 0;
}

void *pthread_getspecific(pthread_key_t key)
{
    return key < KEY_COUNT ? (void *)keys[key].value : NULL;
}

int pthread_setspecific(pthread_key_t key, const void *value)
{
    if (key >= KEY_COUNT || !keys[key].used) return EINVAL;
    keys[key].value = value;
    return 0;
}
