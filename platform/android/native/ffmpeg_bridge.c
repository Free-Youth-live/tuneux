#include <errno.h>
#include <math.h>
#include <stdarg.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#include <libavcodec/avcodec.h>
#include <libavformat/avformat.h>
#include <libavutil/channel_layout.h>
#include <libavutil/dict.h>
#include <libavutil/error.h>
#include <libavutil/mathematics.h>
#include <libavutil/mem.h>
#include <libavutil/opt.h>
#include <libavutil/samplefmt.h>
#include <libswresample/swresample.h>

#define TX_IO_BUFFER_SIZE (32 * 1024)
#define TX_MAX_SAMPLE_RATE 768000

typedef struct {
    double duration_seconds;
    uint32_t sample_rate;
    uint32_t bits_per_sample;
    uint32_t track_id;
    uint16_t channels;
} TxFfmpegParams;

_Static_assert(sizeof(TxFfmpegParams) == 24, "TxFfmpegParams ABI size mismatch");

typedef struct {
    int fd;
} TxInput;

typedef struct {
    AVFormatContext *format;
    AVCodecContext *codec;
    AVIOContext *io;
    SwrContext *swr;
    AVPacket *packet;
    AVFrame *frame;
    TxInput *input;
    AVChannelLayout swr_input_layout;
    int swr_input_rate;
    enum AVSampleFormat swr_input_format;
    int stream_index;
    bool flush_sent;
    bool packet_pending;
} TxFfmpegDecoder;

static void set_error(char *error, size_t capacity, const char *format, ...) {
    if (error == NULL || capacity == 0) {
        return;
    }
    va_list args;
    va_start(args, format);
    (void)vsnprintf(error, capacity, format, args);
    va_end(args);
}

static void set_ffmpeg_error(char *error, size_t capacity, const char *operation, int code) {
    char detail[AV_ERROR_MAX_STRING_SIZE] = {0};
    if (av_strerror(code, detail, sizeof(detail)) < 0) {
        (void)snprintf(detail, sizeof(detail), "FFmpeg error %d", code);
    }
    set_error(error, capacity, "%s: %s", operation, detail);
}

static int read_input(void *opaque, uint8_t *buffer, int size) {
    TxInput *input = opaque;
    for (;;) {
        ssize_t count = read(input->fd, buffer, (size_t)size);
        if (count > 0) {
            return (int)count;
        }
        if (count == 0) {
            return AVERROR_EOF;
        }
        if (errno != EINTR) {
            return AVERROR(errno);
        }
    }
}

static int64_t seek_input(void *opaque, int64_t offset, int whence) {
    TxInput *input = opaque;
    int operation = whence & ~AVSEEK_FORCE;
    if (operation == AVSEEK_SIZE) {
        off_t current = lseek(input->fd, 0, SEEK_CUR);
        if (current < 0) {
            return AVERROR(errno);
        }
        off_t end = lseek(input->fd, 0, SEEK_END);
        if (end < 0) {
            return AVERROR(errno);
        }
        if (lseek(input->fd, current, SEEK_SET) < 0) {
            return AVERROR(errno);
        }
        return end;
    }
    off_t result = lseek(input->fd, (off_t)offset, operation);
    return result < 0 ? AVERROR(errno) : result;
}

static void free_swr(TxFfmpegDecoder *decoder) {
    swr_free(&decoder->swr);
    av_channel_layout_uninit(&decoder->swr_input_layout);
    decoder->swr_input_rate = 0;
    decoder->swr_input_format = AV_SAMPLE_FMT_NONE;
}

static void close_decoder(TxFfmpegDecoder *decoder) {
    if (decoder == NULL) {
        return;
    }
    free_swr(decoder);
    av_packet_free(&decoder->packet);
    av_frame_free(&decoder->frame);
    avcodec_free_context(&decoder->codec);
    avformat_close_input(&decoder->format);
    if (decoder->format != NULL) {
        avformat_free_context(decoder->format);
        decoder->format = NULL;
    }
    if (decoder->io != NULL) {
        av_freep(&decoder->io->buffer);
        avio_context_free(&decoder->io);
    }
    if (decoder->input != NULL) {
        if (decoder->input->fd >= 0) {
            (void)close(decoder->input->fd);
            decoder->input->fd = -1;
        }
        free(decoder->input);
    }
    free(decoder);
}

static int ensure_swr(TxFfmpegDecoder *decoder, const AVFrame *frame, char *error, size_t capacity) {
    if (frame->ch_layout.nb_channels <= 0 || frame->sample_rate <= 0 ||
        frame->sample_rate > TX_MAX_SAMPLE_RATE) {
        set_error(error, capacity, "invalid decoded audio parameters");
        return -1;
    }
    bool compatible = decoder->swr != NULL && decoder->swr_input_rate == frame->sample_rate &&
        decoder->swr_input_format == frame->format &&
        av_channel_layout_compare(&decoder->swr_input_layout, &frame->ch_layout) == 0;
    if (compatible) {
        return 0;
    }
    free_swr(decoder);

    AVChannelLayout input_layout = {0};
    if (av_channel_layout_check(&frame->ch_layout) > 0) {
        int result = av_channel_layout_copy(&input_layout, &frame->ch_layout);
        if (result < 0) {
            set_ffmpeg_error(error, capacity, "copy channel layout", result);
            return result;
        }
    } else {
        av_channel_layout_default(&input_layout, frame->ch_layout.nb_channels);
    }
    AVChannelLayout output_layout = AV_CHANNEL_LAYOUT_STEREO;
    int result = swr_alloc_set_opts2(&decoder->swr, &output_layout, AV_SAMPLE_FMT_FLT,
        frame->sample_rate, &input_layout, frame->format, frame->sample_rate, 0, NULL);
    if (result >= 0) {
        result = swr_init(decoder->swr);
    }
    if (result < 0) {
        av_channel_layout_uninit(&input_layout);
        free_swr(decoder);
        set_ffmpeg_error(error, capacity, "initialize PCM conversion", result);
        return result;
    }
    result = av_channel_layout_copy(&decoder->swr_input_layout, &input_layout);
    av_channel_layout_uninit(&input_layout);
    if (result < 0) {
        free_swr(decoder);
        set_ffmpeg_error(error, capacity, "remember channel layout", result);
        return result;
    }
    decoder->swr_input_rate = frame->sample_rate;
    decoder->swr_input_format = frame->format;
    return 0;
}

static int convert_samples(TxFfmpegDecoder *decoder, const AVFrame *frame, float **samples,
    size_t *sample_count, char *error, size_t capacity) {
    int input_count = frame == NULL ? 0 : frame->nb_samples;
    if (frame != NULL && ensure_swr(decoder, frame, error, capacity) < 0) {
        return -1;
    }
    if (decoder->swr == NULL) {
        return 0;
    }
    int output_capacity = swr_get_out_samples(decoder->swr, input_count);
    if (output_capacity < 0) {
        set_ffmpeg_error(error, capacity, "size PCM conversion", output_capacity);
        return output_capacity;
    }
    if (output_capacity == 0) {
        return 0;
    }
    float *output = av_malloc_array((size_t)output_capacity, 2 * sizeof(float));
    if (output == NULL) {
        set_error(error, capacity, "out of memory for PCM output");
        return AVERROR(ENOMEM);
    }
    uint8_t *output_planes[] = {(uint8_t *)output};
    const uint8_t **input_planes = frame == NULL ? NULL : (const uint8_t **)frame->extended_data;
    int converted = swr_convert(decoder->swr, output_planes, output_capacity, input_planes,
        input_count);
    if (converted < 0) {
        av_free(output);
        set_ffmpeg_error(error, capacity, "convert PCM", converted);
        return converted;
    }
    if (converted == 0) {
        av_free(output);
        return 0;
    }
    *samples = output;
    *sample_count = (size_t)converted * 2;
    return 1;
}

TxFfmpegDecoder *tx_ffmpeg_open_fd(int fd, const char *hint, TxFfmpegParams *params,
    char *error, size_t error_capacity) {
    if (fd < 0 || params == NULL) {
        set_error(error, error_capacity, "invalid file descriptor or parameter output");
        if (fd >= 0) {
            (void)close(fd);
        }
        return NULL;
    }
    const char *configuration = avcodec_configuration();
    if (strstr(configuration, "--enable-gpl") != NULL ||
        strstr(configuration, "--enable-nonfree") != NULL) {
        set_error(error, error_capacity, "GPL/nonfree FFmpeg build refused");
        (void)close(fd);
        return NULL;
    }
    TxFfmpegDecoder *decoder = calloc(1, sizeof(*decoder));
    if (decoder == NULL) {
        set_error(error, error_capacity, "out of memory for decoder");
        (void)close(fd);
        return NULL;
    }
    decoder->stream_index = -1;
    decoder->swr_input_format = AV_SAMPLE_FMT_NONE;
    decoder->input = calloc(1, sizeof(*decoder->input));
    if (decoder->input == NULL) {
        set_error(error, error_capacity, "out of memory for input");
        (void)close(fd);
        close_decoder(decoder);
        return NULL;
    }
    decoder->input->fd = fd;
    if (lseek(fd, 0, SEEK_SET) < 0) {
        set_ffmpeg_error(error, error_capacity, "rewind input", AVERROR(errno));
        close_decoder(decoder);
        return NULL;
    }
    uint8_t *io_buffer = av_malloc(TX_IO_BUFFER_SIZE);
    if (io_buffer == NULL) {
        set_error(error, error_capacity, "out of memory for input buffer");
        close_decoder(decoder);
        return NULL;
    }
    decoder->io = avio_alloc_context(io_buffer, TX_IO_BUFFER_SIZE, 0, decoder->input,
        read_input, NULL, seek_input);
    decoder->format = avformat_alloc_context();
    if (decoder->io == NULL || decoder->format == NULL) {
        // avio_alloc_context 成功后，缓冲区由 close_decoder 统一释放。
        if (decoder->io == NULL) {
            av_free(io_buffer);
        }
        set_error(error, error_capacity, "allocate FFmpeg input context failed");
        close_decoder(decoder);
        return NULL;
    }
    decoder->format->pb = decoder->io;
    decoder->format->flags |= AVFMT_FLAG_CUSTOM_IO;
    int result = avformat_open_input(&decoder->format, hint == NULL ? "audio" : hint, NULL, NULL);
    if (result < 0) {
        set_ffmpeg_error(error, error_capacity, "open media container", result);
        close_decoder(decoder);
        return NULL;
    }
    result = avformat_find_stream_info(decoder->format, NULL);
    if (result < 0) {
        set_ffmpeg_error(error, error_capacity, "read stream information", result);
        close_decoder(decoder);
        return NULL;
    }
    const AVCodec *codec = NULL;
    for (unsigned int index = 0; index < decoder->format->nb_streams; ++index) {
        AVCodecParameters *parameters = decoder->format->streams[index]->codecpar;
        if (parameters->codec_type == AVMEDIA_TYPE_AUDIO) {
            decoder->stream_index = (int)index;
            codec = avcodec_find_decoder(parameters->codec_id);
            break;
        }
    }
    if (decoder->stream_index < 0 || codec == NULL) {
        set_error(error, error_capacity, "no supported audio stream");
        close_decoder(decoder);
        return NULL;
    }
    AVStream *stream = decoder->format->streams[decoder->stream_index];
    decoder->codec = avcodec_alloc_context3(codec);
    decoder->packet = av_packet_alloc();
    decoder->frame = av_frame_alloc();
    if (decoder->codec == NULL || decoder->packet == NULL || decoder->frame == NULL) {
        set_error(error, error_capacity, "allocate FFmpeg decoder failed");
        close_decoder(decoder);
        return NULL;
    }
    result = avcodec_parameters_to_context(decoder->codec, stream->codecpar);
    if (result < 0) {
        set_ffmpeg_error(error, error_capacity, "copy codec parameters", result);
        close_decoder(decoder);
        return NULL;
    }
    decoder->codec->pkt_timebase = stream->time_base;
    result = avcodec_open2(decoder->codec, codec, NULL);
    if (result < 0) {
        set_ffmpeg_error(error, error_capacity, "open audio decoder", result);
        close_decoder(decoder);
        return NULL;
    }
    if (decoder->codec->sample_rate <= 0 || decoder->codec->sample_rate > TX_MAX_SAMPLE_RATE) {
        set_error(error, error_capacity, "invalid source sample rate");
        close_decoder(decoder);
        return NULL;
    }
    double duration = -1.0;
    if (stream->duration != AV_NOPTS_VALUE && stream->time_base.num > 0 &&
        stream->time_base.den > 0) {
        duration = (double)stream->duration * stream->time_base.num / stream->time_base.den;
    } else if (decoder->format->duration != AV_NOPTS_VALUE) {
        duration = (double)decoder->format->duration / AV_TIME_BASE;
    }
    params->duration_seconds = isfinite(duration) && duration >= 0.0 ? duration : -1.0;
    params->sample_rate = (uint32_t)decoder->codec->sample_rate;
    params->bits_per_sample = decoder->codec->bits_per_raw_sample > 0
        ? (uint32_t)decoder->codec->bits_per_raw_sample : 0;
    params->track_id = (uint32_t)decoder->stream_index;
    params->channels = 2;
    return decoder;
}

const char *tx_ffmpeg_codec_name(const TxFfmpegDecoder *decoder) {
    if (decoder == NULL || decoder->codec == NULL || decoder->codec->codec == NULL ||
        decoder->codec->codec->name == NULL) {
        return "unknown";
    }
    return decoder->codec->codec->name;
}

int tx_ffmpeg_next(TxFfmpegDecoder *decoder, float **samples, size_t *sample_count,
    char *error, size_t error_capacity) {
    if (decoder == NULL || samples == NULL || sample_count == NULL) {
        set_error(error, error_capacity, "invalid decode arguments");
        return -1;
    }
    *samples = NULL;
    *sample_count = 0;
    for (;;) {
        int result = avcodec_receive_frame(decoder->codec, decoder->frame);
        if (result == 0) {
            int converted = convert_samples(decoder, decoder->frame, samples, sample_count,
                error, error_capacity);
            av_frame_unref(decoder->frame);
            if (converted != 0) {
                return converted;
            }
            continue;
        }
        if (result == AVERROR_EOF) {
            return convert_samples(decoder, NULL, samples, sample_count, error, error_capacity);
        }
        if (result != AVERROR(EAGAIN)) {
            set_ffmpeg_error(error, error_capacity, "decode audio frame", result);
            return result;
        }
        if (decoder->flush_sent) {
            set_error(error, error_capacity, "decoder did not finish draining");
            return AVERROR_EXTERNAL;
        }
        if (!decoder->packet_pending) {
            result = av_read_frame(decoder->format, decoder->packet);
            if (result == AVERROR_EOF) {
                result = avcodec_send_packet(decoder->codec, NULL);
                if (result < 0 && result != AVERROR_EOF) {
                    set_ffmpeg_error(error, error_capacity, "finish audio decoding", result);
                    return result;
                }
                decoder->flush_sent = true;
                continue;
            }
            if (result < 0) {
                set_ffmpeg_error(error, error_capacity, "read media packet", result);
                return result;
            }
            if (decoder->packet->stream_index != decoder->stream_index) {
                av_packet_unref(decoder->packet);
                continue;
            }
            decoder->packet_pending = true;
        }
        result = avcodec_send_packet(decoder->codec, decoder->packet);
        if (result == AVERROR(EAGAIN)) {
            continue;
        }
        av_packet_unref(decoder->packet);
        decoder->packet_pending = false;
        if (result < 0) {
            set_ffmpeg_error(error, error_capacity, "submit audio packet", result);
            return result;
        }
    }
}

int tx_ffmpeg_seek(TxFfmpegDecoder *decoder, double seconds, char *error, size_t error_capacity) {
    if (decoder == NULL || !isfinite(seconds) || seconds < 0.0 ||
        seconds > (double)INT64_MAX / AV_TIME_BASE) {
        set_error(error, error_capacity, "invalid seek position");
        return -1;
    }
    AVStream *stream = decoder->format->streams[decoder->stream_index];
    int64_t timestamp = av_rescale_q((int64_t)(seconds * AV_TIME_BASE), AV_TIME_BASE_Q,
        stream->time_base);
    int result = av_seek_frame(decoder->format, decoder->stream_index, timestamp,
        AVSEEK_FLAG_BACKWARD);
    if (result < 0) {
        set_ffmpeg_error(error, error_capacity, "seek media", result);
        return result;
    }
    avcodec_flush_buffers(decoder->codec);
    av_packet_unref(decoder->packet);
    av_frame_unref(decoder->frame);
    free_swr(decoder);
    decoder->flush_sent = false;
    decoder->packet_pending = false;
    return 0;
}

static AVDictionaryEntry *find_tag(TxFfmpegDecoder *decoder, const char *key) {
    AVDictionaryEntry *entry = av_dict_get(decoder->format->metadata, key, NULL,
        AV_DICT_IGNORE_SUFFIX);
    if (entry == NULL && decoder->stream_index >= 0) {
        AVStream *stream = decoder->format->streams[decoder->stream_index];
        entry = av_dict_get(stream->metadata, key, NULL, AV_DICT_IGNORE_SUFFIX);
    }
    return entry;
}

void *tx_ffmpeg_tag(TxFfmpegDecoder *decoder, const char *key) {
    if (decoder == NULL || key == NULL) {
        return NULL;
    }
    AVDictionaryEntry *entry = find_tag(decoder, key);
    return entry == NULL || entry->value == NULL ? NULL : av_strdup(entry->value);
}

int tx_ffmpeg_cover(TxFfmpegDecoder *decoder, uint8_t **data, size_t *sample_count,
    char *mime, size_t mime_capacity) {
    if (data == NULL || sample_count == NULL || mime == NULL || mime_capacity == 0) {
        return -1;
    }
    *data = NULL;
    *sample_count = 0;
    mime[0] = '\0';
    if (decoder == NULL) {
        return -1;
    }
    for (unsigned int index = 0; index < decoder->format->nb_streams; ++index) {
        AVStream *stream = decoder->format->streams[index];
        if ((stream->disposition & AV_DISPOSITION_ATTACHED_PIC) == 0) {
            continue;
        }
        AVPacket *packet = &stream->attached_pic;
        if (packet->data == NULL || packet->size <= 0) {
            continue;
        }
        const char *type = NULL;
        switch (stream->codecpar->codec_id) {
            case AV_CODEC_ID_MJPEG: type = "image/jpeg"; break;
            case AV_CODEC_ID_PNG: type = "image/png"; break;
            case AV_CODEC_ID_BMP: type = "image/bmp"; break;
            case AV_CODEC_ID_GIF: type = "image/gif"; break;
            default: break;
        }
        if (type == NULL || packet->size > 16 * 1024 * 1024) {
            continue;
        }
        uint8_t *copy = av_memdup(packet->data, (size_t)packet->size);
        if (copy == NULL) {
            return -1;
        }
        *data = copy;
        *sample_count = (size_t)packet->size;
        (void)snprintf(mime, mime_capacity, "%s", type);
        return 1;
    }
    return 0;
}

void tx_ffmpeg_free_buffer(void *data) {
    av_free(data);
}

void tx_ffmpeg_free_samples(float *samples) {
    av_free(samples);
}

void tx_ffmpeg_close(TxFfmpegDecoder *decoder) {
    close_decoder(decoder);
}
