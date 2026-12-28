#pragma once
#include <stddef.h>
#include <stdint.h>
#ifdef __cplusplus
extern "C" {
#endif
typedef struct {
    uint32_t kind, code;
    int32_t value, x, y;
} PotomInputEvent;

#ifdef __cplusplus
[[noreturn]]
#else
_Noreturn
#endif
void potom_exit(int32_t status);
int64_t potom_mmap(uintptr_t hint, size_t length, uint32_t prot, uint32_t flags);
int64_t potom_munmap(uintptr_t address, size_t length);
int64_t potom_thread_start(uint64_t, uint64_t, uint64_t);
int64_t potom_thread_end(uint64_t, uint64_t, uint64_t);
int64_t potom_thread_join(uint64_t, uint64_t, uint64_t);
int64_t potom_thread_release(uint64_t, uint64_t, uint64_t);
int64_t potom_thread_id(uint64_t, uint64_t, uint64_t);
int64_t potom_thread_yield(uint64_t, uint64_t, uint64_t);
int64_t potom_wait_word(uint64_t, uint64_t, uint64_t);
int64_t potom_signal_word(uint64_t, uint64_t, uint64_t);
uint64_t potom_nanos(void);
int64_t potom_seconds(void);
int64_t potom_resize(int32_t fd, int64_t length);
void potom_pause_ms(uint32_t ms);
int64_t potom_open(const char *path, size_t length, uint64_t flags);
int64_t potom_unlink(const char *path, size_t length);
int64_t potom_rename(const char *old_path, size_t old_size, const char *new_path, size_t new_size);
int64_t potom_rmdir(const char *path, size_t length);
int64_t potom_readdir(int32_t fd, void *out, size_t capacity);
int64_t potom_sync(int32_t fd);
int64_t potom_is_terminal(int32_t fd);
int64_t potom_getpid(void);
int64_t potom_run(const char *path, size_t length, const char *args, size_t bytes);
int64_t potom_getcwd(char *out, size_t size);
int64_t potom_canonicalize(const char *path, size_t length, char *out, size_t size);
int64_t potom_epoch(void);
int64_t potom_close(int32_t fd);
int64_t potom_read(int32_t fd, void *buffer, size_t length);
int64_t potom_write(int32_t fd, const void *buffer, size_t length);
int64_t potom_seek(int32_t fd, int64_t offset, int32_t origin);
int64_t potom_fstat(int32_t fd);
int64_t potom_stat(const char *path, size_t length);
int64_t potom_mkdir(const char *path, size_t length);
int64_t potom_chdir(const char *path, size_t length);
int64_t potom_display(void);
int64_t potom_blit(uint32_t x, uint32_t y, uint32_t width, uint32_t height,
                   const uint32_t *pixels);
int64_t potom_poll(PotomInputEvent *event);
int64_t potom_audio_start(uint32_t rate);
int64_t potom_audio_queue(const void *pcm, size_t bytes);
int64_t potom_audio_drain(void);
int64_t potom_audio_stop(void);

#ifdef __cplusplus
}
#endif
