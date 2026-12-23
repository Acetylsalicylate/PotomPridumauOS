/* Extra file operations for the static SDK. Paths are UTF-8 byte strings. */
#include "platform.h"
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/statvfs.h>
#include <unistd.h>

static int checked(int64_t status)
{
    if (status < 0) { errno = -status; return -1; }
    return (int)status;
}

int chdir(const char *path) { return checked(potom_chdir(path, strlen(path))); }
int rmdir(const char *path) { return checked(potom_rmdir(path, strlen(path))); }
int fsync(int fd) { return checked(potom_sync(fd)); }
int fseeko(FILE *file, off_t offset, int origin) { return fseek(file, offset, origin); }
off_t ftello(FILE *file) { return ftell(file); }
int symlink(const char *target, const char *path) { errno = ENOTSUP; return -1; }
int statvfs(const char *path, struct statvfs *result) { errno = ENOTSUP; return -1; }

int remove(const char *path)
{
    int status = unlink(path);
    return status && errno == EISDIR ? rmdir(path) : status;
}

int rename(const char *old, const char *new)
{
    size_t a = strlen(old), b = strlen(new);
    int64_t rc = potom_rename(old, a, new, b);
    if (rc != -EEXIST) return checked(rc);

    // Kernel RENAME never overwrites. Keep a recoverable copy of the
    // destination until the second rename succeeds. This is not atomic
    // across a power loss, but avoids truncating an earlier build on error.
    struct stat src, dst;
    if (stat(old, &src) || stat(new, &dst)) return -1;
    if (src.st_dev == dst.st_dev && src.st_ino == dst.st_ino) return 0;
    if (S_ISDIR(src.st_mode) || S_ISDIR(dst.st_mode)) {
        errno = S_ISDIR(dst.st_mode) ? EISDIR : ENOTDIR;
        return -1;
    }
    char backup[PATH_MAX + 1];
    const char *slash = strrchr(new, '/');
    size_t prefix = slash ? (size_t)(slash - new) + 1 : 0;
    if (prefix + 17 > sizeof backup) { errno = ENAMETOOLONG; return -1; }
    memcpy(backup, new, prefix);
    for (unsigned i = 0; i < 32 && rc == -EEXIST; ++i) {
        int len = snprintf(backup + prefix, 17, ".old%08x.tmp", (unsigned)rand());
        if (len != 16) { errno = EIO; return -1; }
        rc = potom_rename(new, b, backup, prefix + len);
    }
    if (rc < 0) return checked(rc);
    rc = potom_rename(old, a, new, b);
    if (rc < 0) {
        if (potom_rename(backup, strlen(backup), new, b) < 0) rc = -EIO;
        return checked(rc);
    }
    return unlink(backup);
}

ssize_t readlink(const char *path, char *buf, size_t length)
{
    // Neither the boot archive nor the FAT volumes contain symbolic links.
    int64_t status = potom_stat(path, strlen(path));
    errno = status < 0 ? -status : EINVAL;
    return -1;
}

int isatty(int fd)
{
    if (potom_is_terminal(fd) == 1) return 1;
    errno = ENOTTY;
    return 0;
}

// The descriptor belongs to a single-threaded process. Preserve its position
// even on a short read or failed write.
static ssize_t transfer_at(int fd, void *buffer, size_t size, off_t offset, int writing)
{
    off_t saved = lseek(fd, 0, SEEK_CUR);
    if (saved < 0 || lseek(fd, offset, SEEK_SET) < 0) return -1;
    ssize_t n = writing ? write(fd, buffer, size) : read(fd, buffer, size);
    int error = errno;
    if (lseek(fd, saved, SEEK_SET) < 0) return -1;
    errno = error;
    return n;
}

ssize_t pread(int fd, void *buffer, size_t size, off_t offset)
{
    return transfer_at(fd, buffer, size, offset, 0);
}
ssize_t pwrite(int fd, const void *buffer, size_t size, off_t offset)
{
    return transfer_at(fd, (void *)buffer, size, offset, 1);
}

typedef struct {
    int fd;
    struct dirent entry;
} Directory;

DIR *opendir(const char *path)
{
    int fd = open(path, O_RDONLY | O_DIRECTORY);
    if (fd < 0) return NULL;
    Directory *dir = calloc(1, sizeof *dir);
    if (!dir) { close(fd); return NULL; }
    dir->fd = fd;
    return (DIR *)dir;
}

struct dirent *readdir(DIR *handle)
{
    Directory *dir = (Directory *)handle;
    unsigned char record[8 + NAME_MAX];
    int n = checked(potom_readdir(dir->fd, record, sizeof record));
    if (n <= 0) return NULL;
    if (n <= 8 || n > (int)sizeof record) { errno = EIO; return NULL; }
    uint64_t attr;
    memcpy(&attr, record, 8);
    struct dirent *entry = &dir->entry;
    entry->d_type = attr & (UINT64_C(1) << 32) ? DT_DIR : DT_REG;
    entry->d_reclen = sizeof *entry;
    ++entry->d_off;
    memcpy(entry->d_name, record + 8, n - 8);
    entry->d_name[n - 8] = 0;
    return entry;
}

int closedir(DIR *handle)
{
    Directory *dir = (Directory *)handle;
    int result = close(dir->fd);
    free(dir);
    return result;
}
