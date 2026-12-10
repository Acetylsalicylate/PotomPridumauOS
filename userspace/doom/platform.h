#ifndef POTOM_DOOM_PLATFORM_H
#define POTOM_DOOM_PLATFORM_H

#include <stddef.h>
#include <stdint.h>

#define DOOM_HEAP_BYTES (16UL * 1024 * 1024)

static inline long kernel_call(long number, uintptr_t a, uintptr_t b,
                               uintptr_t c, uintptr_t d)
{
    __asm__ volatile("int $0x80"
                     : "+a"(number)
                     : "D"(a), "S"(b), "d"(c), "c"(d)
                     : "memory", "cc");
    return number;
}

static inline void pause_ms(unsigned milliseconds)
{
    kernel_call(5, milliseconds / 1000, (milliseconds % 1000) * 1000000, 0, 0);
}

int doom_audio_open(unsigned rate);
void doom_audio_queue(const void *pcm, size_t bytes);
void doom_audio_close(void);
double doom_exp2(double exponent);

#endif
