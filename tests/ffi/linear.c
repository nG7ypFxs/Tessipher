#include "tessipher.h"
#include <assert.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#if !QR_HAS_LINEAR
#error "linear API test requires the feature"
#endif

enum {
    WIDTH = 200,
    HEIGHT = 50,
    STRIDE = WIDTH + 4
};
static uint8_t pixels[HEIGHT * STRIDE], payload[64];
static qr_segment segments[16];

static void make_ean8(void) {
    /* EAN-8 12345670, with guard patterns around the two groups of four digits. */
    static const char bars[] = "101"
                               "0011001"
                               "0010011"
                               "0111101"
                               "0100011"
                               "01010"
                               "1001110"
                               "1010000"
                               "1000100"
                               "1110010"
                               "101";
    memset(pixels, 255, sizeof pixels);
    for (size_t y = 9; y < HEIGHT - 9; ++y)
        for (size_t i = 0; i < sizeof bars - 1; ++i)
            if (bars[i] == '1')
                memset(&pixels[y * STRIDE + 33 + 2 * i], 0, 2);
}

static void check_qr(const qr_config *config, uint8_t *core, size_t core_len) {
    FILE *file = fopen("fixtures/v1.pgm", "rb");
    unsigned width, height, maximum;
    assert(file && fscanf(file, "P5 %u %u %u", &width, &height, &maximum) == 3);
    assert(width == 145 && height == 145 && maximum == 255 && fgetc(file) == '\n');
    uint8_t qr_pixels[145 * 145];
    assert(fread(qr_pixels, 1, sizeof qr_pixels, file) == sizeof qr_pixels);
    fclose(file);

    size_t size;
    qr_symbol_result result;
    assert(qr_auto_scratch_bytes(config, width, height, sizeof payload, &size) == QR_OK);
    uint8_t *scratch = malloc(size);
    assert(scratch);
    for (int damaged = 0; damaged <= 1; ++damaged) {
        if (damaged) {
            /* Invert the centers of the lower-right data modules. Each module spans
             * five pixels, with a four-module quiet zone before the symbol. */
            for (size_t y = 9; y < 21; ++y)
                for (size_t x = 9; x < 21; ++x)
                    qr_pixels[(20 + 5 * y + 2) * width + 20 + 5 * x + 2] ^= 255;
        }
        assert(qr_decode_auto_gray(config, 64000000, qr_pixels, sizeof qr_pixels, width, height,
                                   width, scratch, size, core, core_len, payload, sizeof payload,
                                   segments, 16, &result) == QR_OK);
        assert(result.format == QR_SYMBOL_QR && result.payload_len == 4);
        assert(memcmp(payload, "TEST", 4) == 0);
    }
    free(scratch);
}

int main(void) {
    qr_config config;
    qr_memory_info memory;
    assert(qr_default_config(&config) == QR_OK);
    assert(qr_memory(&config, &memory) == QR_OK);
    size_t linear_size, auto_size;
    assert(qr_linear_scratch_bytes(WIDTH, HEIGHT, &linear_size) == QR_OK);
    assert(qr_auto_scratch_bytes(&config, WIDTH, HEIGHT, sizeof payload, &auto_size) == QR_OK);

    const size_t scratch_capacity = linear_size > auto_size ? linear_size : auto_size;
    uint8_t *scratch = malloc(scratch_capacity), *core = malloc(memory.core_scratch_bytes);
    assert(scratch && core);
    make_ean8();
    qr_symbol_result result;
    assert(qr_decode_linear_gray(&config, 64000000, pixels, sizeof pixels, WIDTH, HEIGHT, STRIDE,
                                 scratch, linear_size, payload, sizeof payload, &result) == QR_OK);
    assert(result.format == QR_SYMBOL_EAN8 && result.payload_len == 8);
    assert(memcmp(payload, "12345670", 8) == 0);
    assert(result.corner0_x != result.corner2_x && result.corner0_y != result.corner2_y);
    assert(qr_decode_auto_gray(&config, 64000000, pixels, sizeof pixels, WIDTH, HEIGHT, STRIDE,
                               scratch, auto_size, core, memory.core_scratch_bytes, payload,
                               sizeof payload, segments, 16, &result) == QR_OK);
    assert(result.format == QR_SYMBOL_EAN8 && result.payload_len == 8);
    assert(memcmp(payload, "12345670", 8) == 0);

    memset(&result, 0xA5, sizeof result);
    uint8_t saved[sizeof result];
    memcpy(saved, &result, sizeof result);
    assert(qr_decode_linear_gray(&config, 64000000, pixels, sizeof pixels, WIDTH, HEIGHT, STRIDE,
                                 scratch, linear_size - 1, payload, sizeof payload,
                                 &result) == QR_DETECTOR_SCRATCH_TOO_SMALL);
    assert(qr_decode_auto_gray(&config, 64000000, pixels, sizeof pixels, WIDTH, HEIGHT, STRIDE,
                               scratch, auto_size - 1, core, memory.core_scratch_bytes, payload,
                               sizeof payload, segments, 16,
                               &result) == QR_DETECTOR_SCRATCH_TOO_SMALL);
    assert(qr_decode_linear_gray(&config, 64000000, pixels, sizeof pixels, WIDTH, HEIGHT, STRIDE,
                                 scratch, linear_size, NULL, 0, &result) == QR_OUTPUT_TOO_SMALL);
    assert(qr_decode_auto_gray(&config, 64000000, pixels, sizeof pixels, WIDTH, HEIGHT, STRIDE,
                               scratch, auto_size, core, memory.core_scratch_bytes, NULL, 0,
                               segments, 16, &result) == QR_OUTPUT_TOO_SMALL);
    assert(qr_decode_linear_gray(&config, 1, pixels, sizeof pixels, WIDTH, HEIGHT, STRIDE, scratch,
                                 linear_size, payload, sizeof payload, &result) == QR_PIXEL_BUDGET);
    assert(qr_decode_auto_gray(&config, 1, pixels, sizeof pixels, WIDTH, HEIGHT, STRIDE, scratch,
                               auto_size, core, memory.core_scratch_bytes, payload, sizeof payload,
                               segments, 16, &result) == QR_PIXEL_BUDGET);
    assert(qr_decode_linear_gray(&config, 64000000, pixels, sizeof pixels, WIDTH, HEIGHT, STRIDE,
                                 scratch, linear_size, scratch, 1, &result) == QR_OVERLAP);
    assert(qr_decode_auto_gray(&config, 64000000, pixels, sizeof pixels, WIDTH, HEIGHT, STRIDE,
                               scratch, auto_size, core, memory.core_scratch_bytes, payload,
                               sizeof payload, NULL, 16, &result) == QR_INVALID_ARGUMENT);
    assert(memcmp(&result, saved, sizeof result) == 0);

    size_t invalid = SIZE_MAX;
    assert(qr_linear_scratch_bytes(0, HEIGHT, &invalid) == QR_INVALID_IMAGE);
    assert(qr_auto_scratch_bytes(&config, memory.max_width + 1, HEIGHT, sizeof payload, &invalid) ==
           QR_IMAGE_TOO_LARGE);
    assert(invalid == SIZE_MAX);
    check_qr(&config, core, memory.core_scratch_bytes);
    free(core);
    free(scratch);
    puts("Linear and automatic C image decoding passed");
    return 0;
}
