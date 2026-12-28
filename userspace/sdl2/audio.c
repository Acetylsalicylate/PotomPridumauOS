#include "SDL_internal.h"
#include "SDL.h"
#include "audio/SDL_audio_c.h"
#include "audio/SDL_sysaudio.h"
#include "SDL_timer.h"
#include <platform.h>

struct SDL_PrivateAudioData {
    Uint8 pcm[4096];
};

static int open_output(SDL_AudioDevice *_this, const char *name)
{
    _this->hidden = SDL_calloc(1, sizeof(*_this->hidden));
    if (!_this->hidden) return SDL_OutOfMemory();
    int rate = _this->spec.freq;
    if (rate < 8000 || rate > 48000 || potom_audio_start(rate) < 0) {
        rate = 48000;
        if (potom_audio_start(rate) < 0) {
            SDL_free(_this->hidden);
            _this->hidden = NULL;
            return SDL_SetError("PCM output unavailable");
        }
    }
    _this->spec.freq = rate;
    _this->spec.format = AUDIO_S16LSB;
    _this->spec.channels = 2;
    _this->spec.samples = SDL_min(1024, _this->spec.samples);
    SDL_CalculateAudioSpec(&_this->spec);
    return 0;
}

static Uint8 *buffer(SDL_AudioDevice *_this) { return _this->hidden->pcm; }

static void play(SDL_AudioDevice *_this)
{
    while (!SDL_AtomicGet(&_this->shutdown)) {
        Sint64 n = potom_audio_queue(buffer(_this), _this->spec.size);
        if (n == _this->spec.size) return;
        if (n != -11) {
            SDL_OpenedAudioDeviceDisconnected(_this);
            return;
        }
        SDL_Delay(1);
    }
}

static void close_output(SDL_AudioDevice *_this)
{
    potom_audio_stop();
    SDL_free(_this->hidden);
}

static SDL_bool init(SDL_AudioDriverImpl *impl)
{
    impl->OnlyHasDefaultOutputDevice = SDL_TRUE;
    impl->OpenDevice = open_output;
    impl->GetDeviceBuf = buffer;
    impl->PlayDevice = play;
    impl->CloseDevice = close_output;
    return SDL_TRUE;
}

AudioBootStrap POTOMAUDIO_bootstrap = { "potom", "Potom PCM", init, SDL_FALSE };
