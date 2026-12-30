#include "wave.h"
#include "fstapi.h"
#include "process.h"

#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

enum {
    SX_WAVE_BITS = 0,
    SX_WAVE_REAL = 1,
    SX_WAVE_ENUM = 2,
    SX_WAVE_LOGIC = 3,
    SX_WAVE_LOGIC_VECTOR = 4
};

extern const uint32_t sx_wave_signal_count;
extern const uint32_t sx_wave_signal_ids[];
/* The number that identifies an entry in a VCD, and the entry that shows the
 * same signal's value: itself, or an earlier one. */
extern const uint32_t sx_wave_signal_numbers[];
extern const uint32_t sx_wave_signal_aliases[];
extern const uint32_t sx_wave_signal_widths[];
/* The lowest bit of an element shown by itself; UINT32_MAX for a signal. */
extern const uint32_t sx_wave_signal_fields[];
extern const uint8_t sx_wave_signal_kinds[];
extern const uint32_t sx_wave_signal_companions[];
/* The lowest bit of an element's codes in its companion; UINT32_MAX where the
 * companion is a signal of its own, laid out for the descriptor's width. */
extern const uint32_t sx_wave_signal_companion_fields[];
/* The variants of a payload enum share their storage. A descriptor inside one
 * holds a value of its own while every guard of it, from its offset to the
 * next one, has its tag signal at its value; else it shows zero. */
extern const uint32_t sx_wave_guard_offsets[];
extern const uint32_t sx_wave_guard_tags[];
extern const uint64_t sx_wave_guard_values[];
extern const uint32_t sx_wave_scope_count;
extern const uint32_t sx_wave_scope_parents[];
extern const char *const sx_wave_scope_names[];
extern const uint32_t sx_wave_signal_scopes[];
extern const char *const sx_wave_signal_names[];
extern const uint32_t sx_wave_signal_symbols[];
extern const uint32_t sx_wave_symbol_offsets[];
extern const uint64_t sx_wave_symbol_values[];
extern const char *const sx_wave_symbol_texts[];
extern const char sx_wave_vcd_header[];
extern uint64_t sx_read_word(uint32_t signal, uint32_t word);

static FILE *sx_vcd;
static fstWriterContext *sx_fst;
static fstHandle *sx_fst_handles;
static char *sx_fst_value;
static size_t *sx_value_offsets;
static size_t *sx_meta_offsets;
static uint64_t *sx_last_values;
static uint64_t *sx_last_meta;
static uint8_t *sx_seen;
uint64_t *sx_wave_marks;
/* The entries to compare at the next sample, a bit each. */
static uint64_t *sx_wave_entries;
/* The entries that show a signal, by its value, its companion or a guard:
 * those from `sx_shown_offsets[signal]` to the next signal's. */
static uint32_t *sx_shown_offsets;
static uint32_t *sx_shown;
static uint32_t sx_shown_signals;
static uint64_t sx_wave_base;
static uint64_t sx_wave_last_time;
static int sx_wave_started;
/* Whether the descriptor being sampled is in a variant that is not active. */
static int sx_wave_inactive;

static size_t sx_wave_words(uint64_t width) {
    return (size_t)(width / 64u + (width % 64u != 0));
}

static int sx_wave_add_words(size_t *total, size_t words) {
    if (*total > SIZE_MAX - words) return 0;
    *total += words;
    return 1;
}

static void sx_wave_close_fst(void) {
    if (sx_fst) fstWriterClose(sx_fst);
    sx_fst = 0;
    free(sx_fst_value);
    free(sx_fst_handles);
    sx_fst_value = 0;
    sx_fst_handles = 0;
}

void sx_wave_close(void) {
    if (sx_vcd) fclose(sx_vcd);
    sx_vcd = 0;
    sx_wave_close_fst();
    free(sx_shown);
    free(sx_shown_offsets);
    free(sx_wave_entries);
    free(sx_wave_marks);
    sx_shown = 0;
    sx_shown_offsets = 0;
    sx_shown_signals = 0;
    sx_wave_entries = 0;
    sx_wave_marks = 0;
    free(sx_seen);
    free(sx_last_meta);
    free(sx_last_values);
    free(sx_meta_offsets);
    free(sx_value_offsets);
    sx_seen = 0;
    sx_last_meta = 0;
    sx_last_values = 0;
    sx_meta_offsets = 0;
    sx_value_offsets = 0;
    sx_wave_base = 0;
    sx_wave_last_time = 0;
    sx_wave_started = 0;
}

/* The signals entry `descriptor` reads, `UINT32_MAX` for none: its value, its
 * companion, then the tag of each of its guards. */
static uint32_t sx_wave_reads(uint32_t descriptor) {
    return 2 + sx_wave_guard_offsets[descriptor + 1] -
           sx_wave_guard_offsets[descriptor];
}

static uint32_t sx_wave_read_signal(uint32_t descriptor, uint32_t at) {
    if (at == 0) return sx_wave_signal_ids[descriptor];
    if (at == 1) return sx_wave_signal_companions[descriptor];
    return sx_wave_guard_tags[sx_wave_guard_offsets[descriptor] + at - 2];
}

/* List the entries of each signal, so that a sample costs what changed and
 * not the size of the design. */
static int sx_wave_index(void) {
    uint32_t count = sx_wave_signal_count;
    size_t total = 0;
    for (uint32_t entry = 0; entry < count; ++entry)
        for (uint32_t at = 0; at < sx_wave_reads(entry); ++at) {
            uint32_t signal = sx_wave_read_signal(entry, at);
            if (signal == UINT32_MAX) continue;
            if (signal >= sx_shown_signals) sx_shown_signals = signal + 1;
            ++total;
        }
    if (total > UINT32_MAX) return 0;
    sx_shown_offsets = calloc((size_t)sx_shown_signals + 2, sizeof(uint32_t));
    sx_shown = calloc(total ? total : 1, sizeof(uint32_t));
    sx_wave_entries = calloc(sx_wave_words(count) + 1, sizeof(uint64_t));
    sx_wave_marks =
        calloc(sx_wave_words(sx_shown_signals) + 1, sizeof(uint64_t));
    if (!sx_shown_offsets || !sx_shown || !sx_wave_entries || !sx_wave_marks)
        return 0;
    /* Counted one place on, each start moves to its end as it is filled. */
    for (int fill = 0; fill < 2; ++fill) {
        for (uint32_t entry = 0; entry < count; ++entry) {
            if (sx_wave_signal_aliases[entry] != entry) continue;
            for (uint32_t at = 0; at < sx_wave_reads(entry); ++at) {
                uint32_t signal = sx_wave_read_signal(entry, at);
                if (signal == UINT32_MAX) continue;
                if (fill)
                    sx_shown[sx_shown_offsets[signal + 1]++] = entry;
                else
                    ++sx_shown_offsets[signal + 2];
            }
        }
        for (uint32_t signal = 0; !fill && signal < sx_shown_signals; ++signal)
            sx_shown_offsets[signal + 2] += sx_shown_offsets[signal + 1];
    }
    return 1;
}

void sx_wave_mark(const uint32_t *changes, uint32_t count) {
    for (uint32_t change = 0; change < count; ++change) {
        uint32_t signal = changes[change];
        /* A storage of a test is listed too, past the signals. */
        if (signal < sx_shown_signals)
            sx_wave_marks[signal / 64] |= UINT64_C(1) << (signal % 64);
    }
}

/* Mark the entries to compare: those of each signal marked since the last
 * sample, once however often it changed. */
static void sx_wave_collect(void) {
    size_t words = sx_wave_words(sx_shown_signals);
    for (size_t word = 0; word < words; ++word) {
        uint64_t marks = sx_wave_marks[word];
        sx_wave_marks[word] = 0;
        for (; marks; marks &= marks - 1) {
            size_t signal = word * 64u + (size_t)__builtin_ctzll(marks);
            uint32_t end = sx_shown_offsets[signal + 1];
            for (uint32_t at = sx_shown_offsets[signal]; at < end; ++at)
                sx_wave_entries[sx_shown[at] / 64] |= UINT64_C(1)
                                                      << (sx_shown[at] % 64);
        }
    }
}

static int sx_wave_prepare(void) {
    if (sx_value_offsets) return 1;
    size_t count = sx_wave_signal_count;
    if (count == SIZE_MAX) {
        fprintf(stderr, "waveform state is too large\n");
        return 0;
    }
    sx_value_offsets = calloc(count + 1, sizeof(size_t));
    sx_meta_offsets = calloc(count + 1, sizeof(size_t));
    sx_seen = calloc(count ? count : 1, 1);
    if (!sx_value_offsets || !sx_meta_offsets || !sx_seen) {
        fprintf(stderr, "cannot allocate waveform state\n");
        sx_wave_close();
        return 0;
    }

    size_t value_words = 0;
    size_t meta_words = 0;
    for (uint32_t signal = 0; signal < sx_wave_signal_count; ++signal) {
        sx_value_offsets[signal] = value_words;
        sx_meta_offsets[signal] = meta_words;
        if (!sx_wave_add_words(
                &value_words, sx_wave_words(sx_wave_signal_widths[signal]))) {
            fprintf(stderr, "waveform state is too large\n");
            sx_wave_close();
            return 0;
        }
        if (sx_wave_signal_companions[signal] != UINT32_MAX &&
            !sx_wave_add_words(
                &meta_words,
                sx_wave_words((uint64_t)sx_wave_signal_widths[signal] *
                              sx_companion_bits()))) {
            fprintf(stderr, "waveform state is too large\n");
            sx_wave_close();
            return 0;
        }
    }
    sx_value_offsets[count] = value_words;
    sx_meta_offsets[count] = meta_words;
    sx_last_values = calloc(value_words ? value_words : 1, sizeof(uint64_t));
    sx_last_meta = calloc(meta_words ? meta_words : 1, sizeof(uint64_t));
    if (!sx_last_values || !sx_last_meta || !sx_wave_index()) {
        fprintf(stderr, "cannot allocate waveform values\n");
        sx_wave_close();
        return 0;
    }
    return 1;
}

int sx_wave_open_vcd(const char *path) {
    if (sx_vcd) {
        fprintf(stderr, "more than one VCD output was requested\n");
        return 0;
    }
    if (!sx_wave_prepare()) return 0;
    sx_vcd = fopen(path, "wb");
    if (!sx_vcd) {
        fprintf(stderr, "cannot open VCD output %s\n", path);
        return 0;
    }
    if (fputs(sx_wave_vcd_header, sx_vcd) < 0) {
        fprintf(stderr, "cannot write VCD output %s\n", path);
        fclose(sx_vcd);
        sx_vcd = 0;
        return 0;
    }
    return 1;
}

static int sx_wave_register_scope(uint32_t scope) {
    fstWriterSetScope(sx_fst, FST_ST_VCD_MODULE, sx_wave_scope_names[scope], 0);
    for (uint32_t descriptor = 0; descriptor < sx_wave_signal_count;
         ++descriptor) {
        if (sx_wave_signal_scopes[descriptor] != scope) continue;
        uint8_t kind = sx_wave_signal_kinds[descriptor];
        enum fstVarType fst_kind = kind == SX_WAVE_REAL
                                       ? FST_VT_VCD_REAL
                                       : (kind == SX_WAVE_ENUM
                                              ? FST_VT_GEN_STRING
                                              : FST_VT_VCD_WIRE);
        uint32_t width = kind == SX_WAVE_REAL || kind == SX_WAVE_LOGIC
                             ? 1
                             : (kind == SX_WAVE_ENUM
                                    ? 0
                                    : sx_wave_signal_widths[descriptor]);
        /* Whichever name of a signal comes first makes its handle. */
        fstHandle *shared =
            &sx_fst_handles[sx_wave_signal_aliases[descriptor]];
        fstHandle created = fstWriterCreateVar(
            sx_fst, fst_kind, FST_VD_IMPLICIT, width,
            sx_wave_signal_names[descriptor], *shared);
        if (!created) return 0;
        if (!*shared) *shared = created;
    }
    for (uint32_t child = 0; child < sx_wave_scope_count; ++child)
        if (sx_wave_scope_parents[child] == scope &&
            !sx_wave_register_scope(child))
            return 0;
    fstWriterSetUpscope(sx_fst);
    return 1;
}

int sx_wave_open_fst(const char *path) {
    if (sx_fst) {
        fprintf(stderr, "more than one FST output was requested\n");
        return 0;
    }
    if (!sx_wave_signal_count) {
        fprintf(stderr, "cannot write FST output %s: no observable signals; "
                        "use VCD or run without waveform output\n", path);
        return 0;
    }
    if (!sx_wave_prepare()) return 0;

    size_t count = sx_wave_signal_count;
    sx_fst_handles = calloc(count ? count : 1, sizeof(fstHandle));
    uint64_t max_width = 32;
    for (uint32_t descriptor = 0; descriptor < sx_wave_signal_count;
         ++descriptor)
        if (sx_wave_signal_widths[descriptor] > max_width)
            max_width = sx_wave_signal_widths[descriptor];
    if (max_width >= SIZE_MAX) {
        fprintf(stderr, "FST waveform value is too wide\n");
        sx_wave_close_fst();
        return 0;
    }
    sx_fst_value = malloc((size_t)max_width + 1);
    if (!sx_fst_handles || !sx_fst_value) {
        fprintf(stderr, "cannot allocate FST waveform state\n");
        sx_wave_close_fst();
        return 0;
    }

    sx_fst = fstWriterCreate(path, 1);
    if (!sx_fst) {
        fprintf(stderr, "cannot open FST output %s\n", path);
        sx_wave_close_fst();
        return 0;
    }
    fstWriterSetPackType(sx_fst, FST_WR_PT_LZ4);
    fstWriterSetTimescale(sx_fst, -15);
    fstWriterSetVersion(sx_fst, "siox native test executable");
    for (uint32_t scope = 0; scope < sx_wave_scope_count; ++scope)
        if (sx_wave_scope_parents[scope] == UINT32_MAX &&
            !sx_wave_register_scope(scope)) {
            fprintf(stderr, "cannot register FST waveform hierarchy\n");
            sx_wave_close_fst();
            return 0;
        }
    return 1;
}

void sx_wave_begin_test(void) {
    if (!sx_vcd && !sx_fst) return;
    sx_wave_base = sx_wave_started && sx_wave_last_time != UINT64_MAX
                       ? sx_wave_last_time + 1
                       : (sx_wave_started ? UINT64_MAX : 0);
    memset(sx_seen, 0, sx_wave_signal_count);
    /* The state is a new one: every entry is written once. */
    memset(sx_wave_entries, 0xff,
           sx_wave_words(sx_wave_signal_count) * sizeof(uint64_t));
}

static int sx_wave_active(uint32_t descriptor) {
    uint32_t end = sx_wave_guard_offsets[descriptor + 1];
    for (uint32_t guard = sx_wave_guard_offsets[descriptor]; guard < end; ++guard)
        if (sx_read_word(sx_wave_guard_tags[guard], 0) !=
            sx_wave_guard_values[guard])
            return 0;
    return 1;
}

/* A word of what the descriptor being sampled shows: its value or its codes. */
static uint64_t sx_wave_read(uint32_t signal, uint32_t word) {
    return sx_wave_inactive ? 0 : sx_read_word(signal, word);
}

/* Word `word` of the `bits` bits of `signal` from bit `low` on, or of the
 * whole signal where `low` is UINT32_MAX. Only words the bits reach are read. */
static uint64_t sx_wave_word(uint32_t signal, uint32_t low, uint64_t bits,
                             size_t word) {
    if (low == UINT32_MAX) return sx_wave_read(signal, (uint32_t)word);
    uint64_t at = (uint64_t)low + (uint64_t)word * 64u;
    uint64_t left = bits - (uint64_t)word * 64u;
    uint64_t taken = left < 64u ? left : 64u;
    uint64_t value = sx_wave_read(signal, (uint32_t)(at / 64u)) >> (at % 64u);
    if (at % 64u != 0 && at % 64u + taken > 64u)
        value |= sx_wave_read(signal, (uint32_t)(at / 64u + 1u))
                 << (64u - at % 64u);
    return taken < 64u ? value & ((UINT64_C(1) << taken) - 1u) : value;
}

/* The lowest bit of what a descriptor shows: 0 for a whole signal. */
static uint32_t sx_wave_base_bit(uint32_t field) {
    return field == UINT32_MAX ? 0 : field;
}

/* The first word of a signal, or of the one element a descriptor stands for. */
static uint64_t sx_wave_value(uint32_t descriptor) {
    return sx_wave_word(sx_wave_signal_ids[descriptor],
                        sx_wave_signal_fields[descriptor],
                        sx_wave_signal_widths[descriptor], 0);
}

/* Where the bits a descriptor shows of `signal` start, and how many they
 * are: its value, or its codes in a companion. */
static uint32_t sx_wave_region(uint32_t descriptor, int companion,
                               uint64_t *bits) {
    uint64_t width = sx_wave_signal_widths[descriptor];
    *bits = companion ? width * sx_companion_bits() : width;
    return companion ? sx_wave_signal_companion_fields[descriptor]
                     : sx_wave_signal_fields[descriptor];
}

static int sx_wave_changed(uint32_t descriptor, uint32_t signal, int companion,
                           const size_t *offsets, const uint64_t *last) {
    uint64_t bits;
    uint32_t low = sx_wave_region(descriptor, companion, &bits);
    size_t begin = offsets[descriptor];
    size_t end = offsets[descriptor + 1];
    for (size_t word = 0; word < end - begin; ++word)
        if (sx_wave_word(signal, low, bits, word) != last[begin + word])
            return 1;
    return 0;
}

static void sx_wave_remember(uint32_t descriptor, uint32_t signal,
                             int companion, const size_t *offsets,
                             uint64_t *last) {
    uint64_t bits;
    uint32_t low = sx_wave_region(descriptor, companion, &bits);
    size_t begin = offsets[descriptor];
    size_t end = offsets[descriptor + 1];
    for (size_t word = 0; word < end - begin; ++word)
        last[begin + word] = sx_wave_word(signal, low, bits, word);
}

static unsigned sx_wave_bit(uint32_t signal, uint64_t bit) {
    return (unsigned)((sx_wave_read(signal, (uint32_t)(bit / 64u)) >>
                       (unsigned)(bit % 64u)) &
                      1u);
}

/* The code of an element of a vector: its bit of the value plane, and the
 * bits above from the companion. */
static uint64_t sx_wave_discriminant(uint32_t descriptor, uint32_t element) {
    uint32_t companion = sx_wave_signal_companions[descriptor];
    uint32_t width = sx_wave_signal_widths[descriptor];
    uint32_t base = sx_wave_base_bit(sx_wave_signal_fields[descriptor]);
    uint32_t codes =
        sx_wave_base_bit(sx_wave_signal_companion_fields[descriptor]);
    uint64_t code = sx_wave_bit(sx_wave_signal_ids[descriptor], base + element);
    for (uint32_t index = 0; index < sx_companion_bits(); ++index) {
        uint32_t at = codes + sx_companion_bit(width, element, index);
        code |= (uint64_t)sx_wave_bit(companion, at) << (index + 1);
    }
    return code;
}

static const char *sx_wave_symbol(uint32_t descriptor, uint64_t value) {
    uint32_t symbols = sx_wave_signal_symbols[descriptor];
    uint32_t begin = sx_wave_symbol_offsets[symbols];
    uint32_t end = sx_wave_symbol_offsets[symbols + 1];
    for (uint32_t symbol = begin; symbol < end; ++symbol)
        if (sx_wave_symbol_values[symbol] == value)
            return sx_wave_symbol_texts[symbol];
    return 0;
}

static void sx_wave_timestamp(uint64_t time, int initial, int *wrote) {
    if (*wrote) return;
    if (sx_vcd) {
        if (initial || time != sx_wave_last_time)
            fprintf(sx_vcd, "#%llu\n", (unsigned long long)time);
        if (initial) fputs("$dumpvars\n", sx_vcd);
    }
    if (sx_fst) fstWriterEmitTimeChange(sx_fst, time);
    *wrote = 1;
}

/* End a VCD change with the identifier the header declares. */
static void sx_wave_identify(uint32_t descriptor) {
    fprintf(sx_vcd, "v%u", sx_wave_signal_numbers[descriptor]);
    if (sx_wave_signal_fields[descriptor] != UINT32_MAX)
        fprintf(sx_vcd, "_%u", sx_wave_signal_fields[descriptor]);
    fputc('\n', sx_vcd);
}

static void sx_wave_render_vcd(uint32_t descriptor) {
    uint32_t signal = sx_wave_signal_ids[descriptor];
    uint32_t width = sx_wave_signal_widths[descriptor];
    uint8_t kind = sx_wave_signal_kinds[descriptor];
    uint32_t base = sx_wave_base_bit(sx_wave_signal_fields[descriptor]);
    if (kind == SX_WAVE_REAL) {
        uint64_t bits = sx_wave_value(descriptor);
        double value;
        memcpy(&value, &bits, sizeof value);
        fprintf(sx_vcd, "r%.17g ", value);
    } else if (kind == SX_WAVE_ENUM) {
        uint64_t value = sx_wave_value(descriptor);
        const char *symbol = sx_wave_symbol(descriptor, value);
        if (symbol)
            fprintf(sx_vcd, "s%s ", symbol);
        else
            fprintf(sx_vcd, "s%llu ", (unsigned long long)value);
    } else if (kind == SX_WAVE_LOGIC) {
        const char *symbol =
            sx_wave_symbol(descriptor, sx_wave_value(descriptor));
        fputc(symbol && symbol[0] ? symbol[0] : 'x', sx_vcd);
    } else if (kind == SX_WAVE_LOGIC_VECTOR && width == 1) {
        /* One bit is a scalar change, whether or not it has codes. */
        const char *symbol =
            sx_wave_symbol(descriptor, sx_wave_discriminant(descriptor, 0));
        int character = symbol && symbol[0] ? symbol[0] : 'x';
        if (character != 'x' && character != 'z')
            character = sx_wave_bit(signal, base) ? '1' : '0';
        fputc(character, sx_vcd);
    } else if (kind == SX_WAVE_LOGIC_VECTOR) {
        fputc('b', sx_vcd);
        for (uint32_t remaining = width; remaining != 0; --remaining) {
            uint32_t bit = remaining - 1;
            const char *symbol =
                sx_wave_symbol(descriptor, sx_wave_discriminant(descriptor, bit));
            int character = symbol && symbol[0] ? symbol[0] : 'x';
            if (character != 'x' && character != 'z')
                character = sx_wave_bit(signal, base + bit) ? '1' : '0';
            fputc(character, sx_vcd);
        }
        fputc(' ', sx_vcd);
    } else if (width <= 1) {
        fputc(sx_wave_bit(signal, base) ? '1' : '0', sx_vcd);
    } else {
        fputc('b', sx_vcd);
        for (uint32_t remaining = width; remaining != 0; --remaining)
            fputc(sx_wave_bit(signal, base + remaining - 1) ? '1' : '0',
                  sx_vcd);
        fputc(' ', sx_vcd);
    }
    sx_wave_identify(descriptor);
}

static void sx_wave_render_fst(uint32_t descriptor) {
    uint32_t signal = sx_wave_signal_ids[descriptor];
    uint32_t width = sx_wave_signal_widths[descriptor];
    uint8_t kind = sx_wave_signal_kinds[descriptor];
    uint32_t base = sx_wave_base_bit(sx_wave_signal_fields[descriptor]);
    if (kind == SX_WAVE_REAL) {
        uint64_t bits = sx_wave_value(descriptor);
        double value;
        memcpy(&value, &bits, sizeof value);
        fstWriterEmitValueChange(sx_fst, sx_fst_handles[descriptor], &value);
    } else if (kind == SX_WAVE_ENUM) {
        uint64_t value = sx_wave_value(descriptor);
        const char *symbol = sx_wave_symbol(descriptor, value);
        if (!symbol) {
            snprintf(sx_fst_value, 33, "%llu", (unsigned long long)value);
            symbol = sx_fst_value;
        }
        fstWriterEmitVariableLengthValueChange(
            sx_fst, sx_fst_handles[descriptor], symbol,
            (uint32_t)strlen(symbol));
    } else if (kind == SX_WAVE_LOGIC) {
        const char *symbol =
            sx_wave_symbol(descriptor, sx_wave_value(descriptor));
        sx_fst_value[0] = symbol && symbol[0] ? symbol[0] : 'x';
        sx_fst_value[1] = 0;
        fstWriterEmitValueChange(sx_fst, sx_fst_handles[descriptor],
                                 sx_fst_value);
    } else if (kind == SX_WAVE_LOGIC_VECTOR) {
        for (uint32_t remaining = width; remaining != 0; --remaining) {
            uint32_t bit = remaining - 1;
            const char *symbol =
                sx_wave_symbol(descriptor, sx_wave_discriminant(descriptor, bit));
            int character = symbol && symbol[0] ? symbol[0] : 'x';
            if (character != 'x' && character != 'z')
                character = sx_wave_bit(signal, base + bit) ? '1' : '0';
            sx_fst_value[width - remaining] = (char)character;
        }
        sx_fst_value[width] = 0;
        fstWriterEmitValueChange(sx_fst, sx_fst_handles[descriptor],
                                 sx_fst_value);
    } else {
        for (uint32_t remaining = width; remaining != 0; --remaining)
            sx_fst_value[width - remaining] =
                sx_wave_bit(signal, base + remaining - 1) ? '1' : '0';
        sx_fst_value[width] = 0;
        fstWriterEmitValueChange(sx_fst, sx_fst_handles[descriptor],
                                 sx_fst_value);
    }
}

/* Write what `descriptor` shows, where it differs from what it last showed. */
static void sx_wave_write(uint32_t descriptor, uint64_t time, int initial,
                          int *wrote) {
    if (sx_wave_signal_aliases[descriptor] != descriptor) return;
    uint32_t signal = sx_wave_signal_ids[descriptor];
    uint32_t companion = sx_wave_signal_companions[descriptor];
    sx_wave_inactive = !sx_wave_active(descriptor);
    int changed = !sx_seen[descriptor] ||
                  sx_wave_changed(descriptor, signal, 0, sx_value_offsets,
                                  sx_last_values);
    if (companion != UINT32_MAX)
        changed = changed || sx_wave_changed(descriptor, companion, 1,
                                             sx_meta_offsets, sx_last_meta);
    if (!changed) return;
    sx_wave_timestamp(time, initial, wrote);
    if (sx_vcd) sx_wave_render_vcd(descriptor);
    if (sx_fst) sx_wave_render_fst(descriptor);
    sx_wave_remember(descriptor, signal, 0, sx_value_offsets, sx_last_values);
    if (companion != UINT32_MAX)
        sx_wave_remember(descriptor, companion, 1, sx_meta_offsets,
                         sx_last_meta);
    sx_seen[descriptor] = 1;
}

void sx_wave_sample(uint64_t now) {
    if (!sx_vcd && !sx_fst) return;
    uint64_t time = UINT64_MAX - sx_wave_base < now ? UINT64_MAX
                                                    : sx_wave_base + now;
    int initial = !sx_wave_started;
    int wrote = 0;
    sx_wave_collect();
    size_t words = sx_wave_words(sx_wave_signal_count);
    for (size_t word = 0; word < words; ++word) {
        uint64_t entries = sx_wave_entries[word];
        sx_wave_entries[word] = 0;
        for (; entries; entries &= entries - 1) {
            size_t entry = word * 64u + (size_t)__builtin_ctzll(entries);
            if (entry >= sx_wave_signal_count) break;
            sx_wave_write((uint32_t)entry, time, initial, &wrote);
        }
    }
    if (wrote) {
        if (initial && sx_vcd) fputs("$end\n", sx_vcd);
        sx_wave_started = 1;
        sx_wave_last_time = time;
    }
}
