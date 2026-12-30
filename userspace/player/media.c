// Local files only. Decode a bounded amount of work between input polls.
// Retain queued PCM until its presentation time so pause can stop the DMA
// device immediately and resume without losing the tail of the last buffer.
#include "media.h"
#include <platform.h>
#include <libavformat/avformat.h>
#include <libavcodec/avcodec.h>
#include <libavutil/audio_fifo.h>
#include <libswresample/swresample.h>
#include <libswscale/swscale.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <errno.h>

// A full PCM syscall is 1024 stereo S16 samples. Keep up to 256 ms of
// audio ready for DMA while the software decoder works on expensive frames.
enum { RATE = 48000, BLOCK = 1024, PREFILL = 8, LOOKAHEAD = 12, PICTURES = 9 };
static const AVRational samples = { 1, RATE };

struct Decoder {
    AVFormatContext *file;
    AVCodecContext *audio, *video;
    AVPacket *packet;
    AVFrame *frame;
    int ai, vi;
    SwrContext *resampler;
    AVAudioFifo *pcm;
    SwsContext *scale;
    AVFrame *queue[PICTURES];
    int count;
    int64_t first_sample, next_video, origin, target, last_clock;
    int submitted;
    bool device, eof, priming, got_audio, got_video;
};

static int64_t now(void) { return (int64_t)(potom_nanos() / 1000); }

static void stop_device(Decoder *d)
{
    if (d->device) {
        potom_audio_stop();
        d->device = false;
        d->submitted = 0;
    }
}

static void empty_queues(Decoder *d)
{
    for (int i = 0; i < d->count; i++) av_frame_free(&d->queue[i]);
    d->count = 0;
    if (d->pcm) av_audio_fifo_reset(d->pcm);
    swr_free(&d->resampler);
}

void media_close(Player *p)
{
    Decoder *d = p->decoder;
    if (!d) return;
    stop_device(d);
    empty_queues(d);
    if (d->pcm) av_audio_fifo_free(d->pcm);
    sws_free_context(&d->scale);
    av_frame_free(&d->frame);
    av_packet_free(&d->packet);
    avcodec_free_context(&d->video);
    avcodec_free_context(&d->audio);
    avformat_close_input(&d->file);
    free(d);
    int volume = p->volume;
    bool muted = p->muted;
    memset(p, 0, sizeof(*p));
    p->volume = volume;
    p->muted = muted;
}

static AVCodecContext *stream(AVFormatContext *file, int index)
{
    if (index < 0) return NULL;
    AVStream *s = file->streams[index];
    const AVCodec *codec = avcodec_find_decoder(s->codecpar->codec_id);
    if (!codec || (s->disposition & AV_DISPOSITION_ATTACHED_PIC)) return NULL;
    AVCodecContext *ctx = avcodec_alloc_context3(codec);
    if (!ctx) return NULL;
    ctx->thread_count = 1;
    ctx->pkt_timebase = s->time_base;
    if (avcodec_parameters_to_context(ctx, s->codecpar) < 0 || avcodec_open2(ctx, codec, NULL) < 0)
        avcodec_free_context(&ctx);
    return ctx;
}

static int start_device(Player *p)
{
    Decoder *d = p->decoder;
    if (!p->sound || d->device) return 0;
    if (potom_audio_start(RATE) < 0) {
        p->warning = "Audio output unavailable";
        p->sound = false;
        return p->video ? 0 : AVERROR(ENODEV);
    }
    d->device = true;
    return 0;
}

int media_open(Player *p, const char *path)
{
    media_close(p);
    Decoder *d = p->decoder = calloc(1, sizeof(*d));
    if (!d) return AVERROR(ENOMEM);
    int rc = avformat_open_input(&d->file, path, NULL, NULL);
    if (rc < 0) return rc;
    // Probe only enough input to configure the streams on the guest FAT disk.
    d->file->max_analyze_duration = 2 * AV_TIME_BASE;
    rc = avformat_find_stream_info(d->file, NULL);
    if (rc < 0) return rc;
    d->vi = av_find_best_stream(d->file, AVMEDIA_TYPE_VIDEO, -1, -1, NULL, 0);
    d->ai = av_find_best_stream(d->file, AVMEDIA_TYPE_AUDIO, -1, -1, NULL, 0);
    d->video = stream(d->file, d->vi);
    d->audio = stream(d->file, d->ai);
    p->video = d->video != NULL;
    p->sound = d->audio != NULL;
    if (!p->video && !p->sound) return AVERROR_DECODER_NOT_FOUND;
    if (p->video) p->video_codec = d->video->codec->name;
    if (p->sound) {
        p->audio_codec = d->audio->codec->name;
        d->pcm = av_audio_fifo_alloc(AV_SAMPLE_FMT_S16, 2, RATE / 2);
        if (!d->pcm) return AVERROR(ENOMEM);
    }
    if (d->ai >= 0 && !p->sound) p->warning = "Unsupported audio";
    if (d->vi >= 0 && !p->video &&
        !(d->file->streams[d->vi]->disposition & AV_DISPOSITION_ATTACHED_PIC))
        p->warning = "Unsupported video";
    d->frame = av_frame_alloc();
    d->packet = av_packet_alloc();
    if (!d->frame || !d->packet) return AVERROR(ENOMEM);
    d->origin = d->file->start_time == AV_NOPTS_VALUE ? 0 : d->file->start_time;
    p->duration = FFMAX(0, d->file->duration);
    d->priming = p->dirty = true;
    return start_device(p);
}

int media_seek(Player *p, int64_t position)
{
    Decoder *d = p->decoder;
    if (!d) return AVERROR(EINVAL);
    position = FFMAX(position, 0);
    if (p->duration) position = FFMIN(position, p->duration - 1);
    int rc = av_seek_frame(d->file, -1, position + d->origin, AVSEEK_FLAG_BACKWARD);
    if (rc < 0) return rc;
    stop_device(d);
    empty_queues(d);
    if (d->video) avcodec_flush_buffers(d->video);
    if (d->audio) avcodec_flush_buffers(d->audio);
    p->position = d->next_video = d->target = position;
    d->first_sample = av_rescale_q(position, AV_TIME_BASE_Q, samples);
    d->eof = p->ended = false;
    d->priming = p->dirty = true;
    memset(p->levels, 0, sizeof(p->levels));
    return p->paused ? 0 : start_device(p);
}

int media_pause(Player *p)
{
    if (!p->decoder) return 0;
    if (p->ended) {
        p->paused = false;
        return media_seek(p, 0);
    }
    p->paused = !p->paused;
    p->dirty = true;
    if (p->paused) stop_device(p->decoder);
    else {
        p->decoder->last_clock = now();
        return start_device(p);
    }
    return 0;
}

static int64_t timestamp(Decoder *d, int index, int64_t fallback)
{
    int64_t pts = d->frame->best_effort_timestamp;
    if (pts == AV_NOPTS_VALUE) return fallback;
    return av_rescale_q(pts, d->file->streams[index]->time_base, AV_TIME_BASE_Q) - d->origin;
}

static int picture(Decoder *d)
{
    AVFrame *f = d->frame;
    AVRational tb = d->file->streams[d->vi]->time_base;
    int64_t pts = timestamp(d, d->vi, d->next_video);
    int64_t duration = f->duration > 0 ? av_rescale_q(f->duration, tb, AV_TIME_BASE_Q) : 40000;
    d->next_video = pts + duration;
    if (d->next_video <= d->target) return 0;
    // Draining a decoder with reordered frames can produce more pictures
    // than the lookahead. Keep the most recent ones without growing the queue.
    if (d->count == PICTURES) {
        av_frame_free(&d->queue[0]);
        memmove(d->queue, d->queue + 1, (--d->count) * sizeof(*d->queue));
    }
    AVFrame *copy = av_frame_clone(f);
    if (!copy) return AVERROR(ENOMEM);
    copy->pts = pts;
    d->queue[d->count++] = copy;
    return 0;
}

static int scale_picture(Player *p, AVFrame *frame)
{
    Decoder *d = p->decoder;
    AVRational aspect = av_guess_sample_aspect_ratio(d->file, d->file->streams[d->vi], frame);
    if (aspect.num <= 0 || aspect.den <= 0) aspect = (AVRational){ 1, 1 };
    int w = VIDEO_W, h = VIDEO_H;
    int64_t sx = (int64_t)frame->width * aspect.num, sy = (int64_t)frame->height * aspect.den;
    if (sx <= 0 || sy <= 0) return AVERROR_INVALIDDATA;
    int64_t fit_width = av_rescale(h, sx, sy);
    if (fit_width <= VIDEO_W)
        w = (int)fit_width;
    else h = av_rescale(w, sy, sx);
    w = av_clip(w, 1, VIDEO_W);
    h = av_clip(h, 1, VIDEO_H);
    d->scale = sws_getCachedContext(d->scale, frame->width, frame->height, frame->format,
                                    w, h, AV_PIX_FMT_BGRA, SWS_FAST_BILINEAR, NULL, NULL, NULL);
    if (!d->scale) return AVERROR(ENOMEM);
    memset(p->frame, 0, sizeof(p->frame));
    uint8_t *dst[4] = { (uint8_t *)&p->frame[(VIDEO_H-h)/2*VIDEO_W + (VIDEO_W-w)/2] };
    int strides[4] = { VIDEO_W * 4 };
    int rc = sws_scale(d->scale, (const uint8_t *const *)frame->data, frame->linesize, 0, frame->height, dst, strides);
    if (rc <= 0) return AVERROR_INVALIDDATA;
    if (!d->got_video) {
        printf("player: video %s %dx%d\n", p->video_codec, frame->width, frame->height);
        d->got_video = true;
    }
    p->dirty = true;
    return 0;
}

static int sound(Decoder *d, AVFrame *f)
{
    if (!d->resampler) {
        if (!f) return 0;
        AVChannelLayout stereo = AV_CHANNEL_LAYOUT_STEREO;
        int rc = swr_alloc_set_opts2(&d->resampler, &stereo, AV_SAMPLE_FMT_S16, RATE,
                                     &f->ch_layout, f->format, f->sample_rate, 0, NULL);
        if (rc < 0 || (rc = swr_init(d->resampler)) < 0) return rc;
        d->first_sample = av_rescale_q(timestamp(d, d->ai, d->target), AV_TIME_BASE_Q, samples);
    }
    int n = f ? f->nb_samples : 0;
    int cap = swr_get_out_samples(d->resampler, n);
    if (cap < 0 || cap > RATE * 4) return AVERROR_INVALIDDATA;
    if (!cap) return 0;
    uint8_t *buffer = av_malloc((size_t)cap * 4);
    if (!buffer) return AVERROR(ENOMEM);
    const uint8_t *const *src = f ? (const uint8_t *const *)f->extended_data : NULL;
    int count = swr_convert(d->resampler, &buffer, cap, src, n);
    if (count > 0) {
        void *data = buffer;
        int written = av_audio_fifo_write(d->pcm, &data, count);
        if (written != count) count = AVERROR(ENOMEM);
    }
    av_free(buffer);
    return count < 0 ? count : 0;
}

static int decode(Decoder *d, AVCodecContext *codec, AVPacket *packet)
{
    int rc = avcodec_send_packet(codec, packet);
    if (rc < 0) return rc;
    while ((rc = avcodec_receive_frame(codec, d->frame)) == 0) {
        rc = codec == d->video ? picture(d) : sound(d, d->frame);
        av_frame_unref(d->frame);
        if (rc < 0) return rc;
    }
    return rc == AVERROR(EAGAIN) || rc == AVERROR_EOF ? 0 : rc;
}

static int read_packet(Player *p)
{
    Decoder *d = p->decoder;
    int rc = av_read_frame(d->file, d->packet);
    if (rc == AVERROR_EOF) {
        d->eof = true;
        if (p->video && (rc = decode(d, d->video, NULL)) < 0) return rc;
        if (p->sound && (rc = decode(d, d->audio, NULL)) < 0) return rc;
        return p->sound ? sound(d, NULL) : 0;
    }
    if (rc < 0) return rc;
    int index = d->packet->stream_index;
    if (index == d->vi && p->video) rc = decode(d, d->video, d->packet);
    else if (index == d->ai && p->sound) rc = decode(d, d->audio, d->packet);
    av_packet_unref(d->packet);
    return rc;
}

static int play_pcm(Player *p)
{
    Decoder *d = p->decoder;
    int64_t sample = av_rescale_q(p->position, AV_TIME_BASE_Q, samples);
    // Samples before the seek point, or already presented by the device.
    int64_t elapsed = sample - d->first_sample;
    if (elapsed < 0) return 0;
    int drop = FFMIN(elapsed, av_audio_fifo_size(d->pcm));
    if (drop) {
        av_audio_fifo_drain(d->pcm, drop);
        d->first_sample += drop;
        d->submitted = FFMAX(d->submitted - drop, 0);
    }
    if (drop < elapsed || p->paused) return 0;
    if (d->priming && !d->eof && d->count < PICTURES &&
        av_audio_fifo_size(d->pcm) < BLOCK * PREFILL) return 0;
    bool start = !d->submitted;
    while (d->submitted < BLOCK * LOOKAHEAD) {
        int n = FFMIN(BLOCK, av_audio_fifo_size(d->pcm) - d->submitted);
        if (!n || (n < BLOCK && !d->eof)) break;
        int16_t pcm[2 * BLOCK];
        void *data = pcm;
        if (av_audio_fifo_peek_at(d->pcm, &data, n, d->submitted) != n) return AVERROR_INVALIDDATA;
        int peak = 0;
        for (int i = 0; i < n * 2; i++) {
            pcm[i] = p->muted ? 0 : pcm[i] * p->volume / 100;
            peak = FFMAX(peak, abs(pcm[i]));
        }
        int rc = potom_audio_queue(pcm, n * 4);
        if (rc == -EAGAIN) break;
        if (rc != n * 4) return AVERROR(EIO);
        if (!d->got_audio) {
            printf("player: audio %s 48000 Hz stereo\n", p->audio_codec);
            d->got_audio = true;
        }
        memmove(p->levels, p->levels + 1, LEVELS - 1);
        p->levels[LEVELS - 1] = FFMIN(32, peak / 512);
        d->submitted += n;
    }
    // AC97 normally waits for eight DMA descriptors. Let it start even
    // when playing a short file or keeping a smaller queue for controls.
    if (start && d->submitted && d->submitted < BLOCK * PREFILL) potom_audio_drain();
    return 0;
}

int media_step(Player *p)
{
    Decoder *d = p->decoder;
    if (!d || p->ended || (p->paused && !d->priming)) return 0;
    int64_t clock = now();
    if (!p->paused && !d->priming) {
        int64_t delta = clock - d->last_clock;
        // Under software emulation decoding a frame can take longer than
        // the audio queue. Slow the clock down instead of skipping the song.
        if (p->sound && d->got_audio && !d->eof && d->submitted)
            delta = FFMIN(delta, av_rescale_q(d->submitted, samples, AV_TIME_BASE_Q));
        p->position += FFMAX(delta, 0);
    }
    d->last_clock = clock;

    for (int i = 0; i < 8 && !d->eof && d->count < PICTURES; i++) {
        if (p->sound && av_audio_fifo_size(d->pcm) >= RATE / 3) break;
        int rc = read_packet(p);
        if (rc < 0) return rc;
        if (now() - clock >= 8000) break;
    }
    if (p->sound) {
        int rc = play_pcm(p);
        if (rc < 0) return rc;
        // Let deliberately delayed audio start later than the video, but
        // prefill ordinary playback before starting the presentation clock.
        if (d->priming && !p->paused && !d->submitted && !d->eof && d->count < PICTURES &&
            d->first_sample <= av_rescale_q(p->position, AV_TIME_BASE_Q, samples)) return 0;
    }
    // Drop superseded pictures before scaling. The compositor gets only the
    // most recent complete picture due at this time.
    int due = 0;
    while (due < d->count && d->queue[due]->pts <= p->position + 10000) due++;
    if (!due && d->priming && d->count) due = 1;
    if (due) {
        int rc = scale_picture(p, d->queue[due - 1]);
        if (rc < 0) return rc;
        for (int i = 0; i < due; i++) av_frame_free(&d->queue[i]);
        d->count -= due;
        memmove(d->queue, d->queue + due, d->count * sizeof(*d->queue));
    }
    if (d->priming && (d->eof || due || d->submitted ||
                        (p->sound && av_audio_fifo_size(d->pcm) && (!p->video || !p->paused)))) {
        d->priming = false;
        d->last_clock = now();
    }
    if (d->eof && !d->count && (!p->sound || !av_audio_fifo_size(d->pcm)) &&
        (!p->video || p->position >= d->next_video)) {
        if (d->device && potom_audio_drain() == -EAGAIN) return 0;
        stop_device(d);
        if (!d->got_audio && !d->got_video) return AVERROR_INVALIDDATA;
        p->ended = p->dirty = true;
        if (p->duration) p->position = p->duration;
        puts("player: finished");
    }
    return 0;
}
