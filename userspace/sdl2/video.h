#pragma once
#include "SDL_internal.h"
#include "video/SDL_sysvideo.h"
#include <potom.h>

enum { GUI_WIDTH = 144, GUI_HEIGHT = 84, BLIT_PIXELS = 32768 };

typedef struct {
    SDL_bool desktop;
    SDL_Window *window;
    int width, height;
    Uint32 buttons;
    PotomInputEvent first;
    int have_first;
} PotomVideo;

void Potom_PumpEvents(_THIS);
