#include "platform.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <stdarg.h>
#include <unistd.h>

#include "d_event.h"
#include "d_main.h"
#include "d_net.h"
#include "doomdef.h"
#include "doomstat.h"
#include "i_sound.h"
#include "i_system.h"
#include "i_video.h"
#include "m_argv.h"
#include "m_misc.h"
#include "v_video.h"

static unsigned display_width, display_height, scale;
static uint32_t colors[256];
static uint32_t stripe[32768];
static uint64_t clock_start;
static int audio_open;
static unsigned sound_buffers;
const char *doom_wad_dir;

static uint64_t pair(unsigned low, unsigned high)
{
    return (uint64_t)high << 32 | low;
}

static void blit(unsigned x, unsigned y, unsigned width, unsigned height)
{
    if (kernel_call(32, pair(x, y), pair(width, height), (uintptr_t)stripe,
                    (size_t)width * height) < 0)
        I_Error("Cannot draw to the display");
}

void _start(int argc, char **argv)
{
    static char *arguments[65];
    int index;
    int custom_dir = argc > 1 && argv[1][0] != '-';
    doom_wad_dir = custom_dir ? argv[1] : "/data";
    if (!custom_dir && access("/data/doom2.wad", R_OK) &&
        access("/data/doom.wad", R_OK) && access("/data/doomu.wad", R_OK) &&
        access("/data/doom1.wad", R_OK) && access("/data/tnt.wad", R_OK) &&
        access("/data/plutonia.wad", R_OK))
        doom_wad_dir = "/doom";
    if (custom_dir) {
        arguments[0] = argv[0];
        for (index = 2; index < argc; ++index)
            arguments[index - 1] = argv[index];
        argv = arguments;
        --argc;
    }
    myargc = argc;
    myargv = argv;
    kernel_call(16, (uintptr_t)"/data", 5, 0, 0);
    clock_start = kernel_call(2, 0, 0, 0, 0);
    D_DoomMain();
    exit(0);
}

void I_InitGraphics(void)
{
    long mode = kernel_call(31, 0, 0, 0, 0);
    unsigned rows, row;
    if (mode < 0)
        I_Error("Display unavailable");
    display_width = (uint32_t)mode;
    display_height = (uint64_t)mode >> 32;
    scale = display_width / SCREENWIDTH;
    if (scale > display_height / SCREENHEIGHT)
        scale = display_height / SCREENHEIGHT;
    if (!scale)
        I_Error("Display mode is smaller than 320x200");
    rows = 32768 / display_width;
    memset(stripe, 0, sizeof stripe);
    for (row = 0; row < display_height; row += rows) {
        unsigned count = display_height - row;
        blit(0, row, display_width, count < rows ? count : rows);
    }
}

void I_SetPalette(byte *palette)
{
    unsigned i;
    for (i = 0; i < 256; ++i) {
        const byte *gamma = gammatable[(unsigned)usegamma < 5 ? usegamma : 0];
        colors[i] = (uint32_t)gamma[palette[i * 3]] << 16 |
                    (uint32_t)gamma[palette[i * 3 + 1]] << 8 |
                    gamma[palette[i * 3 + 2]];
    }
}

void I_FinishUpdate(void)
{
    unsigned width = SCREENWIDTH * scale, height = SCREENHEIGHT * scale;
    unsigned x = (display_width - width) / 2, y = (display_height - height) / 2;
    unsigned row, rows = 32768 / width;
    for (row = 0; row < height; row += rows) {
        unsigned count = height - row < rows ? height - row : rows;
        unsigned line, column;
        for (line = 0; line < count; ++line) {
            const byte *source = screens[0] + (row + line) / scale * SCREENWIDTH;
            for (column = 0; column < width; ++column)
                stripe[line * width + column] = colors[source[column / scale]];
        }
        blit(x, y + row, width, count);
    }
}

void I_ReadScreen(byte *screen)
{
    memcpy(screen, screens[0], SCREENWIDTH * SCREENHEIGHT);
}

/* PS/2 set-1 keys, independent of Shift/Caps translation for gameplay. */
static int key_for(unsigned code)
{
    static const char row1[] = "1234567890-=";
    static const char row2[] = "qwertyuiop[]";
    static const char row3[] = "asdfghjkl;'\x60";
    static const char row4[] = "zxcvbnm,./";
    if (code >= 2 && code <= 13) return row1[code - 2];
    if (code >= 16 && code <= 27) return row2[code - 16];
    if (code >= 30 && code <= 41) return row3[code - 30];
    if (code >= 44 && code <= 53) return row4[code - 44];
    if (code >= 0x3b && code <= 0x44) return KEY_F1 + (int)(code - 0x3b);
    switch (code) {
    case 0x01: return KEY_ESCAPE;
    case 0x0e: return KEY_BACKSPACE;
    case 0x0f: return KEY_TAB;
    case 0x1c: case 0x11c: return KEY_ENTER;
    case 0x1d: case 0x11d: return KEY_RCTRL;
    case 0x2a: case 0x36: return KEY_RSHIFT;
    case 0x38: case 0x138: return KEY_RALT;
    case 0x39: return ' ';
    case 0x148: case 0x48: return KEY_UPARROW;
    case 0x14b: case 0x4b: return KEY_LEFTARROW;
    case 0x14d: case 0x4d: return KEY_RIGHTARROW;
    case 0x150: case 0x50: return KEY_DOWNARROW;
    case 0x57: return KEY_F11;
    case 0x58: return KEY_F12;
    default: return 0;
    }
}

void I_StartTic(void)
{
    struct { uint32_t kind, code; int32_t value, x, y; } input;
    long result;
    while ((result = kernel_call(33, (uintptr_t)&input, sizeof input, 0, 0)) > 0) {
        event_t event = {0};
        if (input.kind == 1) {
            if (input.code == 0x58 && input.value)
                I_Quit();
            event.type = input.value ? ev_keydown : ev_keyup;
            event.data1 = key_for(input.code);
            if (!event.data1)
                continue;
        } else if (input.kind == 2) {
            event.type = ev_mouse;
            event.data1 = (input.code & 1) | (input.code & 2) << 1 | (input.code & 4) >> 1;
            event.data2 = input.x * 4;
            event.data3 = -input.y * 4;
        } else {
            continue;
        }
        D_PostEvent(&event);
    }
    if (result < 0)
        I_Error("Input unavailable");
}

int I_GetTime(void)
{
    return (kernel_call(2, 0, 0, 0, 0) - clock_start) * TICRATE / 1000000000;
}

byte *I_ZoneBase(int *size)
{
    byte *zone;
    *size = 8 * 1024 * 1024;
    zone = malloc(*size);
    if (!zone) I_Error("Could not allocate the Doom zone");
    return zone;
}

byte *I_AllocLow(int size)
{
    byte *buffer = malloc(size);
    if (!buffer) I_Error("Out of memory");
    return memset(buffer, 0, size);
}

ticcmd_t *I_BaseTiccmd(void)
{
    static ticcmd_t command;
    return &command;
}

void I_InitNetwork(void)
{
    static doomcom_t local;
    if (M_CheckParm("-net")) I_Error("Network games are unavailable");
    doomcom = &local;
    doomcom->id = DOOMCOM_ID;
    doomcom->ticdup = doomcom->numnodes = doomcom->numplayers = 1;
    netgame = false;
}

void I_NetCmd(void) { doomcom->remotenode = -1; }
void I_Init(void) { I_InitSound(); }
void I_BeginRead(void) {}
void I_EndRead(void) {}
void I_StartFrame(void) {}
void I_UpdateNoBlit(void) {}
void I_ShutdownGraphics(void) {}
void I_WaitVBL(int count) { if (count > 0) pause_ms(count * 1000 / 70); }
void I_Tactile(int on, int off, int total) { (void)on; (void)off; (void)total; }

void I_Quit(void)
{
    D_QuitNetGame();
    I_ShutdownSound();
    I_ShutdownMusic();
    M_SaveDefaults();
    exit(0);
}

void I_Error(char *format, ...)
{
    va_list args;
    va_start(args, format);
    fprintf(stderr, "doom: ");
    vfprintf(stderr, format, args);
    fprintf(stderr, "\n");
    va_end(args);
    exit(1);
}

int doom_audio_open(unsigned rate)
{
    sound_buffers = 0;
    audio_open = kernel_call(17, rate, 0, 0, 0) == 0;
    return audio_open;
}

void doom_audio_queue(const void *pcm, size_t bytes)
{
    long result;
    if (!audio_open) return;
    result = kernel_call(18, (uintptr_t)pcm, bytes, 0, 0);
    if (result >= 0 && ++sound_buffers == 3)
        kernel_call(19, 0, 0, 0, 0);
}

void doom_audio_close(void)
{
    if (audio_open) kernel_call(20, 0, 0, 0, 0);
    audio_open = 0;
}

double doom_exp2(double exponent)
{
    int whole = (int)exponent, i;
    double x = (exponent - whole) * 0.6931471805599453;
    double value = 1.0, term = 1.0;
    for (i = 1; i <= 9; ++i) {
        term *= x / i;
        value += term;
    }
    return whole >= 0 ? value * (1U << whole) : value / (1U << -whole);
}
