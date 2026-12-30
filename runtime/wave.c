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
/* The text of the value being written, room for the widest and one word. */
static char *sx_wave_text;
/* What goes to the VCD, written to the file when it is full. */
enum { SX_VCD_ROOM = 1 << 16 };
static char *sx_vcd_buffer;
static size_t sx_vcd_used;
/* How each change of an entry ends in the VCD: its identifier, and the line. */
typedef struct {
    char text[23];
    uint8_t length;
} sx_wave_ending;
static sx_wave_ending *sx_vcd_endings;
/* The eight digits of each byte, the highest bit first. */
static char sx_wave_digits[256][8];
/* The codes of an entry's elements that show as `x`, and as `z`, a bit each. */
typedef struct {
    uint64_t unknown;
    uint64_t impedance;
} sx_wave_codes;
static sx_wave_codes *sx_wave_shown_codes;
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
    free(sx_fst_handles);
    sx_fst_handles = 0;
}

static void sx_vcd_flush(void) {
    if (sx_vcd_used) fwrite(sx_vcd_buffer, 1, sx_vcd_used, sx_vcd);
    sx_vcd_used = 0;
}

static void sx_vcd_put(const char *text, size_t length) {
    if (length > SX_VCD_ROOM - sx_vcd_used) sx_vcd_flush();
    if (length > SX_VCD_ROOM) {
        fwrite(text, 1, length, sx_vcd);
        return;
    }
    memcpy(sx_vcd_buffer + sx_vcd_used, text, length);
    sx_vcd_used += length;
}

void sx_wave_close(void) {
    if (sx_vcd) {
        sx_vcd_flush();
        fclose(sx_vcd);
    }
    sx_vcd = 0;
    sx_wave_close_fst();
    free(sx_vcd_buffer);
    free(sx_vcd_endings);
    free(sx_wave_text);
    free(sx_wave_shown_codes);
    sx_vcd_buffer = 0;
    sx_vcd_endings = 0;
    sx_wave_text = 0;
    sx_wave_shown_codes = 0;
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

/* What the texts of values are made with. */
static int sx_wave_prepare_text(void) {
    size_t count = sx_wave_signal_count;
    uint64_t width = 32;
    for (size_t entry = 0; entry < count; ++entry)
        if (sx_wave_signal_widths[entry] > width)
            width = sx_wave_signal_widths[entry];
    sx_wave_shown_codes = calloc(count ? count : 1, sizeof(sx_wave_codes));
    if (width < SIZE_MAX - 64) sx_wave_text = malloc((size_t)width + 64);
    if (!sx_wave_shown_codes || !sx_wave_text) return 0;
    for (unsigned byte = 0; byte < 256; ++byte)
        for (unsigned bit = 0; bit < 8; ++bit)
            sx_wave_digits[byte][7 - bit] = (char)('0' + (byte >> bit & 1u));
    for (size_t entry = 0; entry < count; ++entry) {
        if (sx_wave_signal_kinds[entry] != SX_WAVE_LOGIC_VECTOR) continue;
        /* A code without a symbol is unknown. */
        sx_wave_codes shown = {~UINT64_C(0), 0};
        uint32_t symbols = sx_wave_signal_symbols[entry];
        uint32_t end = sx_wave_symbol_offsets[symbols + 1];
        for (uint32_t at = sx_wave_symbol_offsets[symbols]; at < end; ++at) {
            uint64_t code = sx_wave_symbol_values[at];
            char symbol = sx_wave_symbol_texts[at][0];
            if (code >= 64 || !symbol || symbol == 'x') continue;
            shown.unknown &= ~(UINT64_C(1) << code);
            if (symbol == 'z') shown.impedance |= UINT64_C(1) << code;
        }
        sx_wave_shown_codes[entry] = shown;
    }
    return 1;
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
    if (!sx_last_values || !sx_last_meta || !sx_wave_index() ||
        !sx_wave_prepare_text()) {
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
    size_t count = sx_wave_signal_count;
    if (!sx_vcd_buffer) sx_vcd_buffer = malloc(SX_VCD_ROOM);
    if (!sx_vcd_endings)
        sx_vcd_endings = calloc(count ? count : 1, sizeof(sx_wave_ending));
    if (!sx_vcd_buffer || !sx_vcd_endings) {
        fprintf(stderr, "cannot allocate VCD waveform state\n");
        return 0;
    }
    /* The identifiers the header declares. */
    for (size_t entry = 0; entry < count; ++entry) {
        char text[sizeof(sx_vcd_endings->text) + 1];
        uint32_t field = sx_wave_signal_fields[entry];
        int length = field == UINT32_MAX
                         ? snprintf(text, sizeof text, "v%u\n",
                                    sx_wave_signal_numbers[entry])
                         : snprintf(text, sizeof text, "v%u_%u\n",
                                    sx_wave_signal_numbers[entry], field);
        memcpy(sx_vcd_endings[entry].text, text, (size_t)length);
        sx_vcd_endings[entry].length = (uint8_t)length;
    }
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
    if (!sx_fst_handles) {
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

/* Where the bits a descriptor shows of `signal` start, and how many they
 * are: its value, or its codes in a companion. */
static uint32_t sx_wave_region(uint32_t descriptor, int companion,
                               uint64_t *bits) {
    uint64_t width = sx_wave_signal_widths[descriptor];
    *bits = companion ? width * sx_companion_bits() : width;
    return companion ? sx_wave_signal_companion_fields[descriptor]
                     : sx_wave_signal_fields[descriptor];
}

/* Take over the words `descriptor` shows of `signal`, from its bit 0 on, into
 * `last`. Whether they were others. */
static int sx_wave_take(uint32_t descriptor, uint32_t signal, int companion,
                        const size_t *offsets, uint64_t *last) {
    uint64_t bits;
    uint32_t low = sx_wave_region(descriptor, companion, &bits);
    size_t begin = offsets[descriptor];
    size_t end = offsets[descriptor + 1];
    uint64_t differs = 0;
    for (size_t word = 0; word < end - begin; ++word) {
        uint64_t next = sx_wave_word(signal, low, bits, word);
        differs |= next ^ last[begin + word];
        last[begin + word] = next;
    }
    return differs != 0;
}

/* The `count` bits, 1 to 64, from bit `at` of `words` on. */
static uint64_t sx_wave_bits_at(const uint64_t *words, uint64_t at,
                                unsigned count) {
    unsigned shift = (unsigned)(at % 64u);
    uint64_t value = words[at / 64u] >> shift;
    if (shift + count > 64u) value |= words[at / 64u + 1u] << (64u - shift);
    return count < 64u ? value & ((UINT64_C(1) << count) - 1u) : value;
}

/* Those of `count` elements that have one of `codes`: `value` has the lowest
 * bit of each one's code, the companion the others, from its bit `at` on. */
static uint64_t sx_wave_with_codes(uint64_t codes, uint64_t value,
                                   const uint64_t *meta, uint64_t at,
                                   uint32_t width, unsigned count) {
    uint32_t groups = sx_companion_bits();
    uint64_t planes[6] = {value};
    uint64_t others = 0;
    if (groups > 5) groups = 5;
    for (uint32_t group = 0; group < groups; ++group) {
        planes[group + 1] = sx_wave_bits_at(
            meta, at + sx_companion_bit(width, 0, group), count);
        others |= planes[group + 1];
    }
    if (!others && !(codes & 3u)) return 0;
    uint64_t found = 0;
    for (unsigned code = 0; code < 2u << groups; ++code) {
        if (!(codes >> code & 1u)) continue;
        uint64_t with = ~UINT64_C(0);
        for (uint32_t bit = 0; bit <= groups; ++bit)
            with &= code >> bit & 1u ? planes[bit] : ~planes[bit];
        found |= with;
    }
    return count < 64u ? found & ((UINT64_C(1) << count) - 1u) : found;
}

/* Write a digit for each bit or element of the value `descriptor` shows, the
 * highest first, to the text. */
static void sx_wave_write_digits(uint32_t descriptor) {
    const uint64_t *value = sx_last_values + sx_value_offsets[descriptor];
    const uint64_t *meta = sx_last_meta + sx_meta_offsets[descriptor];
    uint32_t width = sx_wave_signal_widths[descriptor];
    int logic = sx_wave_signal_kinds[descriptor] == SX_WAVE_LOGIC_VECTOR;
    char *text = sx_wave_text;
    for (size_t word = sx_wave_words(width); word-- != 0;) {
        uint64_t at = (uint64_t)word * 64u;
        unsigned count = width - at < 64u ? (unsigned)(width - at) : 64u;
        uint64_t digits = value[word] << (64u - count);
        for (unsigned done = 0; done < count; done += 8, digits <<= 8)
            memcpy(text + done, sx_wave_digits[digits >> 56], 8);
        if (logic) {
            sx_wave_codes shown = sx_wave_shown_codes[descriptor];
            uint64_t other = sx_wave_with_codes(
                shown.unknown | shown.impedance, value[word], meta, at, width, count);
            uint64_t impedance =
                other ? sx_wave_with_codes(shown.impedance, value[word], meta,
                                           at, width, count)
                      : 0;
            for (; other; other &= other - 1u) {
                unsigned element = (unsigned)__builtin_ctzll(other);
                text[count - 1u - element] =
                    impedance >> element & 1u ? 'z' : 'x';
            }
        }
        text += count;
    }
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
        if (initial || time != sx_wave_last_time) {
            char text[32];
            int length = snprintf(text, sizeof text, "#%llu\n",
                                  (unsigned long long)time);
            sx_vcd_put(text, (size_t)length);
        }
        if (initial) sx_vcd_put("$dumpvars\n", 10);
    }
    if (sx_fst) fstWriterEmitTimeChange(sx_fst, time);
    *wrote = 1;
}

/* Write the value `descriptor` now shows to each file that is open. */
static void sx_wave_emit(uint32_t descriptor) {
    uint32_t width = sx_wave_signal_widths[descriptor];
    uint8_t kind = sx_wave_signal_kinds[descriptor];
    uint64_t first = sx_last_values[sx_value_offsets[descriptor]];
    const char *text = sx_wave_text;
    size_t length = width;
    /* What the value starts with in a VCD; nothing for one bit. */
    char mark = 0;
    double real;
    if (kind == SX_WAVE_REAL) {
        mark = 'r';
        memcpy(&real, &first, sizeof real);
        if (sx_vcd)
            length = (size_t)snprintf(sx_wave_text, 32, "%.17g", real);
    } else if (kind == SX_WAVE_ENUM) {
        mark = 's';
        const char *symbol = sx_wave_symbol(descriptor, first);
        if (symbol)
            text = symbol;
        else
            snprintf(sx_wave_text, 32, "%llu", (unsigned long long)first);
        length = strlen(text);
    } else if (kind == SX_WAVE_LOGIC) {
        const char *symbol = sx_wave_symbol(descriptor, first);
        sx_wave_text[0] = symbol && symbol[0] ? symbol[0] : 'x';
        length = 1;
    } else {
        sx_wave_write_digits(descriptor);
        if (width > 1) mark = 'b';
    }
    if (sx_vcd) {
        if (mark) sx_vcd_put(&mark, 1);
        sx_vcd_put(text, length);
        if (mark) sx_vcd_put(" ", 1);
        const sx_wave_ending *ending = &sx_vcd_endings[descriptor];
        sx_vcd_put(ending->text, ending->length);
    }
    if (!sx_fst) return;
    fstHandle handle = sx_fst_handles[descriptor];
    if (kind == SX_WAVE_REAL)
        fstWriterEmitValueChange(sx_fst, handle, &real);
    else if (kind == SX_WAVE_ENUM)
        fstWriterEmitVariableLengthValueChange(sx_fst, handle, text,
                                               (uint32_t)length);
    else
        fstWriterEmitValueChange(sx_fst, handle, text);
}

/* Write what `descriptor` shows, where it differs from what it last showed. */
static void sx_wave_write(uint32_t descriptor, uint64_t time, int initial,
                          int *wrote) {
    if (sx_wave_signal_aliases[descriptor] != descriptor) return;
    uint32_t signal = sx_wave_signal_ids[descriptor];
    uint32_t companion = sx_wave_signal_companions[descriptor];
    sx_wave_inactive = !sx_wave_active(descriptor);
    int changed = !sx_seen[descriptor];
    changed |= sx_wave_take(descriptor, signal, 0, sx_value_offsets,
                            sx_last_values);
    if (companion != UINT32_MAX)
        changed |= sx_wave_take(descriptor, companion, 1, sx_meta_offsets,
                                sx_last_meta);
    if (!changed) return;
    sx_wave_timestamp(time, initial, wrote);
    sx_wave_emit(descriptor);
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
        if (initial && sx_vcd) sx_vcd_put("$end\n", 5);
        sx_wave_started = 1;
        sx_wave_last_time = time;
    }
}
