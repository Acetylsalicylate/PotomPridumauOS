/* Process-local state and the guest's UTC clock. */
#include "platform.h"
#include <errno.h>
#include <limits.h>
#include <pwd.h>
#include <signal.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/utsname.h>
#include <time.h>
#include <unistd.h>

_Noreturn void _Exit(int status) { potom_exit(status); }

int raise(int sig)
{
    if (sig == SIGABRT) abort();
    errno = ENOSYS;
    return -1;
}

pid_t getpid(void)
{
    int64_t id = potom_getpid();
    // The synchronous serial runner has no process table entry.
    return id < 0 ? 1 : (pid_t)id;
}

pid_t getsid(pid_t id)
{
    if (!id || id == getpid()) return getpid();
    errno = ENOSYS;
    return -1;
}

int gethostname(char *name, size_t size)
{
    static const char host[] = "potom";
    if (size < sizeof host) { errno = ENAMETOOLONG; return -1; }
    memcpy(name, host, sizeof host);
    return 0;
}

int uname(struct utsname *info)
{
    *info = (struct utsname){.sysname = "PotomPridumauOS", .machine = "x86_64"};
    return gethostname(info->nodename, sizeof info->nodename);
}

/* No account database. POSIX distinguishes a missing entry from an error. */
int getpwnam_r(const char *name, struct passwd *pwd, char *buf, size_t size, struct passwd **result)
{
    *result = NULL;
    return 0;
}

int getpwuid_r(uid_t id, struct passwd *pwd, char *buf, size_t size, struct passwd **result)
{
    *result = NULL;
    return 0;
}

int mprotect(void *addr, size_t length, int protection) { errno = ENOTSUP; return -1; }
int posix_madvise(void *addr, size_t length, int advice) { return ENOTSUP; }

/* POSIX (int-returning) signature used by the SDK headers. */
int sdk_strerror_r(int code, char *buffer, size_t size) __asm__("strerror_r");
int sdk_strerror_r(int code, char *buffer, size_t size)
{
    const char *message = strerror(code);
    size_t length = strlen(message);
    if (size) {
        size_t n = length < size ? length : size - 1;
        memcpy(buffer, message, n);
        buffer[n] = 0;
    }
    return length < size ? 0 : ERANGE;
}

/* Non-cryptographic PRNG, including LLVM's temporary name generation. */
static uint64_t state = 1;
void srand(unsigned seed) { __atomic_store_n(&state, seed, __ATOMIC_RELAXED); }
int rand(void)
{
    uint64_t old = __atomic_load_n(&state, __ATOMIC_RELAXED), next;
    do {
        next = old * UINT64_C(6364136223846793005) + 1;
    } while (!__atomic_compare_exchange_n(&state, &old, next, 0, __ATOMIC_RELAXED, __ATOMIC_RELAXED));
    return (int)(next >> 33);
}

struct tm *gmtime(const time_t *time) { return localtime(time); }
struct tm *gmtime_r(const time_t *time, struct tm *result) { return localtime_r(time, result); }
char *asctime(const struct tm *t) { static char text[26]; return asctime_r(t, text); }
char *ctime(const time_t *time) { static char text[26]; return ctime_r(time, text); }

int clock_gettime(clockid_t id, struct timespec *out)
{
    if (id == CLOCK_REALTIME) {
        *out = (struct timespec){.tv_sec = time(NULL)};
    } else if (id == CLOCK_MONOTONIC) {
        uint64_t ns = potom_nanos();
        *out = (struct timespec){ns / 1000000000, ns % 1000000000};
    } else {
        errno = EINVAL;
        return -1;
    }
    return 0;
}

int nanosleep(const struct timespec *duration, struct timespec *remaining)
{
    if (duration->tv_sec < 0 || (unsigned long)duration->tv_nsec >= 1000000000) {
        errno = EINVAL;
        return -1;
    }
    time_t seconds = duration->tv_sec;
    while (seconds > 3600) {
        potom_pause_ms(3600000);
        seconds -= 3600;
    }
    unsigned ms = seconds * 1000 + (duration->tv_nsec + 999999) / 1000000;
    if (ms) potom_pause_ms(ms);
    if (remaining) *remaining = (struct timespec){0};
    return 0;
}
