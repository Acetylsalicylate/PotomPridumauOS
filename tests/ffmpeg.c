#include <stdio.h>
#include <time.h>
#include <libavformat/avformat.h>
#include <libavcodec/avcodec.h>
#include <libswscale/swscale.h>
#include <libswresample/swresample.h>

#define CHECK(x) do { if (!(x)) { puts("FAIL: " #x); return 1; } } while (0)

int main(void) {
    struct tm leap = {.tm_year = 100, .tm_mon = 2, .tm_mday = 0};
    CHECK(mktime(&leap) == 951782400 && leap.tm_mon == 1 && leap.tm_mday == 29);
    AVFormatContext *fmt = NULL;
    CHECK(avformat_open_input(&fmt, "/sample.wav", NULL, NULL) == 0);
    CHECK(fmt->nb_streams == 1);
    AVCodecParameters *par = fmt->streams[0]->codecpar;
    const AVCodec *decoder = avcodec_find_decoder(par->codec_id);
    CHECK(decoder);
    AVCodecContext *ctx = avcodec_alloc_context3(decoder);
    CHECK(ctx && avcodec_parameters_to_context(ctx, par) == 0);
    CHECK(avcodec_open2(ctx, decoder, NULL) == 0);
    AVPacket *pkt = av_packet_alloc();
    AVFrame *frame = av_frame_alloc();
    CHECK(pkt && frame && av_read_frame(fmt, pkt) == 0);
    CHECK(avcodec_send_packet(ctx, pkt) == 0);
    CHECK(avcodec_receive_frame(ctx, frame) == 0 && frame->nb_samples >= 2);
    SwrContext *swr = NULL;
    AVChannelLayout mono = AV_CHANNEL_LAYOUT_MONO;
    CHECK(swr_alloc_set_opts2(&swr, &mono, AV_SAMPLE_FMT_FLT, 8000,
          &mono, frame->format, frame->sample_rate, 0, NULL) == 0);
    CHECK(swr_init(swr) == 0);
    float samples[2];
    uint8_t *out = (uint8_t *)samples;
    const uint8_t *in = frame->data[0];
    CHECK(swr_convert(swr, &out, 2, &in, 2) == 2);
    CHECK(samples[0] == 0.5f && samples[1] == -0.5f);
    swr_free(&swr);
    av_frame_free(&frame);
    av_packet_free(&pkt);
    avcodec_free_context(&ctx);
    avformat_close_input(&fmt);

    struct SwsContext *scale = sws_getContext(2, 2, AV_PIX_FMT_GRAY8,
        4, 4, AV_PIX_FMT_GRAY8, SWS_POINT, NULL, NULL, NULL);
    uint8_t src[128] = {1, 2, 3, 4}, dst[128] = {0};
    const uint8_t *input[4] = {src};
    uint8_t *output[4] = {dst};
    int from[4] = {2}, to[4] = {4};
    CHECK(scale && sws_scale(scale, input, from, 0, 2, output, to) == 4);
    CHECK(dst[0] == 1 && dst[3] == 2 && dst[12] == 3 && dst[15] == 4);
    sws_freeContext(scale);
    puts("ffmpeg: PASS");
    return 0;
}
