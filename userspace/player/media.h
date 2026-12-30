#pragma once
#include <stdbool.h>
#include <stdint.h>

// The decoder owns its queues. The UI owns the last displayed frame.
enum { VIDEO_W = 320, VIDEO_H = 120, LEVELS = 52 };
typedef struct Decoder Decoder;
typedef struct {
    Decoder *decoder;
    int64_t position, duration; // microseconds relative to the beginning
    int volume;
    bool paused, ended, muted, video, sound, dirty;
    const char *video_codec, *audio_codec, *warning;
    uint32_t frame[VIDEO_W * VIDEO_H];
    uint8_t levels[LEVELS];
} Player;

int media_open(Player *p, const char *path);
void media_close(Player *p);
int media_step(Player *p);
int media_seek(Player *p, int64_t position);
int media_pause(Player *p);
