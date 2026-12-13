#ifndef POTOM_DOOM_PLATFORM_H
#define POTOM_DOOM_PLATFORM_H

#include <stddef.h>
#include <stdint.h>

#define DOOM_HEAP_BYTES (16UL * 1024 * 1024)

#include "../runtime/platform.h"

int doom_audio_open(unsigned rate);
void doom_audio_queue(const void *pcm, size_t bytes);
void doom_audio_close(void);
double doom_exp2(double exponent);

#endif
