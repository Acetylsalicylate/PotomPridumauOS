/* BFD's host probes assume Linux. Fall back to stream I/O, C locale and
   process-local descriptors on PotomPridumauOS. */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <locale.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/resource.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

static char *empty_environment[] = { NULL };
char **environ = empty_environment;
char *getenv(const char *key) { return NULL; }
char *setlocale(int category, const char *name)
{
    if (name && *name && strcmp(name, "C") && strcmp(name, "POSIX")) return NULL;
    return "C";
}

void _exit(int code) { exit(code); }
char *strsignal(int sig) { return "signal"; }
__sighandler_t signal(int sig, __sighandler_t handler) { errno = ENOSYS; return SIG_ERR; }
int lstat(const char *path, struct stat *info) { return stat(path, info); }
uid_t getuid(void) { return 0; }
gid_t getgid(void) { return 0; }
mode_t umask(mode_t mask) { static mode_t current; mode_t old = current; current = mask; return old; }
int chmod(const char *path, mode_t mode) { errno = ENOTSUP; return -1; }
int fseeko64(FILE *file, off64_t pos, int whence) { return fseek(file, pos, whence); }
off64_t ftello64(FILE *file) { return ftell(file); }
int fcntl(int fd, int op, ...)
{
    if (op == F_GETFD) return FD_CLOEXEC;
    if (op == F_SETFD) return 0;
    errno = ENOTSUP;
    return -1;
}
long sysconf(int key)
{
    if (key == _SC_PAGESIZE) return 4096;
    if (key == _SC_OPEN_MAX) return 32;
    errno = EINVAL;
    return -1;
}
int getrlimit(__rlimit_resource_t key, struct rlimit *limit)
{
    if (key != RLIMIT_NOFILE) { errno = ENOSYS; return -1; }
    limit->rlim_cur = limit->rlim_max = sysconf(_SC_OPEN_MAX);
    return 0;
}
void *sbrk(intptr_t n) { errno = ENOSYS; return (void *)-1; }
void *mmap(void *at, size_t len, int prot, int flags, int fd, off_t pos)
{
    errno = ENOSYS;
    return MAP_FAILED;
}
int munmap(void *at, size_t len) { errno = ENOSYS; return -1; }
int ffs(int n) { return n ? __builtin_ctz((unsigned)n) + 1 : 0; }
void *mempcpy(void *dst, const void *src, size_t n) { return (char *)memcpy(dst, src, n) + n; }
size_t mbstowcs(wchar_t *dst, const char *src, size_t n)
{
    size_t i = 0;
    while (!dst || i < n) {
        if ((unsigned char)src[i] > 127) { errno = EILSEQ; return (size_t)-1; }
        if (dst) dst[i] = src[i];
        if (!src[i]) break;
        ++i;
    }
    return i;
}
size_t strftime(char *s, size_t n, const char *fmt, const struct tm *t)
{
    if (strcmp(fmt, "%Y-%m-%dT%H:%M:%S.000%z")) return 0;
    int len = snprintf(s, n, "%04d-%02d-%02dT%02d:%02d:%02d.000+0000",
                       t->tm_year + 1900, t->tm_mon + 1, t->tm_mday,
                       t->tm_hour, t->tm_min, t->tm_sec);
    return len >= 0 && (size_t)len < n ? len : 0;
}
