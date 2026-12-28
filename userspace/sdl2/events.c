#include "video.h"
#include "events/SDL_keyboard_c.h"
#include "events/SDL_mouse_c.h"
#include "events/SDL_windowevents_c.h"
#include "events/scancodes_windows.h"

static SDL_Scancode key(Uint32 code)
{
    // The ABI uses set 1 with bit 8 for an E0 prefix.
    switch (code) {
    case 0x11c: return SDL_SCANCODE_KP_ENTER;
    case 0x11d: return SDL_SCANCODE_RCTRL;
    case 0x135: return SDL_SCANCODE_KP_DIVIDE;
    case 0x138: return SDL_SCANCODE_RALT;
    case 0x37: return SDL_SCANCODE_KP_MULTIPLY;
    case 0x47: return SDL_SCANCODE_KP_7;
    case 0x48: return SDL_SCANCODE_KP_8;
    case 0x49: return SDL_SCANCODE_KP_9;
    case 0x4b: return SDL_SCANCODE_KP_4;
    case 0x4d: return SDL_SCANCODE_KP_6;
    case 0x4f: return SDL_SCANCODE_KP_1;
    case 0x50: return SDL_SCANCODE_KP_2;
    case 0x51: return SDL_SCANCODE_KP_3;
    case 0x52: return SDL_SCANCODE_KP_0;
    case 0x53: return SDL_SCANCODE_KP_PERIOD;
    }
    code &= 255;
    return code < SDL_arraysize(windows_scancode_table) ? windows_scancode_table[code] : SDL_SCANCODE_UNKNOWN;
}

static int next_event(PotomVideo *v, PotomInputEvent *e)
{
    if (v->have_first) {
        v->have_first = 0;
        *e = v->first;
        return 1;
    }
    if (!v->desktop) return potom_poll(e);
    Uint8 p[8];
    long n = gui_receive(p);
    if (n == 1 && p[0] == 4) {
        SDL_SendWindowEvent(v->window, SDL_WINDOWEVENT_CLOSE, 0, 0);
    } else if (n == 8 && p[0] == 2) {
        *e = (PotomInputEvent){1, p[1] | p[2] << 8, p[3], 0, 0};
        SDL_memcpy(&e->x, p + 4, 4);
        return 1;
    } else if (n == 7 && p[0] == 3) {
        *e = (PotomInputEvent){2, p[5], (Sint8)p[6], p[1] | p[2] << 8, p[3] | p[4] << 8};
        return 1;
    }
    return 0;
}

void Potom_PumpEvents(_THIS)
{
    PotomVideo *v = _this->driverdata;
    SDL_Window *w = v->window;
    PotomInputEvent e;
    while (w && next_event(v, &e) > 0) {
        if (e.kind == 1) {
            SDL_Scancode sc = key(e.code);
            if (sc) SDL_SendKeyboardKey(e.value ? SDL_PRESSED : SDL_RELEASED, sc);
            if (e.value && e.x >= 32 && e.x <= 0x10ffff && SDL_IsTextInputActive()) {
                char text[8];
                *SDL_UCS4ToUTF8(e.x, text) = 0;
                SDL_SendKeyboardText(text);
            }
        } else if (e.kind == 2) {
            if (!v->desktop)
                SDL_SendMouseMotion(w, 0, 1, e.x, e.y);
            else if (e.x < GUI_WIDTH && e.y < GUI_HEIGHT)
                SDL_SendMouseMotion(w, 0, 0, e.x * w->w / GUI_WIDTH, e.y * w->h / GUI_HEIGHT);
            const Uint8 buttons[] = {SDL_BUTTON_LEFT, SDL_BUTTON_RIGHT, SDL_BUTTON_MIDDLE};
            for (int i = 0; i < 3; ++i) {
                Uint32 mask = 1u << i;
                if ((v->buttons ^ e.code) & mask)
                    SDL_SendMouseButton(w, 0, e.code & mask ? SDL_PRESSED : SDL_RELEASED, buttons[i]);
            }
            v->buttons = e.code;
            if (e.value) SDL_SendMouseWheel(w, 0, 0, e.value, SDL_MOUSEWHEEL_NORMAL);
        }
    }
}
