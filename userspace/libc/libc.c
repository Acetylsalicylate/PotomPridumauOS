/* Shared C runtime for freestanding user programs. */
#include "platform.h"
#include "locks.h"

unsigned potom_multithreaded;
static Lock heap_lock;

#include <ctype.h>
#include <errno.h>
#include <time.h>
#include <fcntl.h>
#include <limits.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>
#include <sys/stat.h>
#include <sys/mman.h>
#include <unistd.h>

extern unsigned char __heap_start[];
extern unsigned char __heap_size[];

void *mmap(void *hint, size_t len, int prot, int flags, int fd, off_t offset)
{
    if (fd != -1 || offset != 0) { errno = ENOTSUP; return MAP_FAILED; }
    int64_t result = potom_mmap((uintptr_t)hint, len, prot, flags);
    if (result < 0) { errno = -result; return MAP_FAILED; }
    return (void *)(uintptr_t)result;
}

int munmap(void *address, size_t len)
{
    int64_t result = potom_munmap((uintptr_t)address, len);
    if (result < 0) { errno = -result; return -1; }
    return 0;
}

// Each arena has its own chain in address order for coalescing. Allocation
// searches only free blocks, never all the live objects in a compiler AST.
typedef struct Block {
    size_t size, mapped;
    struct Block *next, *prev;
    unsigned free;
} __attribute__((aligned(16))) Block;

// The intrusive list is stored in the payload while a block is free.
typedef struct { Block *next, *prev; } FreeLinks;
_Static_assert(sizeof(FreeLinks) <= 16, "minimum allocation holds free links");
static int initialized;
static Block *bins[64];
static uint64_t occupied;

static unsigned bin_for(size_t bytes)
{
    // Exact sizes up to 512 bytes, then (512, 1024], (1024, 2048], ...
    if (bytes <= 512) return (unsigned)(bytes / 16 - 1);
    unsigned exponent = 63 - __builtin_clzll(bytes - 1);
    unsigned bin = 32 + exponent - 9;
    return bin < 64 ? bin : 63;
}

static FreeLinks *links(Block *block) { return (FreeLinks *)(block + 1); }

static void insert_free(Block *block)
{
    unsigned i = bin_for(block->size);
    block->free = 1;
    *links(block) = (FreeLinks){bins[i], NULL};
    if (bins[i]) links(bins[i])->prev = block;
    bins[i] = block;
    occupied |= UINT64_C(1) << i;
}

static void remove_free(Block *block)
{
    unsigned i = bin_for(block->size);
    FreeLinks f = *links(block);
    if (f.prev) links(f.prev)->next = f.next;
    else bins[i] = f.next;
    if (f.next) links(f.next)->prev = f.prev;
    if (!bins[i]) occupied &= ~(UINT64_C(1) << i);
    block->free = 0;
}

static Block *find_block(size_t size)
{
    uint64_t available = occupied & (UINT64_MAX << bin_for(size));
    while (available) {
        Block *block = bins[__builtin_ctzll(available)];
        while (block && block->size < size) block = links(block)->next;
        if (block) {
            remove_free(block);
            return block;
        }
        available &= available - 1;
    }
    return NULL;
}

// Both blocks must be out of the free lists.
static void join_next(Block *block)
{
    Block *next = block->next;
    block->size += sizeof(Block) + next->size;
    block->next = next->next;
    if (block->next) block->next->prev = block;
}

static void merge_next(Block *block)
{
    if (block->next && block->next->free) {
        remove_free(block->next);
        join_next(block);
    }
}

static void split_block(Block *block, size_t size)
{
    if (block->size - size < sizeof(Block) + 16) return;
    Block *tail = (Block *)((unsigned char *)(block + 1) + size);
    *tail = (Block){block->size - size - sizeof(Block), 0, block->next, block, 0};
    if (tail->next) tail->next->prev = tail;
    block->next = tail;
    block->size = size;
    merge_next(tail);
    insert_free(tail);
}

// The public entry points acquire the heap lock once. Helpers may also
// manipulate adjacent headers, even when the payloads have different owners.
static void *allocate_locked(size_t size)
{
    if (size > SIZE_MAX - sizeof(Block) - 4095) { errno = ENOMEM; return NULL; }
    size = ((size ? size : 1) + 15) & ~(size_t)15;
    if (!initialized) {
        initialized = 1;
        size_t bytes = (size_t)__heap_size;
        if (bytes >= sizeof(Block) + 16) {
            Block *first = (Block *)__heap_start;
            *first = (Block){.size = bytes - sizeof(Block)};
            insert_free(first);
        }
    }
    Block *block = find_block(size);
    if (!block) {
        size_t bytes = (size + sizeof(Block) + 4095) & ~(size_t)4095;
        if (bytes < 1024 * 1024) bytes = 1024 * 1024;
        block = mmap(NULL, bytes, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
        if (block == MAP_FAILED) return NULL;
        *block = (Block){.size = bytes - sizeof(Block), .mapped = bytes};
    }
    split_block(block, size);
    return block + 1;
}

static void free_locked(void *ptr)
{
    if (!ptr) return;
    Block *block = (Block *)ptr - 1;
    if (block->prev && block->prev->free) {
        block = block->prev;
        remove_free(block);
        join_next(block);
    }
    merge_next(block);
    // Keep the arena reusable on failure. free must not modify errno,
    // even when releasing the last record of a detached thread.
    if (block->mapped && !block->next &&
        potom_munmap((uintptr_t)block, block->mapped) >= 0) return;
    insert_free(block);
}

void *malloc(size_t size)
{
    LOCK_GUARD(&heap_lock);
    return allocate_locked(size);
}

void free(void *ptr)
{
    LOCK_GUARD(&heap_lock);
    free_locked(ptr);
}

// Split off a reusable prefix so that even highly aligned allocations use
// the normal block header and can be passed to free() or realloc().
static void *allocate_aligned(size_t alignment, size_t size)
{
    LOCK_GUARD(&heap_lock);
    if (alignment <= 16) return allocate_locked(size);
    size_t extra = alignment + sizeof(Block) + 16;
    if (size > SIZE_MAX - extra) { errno = ENOMEM; return NULL; }
    void *raw = allocate_locked(size + extra);
    if (!raw) return NULL;
    uintptr_t payload = ((uintptr_t)raw + extra - 1) & ~(uintptr_t)(alignment - 1);
    Block *prefix = (Block *)raw - 1;
    split_block(prefix, payload - (uintptr_t)raw - sizeof(Block));
    Block *block = prefix->next;
    remove_free(block);
    free_locked(raw);
    split_block(block, ((size ? size : 1) + 15) & ~(size_t)15);
    return block + 1;
}

void *aligned_alloc(size_t alignment, size_t size)
{
    if (!alignment || (alignment & (alignment - 1)) || size % alignment) {
        errno = EINVAL;
        return NULL;
    }
    return allocate_aligned(alignment, size);
}

int posix_memalign(void **out, size_t alignment, size_t size)
{
    if (alignment < sizeof(void *) || (alignment & (alignment - 1))) return EINVAL;
    int saved = errno;
    void *p = allocate_aligned(alignment, size);
    errno = saved;
    if (!p) return ENOMEM;
    *out = p;
    return 0;
}

void *realloc(void *ptr, size_t size)
{
    LOCK_GUARD(&heap_lock);
    void *replacement;
    size_t old;
    if (!ptr) return allocate_locked(size);
    if (size == 0) { free_locked(ptr); return NULL; }
    Block *block = (Block *)ptr - 1;
    old = block->size;
    if (size <= old || (block->next && block->next->free &&
                        size <= old + sizeof(Block) + block->next->size)) {
        if (size > old) merge_next(block);
        split_block(block, (size + 15) & ~(size_t)15);
        return ptr;
    }
    replacement = allocate_locked(size);
    if (replacement) {
        memcpy(replacement, ptr, old);
        free_locked(ptr);
    }
    return replacement;
}

void *memcpy(void *dest, const void *src, size_t length)
{
    unsigned char *out = dest;
    const unsigned char *in = src;
    for (size_t i = 0; i < length; ++i) out[i] = in[i];
    return dest;
}

void *memset(void *dest, int value, size_t length)
{
    unsigned char *out = dest;
    for (size_t i = 0; i < length; ++i) out[i] = (unsigned char)value;
    return dest;
}

size_t strlen(const char *str)
{
    const char *s = str;
    while (*s) ++s;
    return s - str;
}

char *strcpy(char *dest, const char *src) { return memcpy(dest, src, strlen(src) + 1); }
char *strcat(char *dest, const char *src) { strcpy(dest + strlen(dest), src); return dest; }

char *strncpy(char *dest, const char *src, size_t length)
{
    size_t i = 0;
    while (i < length && src[i]) { dest[i] = src[i]; ++i; }
    while (i < length) dest[i++] = 0;
    return dest;
}

static int lower_ascii(int byte)
{
    return byte >= 'A' && byte <= 'Z' ? byte + ('a' - 'A') : byte;
}

static int compare(const char *a, const char *b, size_t count, int fold)
{
    while (count--) {
        int left = (unsigned char)*a++, right = (unsigned char)*b++;
        int difference = fold ? lower_ascii(left) - lower_ascii(right) : left - right;
        if (difference || left == 0) return difference;
    }
    return 0;
}

int strcmp(const char *a, const char *b) { return compare(a, b, SIZE_MAX, 0); }
int strncmp(const char *a, const char *b, size_t n) { return compare(a, b, n, 0); }
int strcasecmp(const char *a, const char *b) { return compare(a, b, SIZE_MAX, 1); }
int strncasecmp(const char *a, const char *b, size_t n) { return compare(a, b, n, 1); }

const int32_t **__ctype_toupper_loc(void)
{
    static Recursive init_lock;
    GUARD(&init_lock);
    static int32_t table[384];
    static const int32_t *base = table + 128;
    if (!table['A' + 128]) {
        for (int i = -128; i < 256; ++i)
            table[i + 128] = i >= 'a' && i <= 'z' ? i - ('a' - 'A') : i;
    }
    return &base;
}

int abs(int n) { return n < 0 ? (int)(0u - (unsigned)n) : n; }

static int whitespace(unsigned char c)
{
    return c == ' ' || (c >= '\t' && c <= '\r');
}

long strtol(const char *str, char **end, int radix)
{
    const char *begin = str;
    unsigned long value = 0;
    int negative, any = 0, digit;
    if (radix && (radix < 2 || radix > 36)) {
        errno = EINVAL;
        if (end) *end = (char *)begin;
        return 0;
    }
    while (whitespace(*str)) ++str;
    negative = *str == '-';
    if (*str == '-' || *str == '+') ++str;
    if ((radix == 0 || radix == 16) && str[0] == '0' && lower_ascii(str[1]) == 'x' &&
        ((str[2] >= '0' && str[2] <= '9') || (lower_ascii(str[2]) >= 'a' && lower_ascii(str[2]) <= 'f'))) {
        str += 2;
        radix = 16;
    } else if (!radix) {
        radix = *str == '0' ? 8 : 10;
    }
    while ((digit = (unsigned char)*str) != 0) {
        digit = digit >= '0' && digit <= '9' ? digit - '0' : lower_ascii(digit) - 'a' + 10;
        if (digit < 0 || digit >= radix || (!(*str >= '0' && *str <= '9') &&
            (lower_ascii(*str) < 'a' || lower_ascii(*str) > 'z'))) break;
        unsigned long limit = (unsigned long)LONG_MAX + negative;
        if (value > (limit - (unsigned)digit) / (unsigned)radix) {
            value = limit;
            errno = ERANGE;
        } else {
            value = value * (unsigned)radix + (unsigned)digit;
        }
        ++str;
        any = 1;
    }
    if (end) *end = (char *)(any ? str : begin);
    return negative ? (long)(0UL - value) : (long)value;
}

// A static executable has a single lifetime. Interleave atexit handlers
// and C++ destructors in reverse registration order, including handlers
// registered by a callback while the list is being drained.
typedef struct Handler {
    void (*plain)(void);
    void (*destructor)(void *);
    void *object;
    struct Handler *next;
} Handler;

static Handler *on_exit_list, *on_quick_exit_list;
static Lock handlers;

static int register_handler(Handler **list, void (*fn)(void), void (*dtor)(void *), void *object)
{
    Handler *entry = malloc(sizeof *entry);
    if (!entry) return -1;
    lock(&handlers);
    *entry = (Handler){fn, dtor, object, *list};
    *list = entry;
    unlock(&handlers);
    return 0;
}

static void run_handlers(Handler **list)
{
    for (;;) {
        lock(&handlers);
        Handler *top = *list;
        if (top) *list = top->next;
        unlock(&handlers);
        if (!top) break;
        Handler entry = *top;
        free(top);
        if (entry.plain) entry.plain();
        else entry.destructor(entry.object);
    }
}

int atexit(void (*fn)(void)) { return register_handler(&on_exit_list, fn, NULL, NULL); }
int at_quick_exit(void (*fn)(void)) { return register_handler(&on_quick_exit_list, fn, NULL, NULL); }

int __cxa_atexit(void (*dtor)(void *), void *object, void *dso)
{
    (void)dso;
    return register_handler(&on_exit_list, NULL, dtor, object);
}

void quick_exit(int status)
{
    run_handlers(&on_quick_exit_list);
    potom_exit(status);
}

void exit(int status)
{
    run_handlers(&on_exit_list);
#ifdef POTOM_CXX
    extern void (*__fini_array_start[])(void), (*__fini_array_end[])(void);
    for (void (**p)(void) = __fini_array_end; p != __fini_array_start;) (*--p)();
#endif
    potom_exit(status);
}

/* Path and I/O calls use the host C headers for their public types. */
// The filesystem ABI reports size and type but has no inode numbers. File
// caches (notably Clang's include guards) need the same identity from stat
// and fstat, including alternate paths to the same file. Open paths cannot
// be renamed in this OS. FAT lookup is case-insensitive for ASCII names.
static _Atomic uint64_t file_ids[3 + 32];

static uint64_t path_id(const char *name)
{
    char canonical[4096];
    int64_t count = potom_canonicalize(name, strlen(name), canonical, sizeof canonical);
    const char *path = count < 0 ? name : canonical;
    size_t len = count < 0 ? strlen(name) : (size_t)count;
    int fold = (len >= 6 && !memcmp(path, "/data/", 6)) ||
               (len >= 10 && !memcmp(path, "/packages/", 10));
    uint64_t hash = UINT64_C(14695981039346656037);
    for (size_t i = 0; i < len; ++i) {
        unsigned char byte = path[i];
        hash = (hash ^ (fold ? lower_ascii(byte) : byte)) * UINT64_C(1099511628211);
    }
    return hash;
}

static int metadata(int64_t attr, uint64_t id, struct stat *info)
{
    if (attr < 0) { errno = -attr; return -1; }
    memset(info, 0, sizeof *info);
    info->st_size = (uint32_t)attr;
    info->st_mode = (attr & (1LL << 32) ? S_IFDIR | 0111 : S_IFREG) | 0444;
    if (!(attr & (1LL << 33))) info->st_mode |= 0222;
    info->st_nlink = 1;
    info->st_dev = 1;
    info->st_ino = id;
    info->st_blksize = 4096;
    info->st_blocks = (info->st_size + 511) / 512;
    return 0;
}

int open(const char *path, int flags, ...)
{
    unsigned bits = 0;
    if ((flags & O_ACCMODE) != O_WRONLY) bits |= 2;
    if ((flags & O_ACCMODE) != O_RDONLY) bits |= 4;
    if (flags & O_APPEND) bits |= 8;
    if (flags & O_CREAT) bits |= 16;
    if (flags & O_TRUNC) bits |= 32;
    if (flags & O_EXCL) bits |= 64;
    if (flags & O_DIRECTORY) {
        if (bits != 2) { errno = EINVAL; return -1; }
        bits = 1;
    }
    int64_t result = potom_open(path, strlen(path), bits);
    if (result < 0) { errno = -result; return -1; }
    if ((size_t)result < sizeof file_ids / sizeof *file_ids)
        file_ids[result] = path_id(path);
    return (int)result;
}

int close(int fd)
{
    int64_t result = potom_close(fd);
    if (result < 0) { errno = -result; return -1; }
    return 0;
}

static ssize_t transfer(int fd, uintptr_t bytes, size_t length, int writing)
{
    size_t done = 0;
    while (done < length) {
        size_t count = length - done;
        int64_t result;
        if (count > 4096) count = 4096;
        if (writing)
            result = potom_write(fd, (const void *)(bytes + done), count);
        else
            result = potom_read(fd, (void *)(bytes + done), count);
        if (result == -11 && writing && (fd == 1 || fd == 2)) { potom_pause_ms(1); continue; }
        if (result < 0) { errno = -result; return done ? (ssize_t)done : -1; }
        if (!result) break;
        done += result;
        if (!writing && fd == STDIN_FILENO) break;
    }
    return done;
}

ssize_t read(int fd, void *buffer, size_t count) { return transfer(fd, (uintptr_t)buffer, count, 0); }
ssize_t write(int fd, const void *buffer, size_t count) { return transfer(fd, (uintptr_t)buffer, count, 1); }

off_t lseek(int fd, off_t offset, int origin)
{
    if (fd >= 0 && fd <= 2) { errno = ESPIPE; return -1; }
    int64_t result = potom_seek(fd, offset, origin);
    if (result < 0) { errno = -result; return -1; }
    return (off_t)result;
}

int fstat(int fd, struct stat *info)
{
    if (fd >= 0 && fd <= 2) {
        metadata(0, fd + 1, info);
        info->st_mode = S_IFCHR | (fd ? 0222 : 0444);
        return 0;
    }
    uint64_t id = (unsigned)fd < sizeof file_ids / sizeof *file_ids ? file_ids[fd] : 0;
    return metadata(potom_fstat(fd), id, info);
}

int access(const char *path, int mode)
{
    int64_t attr = potom_stat(path, strlen(path));
    if (attr < 0) { errno = -attr; return -1; }
    if ((mode & W_OK) && (attr & (1LL << 33))) { errno = EACCES; return -1; }
    return 0;
}

int mkdir(const char *path, mode_t mode)
{
    (void)mode;
    int64_t result = potom_mkdir(path, strlen(path));
    if (result < 0) { errno = -result; return -1; }
    return 0;
}

typedef struct {
    int fd, eof, error, pushed;
    char **bytes;
    size_t *length, capacity, position;
    Recursive mutex;
} Stream;

void flockfile(FILE *file) { acquire(&((Stream *)file)->mutex, 1); }
int ftrylockfile(FILE *file) { return !acquire(&((Stream *)file)->mutex, 0); }
void funlockfile(FILE *file) { release(&((Stream *)file)->mutex); }
#define STREAM_GUARD(file) GUARD(&((Stream *)(file))->mutex)

FILE *open_memstream(char **bytes, size_t *length)
{
    Stream *stream = malloc(sizeof *stream);
    if (!stream) return NULL;
    *bytes = malloc(1);
    if (!*bytes) { free(stream); return NULL; }
    **bytes = 0;
    *length = 0;
    *stream = (Stream){.fd = -1, .bytes = bytes, .length = length, .capacity = 1};
    return (FILE *)stream;
}

int fileno(FILE *file) { return ((Stream *)file)->fd; }
int fgetc(FILE *file) { return getc(file); }
int getchar(void) { return getc(stdin); }

int ungetc(int c, FILE *file)
{
    STREAM_GUARD(file);
    Stream *stream = (Stream *)file;
    if (c == EOF || stream->pushed) return EOF;
    stream->eof = 0;
    stream->pushed = (unsigned char)c + 1;
    return stream->pushed - 1;
}

char *fgets(char *s, int n, FILE *file)
{
    STREAM_GUARD(file);
    if (n <= 0) return NULL;
    int i = 0;
    while (i < n - 1) {
        int c = getc(file);
        if (c == EOF) {
            if (!i || ferror(file)) return NULL;
            break;
        }
        s[i++] = c;
        if (c == '\n') break;
    }
    s[i] = 0;
    return s;
}

static Stream console_in = {.fd = 0}, console_out = {.fd = 1}, console_error = {.fd = 2};
FILE *stdin = (FILE *)&console_in, *stdout = (FILE *)&console_out, *stderr = (FILE *)&console_error;

FILE *fopen(const char *path, const char *mode)
{
    if (!*mode || !strchr("rwa", *mode)) { errno = EINVAL; return NULL; }
    int fd = open(path, (strchr(mode, '+') ? O_RDWR : mode[0] == 'r' ? O_RDONLY : O_WRONLY)
                  | (strchr(mode, 'x') ? O_EXCL : 0)
                  | (mode[0] == 'w' ? O_CREAT | O_TRUNC : mode[0] == 'a' ? O_CREAT | O_APPEND : 0));
    if (fd < 0) return NULL;
    FILE *stream = fdopen(fd, mode);
    if (!stream) close(fd);
    return stream;
}

FILE *fdopen(int fd, const char *mode)
{
    (void)mode;
    Stream *stream;
    if (fd < 0) return NULL;
    stream = malloc(sizeof *stream);
    if (!stream) { errno = ENOMEM; return NULL; }
    *stream = (Stream){.fd = fd};
    return (FILE *)stream;
}

int fclose(FILE *file)
{
    int result;
    if (file == stdin || file == stdout || file == stderr) return 0;
    result = ((Stream *)file)->bytes ? 0 : close(fileno(file));
    free(file);
    return result;
}

size_t fread(void *buffer, size_t size, size_t count, FILE *file)
{
    STREAM_GUARD(file);
    Stream *stream = (Stream *)file;
    if (!size || !count || count > SIZE_MAX / size) return 0;
    size_t prefix = 0;
    if (stream->pushed) {
        *(unsigned char *)buffer = stream->pushed - 1;
        stream->pushed = 0;
        prefix = 1;
    }
    // Raw reads support nonblocking applications. A stdio consumer such
    // as scanf or std::cin should wait for input instead of seeing EOF.
    ssize_t result;
    for (;;) {
        result = read(stream->fd, (char *)buffer + prefix, count * size - prefix);
        if (result >= 0 || stream->fd != STDIN_FILENO || errno != EAGAIN) break;
        if (prefix) return prefix / size;
        potom_pause_ms(5);
    }
    if (result < 0) stream->error = 1;
    if (result >= 0 && (size_t)result + prefix < count * size) stream->eof = 1;
    if (result >= 0) result += prefix;
    return result < 0 ? 0 : (size_t)result / size;
}

int getc(FILE *file)
{
    unsigned char byte;
    return fread(&byte, 1, 1, file) ? byte : EOF;
}

int fseek(FILE *file, long offset, int origin)
{
    STREAM_GUARD(file);
    Stream *stream = (Stream *)file;
    if (stream->bytes) {
        long base = origin == SEEK_SET ? 0 : origin == SEEK_CUR ? stream->position : *stream->length;
        if (__builtin_add_overflow(base, offset, &offset) || offset < 0) return -1;
        stream->position = offset;
        return 0;
    }
    if (origin == SEEK_CUR && stream->pushed && __builtin_sub_overflow(offset, 1L, &offset))
        return -1;
    if (lseek(stream->fd, offset, origin) < 0) return -1;
    stream->pushed = 0;
    stream->eof = 0;
    return 0;
}

long ftell(FILE *file)
{
    STREAM_GUARD(file);
    Stream *s = (Stream *)file;
    if (s->bytes) return (long)s->position;
    long pos = lseek(s->fd, 0, SEEK_CUR);
    return pos > 0 && s->pushed ? pos - 1 : pos;
}
int feof(FILE *file) { STREAM_GUARD(file); return ((Stream *)file)->eof; }
void clearerr(FILE *file)
{
    STREAM_GUARD(file);
    Stream *s = (Stream *)file;
    s->error = s->eof = 0;
}
void rewind(FILE *file) { STREAM_GUARD(file); fseek(file, 0, SEEK_SET); clearerr(file); }
int fflush(FILE *file)
{
    // Writes are unbuffered, but wait for a concurrent write to finish.
    if (file) { flockfile(file); funlockfile(file); }
    return 0;
}
void setbuf(FILE *file, char *buffer) { (void)file; (void)buffer; }

/* The config reader uses one bounded key/value pair per line. */
int fscanf(FILE *file, const char *format, ...)
{
    STREAM_GUARD(file);
    va_list args;
    char *key, *value;
    int c;
    size_t n = 0;
    if (strcmp(format, "%79s %99[^\n]\n")) return EOF;
    do { c = getc(file); } while (c >= 0 && whitespace(c));
    if (c < 0) return EOF;
    va_start(args, format);
    key = va_arg(args, char *);
    value = va_arg(args, char *);
    va_end(args);
    do {
        if (n < 79) key[n++] = c;
        c = getc(file);
    } while (c >= 0 && !whitespace(c));
    key[n] = '\0';
    while (c == ' ' || c == '\t') c = getc(file);
    n = 0;
    while (c >= 0 && c != '\n' && c != '\r') {
        if (n < 99) value[n++] = c;
        c = getc(file);
    }
    value[n] = '\0';
    return n ? 2 : 1;
}

int sscanf(const char *str, const char *format, ...)
{
    va_list args;
    char *end;
    long value = strtol(str, &end, !strcmp(format, "%x") ? 16 : 0);
    if (end == str) return 0;
    va_start(args, format);
    *va_arg(args, int *) = (int)value;
    va_end(args);
    return 1;
}

typedef struct { char *bytes; size_t capacity, length; } Print;

static void emit(Print *out, char ch)
{
    if (out->length < out->capacity) out->bytes[out->length] = ch;
    ++out->length;
}

extern int potom_format_float(char *, size_t, double, int, unsigned, int)
    __attribute__((weak));

static int build_print(char *buffer, size_t capacity, const char *format, va_list args)
{
    Print out = {buffer, capacity ? capacity - 1 : 0, 0};
    while (*format) {
        if (*format != '%') { emit(&out, *format++); continue; }
        ++format;
        int plus = 0, alternate = 0, left = 0;
        char padding = ' ';
        for (;;) {
            if (*format == '+') plus = 1;
            else if (*format == '#') alternate = 1;
            else if (*format == '-') left = 1;
            else if (*format == '0') padding = '0';
            else break;
            ++format;
        }
        unsigned width = 0, precision = 0;
        int has_precision;
        while (*format >= '0' && *format <= '9') width = width * 10 + *format++ - '0';
        if (*format == '*') {
            int w = va_arg(args, int);
            if (w < 0) left = 1;
            width = w < 0 ? 0u - (unsigned)w : (unsigned)w;
            ++format;
        }
        if (left) padding = ' ';
        has_precision = *format == '.';
        if (has_precision) {
            ++format;
            if (*format == '*') {
                int n = va_arg(args, int);
                has_precision = n >= 0;
                precision = has_precision ? (unsigned)n : 0;
                ++format;
            }
            while (*format >= '0' && *format <= '9') precision = precision * 10 + *format++ - '0';
        }
        int extended = *format == 'L';
        if (extended) ++format;
        int wide = 0;
        if (*format == 'l' || *format == 'z' || *format == 't' || *format == 'j') {
            char modifier = *format++;
            wide = 1;
            if (modifier == 'l' && *format == 'l') ++format;
        } else if (*format == 'h') {
            if (*++format == 'h') ++format;
        }
        char kind = *format;
        if (!kind) break;
        ++format;
        if (kind == '%') { emit(&out, '%'); continue; }
        if (kind == 's') {
            const char *text = va_arg(args, const char *);
            if (!text) text = "(null)";
            size_t len = 0;
            while ((!has_precision || len < precision) && text[len]) ++len;
            if (!left) while (width > len) { emit(&out, ' '); --width; }
            for (size_t i = 0; i < len; ++i) emit(&out, text[i]);
            while (width > len) { emit(&out, ' '); --width; }
            continue;
        }
        if (kind == 'c') { emit(&out, va_arg(args, int)); continue; }
        if (kind == 'f' || kind == 'F' || kind == 'e' || kind == 'E'
            || kind == 'g' || kind == 'G' || kind == 'a' || kind == 'A') {
            double value = extended ? (double)va_arg(args, long double) : va_arg(args, double);
            char number[384];
            int length = potom_format_float
                ? potom_format_float(number, sizeof(number), value, kind,
                                     has_precision ? precision : 6, has_precision)
                : -1;
            if (length < 0) { emit(&out, '?'); continue; }
            if (!left) while (width > (unsigned)length) { emit(&out, padding); --width; }
            for (int i = 0; i < length; ++i) emit(&out, number[i]);
            while (width > (unsigned)length) { emit(&out, ' '); --width; }
            continue;
        }
        unsigned base = kind == 'x' || kind == 'X' || kind == 'p' ? 16 : kind == 'o' ? 8 : 10;
        unsigned long number;
        int negative = 0;
        if (kind == 'p') {
            number = (uintptr_t)va_arg(args, void *);
            emit(&out, '0'); emit(&out, 'x');
        } else if (kind == 'i' || kind == 'd') {
            long signed_number = wide ? va_arg(args, long) : va_arg(args, int);
            negative = signed_number < 0;
            number = negative ? 0UL - (unsigned long)signed_number : (unsigned long)signed_number;
        } else if (kind == 'o' || kind == 'u' || kind == 'x' || kind == 'X') {
            number = wide ? va_arg(args, unsigned long) : va_arg(args, unsigned);
        } else {
            emit(&out, '?');
            continue;
        }
        if (plus && !negative && (kind == 'd' || kind == 'i')) emit(&out, '+');
        if (alternate && number && base == 16) { emit(&out, '0'); emit(&out, kind); }
        char digits[32];
        unsigned n = 0;
        const char *alphabet = kind == 'X' ? "0123456789ABCDEF" : "0123456789abcdef";
        do { digits[n++] = alphabet[number % base]; number /= base; } while (number);
        unsigned padded = n > precision ? n : precision;
        if (!left && padding == ' ') {
            while (width > padded + negative) { emit(&out, ' '); --width; }
        }
        if (negative) emit(&out, '-');
        if (padding == '0' && width > padded + negative) padded = width - negative;
        while (padded > n) { emit(&out, '0'); --padded; }
        while (n) emit(&out, digits[--n]);
        if (left) while (width > padded + negative) { emit(&out, ' '); --width; }
    }
    if (capacity) buffer[out.length < capacity ? out.length : capacity - 1] = '\0';
    return (int)out.length;
}

int vfprintf(FILE *file, const char *format, va_list args)
{
    char bytes[2048];
    va_list copy;
    va_copy(copy, args);
    int count = build_print(bytes, sizeof bytes, format, copy);
    va_end(copy);
    if (count < 0) return -1;
    char *data = bytes;
    if ((size_t)count >= sizeof bytes) {
        data = malloc((size_t)count + 1);
        if (!data) return -1;
        build_print(data, (size_t)count + 1, format, args);
    }
    int ok = fwrite(data, 1, count, file) == (size_t)count;
    if (data != bytes) free(data);
    return ok ? count : -1;
}

int fprintf(FILE *file, const char *format, ...)
{
    va_list args;
    va_start(args, format);
    int result = vfprintf(file, format, args);
    va_end(args);
    return result;
}

int printf(const char *format, ...)
{
    va_list args;
    va_start(args, format);
    int result = vfprintf(stdout, format, args);
    va_end(args);
    return result;
}

int vprintf(const char *format, va_list args) { return vfprintf(stdout, format, args); }

int sprintf(char *out, const char *format, ...)
{
    va_list args;
    va_start(args, format);
    int result = build_print(out, SIZE_MAX, format, args);
    va_end(args);
    return result;
}

int potom_main_errno;
int *(*potom_errno_hook)(void);
int *__errno_location(void)
{
    return __atomic_load_n(&potom_multithreaded, __ATOMIC_ACQUIRE)
        ? potom_errno_hook() : &potom_main_errno;
}
long long strtoll(const char *s, char **end, int base) { return strtol(s, end, base); }
int atoi(const char *s) { return (int)strtol(s, NULL, 10); }

#undef isspace
#undef isprint
#undef isdigit
#undef isalpha
#undef isalnum
int isspace(int c) { return whitespace(c); }
int isprint(int c) { return c >= 32 && c < 127; }
int isdigit(int c) { return c >= '0' && c <= '9'; }
int isalpha(int c) { c = lower_ascii(c); return c >= 'a' && c <= 'z'; }
int isalnum(int c) { return isalpha(c) || isdigit(c); }

void *memmove(void *dest, const void *src, size_t n)
{
    unsigned char *out = dest;
    const unsigned char *in = src;
    if ((uintptr_t)out <= (uintptr_t)in) return memcpy(dest, src, n);
    while (n) { --n; out[n] = in[n]; }
    return dest;
}
char *strchr(const char *s, int c)
{
    while (*s && *s != (char)c) ++s;
    return *s == (char)c ? (char *)s : NULL;
}
char *strrchr(const char *s, int c)
{
    const char *last = NULL;
    do { if (*s == (char)c) last = s; } while (*s++);
    return (char *)last;
}
char *strstr(const char *s, const char *needle)
{
    size_t length = strlen(needle);
    if (!length) return (char *)s;
    for (; *s; ++s) if (strncmp(s, needle, length) == 0) return (char *)s;
    return NULL;
}
#undef putc
int fputc(int c, FILE *file)
{
    unsigned char byte = c;
    return fwrite(&byte, 1, 1, file) == 1 ? byte : EOF;
}
int putchar(int c) { return fputc(c, stdout); }
int ferror(FILE *file) { STREAM_GUARD(file); return ((Stream *)file)->error; }

size_t fwrite(const void *buffer, size_t size, size_t count, FILE *file)
{
    STREAM_GUARD(file);
    Stream *stream = (Stream *)file;
    if (!size || !count || count > SIZE_MAX / size) return 0;
    if (stream->bytes) {
        size_t len = size * count;
        if (len >= SIZE_MAX - stream->position) { stream->error = 1; return 0; }
        size_t end = stream->position + len;
        if (end >= stream->capacity) {
            size_t cap = end < SIZE_MAX / 2 ? 2 * (end + 1) : end + 1;
            char *p = realloc(*stream->bytes, cap);
            if (!p) { stream->error = 1; return 0; }
            *stream->bytes = p;
            stream->capacity = cap;
        }
        char *p = *stream->bytes;
        if (stream->position > *stream->length)
            memset(p + *stream->length, 0, stream->position - *stream->length);
        memcpy(p + stream->position, buffer, len);
        stream->position = end;
        if (end > *stream->length) *stream->length = end;
        p[*stream->length] = 0;
        return count;
    }
    ssize_t result = write(stream->fd, buffer, size * count);
    if (result < 0 || (size_t)result < size * count) stream->error = 1;
    return result < 0 ? 0 : (size_t)result / size;
}

ssize_t getline(char **line, size_t *capacity, FILE *file)
{
    STREAM_GUARD(file);
    size_t used = 0;
    for (;;) {
        if (!*line || used + 1 >= *capacity) {
            size_t size = *line ? *capacity * 2 : 128;
            char *buffer = size > used + 1 ? realloc(*line, size) : NULL;
            if (!buffer) {
                errno = ENOMEM;
                ((Stream *)file)->error = 1;
                return -1;
            }
            *line = buffer;
            *capacity = size;
        }
        int byte = getc(file);
        if (byte == EOF) {
            if (ferror(file) || !used) return -1;
            break;
        }
        (*line)[used++] = byte;
        if (byte == '\n') break;
    }
    (*line)[used] = 0;
    return used;
}

int vsnprintf(char *out, size_t size, const char *format, va_list args)
{
    return build_print(out, size, format, args);
}
int snprintf(char *out, size_t size, const char *format, ...)
{
    va_list args;
    va_start(args, format);
    int result = vsnprintf(out, size, format, args);
    va_end(args);
    return result;
}

int ftruncate(int fd, off_t length)
{
    int64_t result = potom_resize(fd, length);
    if (result < 0) { errno = -result; return -1; }
    return 0;
}

time_t time(time_t *out)
{
    time_t seconds = potom_epoch();
    if (seconds < 0) seconds = potom_seconds();
    if (out) *out = seconds;
    return seconds;
}
char *strerror(int error)
{
    switch (error) {
    case 0: return "Success";
    case ENOENT: return "No such file";
    case EACCES: return "Permission denied";
    case EBUSY: return "Device or resource busy";
    case EEXIST: return "File exists";
    case EFAULT: return "Bad address";
    case EBADF: return "Bad file descriptor";
    case EISDIR: return "Is a directory";
    case ENOTDIR: return "Not a directory";
    case ENOTEMPTY: return "Directory not empty";
    case ENOSYS: return "Function not implemented";
    case ENOTSUP: return "Operation not supported";
    case ENAMETOOLONG: return "File name too long";
    case EMFILE: return "Too many open files";
    case EXDEV: return "Cross-device link";
    case ERANGE: return "Result out of range";
    case ESPIPE: return "Illegal seek";
    case EILSEQ: return "Invalid byte sequence";
    case EROFS: return "Read-only file system";
    case ENOMEM: return "Out of memory";
    case EINVAL: return "Invalid argument";
    case ENOSPC: return "No space left";
    default: return "I/O error";
    }
}
void perror(const char *prefix)
{
    fprintf(stderr, "%s%s%s\n", prefix ? prefix : "", prefix ? ": " : "", strerror(errno));
}

int putc(int c, FILE *file) { return fputc(c, file); }
void abort(void) { potom_exit(134); }

int memcmp(const void *left, const void *right, size_t n)
{
    const unsigned char *a = left, *b = right;
    for (size_t i = 0; i < n; ++i) if (a[i] != b[i]) return a[i] - b[i];
    return 0;
}


int fputs(const char *text, FILE *file)
{
    size_t length = strlen(text);
    return fwrite(text, 1, length, file) == length ? 0 : EOF;
}

int puts(const char *text)
{
    STREAM_GUARD(stdout);
    if (fputs(text, stdout) == EOF || fputc('\n', stdout) == EOF) return EOF;
    return 0;
}

FILE *fopen64(const char *path, const char *mode) { return fopen(path, mode); }

FILE *freopen64(const char *path, const char *mode, FILE *file)
{
    if (file == stdin || file == stdout || file == stderr) {
        errno = ENOSYS;
        return NULL;
    }
    fclose(file);
    return fopen(path, mode);
}

void *calloc(size_t n, size_t size)
{
    if (size && n > SIZE_MAX / size) { errno = ENOMEM; return NULL; }
    void *p = malloc(n * size);
    return p ? memset(p, 0, n * size) : NULL;
}

size_t strnlen(const char *s, size_t limit)
{
    size_t n = 0;
    while (n < limit && s[n]) n++;
    return n;
}

char *strndup(const char *s, size_t n)
{
    n = strnlen(s, n);
    char *p = malloc(n + 1);
    if (p) { memcpy(p, s, n); p[n] = 0; }
    return p;
}

char *strdup(const char *s) { return strndup(s, SIZE_MAX); }

size_t strcspn(const char *s, const char *reject)
{
    size_t i = 0;
    while (s[i] && !strchr(reject, s[i])) i++;
    return i;
}

char *strtok(char *s, const char *sep)
{
    static char *next;
    if (!s) s = next;
    if (!s) return NULL;
    while (*s && strchr(sep, *s)) s++;
    next = s + strcspn(s, sep);
    if (*next) *next++ = 0;
    return *s ? s : NULL;
}

int stat(const char *path, struct stat *info)
{
    int64_t result = potom_stat(path, strlen(path));
    return metadata(result, result < 0 ? 0 : path_id(path), info);
}

int vsprintf(char *s, const char *fmt, va_list ap)
{
    return build_print(s, SIZE_MAX, fmt, ap);
}

int vasprintf(char **s, const char *fmt, va_list ap)
{
    size_t len;
    FILE *out = open_memstream(s, &len);
    if (!out) return -1;
    int result = vfprintf(out, fmt, ap);
    fclose(out);
    if (result < 0) { free(*s); *s = NULL; }
    return result;
}

int getpagesize(void) { return 4096; }

void *memchr(const void *buffer, int character, size_t length)
{
    const unsigned char *bytes = buffer;
    for (size_t i = 0; i < length; ++i)
        if (bytes[i] == (unsigned char)character) return (void *)(bytes + i);
    return NULL;
}
