// Bare-metal image API comparison. Setup, validation, and output are untimed.
#include "corpus.h"
#include "tessipher.h"
#include "quirc.h"
#include "Barcode.h"
#include "ReadBarcode.h"

#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <exception>

extern "C" uint32_t bench_ticks(void);
extern "C" void bench_write(const char *text);
extern "C" void bench_fail(const char *message);

namespace {
constexpr size_t kSegments = 64;
constexpr size_t kPixelLimit = 64000000;
constexpr uint32_t kDecoderCount = 4;

[[noreturn]] void fail(const char *message) {
    bench_fail(message);
    for (;;) {
    }
}

void *allocate(size_t bytes) {
    void *result = std::malloc(bytes ? bytes : 1);
    if (!result)
        fail("benchmark allocation failed");
    return result;
}

struct Observation {
    uint32_t ticks = 0;
    int status = -1;
    bool found = false;
    bool correct = false;
    bool budget_exhausted = false;
};

bool correct_payload(const BenchCase &input, bool found, const uint8_t *payload, size_t length) {
    if (input.negative)
        return !found;
    return found && length == input.expected_len &&
           (length == 0 || std::memcmp(payload, input.expected, length) == 0);
}

struct TessipherContext {
    uint8_t *detector;
    uint8_t *core;
    uint8_t *payload;
    size_t detector_bytes;
    const qr_memory_info &memory;
    qr_segment segments[kSegments]{};

    TessipherContext(const qr_config &config, const qr_memory_info &info, const BenchCase &input,
                     uint32_t mode)
        : detector(nullptr), core(nullptr), payload(nullptr), detector_bytes(0), memory(info) {
        if (qr_detector_scratch_bytes(&config, mode, input.width, input.height, &detector_bytes) !=
            QR_OK)
            fail("Tessipher scratch query failed");
        detector = static_cast<uint8_t *>(allocate(detector_bytes));
        core = static_cast<uint8_t *>(allocate(memory.core_scratch_bytes));
        payload = static_cast<uint8_t *>(allocate(memory.max_payload_bytes));
    }

    ~TessipherContext() {
        std::free(payload);
        std::free(core);
        std::free(detector);
    }

    TessipherContext(const TessipherContext &) = delete;
    TessipherContext &operator=(const TessipherContext &) = delete;

    Observation decode(const qr_config &config, const BenchCase &input, uint32_t mode) {
        Observation observation;
        qr_result result{};
        const uint32_t begin = bench_ticks();
        observation.status = qr_decode_gray_with_mode(
            &config, kPixelLimit, mode, QR_SAMPLING_CENTER, input.pixels,
            static_cast<size_t>(input.width) * input.height, input.width, input.height, input.width,
            detector, detector_bytes, core, memory.core_scratch_bytes, payload,
            memory.max_payload_bytes, segments, kSegments, &result, nullptr);
        observation.ticks = begin - bench_ticks();
        observation.found = observation.status == QR_OK;
        switch (observation.status) {
        case QR_FINDER_CAPACITY:
        case QR_CANDIDATE_BUDGET:
        case QR_RETRY_BUDGET:
        case QR_PIXEL_BUDGET:
            observation.budget_exhausted = true;
            break;
        case QR_OK:
        case QR_NOT_FOUND:
        case QR_FORMAT:
        case QR_VERSION:
        case QR_REED_SOLOMON:
        case QR_TRUNCATED:
        case QR_UNSUPPORTED_MODE:
        case QR_MALFORMED_PAYLOAD:
            break;
        default:
            // A bad harness argument or undersized buffer invalidates the comparison.
            fail("unexpected Tessipher status");
        }
        observation.correct =
            !observation.budget_exhausted &&
            correct_payload(input, observation.found, payload, result.payload_len);
        return observation;
    }
};

struct QuircContext {
    quirc *decoder;
    // These outputs exceed 12 KiB together; keep them out of the MCU stack.
    quirc_code *code;
    quirc_data *data;

    explicit QuircContext(const BenchCase &input)
        : decoder(quirc_new()), code(nullptr), data(nullptr) {
        if (!decoder || quirc_resize(decoder, input.width, input.height) < 0)
            fail("quirc setup failed");
        code = static_cast<quirc_code *>(allocate(sizeof(*code)));
        data = static_cast<quirc_data *>(allocate(sizeof(*data)));
    }

    ~QuircContext() {
        std::free(data);
        std::free(code);
        quirc_destroy(decoder);
    }

    QuircContext(const QuircContext &) = delete;
    QuircContext &operator=(const QuircContext &) = delete;

    Observation decode(const BenchCase &input) {
        Observation observation;
        std::memset(code, 0, sizeof(*code));
        std::memset(data, 0, sizeof(*data));
        const uint32_t begin = bench_ticks();
        uint8_t *buffer = quirc_begin(decoder, nullptr, nullptr);
        std::memcpy(buffer, input.pixels, static_cast<size_t>(input.width) * input.height);
        quirc_end(decoder);
        const int count = quirc_count(decoder);
        for (int index = 0; index < count; ++index) {
            quirc_extract(decoder, index, code);
            observation.status = quirc_decode(code, data);
            if (observation.status != QUIRC_SUCCESS) {
                quirc_flip(code);
                observation.status = quirc_decode(code, data);
            }
            if (observation.status == QUIRC_SUCCESS) {
                observation.found = true;
                break;
            }
        }
        observation.ticks = begin - bench_ticks();
        observation.correct = correct_payload(input, observation.found, data->payload,
                                              static_cast<size_t>(data->payload_len));
        return observation;
    }
};

Observation decode_zxing(const BenchCase &input, const ZXing::ReaderOptions &options) {
    Observation observation;
    const ZXing::ImageView image(input.pixels, input.width, input.height, ZXing::ImageFormat::Lum);
    ZXing::Barcode barcode;
    const uint32_t begin = bench_ticks();
    barcode = ZXing::ReadBarcode(image, options);
    observation.ticks = begin - bench_ticks();
    observation.found = barcode.isValid();
    observation.status =
        observation.found ? 0 : (barcode.error() ? static_cast<int>(barcode.error().type()) : -1);
    if (observation.found) {
        const auto payload = barcode.bytes();
        observation.correct = correct_payload(input, true, payload.data(), payload.size());
    } else {
        observation.correct = input.negative;
    }
    return observation;
}

void write_json_string(const char *text) {
    bench_write("\"");
    for (const auto *cursor = reinterpret_cast<const unsigned char *>(text); *cursor; ++cursor) {
        char escaped[7]{};
        if (*cursor == '"' || *cursor == '\\') {
            escaped[0] = '\\';
            escaped[1] = static_cast<char>(*cursor);
        } else if (*cursor < 0x20) {
            std::snprintf(escaped, sizeof(escaped), "\\u%04x", static_cast<unsigned>(*cursor));
        } else {
            escaped[0] = static_cast<char>(*cursor);
        }
        bench_write(escaped);
    }
    bench_write("\"");
}

void write_observation(const BenchCase &input, const char *decoder, uint32_t round,
                       const Observation &observation) {
    bench_write("{\"type\":\"sample\",\"case\":");
    write_json_string(input.name);
    bench_write(",\"decoder\":");
    write_json_string(decoder);
    char fields[192];
    const int length = std::snprintf(
        fields, sizeof(fields),
        ",\"round\":%lu,\"ticks\":%lu,\"status\":%d,\"found\":%s,\"correct\":%s,"
        "\"budget_exhausted\":%s}\n",
        static_cast<unsigned long>(round), static_cast<unsigned long>(observation.ticks),
        observation.status, observation.found ? "true" : "false",
        observation.correct ? "true" : "false", observation.budget_exhausted ? "true" : "false");
    if (length < 0 || static_cast<size_t>(length) >= sizeof(fields))
        fail("benchmark output overflow");
    bench_write(fields);
}

int run_benchmark() {
    qr_config config{};
    qr_memory_info memory{};
    if (qr_default_config(&config) != QR_OK || qr_memory(&config, &memory) != QR_OK ||
        kSegments > memory.max_segments)
        fail("Tessipher configuration query failed");

    const char *names[kDecoderCount] = {"tessipher-direct", "tessipher-fast",
#ifdef BENCH_QUIRC_FLOAT
                                        "quirc-float",
#else
                                        "quirc-double",
#endif
                                        "zxing-cpp"};

    for (uint32_t case_index = 0; case_index < bench_case_count; ++case_index) {
        const BenchCase &input = bench_cases[case_index];
        if (!input.width || !input.height || input.width > memory.max_width ||
            input.height > memory.max_height || !input.pixels ||
            (!input.negative && input.expected_len && !input.expected))
            fail("invalid benchmark corpus entry");

        TessipherContext direct(config, memory, input, QR_MODE_DIRECT);
        TessipherContext fast(config, memory, input, QR_MODE_FAST);
        QuircContext quirc_context(input);
        ZXing::ReaderOptions options;
        options.setFormats(ZXing::BarcodeFormat::QRCodeModel2)
            .setMaxNumberOfSymbols(1)
            .setTryHarder(true)
            .setTryRotate(true)
            .setTryInvert(true)
            .setTryDownscale(true)
            .setIsPure(false)
            .setBinarizer(ZXing::Binarizer::LocalAverage)
            .setReturnErrors(false);

        for (uint32_t round = 0; round < BENCH_WARMUP + BENCH_SAMPLES; ++round) {
            for (uint32_t offset = 0; offset < kDecoderCount; ++offset) {
                const uint32_t index = (round + offset) % kDecoderCount;
                Observation observation;
                switch (index) {
                case 0:
                    observation = direct.decode(config, input, QR_MODE_DIRECT);
                    break;
                case 1:
                    observation = fast.decode(config, input, QR_MODE_FAST);
                    break;
                case 2:
                    observation = quirc_context.decode(input);
                    break;
                default:
                    observation = decode_zxing(input, options);
                    break;
                }
                if (round >= BENCH_WARMUP)
                    write_observation(input, names[index], round - BENCH_WARMUP, observation);
            }
        }
    }
    bench_write("{\"type\":\"complete\"}\n");
    return 0;
}
} // namespace

int main() {
    try {
        return run_benchmark();
    } catch (const std::exception &error) {
        fail(error.what());
    } catch (...) {
        fail("unhandled benchmark exception");
    }
}
