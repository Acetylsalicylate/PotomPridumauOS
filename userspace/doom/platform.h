#ifndef POTOM_DOOM_PLATFORM_H
#define POTOM_DOOM_PLATFORM_H

#include <stddef.h>
#include <stdint.h>

#define DOOM_HEAP_BYTES (16UL * 1024 * 1024)

typedef struct {
    uint32_t kind, code;
    int32_t value, x, y;
} PotomInputEvent;

_Noreturn void potom_exit(int32_t status);
uint64_t potom_nanos(void);
int64_t potom_seconds(void);
int64_t potom_resize(int32_t fd, int64_t length);
void potom_pause_ms(uint32_t ms);
int64_t potom_open(const char *path, size_t length, uint64_t flags);
int64_t potom_unlink(const char *path, size_t length);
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

int doom_audio_open(unsigned rate);
void doom_audio_queue(const void *pcm, size_t bytes);
void doom_audio_close(void);
double doom_exp2(double exponent);

#endif
