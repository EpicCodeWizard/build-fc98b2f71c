// AAC-ELD and AAC-LC through libavcodec, interleaved s16 out.
#include <libavcodec/avcodec.h>
#include <libavutil/log.h>
#include <libavutil/mem.h>
#include <math.h>
#include <string.h>

typedef struct aacd {
    AVCodecContext *c;
    AVPacket *pkt;
    AVFrame *frm;
} aacd;

void aacd_close(aacd *d) {
    if (!d) return;
    avcodec_free_context(&d->c);
    av_packet_free(&d->pkt);
    av_frame_free(&d->frm);
    av_free(d);
}

// NULL when this libavcodec was built without the AAC decoder.
aacd *aacd_open(const uint8_t *asc, int len, int rate) {
    const AVCodec *codec = avcodec_find_decoder(AV_CODEC_ID_AAC);
    if (!codec) return NULL;
    av_log_set_level(AV_LOG_QUIET); // errors come back as results
    aacd *d = av_mallocz(sizeof(aacd));
    if (!d) return NULL;
    d->c = avcodec_alloc_context3(codec);
    d->pkt = av_packet_alloc();
    d->frm = av_frame_alloc();
    if (!d->c || !d->pkt || !d->frm) goto fail;
    d->c->sample_rate = rate;
    d->c->flags |= AV_CODEC_FLAG_LOW_DELAY;
    d->c->extradata = av_mallocz(len + AV_INPUT_BUFFER_PADDING_SIZE);
    if (!d->c->extradata) goto fail;
    memcpy(d->c->extradata, asc, len);
    d->c->extradata_size = len;
    if (avcodec_open2(d->c, codec, NULL) < 0) goto fail;
    return d;
fail:
    aacd_close(d);
    return NULL;
}

// Samples per channel written to out (stereo, room for max), 0 for none yet, <0 on error.
int aacd_decode(aacd *d, const uint8_t *au, int size, int16_t *out, int max) {
    // non-refcounted: libavcodec takes one padded copy itself
    d->pkt->data = (uint8_t *)au;
    d->pkt->size = size;
    int r = avcodec_send_packet(d->c, d->pkt);
    d->pkt->data = NULL;
    d->pkt->size = 0;
    if (r < 0) return r;
    int n = 0;
    while ((r = avcodec_receive_frame(d->c, d->frm)) == 0) {
        const AVFrame *f = d->frm;
        int ch = f->ch_layout.nb_channels;
        if (f->format != AV_SAMPLE_FMT_FLTP || ch < 1 || n + f->nb_samples > max) {
            av_frame_unref(d->frm);
            return AVERROR(EINVAL);
        }
        const float *l = (const float *)f->extended_data[0];
        const float *rr = ch > 1 ? (const float *)f->extended_data[1] : l;
        for (int i = 0; i < f->nb_samples; i++) {
            const float s[2] = {l[i], rr[i]};
            for (int k = 0; k < 2; k++) {
                float v = s[k] * 32768.0f;
                // !(v > x) also catches NaN
                out[2 * (n + i) + k] = !(v > -32768.0f) ? -32768 : v > 32767.0f ? 32767 : (int16_t)lrintf(v);
            }
        }
        n += f->nb_samples;
        av_frame_unref(d->frm);
    }
    return r == AVERROR(EAGAIN) ? n : r;
}
