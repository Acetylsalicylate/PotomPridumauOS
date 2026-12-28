#include <stdio.h>
#include <platform.h>
#include <time.h>
#include <string.h>
#include <libavutil/cpu.h>
#include <libavformat/avformat.h>
#include <libavcodec/avcodec.h>
#include <libswscale/swscale.h>
#include <libswresample/swresample.h>

#define CHECK(x) do { if (!(x)) { puts("FAIL: " #x); return 1; } } while (0)

int main(void) {
    char version[24];
    CHECK(snprintf(version, sizeof(version), "lib%-11s %2d", "avcodec", 63) == 17);
    CHECK(!strcmp(version, "libavcodec     63"));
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

    CHECK(av_get_cpu_flags() & AV_CPU_FLAG_SSE2);
    SwsContext *scale = sws_alloc_context();
    AVFrame *src = av_frame_alloc(), *dst = av_frame_alloc();
    CHECK(scale && src && dst);
    scale->threads = 2;
    scale->flags = SWS_POINT;
    scale->src_format = scale->dst_format = src->format = dst->format = AV_PIX_FMT_GRAY8;
    scale->src_w = scale->src_h = src->width = src->height = 256;
    scale->dst_w = scale->dst_h = dst->width = dst->height = 512;
    CHECK(sws_init_context(scale, NULL, NULL) == 0 && scale->threads == 2);
    CHECK(av_frame_get_buffer(src, 32) == 0 && av_frame_get_buffer(dst, 32) == 0);
    for (int y = 0; y < 256; y++)
        for (int x = 0; x < 256; x++)
            src->data[0][y * src->linesize[0] + x] = 1 + x + 3 * y;
    // sws_scale() uses only the first slice context. Submit the whole frame.
    for (int i = 0; i < 16; i++)
        CHECK(sws_scale_frame(scale, dst, src) >= 0);
    for (int y = 0; y < 512; y++)
        for (int x = 0; x < 512; x++)
            CHECK(dst->data[0][y * dst->linesize[0] + x] == (uint8_t)(1 + x / 2 + 3 * (y / 2)));
    av_frame_free(&src);
    av_frame_free(&dst);
    sws_free_context(&scale);
    static const char probe[] = "-v\0error\0-show_entries\0stream=codec_name\0/sample.wav";
    static const char encode[] = "-nostdin\0-v\0error\0-i\0/sample.wav\0-f\0null\0-";
    static const char play[] = "-v\0error\0-an\0-autoexit\0/sample.y4m";
    CHECK(potom_run("/bin/ffprobe", 12, probe, sizeof(probe)) == 0);
    CHECK(potom_run("/bin/ffmpeg", 11, encode, sizeof(encode)) == 0);
    CHECK(potom_run("/bin/ffplay", 11, play, sizeof(play)) == 0);
    puts("ffmpeg: PASS");
    return 0;
}
