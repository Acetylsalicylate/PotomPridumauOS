// A native desktop window. Files chooses the path, never a shell command.
#include "media.h"
#include <potom.h>
#include <libavutil/error.h>
#include <libavutil/log.h>
#include <errno.h>
#include <stdio.h>
#include <string.h>

enum { WIDTH = 320, HEIGHT = 192, TOP = 22, FOOT = TOP + VIDEO_H };
enum { INK = 0x112035, DARK = 0x0b1829, PANEL = 0x192e45, LINE = 0x2a425c,
       MINT = 0x60ebc3, BLUE = 0x80bbff, WHITE = 0xf4f8ff, MUTED = 0xa3bbd1 };
static uint32_t pixels[WIDTH * HEIGHT];
static GuiBuffer canvas = { pixels, WIDTH, HEIGHT };
static Player player = { .volume = 80 };
static char name[4096];
static const char *error;
static bool quit;

static void fill(int x, int y, int w, int h, uint32_t color)
{
    gui_fill(&canvas, x, y, w, h, color);
}

static void label(int x, int y, const char *s, uint32_t color)
{
    gui_text(&canvas, x, y, s, strlen(s), color);
}

static void center(int y, const char *s, uint32_t color)
{
    label((WIDTH - (int)strlen(s) * 6) / 2, y, s, color);
}

static void triangle(int x, int y, uint32_t color)
{
    for (int i = 0; i < 7; ++i) fill(x+i, y-3+i/2, 1, 7-i/2*2, color);
}

static void filename(const char *s)
{
    const char *end = s;
    for (int i = 0; *end && i < 31; ++i) {
        do { ++end; } while ((*end & 0xc0) == 0x80);
    }
    gui_text(&canvas, 9, 8, s, end-s, WHITE);
    if (*end) label(195, 8, "...", MUTED);
}

static void timecode(int x, int64_t usec)
{
    int sec = (int)(usec / 1000000);
    char text[32];
    if (sec >= 3600) snprintf(text, sizeof(text), "%d:%02d:%02d", sec/3600, sec/60%60, sec%60);
    else snprintf(text, sizeof(text), "%02d:%02d", sec/60, sec%60);
    label(x, 151, text, MUTED);
}

static void paint(void)
{
    Player *p = &player;
    fill(0, 0, WIDTH, HEIGHT, PANEL);
    filename(*name ? name : "No file open");
    if (p->decoder) {
        const char *codec = p->video ? p->video_codec : p->audio_codec;
        if (!strcmp(codec, "mp3float")) codec = "MP3";
        else if (!strcmp(codec, "pcm_s16le")) codec = "PCM";
        else if (!strcmp(codec, "h264")) codec = "H.264";
        else if (!strcmp(codec, "rawvideo")) codec = "RAW";
        label(264 - 6 * (int)strlen(codec), 8, codec, BLUE);
    }
    fill(272, 3, 43, 16, 0x294764);
    label(282, 8, "Open", MINT);
    fill(0, TOP, WIDTH, VIDEO_H, DARK);

    if (!p->decoder) {
        if (error) {
            center(62, "Cannot play file", 0xffab96);
            center(79, error, WHITE);
            center(104, "Choose another file with Open", MUTED);
        } else {
            fill(138, 39, 44, 32, 0x9c8bff);
            fill(140, 41, 40, 28, 0x473c82);
            for (int i = 0; i < 5; i++) {
                fill(142+8*i, 43, 4, 3, 0xcac1ff);
                fill(142+8*i, 64, 4, 3, 0xcac1ff);
            }
            triangle(157, 55, WHITE);
            center(81, "Choose music or video in Files", WHITE);
            fill(110, 97, 100, 19, MINT);
            center(103, "Open files", INK);
            center(125, "Enter  /  O", MUTED);
        }
    } else if (p->video) {
        memcpy(pixels + TOP * WIDTH, p->frame, sizeof(p->frame));
    } else {
        center(35, "AUDIO", BLUE);
        for (int i = 0; i < LEVELS; ++i) {
            int h = 1 + p->levels[i];
            fill(31+5*i, 81-h, 3, h, i >= 42 ? MINT : BLUE);
            fill(31+5*i, 82, 3, h, i >= 42 ? 0x328578 : 0x395b88);
        }
        center(121, "48 kHz   /   Stereo", MUTED);
    }
    if (p->warning) {
        fill(0, TOP, WIDTH, 14, DARK);
        center(TOP+3, p->warning, 0xffce85);
    }
    if (p->decoder && (p->paused || p->ended)) {
        fill(124, 71, 72, 22, INK);
        center(78, p->ended ? "Finished" : "Paused", MINT);
    }
    fill(0, FOOT, WIDTH, HEIGHT-FOOT, INK);
    fill(0, FOOT, WIDTH, 1, LINE);
    timecode(7, p->position);
    if (p->duration) timecode(266, p->duration);
    else label(272, 151, "--:--", MUTED);
    int progress = p->duration ? (int)((double)p->position / p->duration * 202) : 0;
    progress = progress > 202 ? 202 : progress;
    fill(58, 153, 202, 3, 0x385571);
    fill(58, 153, progress, 3, MINT);
    if (p->duration) fill(56+progress, 151, 5, 7, WHITE);

    fill(7, 166, 35, 20, p->decoder ? MINT : LINE);
    if (p->decoder && !p->paused && !p->ended) {
        fill(20, 171, 3, 10, INK);
        fill(26, 171, 3, 10, INK);
    } else triangle(22, 176, INK);
    fill(47, 166, 36, 20, LINE);
    fill(86, 166, 36, 20, LINE);
    label(56, 172, "-5s", WHITE);
    label(95, 172, "+5s", WHITE);
    const char *status = !p->decoder ? "Ready" : p->ended ? "Replay" : p->paused ? "Paused" : "Playing";
    label(132, 172, status, MINT);
    fill(191, 166, 44, 20, LINE);
    label(195, 172, p->muted ? "Unmute" : " Mute", WHITE);
    fill(242, 174, 43, 4, LINE);
    fill(242, 174, 43*p->volume/100, 4, p->muted ? MUTED : BLUE);
    char volume[10];
    snprintf(volume, sizeof(volume), "%d%%", p->volume);
    label(290, 172, volume, MUTED);
    long rc = gui_present(&canvas);
    p->dirty = rc == -EAGAIN;
    if (rc < 0 && !p->dirty) quit = true;
}

static void failure(int rc)
{
    char reason[128] = {0};
    av_strerror(rc, reason, sizeof(reason));
    fprintf(stderr, "player: %s (%d)\n", reason, rc);
    error = player.warning ? player.warning :
            rc == AVERROR_DECODER_NOT_FOUND ? "Codec unavailable in this build" :
            rc == AVERROR(ENOENT) ? "File not found" :
            rc == AVERROR(ENOMEM) ? "Out of memory" :
            rc == AVERROR(EIO) ? "Read or audio output error" :
            "Invalid or unsupported format";
    media_close(&player);
    player.dirty = true;
}

static void open_file(const char *path)
{
    if (*path != '/') return;
    const char *base = strrchr(path, '/');
    snprintf(name, sizeof(name), "%s", base + 1);
    printf("player: opening %s\n", path);
    error = NULL;
    int rc = media_open(&player, path);
    if (rc < 0) failure(rc);
}

static void browse(void)
{
    const uint8_t files[] = {6, 5};
    if (gui_send(files, sizeof(files)) < 0) {
        player.warning = "Files busy, try again";
        player.dirty = true;
    }
}

static void toggle(void)
{
    if (!player.decoder) { browse(); return; }
    int rc = media_pause(&player);
    if (rc < 0) failure(rc);
    else puts(player.paused ? "player: paused" : "player: playing");
}

static void seek(int64_t target)
{
    if (!player.decoder) return;
    if (media_seek(&player, target) < 0) {
        player.warning = "Seeking unavailable";
        player.dirty = true;
    } else printf("player: seek %d ms\n", (int)(player.position / 1000));
}

static void volume(int level)
{
    player.volume = level < 0 ? 0 : level > 100 ? 100 : level;
    player.muted = false;
    player.dirty = true;
}

static void key(int code)
{
    switch (code) {
    case 1: case 0x10: quit = true; break;
    case 0x18: browse(); break;
    case 0x1c: case 0x11c: case 0x39: toggle(); break;
    case 0x14b: seek(player.position-5000000); break;
    case 0x14d: seek(player.position+5000000); break;
    case 0x147: seek(0); break;
    case 0x148: volume(player.volume+5); break;
    case 0x150: volume(player.volume-5); break;
    case 0x32: player.muted = !player.muted; player.dirty = true; break;
    }
}

static void pointer(int x, int y, bool down, int wheel)
{
    static bool held, changing_volume;
    bool press = !held && down;
    held = down;
    if (!down) changing_volume = false;
    if (x >= WIDTH || y >= HEIGHT) return;
    if (wheel) volume(player.volume+5*wheel);
    if (changing_volume) { volume((x-242)*100/43); return; }
    if (!press) return;
    if (y < TOP && x >= 272) browse();
    else if (y >= TOP && y < FOOT) toggle();
    else if (y >= FOOT && y < 164 && x >= 55 && x <= 263 && player.duration)
        seek(player.duration * (x-58) / 202);
    else if (y >= 166 && y < 186) {
        if (x < 43) toggle();
        else if (x >= 47 && x < 83) key(0x14b);
        else if (x >= 86 && x < 122) key(0x14d);
        else if (x >= 191 && x < 235) key(0x32);
        else if (x >= 240) { changing_volume = true; volume((x-242)*100/43); }
    }
}

int main(int argc, char **argv)
{
    if (gui_prepare(WIDTH, HEIGHT) <= 0) return 1;
    av_log_set_level(AV_LOG_ERROR);
    player.dirty = true;
    puts("player: ready");
    if (argc > 1) open_file(argv[1]);
    uint64_t last = 0;
    while (!quit) {
        uint8_t packet[4097];
        for (int i = 0; i < 32; ++i) {
            long n = gui_receive_bytes(packet, sizeof(packet)-1);
            if (n <= 0) break;
            if (n == 1 && packet[0] == 4) { quit = true; break; }
            if (n == 8 && packet[0] == 2 && packet[3]) key(packet[1] | packet[2]<<8);
            if (n == 7 && packet[0] == 3)
                pointer(packet[1] | packet[2]<<8, packet[3] | packet[4]<<8, packet[5]&1, (int8_t)packet[6]);
            if (n > 1 && packet[0] == 8) {
                packet[n] = 0;
                open_file((char *)packet+1);
            }
        }
        if (quit) break;
        int rc = media_step(&player);
        if (rc < 0) failure(rc);
        bool playing = player.decoder && !player.paused && !player.ended;
        uint64_t now = potom_nanos();
        if (player.dirty || (playing && now-last >= 80000000)) {
            paint();
            last = now;
        }
        potom_pause_ms(playing ? 2 : 20);
    }
    media_close(&player);
    return 0;
}
