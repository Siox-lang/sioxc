#include "process.h"
#include "wave.h"

#include <errno.h>
#include <math.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/resource.h>

enum {
    SX_PROCESS_COMPLETED = 0,
    SX_PROCESS_SUSPENDED = 1,
    SX_PROCESS_STOPPED = 2,
    SX_PROCESS_FINISHED = 3,
    SX_PROCESS_SETTLING = 4,
    SX_PROCESS_UNSUPPORTED = 255,
    SX_PROCESS_ABI = 30,
    /* The activation of a group of assignments. */
    SX_GROUP = 5,
    SX_EVENT_WRITE = 0,
    SX_EVENT_RESUME = 1,
    SX_SUSPENSION_NONE = 0,
    SX_SUSPENSION_TIME = 1,
    SX_SUSPENSION_SETTLE = 2,
    SX_SUSPENSION_CONDITION = 3
};

/* An entry is given the block to resume at and, where the processes of the
 * instances of an entity share it, the list of this one's signals. */
typedef uint8_t (*sx_process_entry)(uint32_t resume_block,
                                    const uint32_t *signals);

extern const uint32_t sx_process_abi_version;
extern const uint32_t sx_test_count;
extern const uint32_t sx_test_roots[];
/* What a relative file path in a test is relative to. */
extern const char sx_source_directory[];
extern const uint32_t sx_test_process_offsets[];
extern const uint32_t sx_test_process_ids[];
extern const uint32_t sx_process_count;
extern sx_process_entry const sx_process_entries[];
extern const uint32_t *const sx_process_contexts[];
extern const uint32_t sx_process_roots[];
extern const uint32_t sx_process_initial_blocks[];
extern const uint8_t sx_process_activations[];
/* The processes that groups run from the second moment on. */
extern const uint32_t sx_grouped_count;
extern const uint32_t sx_grouped[];
/* The reactive processes sensitive to each signal, then to each storage. */
extern const uint32_t sx_process_signal_count;
/* The signals, then the storages: what a process can wait for. */
extern const uint32_t sx_process_source_count;
extern const uint32_t sx_process_waiter_offsets[];
extern const uint32_t sx_process_waiters[];
/* Under each of those sources, one place further, the conditions that read it:
 * the process waiting and the block that tests it. First come the conditions
 * to test after any change. */
/* How many awaited conditions the design has, in all the lists. */
extern const uint32_t sx_condition_count;
extern const uint32_t sx_condition_offsets[];
extern const uint32_t sx_condition_processes[];
extern const uint32_t sx_condition_blocks[];
extern const uint32_t sx_source_location_count;
extern const uint32_t sx_source_location_files[];
extern const uint32_t sx_source_location_offsets[];
extern const char *const sx_source_location_texts[];
extern const uint32_t sx_index_site_count;
extern const int64_t sx_index_site_left[];
extern const int64_t sx_index_site_right[];
/* Bit 0: the site checks a value of a ranged type, not an index. Bit 1: it
 * checks a `natural`. */
extern const int64_t sx_index_site_value[];
extern const char *const sx_index_site_locations[];
extern const uint32_t sx_range_site_count;
extern const char *const sx_range_site_locations[];
extern const uint32_t sx_range_signal_count;
extern const char *const sx_range_signal_names[];
extern const int64_t sx_range_signal_left[];
extern const int64_t sx_range_signal_right[];
extern const int64_t sx_range_signal_natural[];
extern const char *const sx_range_signal_locations[];

extern void sx_reset_test(uint32_t root);
/* The signals have the values they start with: also their values before. */
extern void sx_process_start(void);
extern uint8_t sx_process_commit(void);
/* What the last commit changed, by index into the waiters: a signal, or the
 * signal count plus a storage. */
extern uint32_t sx_process_change_count;
extern uint32_t sx_process_changes[];
extern uint32_t sx_index_error(void);
extern int64_t sx_index_value(void);
extern uint32_t sx_range_error(void);
extern uint32_t sx_arith_error(void);
extern uint32_t sx_design_fault(void);
extern uint32_t sx_arith_kind(void);
extern const uint32_t sx_arith_site_count;
extern const char *const sx_arith_site_locations[];
extern int64_t sx_range_value(void);
extern uint32_t sx_range_site(void);
extern uint8_t sx_process_apply_scheduled(uint32_t site, uint32_t offset,
                                          const uint64_t *words,
                                          const uint64_t *masks,
                                          uint32_t word_count);

typedef struct sx_event {
    struct sx_event *next;
    uint64_t due;
    uint64_t sequence;
    uint32_t target;
    uint32_t process;
    uint32_t resume_block;
    uint32_t word_count;
    uint32_t lane_count;
    uint32_t waveform;
    uint32_t offset;
    uint32_t width;
    uint8_t reverse;
    uint8_t timeout; /* the timer of an `await <condition> for <time>` */
    const uint32_t *lane_offsets;
    const uint32_t *lane_widths;
    uint8_t kind;
    /* Primary words, optional companion words, then word_count mask words.
     * The selected offset is owned by this event, never a live selector. */
    uint64_t words[];
} sx_event;

static char *sx_error;
static char sx_error_fallback[] = "cannot allocate runtime error message";
static sx_event *sx_events;
/* Armed `await <condition> for <time>` timers still in `sx_events`. */
static uint32_t sx_armed_timeouts;
static uint64_t sx_now;
static uint64_t sx_sequence;
static int sx_running;
static uint32_t sx_current_process;
static uint8_t sx_suspension_kind;
static uint32_t sx_settle_resume_block;
static uint32_t sx_condition_recheck_block;
static uint32_t sx_warnings;
static char *sx_format;
static size_t sx_format_len;
static size_t sx_format_cap;
/* Where each test starts its random numbers, unless it calls `seed`. */
static const uint64_t sx_random_start = UINT64_C(0x9E3779B97F4A7C15);
static uint64_t sx_random_state = UINT64_C(0x9E3779B97F4A7C15);

/* A runtime-owned string, or (with `elements`) a runtime-sized array of
 * packed values up to 64 bits read by `read<T[]>`. Both are addressed by
 * handle and indexed by the same services. */
typedef struct {
    uint32_t *values;
    size_t length;
    char *utf8;
    size_t byte_length;
    uint64_t *elements;
    size_t element_words;
    size_t capacity; /* elements allocated, for `push` */
    int64_t left;    /* the label of the first element */
    int descending;  /* the labels count down from it */
} sx_runtime_string;

/* The label of the last element; one before `left` in an empty array. */
static int64_t sx_runtime_array_right(const sx_runtime_string *string) {
    int64_t last = (int64_t)string->length - 1;
    return string->descending ? string->left - last : string->left + last;
}

/* Where the element labelled `label` is: past the end for a label the array
 * does not have. */
static uint64_t sx_runtime_array_position(const sx_runtime_string *string,
                                          uint64_t label) {
    return string->descending ? (uint64_t)string->left - label
                              : label - (uint64_t)string->left;
}

static sx_runtime_string *sx_strings;
static size_t sx_string_count;
static size_t sx_string_capacity;

/* The test arguments, `name=value` or `name`. */
static const char *const *sx_arguments;
static int sx_argument_count;

/* How many delta cycles one simulation time may take before the design counts
 * as one that never settles; zero is no limit. The default is NVC's. */
static uint64_t sx_delta_limit = 10000;
static void sx_set_error(const char *format, ...);
/* `value` in decimal, that of a `natural` without a sign. */
static const char *sx_number(char text[24], int64_t value, int natural) {
    snprintf(text, 24, natural ? "%llu" : "%lld", (unsigned long long)value);
    return text;
}
static sx_runtime_string *sx_runtime_string_for(uint64_t handle);
static uint64_t sx_runtime_string_register(char *bytes, uint32_t *values,
                                           size_t length, const char *what);

const char *sx_runtime_error(void) { return sx_error; }
uint64_t sx_runtime_now(void) { return sx_now; }
void sx_runtime_stop_delta(uint64_t limit) { sx_delta_limit = limit; }
void sx_runtime_arguments(const char *const *arguments, int count) {
    sx_arguments = arguments;
    sx_argument_count = count;
}
uint32_t sx_runtime_warning_count(void) { return sx_warnings; }

void sx_runtime_seed(uint64_t seed) { sx_random_state = seed ? seed : 1; }

uint64_t sx_runtime_rand(void) {
    sx_random_state ^= sx_random_state >> 12;
    sx_random_state ^= sx_random_state << 25;
    sx_random_state ^= sx_random_state >> 27;
    return sx_random_state * UINT64_C(0x2545F4914F6CDD1D);
}

uint64_t sx_runtime_randint(uint64_t left, uint64_t right) {
    if (right < left) {
        uint64_t swap = left;
        left = right;
        right = swap;
    }
    uint64_t span = right - left;
    if (span == UINT64_MAX) return left + sx_runtime_rand();
    uint64_t range = span + 1;
    uint64_t threshold = (UINT64_C(0) - range) % range;
    uint64_t draw;
    do {
        draw = sx_runtime_rand();
    } while (draw < threshold);
    return left + draw % range;
}

uint64_t sx_runtime_uniform(void) {
    double value = (double)(sx_runtime_rand() >> 11) /
                   (double)(UINT64_C(1) << 53);
    uint64_t bits;
    memcpy(&bits, &value, sizeof(bits));
    return bits;
}

static void sx_clear_strings(void) {
    for (size_t index = 0; index < sx_string_count; ++index) {
        free(sx_strings[index].values);
        free(sx_strings[index].utf8);
        free(sx_strings[index].elements);
    }
    free(sx_strings);
    sx_strings = 0;
    sx_string_count = 0;
    sx_string_capacity = 0;
}

static int sx_utf8_next(const unsigned char *data, size_t length,
                        size_t *cursor, uint32_t *value) {
    size_t at = *cursor;
    if (at >= length) return 0;
    unsigned b0 = data[at++];
    if (b0 <= 0x7f) *value = b0;
    else if (b0 >= 0xc2 && b0 <= 0xdf && at < length
             && (data[at] & 0xc0) == 0x80) {
        *value = ((b0 & 0x1f) << 6) | (data[at++] & 0x3f);
    } else if (b0 >= 0xe0 && b0 <= 0xef && at + 1 < length
               && (data[at] & 0xc0) == 0x80 && (data[at + 1] & 0xc0) == 0x80
               && !(b0 == 0xe0 && data[at] < 0xa0)
               && !(b0 == 0xed && data[at] >= 0xa0)) {
        *value = ((b0 & 0x0f) << 12) | ((data[at] & 0x3f) << 6)
                 | (data[at + 1] & 0x3f);
        at += 2;
    } else if (b0 >= 0xf0 && b0 <= 0xf4 && at + 2 < length
               && (data[at] & 0xc0) == 0x80 && (data[at + 1] & 0xc0) == 0x80
               && (data[at + 2] & 0xc0) == 0x80
               && !(b0 == 0xf0 && data[at] < 0x90)
               && !(b0 == 0xf4 && data[at] >= 0x90)) {
        *value = ((b0 & 0x07) << 18) | ((data[at] & 0x3f) << 12)
                 | ((data[at + 1] & 0x3f) << 6) | (data[at + 2] & 0x3f);
        at += 3;
    } else return -1;
    *cursor = at;
    return 1;
}

uint64_t sx_runtime_read_utf8(const char *path) {
    if (!path) {
        sx_set_error("read<String>: invalid path");
        return 0;
    }
    FILE *file = fopen(path, "rb");
    if (!file) {
        sx_set_error("read<String>(\"%s\"): cannot open file", path);
        return 0;
    }
    if (fseek(file, 0, SEEK_END) || ftell(file) < 0) {
        fclose(file);
        sx_set_error("read<String>(\"%s\"): cannot determine file length", path);
        return 0;
    }
    long end = ftell(file);
    if (end < 0 || fseek(file, 0, SEEK_SET)) {
        fclose(file);
        sx_set_error("read<String>(\"%s\"): cannot seek file", path);
        return 0;
    }
    size_t length = (size_t)end;
    if (length == SIZE_MAX || length > SIZE_MAX / sizeof(uint32_t)) {
        fclose(file);
        sx_set_error("read<String>(\"%s\"): file is too large", path);
        return 0;
    }
    char *bytes = malloc(length + 1);
    uint32_t *values = calloc(length ? length : 1, sizeof(uint32_t));
    if (!bytes || !values) {
        free(bytes);
        free(values);
        fclose(file);
        sx_set_error("read<String>(\"%s\"): out of memory", path);
        return 0;
    }
    size_t read = fread(bytes, 1, length, file);
    fclose(file);
    if (read != length) {
        free(bytes);
        free(values);
        sx_set_error("read<String>(\"%s\"): short read", path);
        return 0;
    }
    return sx_runtime_string_register(bytes, values, length, path);
}

/* Decode `length` UTF-8 `bytes` (owned, with room for a NUL) into `values`
 * (owned, `length` code points of room) and register the runtime string.
 * `what` names the source in an error. */
static uint64_t sx_runtime_string_register(char *bytes, uint32_t *values,
                                           size_t length, const char *what) {
    bytes[length] = 0;
    size_t cursor = 0, count = 0;
    while (cursor < length) {
        if (sx_utf8_next((const unsigned char *)bytes, length, &cursor,
                         &values[count]) < 0) {
            free(bytes);
            free(values);
            sx_set_error("read<String>(\"%s\"): file is not valid UTF-8", what);
            return 0;
        }
        ++count;
    }
    if (sx_string_count == sx_string_capacity) {
        size_t capacity = sx_string_capacity ? sx_string_capacity * 2 : 4;
        if (capacity < sx_string_capacity
            || capacity > SIZE_MAX / sizeof(sx_runtime_string)) {
            free(bytes);
            free(values);
            sx_set_error("read<String>(\"%s\"): too many runtime strings", what);
            return 0;
        }
        sx_runtime_string *grown = realloc(
            sx_strings, capacity * sizeof(sx_runtime_string));
        if (!grown) {
            free(bytes);
            free(values);
            sx_set_error("read<String>(\"%s\"): out of memory", what);
            return 0;
        }
        sx_strings = grown;
        sx_string_capacity = capacity;
    }
    sx_strings[sx_string_count] = (sx_runtime_string){
        values, count, bytes, length, 0, 0, 0, 0, 0
    };
    return (uint64_t)++sx_string_count;
}

/* A runtime string of `text` (a fixed `Char[N]` assigned to a `string`
 * element or local). */
uint64_t sx_runtime_string_from_utf8(const char *text) {
    return sx_runtime_string_from_bytes(text, text ? strlen(text) : 0);
}

/* A runtime string of `length` bytes of UTF-8 at `text`: an embedded NUL is
 * a character, not the end (#908). */
uint64_t sx_runtime_string_from_bytes(const char *text, uint64_t length) {
    char *bytes = malloc(length + 1);
    uint32_t *values = calloc(length ? length : 1, sizeof(uint32_t));
    if (!bytes || !values) {
        free(bytes);
        free(values);
        sx_set_error("runtime string: out of memory");
        return 0;
    }
    memcpy(bytes, text ? text : "", length);
    return sx_runtime_string_register(bytes, values, length, "<string>");
}

/* Register a runtime array of `count` elements of `words` words each; it
 * owns `elements`. Zero (and `elements` freed) when the table cannot grow. */
static uint64_t sx_runtime_array_add(uint64_t *elements, size_t count,
                                     size_t words) {
    if (sx_string_count == sx_string_capacity) {
        size_t capacity = sx_string_capacity ? sx_string_capacity * 2 : 4;
        sx_runtime_string *grown =
            capacity > SIZE_MAX / sizeof(sx_runtime_string)
                ? 0
                : realloc(sx_strings, capacity * sizeof(sx_runtime_string));
        if (!grown) {
            free(elements);
            return 0;
        }
        sx_strings = grown;
        sx_string_capacity = capacity;
    }
    sx_strings[sx_string_count] =
        (sx_runtime_string){0, count, 0, 0, elements, words, count, 0, 0};
    return (uint64_t)++sx_string_count;
}

/* Handle zero is the empty runtime array: an unset `T[]`, or `[]`. */
static uint64_t sx_empty_word;
static sx_runtime_string sx_empty_array = {0, 0, 0, 0, &sx_empty_word, 1, 0, 0, 0};

static sx_runtime_string *sx_runtime_array_for(uint64_t handle) {
    return handle ? sx_runtime_string_for(handle) : &sx_empty_array;
}

/* `read<T[]>(path)`: the whole file as little-endian elements of
 * `element_bytes` each (1..8); a trailing partial element is an error. */
/* The bits `from` on of the little-endian `bytes`, `width` of them, put in
 * `words` from bit `to` on. */
static void sx_copy_bits(const unsigned char *bytes, uint64_t from, uint64_t *words,
                         uint64_t to, uint64_t width) {
    for (uint64_t bit = 0; bit < width; ++bit) {
        uint64_t at = from + bit;
        uint64_t set = (bytes[at / 8] >> (at % 8)) & 1;
        words[(to + bit) / 64] |= set << ((to + bit) % 64);
    }
}

uint64_t sx_runtime_read_array_fields(const char *path, uint64_t element_bytes,
                                      uint64_t words, const uint32_t *segments,
                                      uint64_t segment_count);

uint64_t sx_runtime_read_array(const char *path, uint64_t element_bytes) {
    return sx_runtime_read_array_fields(path, element_bytes, 0, 0, 0);
}

/* `read<T[]>(path)`: a binary file of elements of `element_bytes` each. An
 * element of `words` words takes its bits as the (from, to, width) triples
 * of `segments` place them, as an array of vectors stores each vector in a
 * field of its own; with none, as they are. */
uint64_t sx_runtime_read_array_fields(const char *path, uint64_t element_bytes,
                                      uint64_t words, const uint32_t *segments,
                                      uint64_t segment_count) {
    if (!path || element_bytes == 0 || element_bytes > (UINT64_C(1) << 20)) {
        sx_set_error("read<T[]>: invalid element size");
        return 0;
    }
    FILE *file = fopen(path, "rb");
    if (!file) {
        sx_set_error("read<T[]>(\"%s\"): cannot open file", path);
        return 0;
    }
    if (fseek(file, 0, SEEK_END) != 0) {
        fclose(file);
        sx_set_error("read<T[]>(\"%s\"): cannot determine file length", path);
        return 0;
    }
    long end = ftell(file);
    if (end < 0 || fseek(file, 0, SEEK_SET) != 0) {
        fclose(file);
        sx_set_error("read<T[]>(\"%s\"): cannot determine file length", path);
        return 0;
    }
    size_t length = (size_t)end;
    if (length % element_bytes != 0) {
        fclose(file);
        sx_set_error("read<T[]>(\"%s\"): %zu bytes is not a whole number of "
                     "%u-byte elements", path, length, (unsigned)element_bytes);
        return 0;
    }
    size_t count = length / element_bytes;
    if (!segments || words == 0) words = (element_bytes + 7) / 8;
    if (words > (UINT64_C(1) << 20)) {
        fclose(file);
        sx_set_error("read<T[]>: invalid element size");
        return 0;
    }
    unsigned char *bytes = malloc(length ? length : 1);
    uint64_t *elements =
        count > SIZE_MAX / sizeof(uint64_t) / words
            ? 0
            : calloc(count ? count * words : 1, sizeof(uint64_t));
    if (!bytes || !elements) {
        free(bytes);
        free(elements);
        fclose(file);
        sx_set_error("read<T[]>(\"%s\"): out of memory", path);
        return 0;
    }
    size_t read = fread(bytes, 1, length, file);
    fclose(file);
    if (read != length) {
        free(bytes);
        free(elements);
        sx_set_error("read<T[]>(\"%s\"): short read", path);
        return 0;
    }
    for (size_t element = 0; element < count; ++element) {
        if (segments) {
            for (uint64_t segment = 0; segment < segment_count; ++segment) {
                const uint32_t *part = segments + 3 * segment;
                sx_copy_bits(bytes + element * element_bytes, part[0],
                             elements + element * words, part[1], part[2]);
            }
            continue;
        }
        for (size_t byte = 0; byte < element_bytes; ++byte) {
            elements[element * words + byte / 8] |=
                (uint64_t)bytes[element * element_bytes + byte] << (8 * (byte % 8));
        }
    }
    free(bytes);
    uint64_t handle = sx_runtime_array_add(elements, count, words);
    if (!handle) sx_set_error("read<T[]>(\"%s\"): out of memory", path);
    return handle;
}

/* `read<Logic[]>(path)`: a text file of a character enum's symbols, one
 * element per symbol, whitespace skipped (as VHDL textio reads a
 * std_logic_vector). An element holds the code the compiler stores its symbol
 * as: `codes` has one for each symbol of `alphabet`. */
uint64_t sx_runtime_read_symbols(const char *path, const char *alphabet,
                                 const uint64_t *codes) {
    if (!path || !alphabet || !codes) {
        sx_set_error("read<T[]>: invalid symbol read");
        return 0;
    }
    FILE *file = fopen(path, "rb");
    if (!file) {
        sx_set_error("read<T[]>(\"%s\"): cannot open file", path);
        return 0;
    }
    size_t count = 0, capacity = 64;
    uint64_t *elements = malloc(capacity * sizeof(uint64_t));
    size_t offset = 0;
    int byte;
    while (elements && (byte = fgetc(file)) != EOF) {
        ++offset;
        if (byte == ' ' || byte == '\t' || byte == '\n' || byte == '\r') continue;
        const char *symbol = byte ? strchr(alphabet, byte) : 0;
        if (!symbol) {
            fclose(file);
            free(elements);
            sx_set_error("read<T[]>(\"%s\"): '%c' at byte %zu is not one of \"%s\"",
                         path, byte, offset, alphabet);
            return 0;
        }
        if (count == capacity) {
            uint64_t *grown = realloc(elements, 2 * capacity * sizeof(uint64_t));
            if (!grown) {
                free(elements);
                elements = 0;
                break;
            }
            elements = grown;
            capacity *= 2;
        }
        elements[count++] = codes[symbol - alphabet];
    }
    fclose(file);
    uint64_t handle = elements ? sx_runtime_array_add(elements, count, 1) : 0;
    if (!handle) sx_set_error("read<T[]>(\"%s\"): out of memory", path);
    else sx_strings[handle - 1].capacity = capacity;
    return handle;
}

/* `ys = xs` for a runtime array: arrays are values, so the target gets its
 * own elements and a later element write to one leaves the other alone.
 * ponytail: a copy is never freed (no handle lifetime yet); copying in a
 * long loop grows memory until arrays get ownership. */
uint64_t sx_runtime_array_copy(uint64_t handle, uint64_t depth) {
    if (!handle) return 0;
    sx_runtime_string *string = sx_runtime_string_for(handle);
    if (!string) return 0;
    if (!string->elements) return handle; /* strings are never written */
    size_t words = string->length * string->element_words;
    uint64_t *elements = malloc(words ? words * sizeof(uint64_t) : 1);
    if (!elements) {
        sx_set_error("runtime array copy: out of memory");
        return 0;
    }
    memcpy(elements, string->elements, words * sizeof(uint64_t));
    /* `integer[][]`: each element is a handle, copied in turn. The table
     * may move while copying, so `string` is not used past here. */
    size_t length = string->length, element_words = string->element_words;
    int64_t left = string->left;
    int descending = string->descending;
    for (size_t element = 0; depth && element < length; ++element)
        elements[element] = sx_runtime_array_copy(elements[element], depth - 1);
    uint64_t copy = sx_runtime_array_add(elements, length, element_words);
    if (!copy) {
        sx_set_error("runtime array copy: out of memory");
        return 0;
    }
    sx_strings[copy - 1].left = left;
    sx_strings[copy - 1].descending = descending;
    return copy;
}

/* One Unicode scalar as UTF-8 at `out`; the bytes written. */
static size_t sx_utf8_put(char *out, uint32_t scalar) {
    if (scalar < 0x80) {
        out[0] = (char)scalar;
        return 1;
    }
    if (scalar < 0x800) {
        out[0] = (char)(0xC0 | scalar >> 6);
        out[1] = (char)(0x80 | (scalar & 0x3F));
        return 2;
    }
    if (scalar < 0x10000) {
        out[0] = (char)(0xE0 | scalar >> 12);
        out[1] = (char)(0x80 | (scalar >> 6 & 0x3F));
        out[2] = (char)(0x80 | (scalar & 0x3F));
        return 3;
    }
    out[0] = (char)(0xF0 | scalar >> 18);
    out[1] = (char)(0x80 | (scalar >> 12 & 0x3F));
    out[2] = (char)(0x80 | (scalar >> 6 & 0x3F));
    out[3] = (char)(0x80 | (scalar & 0x3F));
    return 4;
}

/* The elements at the positions `left` to `right` of `string`, back to front
 * where `left` is the last, as a new one that counts from 0.
 * ponytail: like a copy, a slice is never freed. */
static uint64_t sx_runtime_array_part(const sx_runtime_string *string,
                                      uint64_t left, uint64_t right) {
    size_t count = (size_t)(left > right ? left - right : right - left) + 1;
    if (string->elements) {
        size_t words = string->element_words;
        uint64_t *elements = malloc(count * words * sizeof(uint64_t));
        if (!elements) {
            sx_set_error("runtime array slice: out of memory");
            return 0;
        }
        for (size_t k = 0; k < count; ++k) {
            uint64_t from = left <= right ? left + k : left - k;
            memcpy(elements + k * words, string->elements + from * words,
                   words * sizeof(uint64_t));
        }
        uint64_t made = sx_runtime_array_add(elements, count, words);
        if (!made) sx_set_error("runtime array slice: out of memory");
        return made;
    }
    char *bytes = malloc(count * 4 + 1);
    uint32_t *values = calloc(count, sizeof(uint32_t));
    if (!bytes || !values) {
        free(bytes);
        free(values);
        sx_set_error("runtime string slice: out of memory");
        return 0;
    }
    size_t length = 0;
    for (size_t k = 0; k < count; ++k) {
        uint64_t from = left <= right ? left + k : left - k;
        length += sx_utf8_put(bytes + length, string->values[from]);
    }
    return sx_runtime_string_register(bytes, values, length, "<string>");
}

/* The new array `made`, counting from `left`. */
static uint64_t sx_runtime_array_labelled(uint64_t made, uint64_t left,
                                          int descending) {
    if (made) {
        sx_strings[made - 1].left = (int64_t)left;
        sx_strings[made - 1].descending = descending;
    }
    return made;
}

/* `xs[left..right]` of a runtime string or array, as a new one: inclusive
 * labels, which the slice keeps; a range against the array's own direction
 * reverses it, as a fixed array's slice does. */
uint64_t sx_runtime_array_slice(uint64_t handle, uint64_t left, uint64_t right) {
    sx_runtime_string *string = sx_runtime_array_for(handle);
    if (!string) return 0;
    uint64_t first = sx_runtime_array_position(string, left);
    uint64_t last = sx_runtime_array_position(string, right);
    if (first >= string->length || last >= string->length) {
        sx_set_error("slice %lld..%lld is outside declared range %lld..%lld",
                     (long long)left, (long long)right, (long long)string->left,
                     (long long)sx_runtime_array_right(string));
        return 0;
    }
    return sx_runtime_array_labelled(sx_runtime_array_part(string, first, last),
                                     left, (int64_t)left > (int64_t)right);
}

/* The elements of `handle` with the labels from `left` on, in a new array
 * unless it has those already or `fresh` says that nothing else holds it. */
uint64_t sx_runtime_array_relabel(uint64_t handle, uint64_t left,
                                  uint64_t descending, uint64_t fresh) {
    sx_runtime_string *string = handle ? sx_runtime_array_for(handle) : 0;
    if (!string || !string->length) return handle;
    if (string->left == (int64_t)left && string->descending == (int)descending)
        return handle;
    if (!fresh) handle = sx_runtime_array_part(string, 0, string->length - 1);
    return sx_runtime_array_labelled(handle, left, (int)descending);
}

/* `width` bits (1..64) of `words` from bit `offset` on. */
static uint64_t sx_bits_at(const uint64_t *words, uint64_t offset, uint64_t width) {
    const uint64_t *word = words + offset / 64;
    unsigned shift = (unsigned)(offset % 64), spare = (unsigned)(64 - width);
    uint64_t value = word[0] >> shift;
    if (shift + width > 64) value |= word[1] << (64 - shift);
    return value << spare >> spare;
}

/* What `map`, of `length` numbers, says of each element of the array `handle`
 * (`ProcessHostValueOp::ArrayWalk`). Zero after a failure. */
static int sx_runtime_elements_walk(uint64_t handle, const uint64_t *map, uint64_t length) {
    sx_runtime_string *string = handle ? sx_runtime_array_for(handle) : 0;
    if (!string || !string->elements) return !handle || string;
    /* A copy may move the table of arrays, not the elements. */
    uint64_t *elements = string->elements;
    size_t count = string->length, element_words = string->element_words;
    for (size_t element = 0; element < count; ++element) {
        uint64_t *words = elements + element * element_words;
        const uint64_t *part = map, *next;
        for (; part < map + length; part = next) {
            uint64_t kind = part[0], offset = part[1], width = part[2];
            const uint64_t *tag = part + 4, *rest = tag + 3 * part[3];
            next = rest + 3 + rest[2];
            while (tag < rest && sx_bits_at(words, tag[0], tag[1]) == tag[2]) tag += 3;
            if (tag < rest) continue;
            uint64_t value = sx_bits_at(words, offset, width);
            if (kind == 0 || kind == 3) {
                int64_t low = (int64_t)rest[0], high = (int64_t)rest[1];
                /* A range below zero is of a signed field. */
                unsigned spare = (unsigned)(64 - width);
                int64_t number = low < 0 ? (int64_t)(value << spare) >> spare
                                         : (int64_t)value;
                if (number < low || number > high) {
                    char text[24];
                    sx_set_error("value %s is outside declared range %lld..%lld",
                                 sx_number(text, number, kind == 3), (long long)low,
                                 (long long)high);
                    return 0;
                }
                continue;
            }
            if (kind == 2 && value) {
                value = sx_runtime_array_copy(value, 0);
                if (!value) return 0;
                unsigned shift = (unsigned)(offset % 64);
                uint64_t *word = words + offset / 64;
                word[0] = shift ? (word[0] & ~(UINT64_MAX << shift)) | value << shift : value;
                if (shift)
                    word[1] = (word[1] & (UINT64_MAX << shift)) | value >> (64 - shift);
            }
            if (rest[2] && !sx_runtime_elements_walk(value, rest + 3, rest[2])) return 0;
        }
    }
    return 1;
}

uint64_t sx_runtime_array_walk(uint64_t handle, const uint64_t *map, uint64_t length) {
    sx_runtime_elements_walk(handle, map, length);
    return handle;
}

/* A runtime array from a fixed array's packed bits: `count` elements of
 * `width` bits each, element 0 in the lowest bits. */
uint64_t sx_runtime_array_from(const uint64_t *words, uint64_t count,
                               uint64_t width) {
    size_t element_words = width ? (size_t)((width + 63) / 64) : 1;
    if (count > SIZE_MAX / sizeof(uint64_t) / element_words) {
        sx_set_error("runtime array: out of memory");
        return 0;
    }
    uint64_t *elements =
        calloc(count ? (size_t)count * element_words : 1, sizeof(uint64_t));
    if (!elements) {
        sx_set_error("runtime array: out of memory");
        return 0;
    }
    for (uint64_t element = 0; element < count; ++element)
        for (uint64_t bit = 0; bit < width; ++bit) {
            uint64_t at = element * width + bit;
            if (words[at / 64] >> (at % 64) & 1)
                elements[element * element_words + bit / 64] |= UINT64_C(1) << (bit % 64);
        }
    uint64_t handle = sx_runtime_array_add(elements, (size_t)count, element_words);
    if (!handle) sx_set_error("runtime array: out of memory");
    return handle;
}

const char *sx_runtime_string_utf8(uint64_t handle);

/* Text being built by `sx_runtime_array_text`. */
typedef struct {
    char *bytes;
    size_t length, capacity;
} sx_text;

static void sx_text_append(sx_text *text, const char *piece, size_t length) {
    if (text->length + length + 1 > text->capacity) {
        size_t capacity = text->capacity ? text->capacity * 2 : 32;
        while (capacity < text->length + length + 1) capacity *= 2;
        char *grown = realloc(text->bytes, capacity);
        if (!grown) return;
        text->bytes = grown;
        text->capacity = capacity;
    }
    memcpy(text->bytes + text->length, piece, length);
    text->length += length;
    text->bytes[text->length] = 0;
}

static void sx_text_utf8(sx_text *text, uint32_t code) {
    char encoded[4];
    size_t length;
    if (code < 0x80) {
        encoded[0] = (char)code;
        length = 1;
    } else if (code < 0x800) {
        encoded[0] = (char)(0xC0 | code >> 6);
        encoded[1] = (char)(0x80 | (code & 0x3F));
        length = 2;
    } else if (code < 0x10000) {
        encoded[0] = (char)(0xE0 | code >> 12);
        encoded[1] = (char)(0x80 | (code >> 6 & 0x3F));
        encoded[2] = (char)(0x80 | (code & 0x3F));
        length = 3;
    } else {
        encoded[0] = (char)(0xF0 | code >> 18);
        encoded[1] = (char)(0x80 | (code >> 12 & 0x3F));
        encoded[2] = (char)(0x80 | (code >> 6 & 0x3F));
        encoded[3] = (char)(0x80 | (code & 0x3F));
        length = 4;
    }
    sx_text_append(text, encoded, length);
}

/* `print!("{}", v)` of a runtime array: `[a, b]` as a runtime string. Each
 * element is one word read as `kind`: 0 a signed number of `width` bits, 1
 * an unsigned one, 2 a `real`, 3 a `Char`, 4 a runtime string, 5 a `Bool`.
 * `debug` quotes text, as `{:?}` does. */
uint64_t sx_runtime_array_text(uint64_t handle, uint32_t kind, uint32_t width,
                               uint32_t debug) {
    sx_text text = {0, 0, 0};
    sx_text_append(&text, "[", 1);
    sx_runtime_string *array = handle ? sx_runtime_array_for(handle) : 0;
    size_t length = array && array->elements ? array->length : 0;
    for (size_t index = 0; index < length; ++index) {
        uint64_t word = array->elements[index * array->element_words];
        char number[64];
        if (index) sx_text_append(&text, ", ", 2);
        switch (kind) {
        case 0: {
            int64_t value = (int64_t)word;
            if (width > 0 && width < 64) {
                uint64_t sign = UINT64_C(1) << (width - 1);
                word &= (sign << 1) - 1;
                value = (int64_t)((word ^ sign) - sign);
            }
            int n = snprintf(number, sizeof number, "%lld", (long long)value);
            sx_text_append(&text, number, (size_t)n);
            break;
        }
        case 2: {
            double value;
            memcpy(&value, &word, sizeof value);
            int n = snprintf(number, sizeof number, "%g", value);
            sx_text_append(&text, number, (size_t)n);
            break;
        }
        case 3:
            if (debug) sx_text_append(&text, "'", 1);
            sx_text_utf8(&text, (uint32_t)word);
            if (debug) sx_text_append(&text, "'", 1);
            break;
        case 4: {
            const char *element = sx_runtime_string_utf8(word);
            if (debug) sx_text_append(&text, "\"", 1);
            sx_text_append(&text, element ? element : "", element ? strlen(element) : 0);
            if (debug) sx_text_append(&text, "\"", 1);
            break;
        }
        case 5:
            sx_text_append(&text, word ? "true" : "false", word ? 4 : 5);
            break;
        default: {
            if (width > 0 && width < 64) word &= (UINT64_C(1) << width) - 1;
            int n = snprintf(number, sizeof number, "%llu", (unsigned long long)word);
            sx_text_append(&text, number, (size_t)n);
        }
        }
    }
    sx_text_append(&text, "]", 1);
    uint64_t result = sx_runtime_string_from_utf8(text.bytes ? text.bytes : "[]");
    free(text.bytes);
    return result;
}

/* `xs[index] = value`: the element's `count` words, zero-extended. */
void sx_runtime_array_store(uint64_t handle, uint64_t index,
                            const uint64_t *words, uint32_t count) {
    sx_runtime_string *string = sx_runtime_array_for(handle);
    if (!string) return;
    if (!string->elements) {
        sx_set_error("a runtime string is not writable");
        return;
    }
    uint64_t label = index;
    index = sx_runtime_array_position(string, label);
    if (index >= string->length) {
        sx_set_error("index %lld is outside declared range %lld..%lld",
                     (long long)label, (long long)string->left,
                     (long long)sx_runtime_array_right(string));
        return;
    }
    uint64_t *element = string->elements + index * string->element_words;
    size_t copy = count < string->element_words ? count : string->element_words;
    memset(element, 0, string->element_words * sizeof(uint64_t));
    memcpy(element, words, copy * sizeof(uint64_t));
}

/* Room for `count` elements, doubling the allocation as a Rust `Vec` does. */
static int sx_runtime_array_reserve(sx_runtime_string *string, uint64_t count) {
    if (count <= string->capacity) return 1;
    uint64_t capacity = string->capacity ? string->capacity * 2 : 4;
    if (capacity < count) capacity = count;
    uint64_t *grown =
        capacity > SIZE_MAX / sizeof(uint64_t) / string->element_words
            ? 0
            : realloc(string->elements,
                      capacity * string->element_words * sizeof(uint64_t));
    if (!grown) {
        sx_set_error("runtime array: out of memory");
        return 0;
    }
    string->elements = grown;
    string->capacity = capacity;
    return 1;
}

/* `core::intrinsics::array_push`: append one element of `count` words. Returns
 * the handle, a new one for the empty array. */
uint64_t sx_runtime_array_push(uint64_t handle, const uint64_t *words,
                               uint32_t count) {
    if (!handle) {
        uint64_t *elements = malloc((count ? count : 1) * sizeof(uint64_t));
        if (!elements) {
            sx_set_error("push: out of memory");
            return 0;
        }
        memcpy(elements, words, (size_t)count * sizeof(uint64_t));
        uint64_t created = sx_runtime_array_add(elements, 1, count ? count : 1);
        if (!created) sx_set_error("push: out of memory");
        return created;
    }
    sx_runtime_string *string = sx_runtime_string_for(handle);
    if (!string) return handle;
    if (!string->elements) {
        sx_set_error("a runtime string is not writable");
        return handle;
    }
    if (!sx_runtime_array_reserve(string, string->length + 1)) return handle;
    uint64_t *element =
        string->elements + string->length * string->element_words;
    size_t copy = count < string->element_words ? count : string->element_words;
    memset(element, 0, string->element_words * sizeof(uint64_t));
    memcpy(element, words, copy * sizeof(uint64_t));
    ++string->length;
    return handle;
}

/* `core::intrinsics::array_resize`: keep the first `length` elements, of
 * `words` words each; those added are zero. Returns the handle, a new one for
 * the empty array. */
uint64_t sx_runtime_array_resize(uint64_t handle, uint64_t length,
                                 uint64_t words) {
    if ((int64_t)length < 0) {
        sx_set_error("a runtime array cannot have %lld elements", (long long)length);
        return handle;
    }
    if (!handle) {
        if (!length) return 0;
        uint64_t *elements = calloc(length, words * sizeof(uint64_t));
        uint64_t created = elements ? sx_runtime_array_add(elements, length, words) : 0;
        if (!created) sx_set_error("runtime array: out of memory");
        return created;
    }
    sx_runtime_string *string = sx_runtime_string_for(handle);
    if (!string) return handle;
    /* A string is never written: a shorter one is a new one. */
    if (!string->elements)
        return !length || length == string->length
                   ? (length ? handle : 0)
                   : sx_runtime_array_part(string, 0, length - 1);
    if (length > string->length) {
        if (!sx_runtime_array_reserve(string, length)) return handle;
        memset(string->elements + string->length * string->element_words, 0,
               (length - string->length) * string->element_words * sizeof(uint64_t));
    }
    string->length = length;
    return handle;
}

uint8_t sx_runtime_read_utf8_fixed(const char *path, uint64_t *words,
                                   uint32_t word_count,
                                   uint32_t character_capacity) {
    if (!words || (uint64_t)word_count * sizeof(uint64_t) <
                      (uint64_t)character_capacity * sizeof(uint32_t)) {
        sx_set_error("read<Char[N]>: invalid fixed-text destination");
        return 0;
    }
    uint64_t handle = sx_runtime_read_utf8(path);
    if (!handle) return 0;
    sx_runtime_string *string = sx_runtime_string_for(handle);
    if (!string) return 0;
    if (string->length > character_capacity) {
        sx_set_error(
            "read(\"%s\"): %llu characters do not fit [Char; %u]",
            path ? path : "", (unsigned long long)string->length,
            (unsigned)character_capacity);
        return 0;
    }
    memset(words, 0, (size_t)word_count * sizeof(uint64_t));
    for (size_t index = 0; index < string->length; ++index) {
        uint64_t bit_offset = (uint64_t)index * 32;
        words[bit_offset / 64] |=
            (uint64_t)string->values[index] << (bit_offset % 64);
    }
    return 1;
}

uint8_t sx_runtime_read_binary(const char *path, uint64_t *words,
                               uint32_t word_count, uint32_t byte_capacity) {
    if (!path || !words || !word_count) {
        sx_set_error("read: invalid binary destination");
        return 0;
    }
    if ((uint64_t)word_count * sizeof(uint64_t) < byte_capacity) {
        sx_set_error("read: invalid binary destination capacity");
        return 0;
    }
    FILE *file = fopen(path, "rb");
    if (!file) {
        sx_set_error("read(\"%s\"): cannot open file", path);
        return 0;
    }
    if (fseek(file, 0, SEEK_END) || ftell(file) < 0) {
        fclose(file);
        sx_set_error("read(\"%s\"): cannot determine file length", path);
        return 0;
    }
    long end = ftell(file);
    if (end < 0 || fseek(file, 0, SEEK_SET)) {
        fclose(file);
        sx_set_error("read(\"%s\"): cannot seek file", path);
        return 0;
    }
    if ((uint64_t)end > byte_capacity) {
        fclose(file);
        sx_set_error("read(\"%s\"): %llu bytes do not fit in %u bytes", path,
                     (unsigned long long)end, (unsigned)byte_capacity);
        return 0;
    }
    memset(words, 0, (size_t)word_count * sizeof(uint64_t));
    size_t length = (size_t)end;
    unsigned char bytes[4096];
    size_t offset = 0;
    while (offset < length) {
        size_t remaining = length - offset;
        size_t count = remaining < sizeof(bytes) ? remaining : sizeof(bytes);
        size_t read = fread(bytes, 1, count, file);
        if (read != count) {
            fclose(file);
            sx_set_error("read(\"%s\"): short read", path);
            return 0;
        }
        for (size_t index = 0; index < count; ++index) {
            size_t destination = offset + index;
            words[destination / 8] |=
                (uint64_t)bytes[index] << ((destination % 8) * 8);
        }
        offset += count;
    }
    fclose(file);
    return 1;
}

/* A path computed when the test runs, resolved as a literal one is at
 * compile time: relative to the source's directory, absolute unchanged. The
 * result stays valid until the next call. */
static int sx_fail(const char *message);

const char *sx_runtime_source_path(const char *directory, const char *path) {
    static char *joined;
    if (!path || path[0] == '/' || !directory || !directory[0]) return path;
    size_t directory_length = strlen(directory);
    size_t path_length = strlen(path);
    char *grown = realloc(joined, directory_length + path_length + 2);
    if (!grown) {
        sx_fail("cannot allocate a file path");
        return path;
    }
    joined = grown;
    memcpy(joined, directory, directory_length);
    size_t cursor = directory_length;
    if (joined[cursor - 1] != '/') joined[cursor++] = '/';
    memcpy(joined + cursor, path, path_length + 1);
    return joined;
}

uint64_t sx_runtime_file_exists(const char *path) {
    if (!path) return 0;
    FILE *file = fopen(path, "rb");
    if (!file) return 0;
    fclose(file);
    return 1;
}

static sx_runtime_string *sx_runtime_string_for(uint64_t handle) {
    if (!handle || handle > sx_string_count) {
        sx_set_error("invalid runtime string handle");
        return 0;
    }
    return &sx_strings[handle - 1];
}

void sx_runtime_debug_string(uint32_t root, uint64_t handle, uint64_t *length,
                             const uint32_t **data, uint64_t *byte_length,
                             const char **utf8) {
    *length = 0;
    *data = 0;
    *byte_length = 0;
    *utf8 = 0;
    /* Do not use string_for: inspection must not raise a simulation error,
     * including before initialization and between tests. No allocation. */
    if (sx_current_process >= sx_process_count
        || sx_process_roots[sx_current_process] != root
        || !handle || handle > sx_string_count) return;
    const sx_runtime_string *string = &sx_strings[handle - 1];
    /* A runtime array has no code points to show; it reads as empty here. */
    if (string->elements) return;
    *length = (uint64_t)string->length;
    *data = string->values;
    *byte_length = (uint64_t)string->byte_length;
    *utf8 = string->utf8;
}

/* A runtime string's UTF-8 text, for a file path read from a fixture. */
const char *sx_runtime_string_utf8(uint64_t handle) {
    if (!handle) return ""; /* an unset `string` */
    sx_runtime_string *string = sx_runtime_string_for(handle);
    return string && string->utf8 ? string->utf8 : "";
}

/* A bound of the array's labels: its left (0), right (1), low (2) or high (3)
 * one, or whether they count up (4). */
uint64_t sx_runtime_array_bound(uint64_t handle, uint64_t which) {
    sx_runtime_string *string = sx_runtime_array_for(handle);
    if (!string) return 0;
    if (which == 4) return !string->descending;
    int right = which == 1 || which == (string->descending ? 2 : 3);
    return (uint64_t)(right ? sx_runtime_array_right(string) : string->left);
}

uint64_t sx_runtime_string_length(uint64_t handle) {
    sx_runtime_string *string = sx_runtime_array_for(handle);
    return string ? (uint64_t)string->length : 0;
}

/* The element at a position, whatever its label: a loop over the array. */
uint64_t sx_runtime_string_index(uint64_t handle, uint64_t index) {
    sx_runtime_string *string = sx_runtime_array_for(handle);
    if (!string) return 0;
    if (index >= string->length) {
        sx_set_error("runtime string index %lld is out of bounds for length %llu",
                     (long long)index,
                     (unsigned long long)string->length);
        return 0;
    }
    return string->elements ? string->elements[index * string->element_words]
                            : string->values[index];
}

uint64_t sx_runtime_string_equals_utf8(uint64_t handle, const char *text,
                                       uint64_t length) {
    if (!handle) return length == 0; /* an unset `String` is empty */
    sx_runtime_string *string = sx_runtime_string_for(handle);
    if (!string || !text) return 0;
    return length == string->byte_length
        && memcmp(string->utf8, text, (size_t)length) == 0;
}

uint64_t sx_runtime_string_equals(uint64_t left, uint64_t right) {
    /* An unset `String` (handle zero) is empty. */
    sx_runtime_string *a = left ? sx_runtime_string_for(left) : 0;
    sx_runtime_string *b = right ? sx_runtime_string_for(right) : 0;
    uint64_t a_length = a ? a->byte_length : 0;
    uint64_t b_length = b ? b->byte_length : 0;
    return a_length == b_length
        && (a_length == 0 || memcmp(a->utf8, b->utf8, (size_t)a_length) == 0);
}

static void sx_clear_error(void) {
    if (sx_error != sx_error_fallback) free(sx_error);
    sx_error = 0;
}

static void sx_set_error(const char *format, ...) {
    if (sx_error) return;
    va_list arguments;
    va_start(arguments, format);
    va_list measured;
    va_copy(measured, arguments);
    int length = vsnprintf(0, 0, format, measured);
    va_end(measured);
    if (length >= 0) {
        sx_error = malloc((size_t)length + 1);
        if (sx_error)
            vsnprintf(sx_error, (size_t)length + 1, format, arguments);
    }
    va_end(arguments);
    if (!sx_error) sx_error = sx_error_fallback;
}

static void sx_append_error_location(const char *location) {
    if (!location || !*location || !sx_error || sx_error == sx_error_fallback)
        return;
    size_t message_length = strlen(sx_error);
    size_t location_length = strlen(location);
    static const char prefix[] = "\n  --> ";
    if (message_length > SIZE_MAX - sizeof(prefix) - location_length) return;
    size_t length = message_length + sizeof(prefix) - 1 + location_length + 1;
    char *grown = realloc(sx_error, length);
    if (!grown) return;
    sx_error = grown;
    memcpy(sx_error + message_length, prefix, sizeof(prefix) - 1);
    memcpy(sx_error + message_length + sizeof(prefix) - 1, location,
           location_length + 1);
}

static int sx_fail(const char *message) {
    sx_set_error("%s", message);
    return 1;
}

static int sx_format_reserve(size_t extra) {
    if (extra > SIZE_MAX - sx_format_len - 1) {
        sx_fail("runtime message is too large");
        return 0;
    }
    size_t needed = sx_format_len + extra + 1;
    if (needed <= sx_format_cap) return 1;
    size_t capacity = sx_format_cap ? sx_format_cap : 64;
    while (capacity < needed) {
        if (capacity > SIZE_MAX / 2) {
            capacity = needed;
            break;
        }
        capacity *= 2;
    }
    char *grown = realloc(sx_format, capacity);
    if (!grown) {
        sx_fail("cannot allocate runtime message");
        return 0;
    }
    sx_format = grown;
    sx_format_cap = capacity;
    return 1;
}

/* The notation the next number is written in (`{:.3e}`, `{:#x}`), set by
 * sx_runtime_format_notation and reset once a number consumes it. */
enum {
    SX_FORM_DISPLAY = 0,
    SX_FORM_LOWER_EXP = 1,
    SX_FORM_UPPER_EXP = 2,
    SX_FORM_LOWER_HEX = 3,
    SX_FORM_UPPER_HEX = 4,
    SX_FORM_BINARY = 5,
    SX_FORM_OCTAL = 6,
};
/* `+`, `#`, and `?`: a Debug real keeps its point (`2.0`). */
enum { SX_NOTATION_PLUS = 1u, SX_NOTATION_ALTERNATE = 2u, SX_NOTATION_DEBUG = 4u };
static uint32_t sx_notation_form;
static int32_t sx_notation_precision = -1;
static uint32_t sx_notation_flags;

/* The next number was written by its elements already. */
static uint8_t sx_format_elements_written;

static void sx_notation_reset(void) {
    sx_format_elements_written = 0;
    sx_notation_form = SX_FORM_DISPLAY;
    sx_notation_precision = -1;
    sx_notation_flags = 0;
}

/* Padded regions: each `{:width}` placeholder's whole output, measured and
 * padded when it closes. Deeper nesting than this is written unpadded. */
#define SX_FORMAT_FRAMES 32u
static struct {
    size_t start;
    uint32_t fill;
    uint32_t align;
    uint32_t width;
    uint32_t zero;
} sx_format_frames[SX_FORMAT_FRAMES];
static uint32_t sx_format_depth;

void sx_runtime_format_begin(void) {
    sx_format_len = 0;
    sx_format_depth = 0;
    sx_notation_reset();
    if (sx_format_reserve(0)) sx_format[0] = 0;
}

void sx_runtime_format_text(const char *text) {
    if (text) sx_runtime_format_bytes(text, strlen(text));
}

/* Append `length` bytes, NULs included (#908). */
void sx_runtime_format_bytes(const char *text, uint64_t length) {
    if (!text || sx_error) return;
    if (!sx_format_reserve(length)) return;
    memcpy(sx_format + sx_format_len, text, length);
    sx_format_len += length;
    sx_format[sx_format_len] = 0;
}

/* The bytes formatted so far, for a string made of them. */
uint64_t sx_runtime_format_length(void) { return sx_format_len; }

/* A runtime string's text, all its bytes. */
void sx_runtime_format_string(uint64_t handle) {
    sx_runtime_string *string = handle ? sx_runtime_string_for(handle) : 0;
    if (string && string->utf8) sx_runtime_format_bytes(string->utf8, string->byte_length);
}

void sx_runtime_format_notation(uint32_t form, int32_t precision, uint32_t flags) {
    sx_notation_form = form;
    sx_notation_precision = precision;
    sx_notation_flags = flags;
}

void sx_runtime_format_open(uint32_t fill, uint32_t align, uint32_t width,
                            uint32_t zero) {
    if (sx_format_depth < SX_FORMAT_FRAMES) {
        sx_format_frames[sx_format_depth].start = sx_format_len;
        sx_format_frames[sx_format_depth].fill = fill;
        sx_format_frames[sx_format_depth].align = align;
        sx_format_frames[sx_format_depth].width = width;
        sx_format_frames[sx_format_depth].zero = zero;
    }
    ++sx_format_depth;
}

/* Insert `count` copies of the UTF-8 encoding of `fill` at `at`. */
static void sx_format_insert(size_t at, uint32_t fill, size_t count) {
    char encoded[5] = {0};
    size_t size;
    if (fill <= 0x7fu) {
        encoded[0] = (char)fill;
        size = 1;
    } else if (fill <= 0x7ffu) {
        encoded[0] = (char)(0xc0u | (fill >> 6u));
        encoded[1] = (char)(0x80u | (fill & 0x3fu));
        size = 2;
    } else if (fill <= 0xffffu) {
        encoded[0] = (char)(0xe0u | (fill >> 12u));
        encoded[1] = (char)(0x80u | ((fill >> 6u) & 0x3fu));
        encoded[2] = (char)(0x80u | (fill & 0x3fu));
        size = 3;
    } else {
        encoded[0] = (char)(0xf0u | (fill >> 18u));
        encoded[1] = (char)(0x80u | ((fill >> 12u) & 0x3fu));
        encoded[2] = (char)(0x80u | ((fill >> 6u) & 0x3fu));
        encoded[3] = (char)(0x80u | (fill & 0x3fu));
        size = 4;
    }
    if (!count || count > SIZE_MAX / size || !sx_format_reserve(count * size)) return;
    memmove(sx_format + at + count * size, sx_format + at, sx_format_len - at + 1);
    for (size_t index = 0; index < count; ++index)
        memcpy(sx_format + at + index * size, encoded, size);
    sx_format_len += count * size;
}

void sx_runtime_format_close(void) {
    if (!sx_format_depth) return;
    uint32_t depth = --sx_format_depth;
    if (depth >= SX_FORMAT_FRAMES || sx_error) return;
    size_t start = sx_format_frames[depth].start;
    size_t characters = 0;
    for (size_t at = start; at < sx_format_len; ++at)
        characters += ((unsigned char)sx_format[at] & 0xc0u) != 0x80u;
    uint32_t width = sx_format_frames[depth].width;
    if (characters >= width) return;
    size_t pad = width - characters;
    if (sx_format_frames[depth].zero) {
        /* Zeros go after the sign and any radix prefix: -0042, 0x002a. */
        size_t at = start;
        if (at < sx_format_len && (sx_format[at] == '-' || sx_format[at] == '+')) ++at;
        /* NaN and inf are no digits: spaces, right-aligned, as in Rust (#909). */
        if (at < sx_format_len && (sx_format[at] == 'N' || sx_format[at] == 'i')) {
            sx_format_insert(start, ' ', pad);
            return;
        }
        if (at + 1 < sx_format_len && sx_format[at] == '0' &&
            (sx_format[at + 1] == 'x' || sx_format[at + 1] == 'b' ||
             sx_format[at + 1] == 'o'))
            at += 2;
        sx_format_insert(at, '0', pad);
        return;
    }
    uint32_t fill = sx_format_frames[depth].fill;
    switch (sx_format_frames[depth].align) {
    case 0: /* left */
        sx_format_insert(sx_format_len, fill, pad);
        break;
    case 1: /* center: the odd character goes right, as in Rust */
        sx_format_insert(sx_format_len, fill, pad - pad / 2u);
        sx_format_insert(start, fill, pad / 2u);
        break;
    default: /* right */
        sx_format_insert(start, fill, pad);
        break;
    }
}

/* Append `length` decimal digits (most significant first) in scientific
 * form, Rust's `1.2345e4`: `precision` digits after the point (rounded half
 * up), or as many as the value has when negative. */
static void sx_format_scientific(const char *digits, size_t length, int negative,
                                 int32_t precision, int upper) {
    char *mantissa = malloc(length + 2u);
    if (!mantissa) {
        sx_fail("cannot allocate runtime scientific value");
        return;
    }
    memcpy(mantissa, digits, length);
    size_t exponent = length - 1u;
    size_t keep = length;
    if (precision >= 0 && (size_t)precision + 1u < length) {
        keep = (size_t)precision + 1u;
        if (mantissa[keep] >= '5') {
            size_t at = keep;
            while (at > 0) {
                if (mantissa[at - 1] != '9') {
                    ++mantissa[at - 1];
                    break;
                }
                mantissa[at - 1] = '0';
                --at;
            }
            if (at == 0) {
                /* 9.99 rounded up: one more digit before the point. */
                memmove(mantissa + 1, mantissa, keep);
                mantissa[0] = '1';
                ++exponent;
            }
        }
    } else if (precision < 0) {
        while (keep > 1 && mantissa[keep - 1] == '0') --keep;
    }
    size_t after = precision >= 0 ? (size_t)precision : keep - 1u;
    char exponent_text[32];
    snprintf(exponent_text, sizeof exponent_text, "%c%zu", upper ? 'E' : 'e', exponent);
    size_t total = (size_t)negative + 1u + (after ? after + 1u : 0u) + strlen(exponent_text);
    if (!sx_format_reserve(total)) {
        free(mantissa);
        return;
    }
    if (negative) sx_format[sx_format_len++] = '-';
    sx_format[sx_format_len++] = mantissa[0];
    if (after) {
        sx_format[sx_format_len++] = '.';
        for (size_t index = 1; index <= after; ++index)
            sx_format[sx_format_len++] = index < keep ? mantissa[index] : '0';
    }
    sx_format[sx_format_len] = 0;
    sx_runtime_format_text(exponent_text);
    free(mantissa);
}

/* The code of `element`: its lowest bit in `value`, the others in `rest`. */
static uint32_t sx_element_code(const uint64_t *value, const uint64_t *rest,
                                uint32_t width, uint32_t groups, uint32_t element) {
    uint32_t code = (uint32_t)(value[element / 64u] >> (element % 64u)) & 1u;
    for (uint32_t group = 0; group < groups; ++group) {
        uint64_t bit = (uint64_t)group * width + element;
        code |= ((uint32_t)(rest[bit / 64u] >> (bit % 64u)) & 1u) << (group + 1u);
    }
    return code;
}

void sx_runtime_format_elements(const uint64_t *value, const uint64_t *rest,
                                uint32_t width, uint32_t groups, const char *symbols,
                                uint64_t unknown, uint64_t impedance) {
    uint8_t plain = 1;
    for (uint64_t bit = 0; bit < (uint64_t)groups * width && plain; bit += 64u)
        plain = rest[bit / 64u] == 0;
    if (plain || sx_error) return;
    uint32_t bits = 1;
    const char *prefix = "";
    if (sx_notation_form == SX_FORM_BINARY) prefix = "0b";
    if (sx_notation_form == SX_FORM_OCTAL) bits = 3, prefix = "0o";
    if (sx_notation_form == SX_FORM_LOWER_HEX || sx_notation_form == SX_FORM_UPPER_HEX)
        bits = 4, prefix = "0x";
    uint8_t known = 1;
    for (uint32_t element = 0; element < width && known; ++element)
        known = !((unknown >> sx_element_code(value, rest, width, groups, element)) & 1u);
    /* A weak level is a number; only `{:b}` shows which level it is. */
    if (known && sx_notation_form != SX_FORM_BINARY) return;
    if (*prefix == 0 && sx_format_depth && sx_format_depth <= SX_FORMAT_FRAMES &&
        sx_format_frames[sx_format_depth - 1u].zero) {
        /* No number to put zeros before: spaces, as NaN has. */
        sx_format_frames[sx_format_depth - 1u].zero = 0;
        sx_format_frames[sx_format_depth - 1u].fill = ' ';
        sx_format_frames[sx_format_depth - 1u].align = 2;
    }
    if (sx_notation_flags & SX_NOTATION_ALTERNATE) sx_runtime_format_text(prefix);
    const char *digits =
        sx_notation_form == SX_FORM_UPPER_HEX ? "0123456789ABCDEF" : "0123456789abcdef";
    /* As VHDL's to_hstring: a digit is Z when all of its elements are, and X
     * when any other is unknown. */
    for (uint32_t digit = (width - 1u) / bits + 1u; digit-- > 0;) {
        uint32_t number = 0, open = 0, lost = 0, count = 0, code = 0;
        for (uint32_t at = 0; at < bits && digit * bits + at < width; ++at, ++count) {
            code = sx_element_code(value, rest, width, groups, digit * bits + at);
            number |= (code & 1u) << at;
            open += (uint32_t)(impedance >> code) & 1u;
            lost += (uint32_t)(unknown >> code) & 1u;
        }
        char text = digits[number];
        if (bits == 1u)
            text = symbols[code];
        else if (open == count)
            text = 'Z';
        else if (lost)
            text = 'X';
        sx_runtime_format_bytes(&text, 1);
    }
    sx_format_elements_written = 1;
}

static void sx_runtime_format_integer(const uint64_t *words,
                                      uint32_t word_count, uint32_t width,
                                      uint8_t is_signed) {
    uint8_t written = sx_format_elements_written;
    uint32_t form = sx_notation_form;
    int32_t precision = sx_notation_precision;
    uint32_t flags = sx_notation_flags;
    sx_notation_reset();
    if (sx_error || written) return;
    if (!words || !word_count || !width ||
        word_count != (width - 1u) / 64u + 1u) {
        sx_fail("invalid runtime integer format value");
        return;
    }
    if ((size_t)word_count > SIZE_MAX / sizeof(uint64_t)) {
        sx_fail("runtime integer is too large");
        return;
    }
    uint64_t *magnitude = malloc((size_t)word_count * sizeof(uint64_t));
    if (!magnitude) {
        sx_fail("cannot allocate runtime integer format value");
        return;
    }
    memcpy(magnitude, words, (size_t)word_count * sizeof(uint64_t));
    uint32_t top_bits = width % 64u;
    uint64_t top_mask = top_bits ? (UINT64_MAX >> (64u - top_bits)) : UINT64_MAX;
    magnitude[word_count - 1] &= top_mask;
    uint32_t base = 10;
    if (form == SX_FORM_LOWER_HEX || form == SX_FORM_UPPER_HEX) base = 16;
    if (form == SX_FORM_BINARY) base = 2;
    if (form == SX_FORM_OCTAL) base = 8;
    /* A radix form writes the bits, two's complement included, as Rust's
     * `{:x}` of a negative number does; decimal writes the signed value. */
    uint8_t negative = base == 10 && is_signed &&
        ((magnitude[(width - 1u) / 64u] >> ((width - 1u) % 64u)) & 1u);
    if (negative) {
        for (uint32_t word = 0; word < word_count; ++word)
            magnitude[word] = ~magnitude[word];
        magnitude[word_count - 1] &= top_mask;
        uint64_t carry = 1;
        for (uint32_t word = 0; word < word_count && carry; ++word) {
            uint64_t before = magnitude[word];
            magnitude[word] += carry;
            carry = magnitude[word] < before;
        }
        magnitude[word_count - 1] &= top_mask;
    }

    size_t digit_cap = (size_t)width + 3u;
    char *digits = malloc(digit_cap);
    if (!digits) {
        free(magnitude);
        sx_fail("cannot allocate runtime decimal value");
        return;
    }
    const char *alphabet = form == SX_FORM_UPPER_HEX ? "0123456789ABCDEF" : "0123456789abcdef";
    size_t length = 0;
    for (;;) {
        uint8_t nonzero = 0;
        for (uint32_t word = 0; word < word_count; ++word)
            nonzero |= magnitude[word] != 0;
        if (!nonzero) break;
        uint64_t remainder = 0;
        for (uint32_t word = word_count; word-- > 0;) {
            __uint128_t dividend = ((__uint128_t)remainder << 64u) | magnitude[word];
            magnitude[word] = (uint64_t)(dividend / base);
            remainder = (uint64_t)(dividend % base);
        }
        digits[length++] = alphabet[remainder];
    }
    if (!length) digits[length++] = '0';
    /* Most significant digit first from here on. */
    for (size_t low = 0, high = length - 1; low < high; ++low, --high) {
        char swap = digits[low];
        digits[low] = digits[high];
        digits[high] = swap;
    }
    if ((flags & SX_NOTATION_PLUS) && !negative) sx_runtime_format_text("+");
    if (form == SX_FORM_LOWER_EXP || form == SX_FORM_UPPER_EXP) {
        sx_format_scientific(digits, length, negative, precision,
                             form == SX_FORM_UPPER_EXP);
    } else {
        const char *prefix = "";
        if (flags & SX_NOTATION_ALTERNATE)
            prefix = base == 16 ? "0x" : base == 2 ? "0b" : base == 8 ? "0o" : "";
        size_t prefix_length = strlen(prefix);
        if (sx_format_reserve(length + negative + prefix_length)) {
            if (negative) sx_format[sx_format_len++] = '-';
            memcpy(sx_format + sx_format_len, prefix, prefix_length);
            sx_format_len += prefix_length;
            memcpy(sx_format + sx_format_len, digits, length);
            sx_format_len += length;
            sx_format[sx_format_len] = 0;
        }
    }
    free(digits);
    free(magnitude);
}

void sx_runtime_format_unsigned(const uint64_t *words, uint32_t word_count,
                                uint32_t width) {
    sx_runtime_format_integer(words, word_count, width, 0);
}

void sx_runtime_format_signed(const uint64_t *words, uint32_t word_count,
                              uint32_t width) {
    sx_runtime_format_integer(words, word_count, width, 1);
}

/* An integer of at most one word, by value: no array to pass. */
void sx_runtime_format_unsigned_word(uint64_t word, uint32_t width) {
    sx_runtime_format_integer(&word, 1, width, 0);
}

void sx_runtime_format_signed_word(uint64_t word, uint32_t width) {
    sx_runtime_format_integer(&word, 1, width, 1);
}

/* Rust's `{}` of a float: the fewest digits that read back as the same
 * double, positional, never an exponent (`166.21484375`, `0.30000000000000004`,
 * `1e20` as `100000000000000000000`). `%g` kept six digits. */
static void sx_shortest_positional(double value, char *out, size_t size) {
    char scientific[64];
    int digits = 0;
    for (; digits < 17; ++digits) {
        snprintf(scientific, sizeof scientific, "%.*e", digits, value);
        if (strtod(scientific, NULL) == value) break;
    }
    snprintf(scientific, sizeof scientific, "%.*e", digits, value);
    char mantissa[32];
    size_t count = 0;
    const char *cursor = scientific;
    int negative = *cursor == '-';
    if (negative) ++cursor;
    for (; *cursor && *cursor != 'e'; ++cursor)
        if (*cursor != '.') mantissa[count++] = *cursor;
    while (count > 1 && mantissa[count - 1] == '0') --count;
    long power = *cursor == 'e' ? strtol(cursor + 1, NULL, 10) : 0;
    size_t at = 0;
    if (negative && at + 1 < size) out[at++] = '-';
    if (power < 0) {
        for (const char *lead = "0."; *lead && at + 1 < size; ++lead) out[at++] = *lead;
        for (long zero = 0; zero < -power - 1 && at + 1 < size; ++zero) out[at++] = '0';
        for (size_t i = 0; i < count && at + 1 < size; ++i) out[at++] = mantissa[i];
    } else {
        for (long i = 0; i <= power && at + 1 < size; ++i)
            out[at++] = (size_t)i < count ? mantissa[i] : '0';
        if ((size_t)power + 1 < count && at + 1 < size) {
            out[at++] = '.';
            for (size_t i = (size_t)power + 1; i < count && at + 1 < size; ++i)
                out[at++] = mantissa[i];
        }
    }
    out[at] = 0;
}

void sx_runtime_format_real(uint64_t bits) {
    uint32_t form = sx_notation_form;
    int32_t precision = sx_notation_precision;
    uint32_t flags = sx_notation_flags;
    sx_notation_reset();
    union { uint64_t bits; double value; } real;
    char rendered[512];
    real.bits = bits;
    if ((flags & SX_NOTATION_PLUS) && !signbit(real.value) && !isnan(real.value))
        sx_runtime_format_text("+");
    /* Rust's `{:?}` takes the exponent form outside [1e-4, 1e16). */
    if ((flags & SX_NOTATION_DEBUG) && precision < 0 && isfinite(real.value) &&
        real.value != 0 && (fabs(real.value) >= 1e16 || fabs(real.value) < 1e-4))
        form = SX_FORM_LOWER_EXP;
    if (!isfinite(real.value) ||
        (form != SX_FORM_LOWER_EXP && form != SX_FORM_UPPER_EXP)) {
        if (precision >= 0 && isfinite(real.value))
            snprintf(rendered, sizeof rendered, "%.*f", (int)(precision > 300 ? 300 : precision),
                     real.value);
        else if (isnan(real.value))
            snprintf(rendered, sizeof rendered, "NaN");
        else if (!isfinite(real.value))
            snprintf(rendered, sizeof rendered, "%s", real.value < 0 ? "-inf" : "inf");
        else
            sx_shortest_positional(real.value, rendered, sizeof rendered);
        sx_runtime_format_text(rendered);
        if ((flags & SX_NOTATION_DEBUG) && isfinite(real.value) && !strpbrk(rendered, ".e"))
            sx_runtime_format_text(".0");
        return;
    }
    /* Scientific: the requested digits, or the fewest that read back as the
     * same double, then Rust's exponent form (`e4`, `e-5`, no padding). */
    int digits = precision >= 0 ? (precision > 300 ? 300 : precision) : 0;
    if (precision < 0) {
        for (; digits < 17; ++digits) {
            snprintf(rendered, sizeof rendered, "%.*e", digits, real.value);
            if (strtod(rendered, NULL) == real.value) break;
        }
    }
    snprintf(rendered, sizeof rendered, "%.*e", digits, real.value);
    char *exponent = strchr(rendered, 'e');
    if (!exponent) {
        sx_runtime_format_text(rendered);
        return;
    }
    long power = strtol(exponent + 1, NULL, 10);
    *exponent = 0;
    char tail[32];
    snprintf(tail, sizeof tail, "%c%ld", form == SX_FORM_UPPER_EXP ? 'E' : 'e', power);
    sx_runtime_format_text(rendered);
    sx_runtime_format_text(tail);
}

void sx_runtime_format_char(uint32_t value) {
    char encoded[5] = {0};
    size_t length = 1;
    if (value > 0x10ffffu || (value >= 0xd800u && value <= 0xdfffu)) value = 0xfffdu;
    if (value <= 0x7fu) {
        encoded[0] = (char)value;
    } else if (value <= 0x7ffu) {
        encoded[0] = (char)(0xc0u | (value >> 6u));
        encoded[1] = (char)(0x80u | (value & 0x3fu));
        length = 2;
    } else if (value <= 0xffffu) {
        encoded[0] = (char)(0xe0u | (value >> 12u));
        encoded[1] = (char)(0x80u | ((value >> 6u) & 0x3fu));
        encoded[2] = (char)(0x80u | (value & 0x3fu));
        length = 3;
    } else {
        encoded[0] = (char)(0xf0u | (value >> 18u));
        encoded[1] = (char)(0x80u | ((value >> 12u) & 0x3fu));
        encoded[2] = (char)(0x80u | ((value >> 6u) & 0x3fu));
        encoded[3] = (char)(0x80u | (value & 0x3fu));
        length = 4;
    }
    sx_runtime_format_bytes(encoded, length);
}

const char *sx_runtime_format_end(void) {
    return sx_format ? sx_format : "";
}

static int sx_fail_id(const char *message, uint32_t id) {
    sx_set_error("%s %u", message, (unsigned)id);
    return 1;
}

static int sx_fail_process_block(const char *message, uint32_t process,
                                 uint32_t block) {
    sx_set_error("%s %u block %u", message, (unsigned)process,
                 (unsigned)block);
    return 1;
}

static const char *sx_source_location(uint32_t file, uint32_t offset) {
    for (uint32_t location = 0; location < sx_source_location_count;
         ++location)
        if (sx_source_location_files[location] == file &&
            sx_source_location_offsets[location] == offset)
            return sx_source_location_texts[location];
    return 0;
}

void sx_runtime_note_location(uint32_t file, uint32_t offset) {
    /* A failed element read already names its line. */
    if (!sx_error || strstr(sx_error, "\n  --> ")) return;
    sx_append_error_location(sx_source_location(file, offset));
}

uint64_t sx_runtime_string_index_at(uint64_t handle, uint64_t index,
                                    uint32_t file, uint32_t offset) {
    sx_runtime_string *string = sx_runtime_array_for(handle);
    if (!string) {
        sx_append_error_location(sx_source_location(file, offset));
        return 0;
    }
    uint64_t label = index;
    index = sx_runtime_array_position(string, label);
    if (index >= string->length) {
        sx_set_error("index %lld is outside declared range %lld..%lld",
                     (long long)label, (long long)string->left,
                     (long long)sx_runtime_array_right(string));
        sx_append_error_location(sx_source_location(file, offset));
        return 0;
    }
    return string->elements ? string->elements[index * string->element_words]
                            : string->values[index];
}

/* One element of a runtime array wider than a word: its `count` words,
 * zero-filled past the element, checked against the loaded length. The
 * caller's read check adds the source location to a failure. `labelled`:
 * `index` is a label, not the position a loop over the array counts. */
void sx_runtime_array_index_words(uint64_t handle, uint64_t index, uint64_t *words,
                                  uint32_t count, uint32_t labelled) {
    sx_runtime_string *string;
    memset(words, 0, (size_t)count * sizeof(uint64_t));
    string = sx_runtime_array_for(handle);
    if (!string || !string->elements) return;
    uint64_t label = index;
    if (labelled) index = sx_runtime_array_position(string, label);
    if (index >= string->length) {
        sx_set_error("index %lld is outside declared range %lld..%lld",
                     (long long)label, (long long)string->left,
                     (long long)sx_runtime_array_right(string));
        return;
    }
    size_t copy = count < string->element_words ? count : string->element_words;
    memcpy(words, string->elements + index * string->element_words,
           copy * sizeof(uint64_t));
}

/* Write a message: all of what was formatted, NULs included, or a text up to
 * its end. */
static void sx_write_message(const char *message, FILE *file) {
    fwrite(message, 1, message == sx_format ? sx_format_len : strlen(message),
           file);
    fputc('\n', file);
}

uint8_t sx_runtime_assert(uint8_t condition, const char *message,
                          uint32_t file, uint32_t offset) {
    if (condition) return 0;
    if (!message || !*message) message = "assertion failed";
    const char *location = sx_source_location(file, offset);
    if (location)
        sx_set_error("%s\n  --> %s", message, location);
    else
        sx_set_error("%s (source %u:%u)", message, (unsigned)file,
                     (unsigned)offset);
    return 1;
}

void sx_runtime_warn(uint8_t condition, const char *message,
                     uint32_t file, uint32_t offset) {
    if (condition) return;
    if (!message || !*message) message = "warning";
    const char *location = sx_source_location(file, offset);
    fputs("warning: ", stderr);
    sx_write_message(message, stderr);
    if (location)
        fprintf(stderr, "  --> %s\n", location);
    else
        fprintf(stderr, "  --> source %u:%u\n", (unsigned)file,
                (unsigned)offset);
    sx_warnings++;
}

void sx_runtime_print(const char *message) {
    sx_write_message(message ? message : "", stdout);
}

static void sx_clear_events(void) {
    sx_armed_timeouts = 0;
    while (sx_events) {
        sx_event *event = sx_events;
        sx_events = event->next;
        free(event);
    }
}

static void sx_insert_event(sx_event *event) {
    sx_event **position = &sx_events;
    while (*position && ((*position)->due < event->due ||
                         ((*position)->due == event->due &&
                          (*position)->sequence < event->sequence)))
        position = &(*position)->next;
    event->next = *position;
    *position = event;
}

static sx_event *sx_allocate_event(uint64_t delay, uint32_t word_count) {
    size_t word_bytes = (size_t)word_count * sizeof(uint64_t);
    if (word_count && word_bytes / sizeof(uint64_t) != word_count) {
        sx_fail("invalid Process IR event value");
        return 0;
    }
    if (word_bytes > (SIZE_MAX - sizeof(sx_event)) / 2) {
        sx_fail("invalid Process IR event value");
        return 0;
    }
    sx_event *event = malloc(sizeof(sx_event) + word_bytes * 2);
    if (!event) {
        sx_fail("cannot allocate Process IR event");
        return 0;
    }
    event->next = 0;
    event->due = UINT64_MAX - sx_now < delay ? UINT64_MAX : sx_now + delay;
    event->sequence = sx_sequence++;
    event->target = 0;
    event->process = UINT32_MAX;
    event->resume_block = 0;
    event->timeout = 0;
    event->word_count = word_count;
    event->lane_count = 0;
    event->waveform = 0;
    event->offset = 0;
    event->width = 0;
    event->reverse = 0;
    event->lane_offsets = 0;
    event->lane_widths = 0;
    event->kind = SX_EVENT_WRITE;
    return event;
}

static uint64_t *sx_event_masks(sx_event *event) {
    return event->words + event->word_count;
}

static const uint64_t *sx_event_const_masks(const sx_event *event) {
    return event->words + event->word_count;
}

static int sx_bit(const uint64_t *words, uint32_t bit) {
    return (int)((words[bit / 64] >> (bit % 64)) & UINT64_C(1));
}

static void sx_set_bit(uint64_t *words, uint32_t bit) {
    words[bit / 64] |= UINT64_C(1) << (bit % 64);
}

static void sx_clear_lane(sx_event *event, uint32_t lane) {
    uint32_t offset = event->lane_offsets[lane];
    uint32_t width = event->lane_widths[lane];
    uint64_t *masks = sx_event_masks(event);
    for (uint32_t bit = 0; bit < width; ++bit)
        masks[(offset + bit) / 64] &=
            ~(UINT64_C(1) << ((offset + bit) % 64));
    uint32_t primary_words = event->width / 64 + (event->width % 64 != 0);
    if (event->word_count > primary_words) {
        for (uint32_t bit = 0; bit < width; ++bit)
            for (uint32_t index = 0; index < sx_companion_bits(); ++index) {
                uint32_t at = sx_companion_bit(event->width, offset + bit, index);
                masks[primary_words + at / 64] &= ~(UINT64_C(1) << (at % 64));
            }
    }
}

static int sx_lane_active(const sx_event *event, uint32_t lane) {
    uint32_t offset = event->lane_offsets[lane];
    uint32_t width = event->lane_widths[lane];
    const uint64_t *masks = sx_event_const_masks(event);
    for (uint32_t bit = 0; bit < width; ++bit)
        if (!sx_bit(masks, offset + bit)) return 0;
    return 1;
}

static uint32_t sx_lane_physical_offset(const sx_event *event, uint32_t lane) {
    uint32_t relative = event->lane_offsets[lane];
    if (event->reverse)
        relative = event->width - relative - event->lane_widths[lane];
    return event->offset + relative;
}

static int sx_find_lane(const sx_event *event, const sx_event *incoming,
                        uint32_t incoming_lane,
                        uint32_t *lane) {
    if (event->waveform != incoming->waveform) return 0;
    uint32_t offset = sx_lane_physical_offset(incoming, incoming_lane);
    for (uint32_t index = 0; index < event->lane_count; ++index) {
        if (sx_lane_physical_offset(event, index) == offset &&
            event->lane_widths[index] == incoming->lane_widths[incoming_lane] &&
            sx_lane_active(event, index)) {
            *lane = index;
            return 1;
        }
    }
    return 0;
}

static int sx_lane_value_equals(const sx_event *event, uint32_t old_lane,
                                const sx_event *incoming, uint32_t lane) {
    uint32_t offset = incoming->lane_offsets[lane];
    uint32_t width = incoming->lane_widths[lane];
    if (event->lane_widths[old_lane] != width) return 0;
    uint32_t old_offset = event->lane_offsets[old_lane];
    for (uint32_t bit = 0; bit < width; ++bit)
        if (sx_bit(event->words, old_offset + bit) !=
            sx_bit(incoming->words, offset + bit))
            return 0;
    uint32_t old_primary = event->width / 64 + (event->width % 64 != 0);
    uint32_t new_primary = incoming->width / 64 + (incoming->width % 64 != 0);
    int old_meta = event->word_count > old_primary;
    int new_meta = incoming->word_count > new_primary;
    if (old_meta != new_meta) return 0;
    if (old_meta) {
        for (uint32_t bit = 0; bit < width; ++bit)
            for (uint32_t index = 0; index < sx_companion_bits(); ++index)
                if (sx_bit(event->words + old_primary,
                           sx_companion_bit(event->width, old_offset + bit, index)) !=
                    sx_bit(incoming->words + new_primary,
                           sx_companion_bit(incoming->width, offset + bit, index)))
                    return 0;
    }
    return 1;
}

static int sx_event_has_value(const sx_event *event) {
    const uint64_t *masks = sx_event_const_masks(event);
    for (uint32_t word = 0; word < event->word_count; ++word)
        if (masks[word]) return 1;
    return 0;
}

/* Edit one driver's projected output waveform using the VHDL default
 * inertial rule. The rejection limit equals the delay, hence every still
 * pending transaction before the new due time lies in the rejection window.
 * Retain only each scalar subelement's equal-valued suffix and remove every
 * later transaction for that driver/subelement. A composite event carries a
 * mask so independently rejected lanes can still expire together. */
static void sx_reject_inertial_transactions(sx_event *incoming) {
    for (uint32_t lane = 0; lane < incoming->lane_count; ++lane) {
        sx_event *last_different = 0;
        for (sx_event *event = sx_events;
             event && event->due < incoming->due; event = event->next) {
            uint32_t old_lane;
            if (event->kind == SX_EVENT_WRITE &&
                sx_find_lane(event, incoming, lane, &old_lane) &&
                !sx_lane_value_equals(event, old_lane, incoming, lane))
                last_different = event;
        }

        int reject_prefix = last_different != 0;
        for (sx_event *event = sx_events; event; event = event->next) {
            uint32_t old_lane;
            int same_waveform = event->kind == SX_EVENT_WRITE &&
                                sx_find_lane(event, incoming, lane, &old_lane);
            if (same_waveform &&
                (event->due >= incoming->due || reject_prefix))
                sx_clear_lane(event, old_lane);
            if (event == last_different) reject_prefix = 0;
        }
    }

    sx_event **position = &sx_events;
    while (*position) {
        sx_event *event = *position;
        if (event->kind != SX_EVENT_WRITE || sx_event_has_value(event)) {
            position = &event->next;
            continue;
        }
        *position = event->next;
        free(event);
    }
}

void sx_runtime_schedule(uint32_t site, uint64_t delay, const uint64_t *words,
                         uint32_t word_count, uint32_t waveform,
                         uint32_t offset, uint32_t width, uint8_t reverse,
                         const uint32_t *lane_offsets,
                         const uint32_t *lane_widths, uint32_t lane_count) {
    if (sx_error) return;
    if (!sx_running) {
        sx_fail("delayed write scheduled outside a running test");
        return;
    }
    uint64_t primary_words = ((uint64_t)width + 63) / 64;
    uint64_t meta_words = ((uint64_t)width * sx_companion_bits() + 63) / 64;
    if (!words || !width || !word_count || !lane_offsets ||
        !lane_widths || !lane_count || reverse > 1 ||
        (word_count != primary_words && word_count != primary_words + meta_words) ||
        (uint64_t)word_count * 64 > UINT32_MAX ||
        (uint64_t)offset + width > UINT32_MAX) {
        sx_fail("invalid delayed Process IR value");
        return;
    }
    sx_event *event = sx_allocate_event(delay, word_count);
    if (!event) return;
    event->target = site;
    event->process = sx_current_process;
    event->lane_count = lane_count;
    event->waveform = waveform;
    event->offset = offset;
    event->width = width;
    event->reverse = reverse;
    event->lane_offsets = lane_offsets;
    event->lane_widths = lane_widths;
    for (uint32_t word = 0; word < word_count; ++word)
        event->words[word] = words[word];
    memset(sx_event_masks(event), 0, (size_t)word_count * sizeof(uint64_t));
    for (uint32_t lane = 0; lane < lane_count; ++lane) {
        uint64_t end = (uint64_t)lane_offsets[lane] + lane_widths[lane];
        if (!lane_widths[lane] || end > width) {
            free(event);
            sx_fail("invalid delayed Process IR lane");
            return;
        }
        for (uint32_t bit = 0; bit < lane_widths[lane]; ++bit) {
            uint32_t at = lane_offsets[lane] + bit;
            if (sx_bit(sx_event_masks(event), at)) {
                free(event);
                sx_fail("overlapping delayed Process IR lanes");
                return;
            }
            sx_set_bit(sx_event_masks(event), at);
            if (word_count > primary_words) {
                uint64_t *meta = sx_event_masks(event) + primary_words;
                for (uint32_t index = 0; index < sx_companion_bits(); ++index)
                    sx_set_bit(meta, sx_companion_bit(width, at, index));
            }
        }
    }
    sx_reject_inertial_transactions(event);
    sx_insert_event(event);
}

void sx_runtime_suspend_time(uint32_t process, uint32_t resume_block,
                             uint64_t delay) {
    if (sx_error) return;
    if (!sx_running || sx_current_process == UINT32_MAX) {
        sx_fail("process suspension registered outside a running process");
        return;
    }
    if (process != sx_current_process || process >= sx_process_count) {
        sx_fail_id("invalid suspending Process IR process", process);
        return;
    }
    if (sx_suspension_kind != SX_SUSPENSION_NONE) {
        sx_fail_id("process registered more than one suspension", process);
        return;
    }
    sx_event *event = sx_allocate_event(delay, 0);
    if (!event) return;
    event->kind = SX_EVENT_RESUME;
    event->target = process;
    event->process = process;
    event->resume_block = resume_block;
    sx_insert_event(event);
    sx_suspension_kind = SX_SUSPENSION_TIME;
}

/* `x = v after t` for a `time` computed at run time: signed, so a negative
 * one is no delay, as VHDL's "illegal negative delay". A literal delay goes
 * to `sx_runtime_schedule`, unsigned up to the end of the timeline. */
void sx_runtime_schedule_signed(uint32_t site, uint64_t delay, const uint64_t *words,
                                uint32_t word_count, uint32_t waveform,
                                uint32_t offset, uint32_t width, uint8_t reverse,
                                const uint32_t *lane_offsets,
                                const uint32_t *lane_widths, uint32_t lane_count) {
    if (sx_error) return;
    if ((int64_t)delay < 0) {
        sx_set_error("`after` was given a negative time (%lld fs)",
                     (long long)(int64_t)delay);
        return;
    }
    sx_runtime_schedule(site, delay, words, word_count, waveform, offset, width,
                        reverse, lane_offsets, lane_widths, lane_count);
}

/* `await t` for a `time` computed at run time: signed, so a negative one
 * cannot be waited for. A literal delay goes to `sx_runtime_suspend_time`,
 * unsigned up to the end of the timeline. */
void sx_runtime_suspend_signed_time(uint32_t process, uint32_t resume_block,
                                    uint64_t delay) {
    if (sx_error) return;
    if ((int64_t)delay < 0) {
        sx_set_error("`await` was given a negative time (%lld fs)",
                     (long long)(int64_t)delay);
        return;
    }
    sx_runtime_suspend_time(process, resume_block, delay);
}

void sx_runtime_settle(uint32_t process, uint32_t resume_block) {
    if (sx_error) return;
    if (!sx_running || sx_current_process == UINT32_MAX) {
        sx_fail("process settle registered outside a running process");
        return;
    }
    if (process != sx_current_process || process >= sx_process_count) {
        sx_fail_id("invalid settling Process IR process", process);
        return;
    }
    if (sx_suspension_kind != SX_SUSPENSION_NONE) {
        sx_fail_id("process registered more than one suspension", process);
        return;
    }
    sx_settle_resume_block = resume_block;
    sx_suspension_kind = SX_SUSPENSION_SETTLE;
}

/* The condition of an `await <condition> for <time>` held, so its timer, the
 * only resume event a running process can own, must not fire. Only this
 * disarms it; a settle inside the condition (a helper writing a signal)
 * leaves it armed. The process goes on in the delta cycle that met the
 * condition, as after `wait until … for …` in VHDL. Gives 1 if the test
 * failed. */
uint32_t sx_runtime_await_met(uint32_t process, uint64_t delay) {
    (void)delay;
    if (sx_error) return 1;
    if (!sx_running || sx_current_process == UINT32_MAX) {
        sx_fail("a met await registered outside a running process");
        return 1;
    }
    if (process != sx_current_process || process >= sx_process_count) {
        sx_fail_id("invalid awaiting Process IR process", process);
        return 1;
    }
    if (sx_armed_timeouts) {
        for (sx_event **at = &sx_events; *at; at = &(*at)->next) {
            if ((*at)->timeout && (*at)->target == process) {
                sx_event *timer = *at;
                *at = timer->next;
                free(timer);
                --sx_armed_timeouts;
                break;
            }
        }
    }
    return 0;
}

/* The same for a timeout computed at run time: a negative one fails the
 * test even when the condition held at once and no timer was armed. */
uint32_t sx_runtime_await_met_signed(uint32_t process, uint64_t delay) {
    if (sx_error) return 1;
    if ((int64_t)delay < 0) {
        sx_set_error("`await ... for` was given a negative time (%lld fs)",
                     (long long)(int64_t)delay);
        return 1;
    }
    return sx_runtime_await_met(process, delay);
}

void sx_runtime_suspend_condition(uint32_t process, uint32_t recheck_block) {
    if (sx_error) return;
    if (!sx_running || sx_current_process == UINT32_MAX) {
        sx_fail("process suspension registered outside a running process");
        return;
    }
    if (process != sx_current_process || process >= sx_process_count) {
        sx_fail_id("invalid suspending Process IR process", process);
        return;
    }
    if (sx_suspension_kind != SX_SUSPENSION_NONE) {
        sx_fail_id("process registered more than one suspension", process);
        return;
    }
    sx_condition_recheck_block = recheck_block;
    sx_suspension_kind = SX_SUSPENSION_CONDITION;
}

/* `await <condition> for <time>`, first suspension: wait for a state change
 * as `sx_runtime_suspend_condition` does, and arm a timer that resumes at
 * `timeout_block` after `delay`. A later settle (the condition held) disarms
 * it. */
void sx_runtime_suspend_condition_for(uint32_t process, uint32_t recheck_block,
                                      uint32_t timeout_block, uint64_t delay) {
    sx_runtime_suspend_condition(process, recheck_block);
    if (sx_error) return;
    sx_event *event = sx_allocate_event(delay, 0);
    if (!event) return;
    event->kind = SX_EVENT_RESUME;
    event->target = process;
    event->process = process;
    event->resume_block = timeout_block;
    event->timeout = 1;
    sx_insert_event(event);
    ++sx_armed_timeouts;
}

void sx_runtime_suspend_condition_for_signed(uint32_t process,
                                             uint32_t recheck_block,
                                             uint32_t timeout_block,
                                             uint64_t delay) {
    if (sx_error) return;
    if ((int64_t)delay < 0) {
        sx_set_error("`await ... for` was given a negative time (%lld fs)",
                     (long long)(int64_t)delay);
        return;
    }
    sx_runtime_suspend_condition_for(process, recheck_block, timeout_block,
                                     delay);
}

/* Say which check of the design failed: `sx_design_fault` is not zero. Kept
 * out of line, or every test of the scheduler pays for its registers. */
__attribute__((noinline, cold)) static int sx_design_failure(void) {
    uint32_t index = sx_index_error();
    if (index) {
        uint32_t site = index - 1;
        if (site < sx_index_site_count) {
            char text[24];
            sx_set_error("%s %s is outside declared range %lld..%lld",
                         sx_index_site_value[site] & 1 ? "value" : "index",
                         sx_number(text, sx_index_value(), sx_index_site_value[site] & 2),
                         (long long)sx_index_site_left[site],
                         (long long)sx_index_site_right[site]);
            sx_append_error_location(sx_index_site_locations[site]);
        } else {
            sx_set_error("runtime index failure at site %u: index %lld",
                         (unsigned)site, (long long)sx_index_value());
        }
        return 1;
    }
    uint32_t arith = sx_arith_error();
    if (arith) {
        switch (sx_arith_kind()) {
        case 1:
            sx_set_error("an `integer` result does not fit in 64 bits");
            break;
        case 2:
            sx_set_error("division by zero");
            break;
        case 4:
            sx_set_error("a number does not fit the vector it is stored in; a written conversion keeps its low bits");
            break;
        default:
            sx_set_error("a `natural` result is outside 0 to 2^64 - 1");
            break;
        }
        if (arith <= sx_arith_site_count)
            sx_append_error_location(sx_arith_site_locations[arith - 1]);
        return 1;
    }
    uint32_t signal = sx_range_error();
    if (signal) {
        uint32_t site = sx_range_site();
        uint32_t id = signal - 1;
        if (id >= sx_range_signal_count) {
            sx_set_error(
                "runtime range failure for invalid signal %u at site %u: value %lld",
                (unsigned)id, (unsigned)(site ? site - 1 : 0),
                (long long)sx_range_value());
            return 1;
        }
        char text[24];
        sx_set_error("`%s` left its range %lld..%lld (it was %s)",
                     sx_range_signal_names[id],
                     (long long)sx_range_signal_left[id],
                     (long long)sx_range_signal_right[id],
                     sx_number(text, sx_range_value(), sx_range_signal_natural[id] != 0));
        const char *location = sx_range_signal_locations[id];
        if (site && site <= sx_range_site_count &&
            sx_range_site_locations[site - 1][0])
            location = sx_range_site_locations[site - 1];
        sx_append_error_location(location);
        return 1;
    }
    return 0;
}

/* Whether the design has failed: a check in a process, or a conversion in a
 * connection, which a commit runs. */
__attribute__((always_inline)) static inline int sx_design_failed(void) {
    if (__builtin_expect(sx_error != 0, 0)) return 1;
    return __builtin_expect(sx_design_fault() != 0, 0) ? sx_design_failure() : 0;
}

/* A set of processes, visited in the order of their ids. After its words comes
 * a bit for each of them that is not zero: a visit costs what is in the set,
 * not how many processes the design has. */
static size_t sx_set_words(void) { return (size_t)sx_process_count / 64 + 1; }

static uint64_t *sx_set_new(void) {
    size_t words = sx_set_words();
    return calloc(words + words / 64 + 1, sizeof(uint64_t));
}

static void sx_set_add(uint64_t *set, uint32_t process) {
    size_t word = process / 64;
    set[word] |= UINT64_C(1) << (process % 64);
    set[sx_set_words() + word / 64] |= UINT64_C(1) << (word % 64);
}

static void sx_set_remove(uint64_t *set, uint32_t process) {
    size_t word = process / 64;
    set[word] &= ~(UINT64_C(1) << (process % 64));
    if (!set[word])
        set[sx_set_words() + word / 64] &= ~(UINT64_C(1) << (word % 64));
}

static int sx_set_has(const uint64_t *set, uint32_t process) {
    return set[process / 64] >> (process % 64) & 1;
}

/* The first member from `process` on, or the process count. */
static uint32_t sx_set_next(const uint64_t *set, uint32_t process) {
    if (process >= sx_process_count) return sx_process_count;
    size_t word = process / 64;
    uint64_t bits = set[word] >> (process % 64) << (process % 64);
    if (!bits) {
        size_t words = sx_set_words();
        if (++word == words) return sx_process_count;
        const uint64_t *filled = set + words;
        size_t group = word / 64;
        uint64_t left = filled[group] >> (word % 64) << (word % 64);
        while (!left) {
            if (++group > (words - 1) / 64) return sx_process_count;
            left = filled[group];
        }
        word = group * 64 + (size_t)__builtin_ctzll(left);
        bits = set[word];
    }
    return (uint32_t)(word * 64) + (uint32_t)__builtin_ctzll(bits);
}

static void sx_set_clear(uint64_t *set) {
    size_t words = sx_set_words();
    for (size_t group = 0; group <= (words - 1) / 64; ++group) {
        uint64_t left = set[words + group];
        for (; left; left &= left - 1)
            set[group * 64 + (size_t)__builtin_ctzll(left)] = 0;
        set[words + group] = 0;
    }
}

/* What a test knows of one process, in the eight bytes of a word. All of
 * them zero is the process of hardware that may run whenever it is woken,
 * which most are: one compare tells it from every other. */
typedef struct {
    uint8_t stopped;
    uint8_t suspended;   /* an `SX_SUSPENSION_*` */
    uint8_t settling;    /* in the settling set */
    uint8_t unselected;  /* does not belong to the test */
    uint8_t foreground;  /* not reactive: of a test, or an initializer */
    uint8_t unused[3];
} sx_process_state;

/* Whether nothing is set in `state`. */
__attribute__((always_inline)) static inline int sx_plain(const sx_process_state *state) {
    uint64_t word;
    memcpy(&word, state, sizeof word);
    return word == 0;
}

/* What a test knows of each process. */
typedef struct {
    uint64_t *ready;    /* runs in this delta cycle */
    uint64_t *next;     /* runs in the next one */
    uint64_t *settling; /* resumes once the design has settled */
    uint64_t *plain;    /* a bit for each process that is `sx_plain` */
    sx_process_state *state;
    uint32_t *resume_blocks;
} sx_schedule;

/* Keep the bit of `process` as its state now is. */
static void sx_state_changed(const sx_schedule *schedule, uint32_t process) {
    uint64_t bit = UINT64_C(1) << (process % 64);
    if (sx_plain(&schedule->state[process]))
        schedule->plain[process / 64] |= bit;
    else
        schedule->plain[process / 64] &= ~bit;
}

/* Run the groups of a test, whose processes are listed from `begin` to `end`,
 * and no longer their members. */
static void sx_start_groups(const sx_schedule *schedule, uint32_t begin, uint32_t end) {
    for (uint32_t item = 0; item < sx_grouped_count; ++item) {
        uint32_t process = sx_grouped[item];
        schedule->state[process].unselected = 1;
        sx_state_changed(schedule, process);
    }
    for (uint32_t item = begin; item < end; ++item) {
        uint32_t process = sx_test_process_ids[item];
        if (sx_process_activations[process] != SX_GROUP) continue;
        schedule->state[process].unselected = 0;
        sx_state_changed(schedule, process);
    }
}

/* The processes that wait for a change, those of one word of a set together:
 * the entries of `sx_waiting` from `sx_waiting_offsets[source]` to the next
 * one's. Made of the table of the object by the first test, for all of them:
 * a clock wakes 64 registers with one entry. */
typedef struct {
    uint64_t members;
    size_t word;
} sx_waiters;
static sx_waiters *sx_waiting;
static uint32_t *sx_waiting_offsets;

static int sx_group_waiters(uint32_t sources) {
    if (sx_waiting) return 1;
    uint32_t all = sx_process_waiter_offsets[sources];
    sx_waiters *groups = malloc(((size_t)all + 1) * sizeof(sx_waiters));
    uint32_t *offsets = malloc(((size_t)sources + 1) * sizeof(uint32_t));
    if (!groups || !offsets) {
        free(groups);
        free(offsets);
        return 0;
    }
    uint32_t count = 0;
    for (uint32_t source = 0; source < sources; ++source) {
        offsets[source] = count;
        uint32_t end = sx_process_waiter_offsets[source + 1];
        for (uint32_t item = sx_process_waiter_offsets[source]; item < end; ++item) {
            uint32_t process = sx_process_waiters[item];
            /* The table is in the order of the processes. */
            if (count == offsets[source] || groups[count - 1].word != process / 64)
                groups[count++] = (sx_waiters){0, process / 64};
            groups[count - 1].members |= UINT64_C(1) << (process % 64);
        }
    }
    offsets[sources] = count;
    sx_waiting = groups;
    sx_waiting_offsets = offsets;
    return 1;
}

/* Make ready in `ready` the processes that wait for a condition listed at
 * `list`: they test it again. */
static void sx_wake_conditions(const sx_schedule *schedule, uint64_t *ready,
                               uint32_t list) {
    uint32_t end = sx_condition_offsets[list + 1];
    for (uint32_t item = sx_condition_offsets[list]; item < end; ++item) {
        uint32_t process = sx_condition_processes[item];
        if (schedule->state[process].suspended == SX_SUSPENSION_CONDITION &&
            schedule->resume_blocks[process] == sx_condition_blocks[item]) {
            schedule->state[process].suspended = SX_SUSPENSION_NONE;
            sx_state_changed(schedule, process);
            sx_set_add(ready, process);
        }
    }
}

/* Publish what is staged, and tell an open waveform what changed. */
static uint8_t sx_publish(void) {
    uint8_t changed = sx_process_commit();
    if (changed && sx_wave_marks)
        sx_wave_mark(sx_process_changes, sx_process_change_count);
    return changed;
}

/* Make ready in `ready` what waits for a change of the last commit: the
 * processes sensitive to what changed, and those waiting for a condition that
 * reads it. */
static void sx_wake(const sx_schedule *schedule, uint64_t *ready) {
    /* What waits is hardware. One that is stopped, suspended, settling or of
     * another test is not plain, and is not woken. */
    const uint64_t *plain = schedule->plain;
    uint64_t *filled = ready + sx_set_words();
    /* The lists of awaited conditions are walked where the design has one. */
    int conditions = sx_condition_count != 0;
    for (uint32_t change = 0; change < sx_process_change_count; ++change) {
        uint32_t id = sx_process_changes[change];
        uint32_t end = sx_waiting_offsets[id + 1];
        for (uint32_t item = sx_waiting_offsets[id]; item < end; ++item) {
            size_t word = sx_waiting[item].word;
            uint64_t woken = sx_waiting[item].members & plain[word];
            /* Many changes wake the same: all registers of a clock the logic
             * behind them. Each write would wait for the one before it. */
            if (!(woken & ~ready[word])) continue;
            ready[word] |= woken;
            filled[word / 64] |= UINT64_C(1) << (word % 64);
        }
        if (conditions) sx_wake_conditions(schedule, ready, id + 1);
    }
    if (conditions) sx_wake_conditions(schedule, ready, 0);
}

/* Append `text` to the current error, on a line of its own. */
static void sx_append_error_line(const char *text) {
    if (!sx_error || sx_error == sx_error_fallback) return;
    size_t message_length = strlen(sx_error);
    size_t text_length = strlen(text);
    static const char prefix[] = "\n  ";
    char *grown = realloc(sx_error,
                          message_length + sizeof(prefix) + text_length);
    if (!grown) return;
    sx_error = grown;
    memcpy(sx_error + message_length, prefix, sizeof(prefix) - 1);
    memcpy(sx_error + message_length + sizeof(prefix) - 1, text,
           text_length + 1);
}

/* The design still changes after `sx_delta_limit` delta cycles at one time:
 * fail with the signals whose changes woke the processes now ready. */
static int sx_fail_delta_limit(const uint64_t *ready) {
    enum { SX_NAMED_SIGNALS = 8 };
    uint32_t named[SX_NAMED_SIGNALS];
    uint32_t count = 0;
    int more = 0;
    sx_set_error("the design did not settle: %llu delta cycles at %llu fs",
                 (unsigned long long)sx_delta_limit,
                 (unsigned long long)sx_now);
    /* In the order of the signals, not that in which processes wrote them. */
    for (uint32_t from = 0; from < sx_process_signal_count;) {
        uint32_t id = sx_process_signal_count;
        for (uint32_t change = 0; change < sx_process_change_count; ++change) {
            uint32_t other = sx_process_changes[change];
            if (other >= from && other < id) id = other;
        }
        if (id == sx_process_signal_count) break;
        from = id + 1;
        uint32_t end = sx_process_waiter_offsets[id + 1];
        uint32_t item = sx_process_waiter_offsets[id];
        while (item < end && !sx_set_has(ready, sx_process_waiters[item])) ++item;
        if (item == end) continue;
        if (count == SX_NAMED_SIGNALS) {
            more = 1;
            break;
        }
        named[count++] = id;
    }
    for (uint32_t item = 0; item < count; ++item) {
        char line[512];
        snprintf(line, sizeof line, "`%s` still changes",
                 sx_range_signal_names[named[item]]);
        sx_append_error_line(line);
        sx_append_error_location(sx_range_signal_locations[named[item]]);
    }
    if (more) sx_append_error_line("and more signals still change");
    sx_append_error_line(
        "a longer chain of delta cycles needs a higher `--stop-delta`");
    return 1;
}

static int sx_release_settling(const sx_schedule *schedule, uint64_t *ready) {
    int released = 0;
    for (uint32_t process = sx_set_next(schedule->settling, 0);
         process < sx_process_count;
         process = sx_set_next(schedule->settling, process + 1)) {
        if (schedule->state[process].unselected || schedule->state[process].stopped) continue;
        sx_set_remove(schedule->settling, process);
        schedule->state[process].settling = 0;
        sx_state_changed(schedule, process);
        sx_set_add(ready, process);
        released = 1;
    }
    return released;
}

/* Apply every transaction due in the current simulation time. Delays of zero
 * are therefore staged into the update phase that follows the process batch
 * which scheduled them, before sensitivity-driven processes resume. */
static int sx_apply_due_events(const sx_schedule *schedule, uint64_t *ready) {
    sx_process_state *state = schedule->state;
    uint32_t *resume_blocks = schedule->resume_blocks;
    while (sx_events && sx_events->due == sx_now) {
        sx_event *event = sx_events;
        sx_events = event->next;
        if (event->kind == SX_EVENT_RESUME) {
            uint32_t process = event->target;
            /* A timer due while a change already woke its process (only a
             * zero `for` can race that way): the wait ends as timed out. */
            if (event->timeout && process < sx_process_count &&
                !state[process].suspended) {
                --sx_armed_timeouts;
                resume_blocks[process] = event->resume_block;
                free(event);
                continue;
            }
            if (process >= sx_process_count || !state[process].suspended) {
                free(event);
                return sx_fail_id("invalid Process IR resume event", process);
            }
            if (event->timeout) --sx_armed_timeouts;
            resume_blocks[process] = event->resume_block;
            state[process].suspended = 0;
            sx_state_changed(schedule, process);
            sx_set_add(ready, process);
            free(event);
            continue;
        }
        if (event->kind != SX_EVENT_WRITE) {
            free(event);
            return sx_fail("invalid Process IR event kind");
        }
        uint8_t applied = sx_process_apply_scheduled(
            event->target, event->offset, event->words, sx_event_masks(event),
            event->word_count);
        free(event);
        if (applied == SX_PROCESS_UNSUPPORTED)
            return sx_fail("invalid or unsupported delayed Process IR site");
        if (applied != SX_PROCESS_COMPLETED)
            return sx_fail("failed to apply delayed Process IR write");
        if (sx_design_failed()) return 1;
    }
    return 0;
}

/* `extern "runtime"` functions of `std`: every argument and result is a word,
 * a `String` its handle. One without a siox result is also given the source
 * file and offset of the call, and says whether it failed. */

/* `std::sim::now()`: the time of the current cycle, as VHDL's `now`. */
uint64_t sx_runtime_sim_now(void) { return sx_now; }

/* `std::fs::write` and `append`: nothing is written once the test has failed,
 * as computing what to write may be what failed. */
static uint64_t sx_write_file(const char *operation, const char *mode,
                              uint64_t path_handle, uint64_t text_handle,
                              uint64_t source, uint64_t offset) {
    if (sx_design_failed()) return 1;
    const char *text = sx_runtime_string_utf8(text_handle);
    size_t length = text_handle
        ? (size_t)sx_strings[text_handle - 1].byte_length : 0;
    const char *path = sx_runtime_source_path(
        sx_source_directory, sx_runtime_string_utf8(path_handle));
    if (sx_error) return 1;
    FILE *file = fopen(path, mode);
    if (!file) {
        sx_set_error("%s(\"%s\"): cannot open file: %s", operation, path,
                     strerror(errno));
        sx_append_error_location(
            sx_source_location((uint32_t)source, (uint32_t)offset));
        return 1;
    }
    errno = 0;
    int written = fwrite(text, 1, length, file) == length;
    if (fclose(file) || !written) {
        sx_set_error("%s(\"%s\"): cannot write file: %s", operation, path,
                     strerror(errno));
        sx_append_error_location(
            sx_source_location((uint32_t)source, (uint32_t)offset));
        return 1;
    }
    return 0;
}

uint64_t sx_runtime_fs_write(uint64_t path, uint64_t text, uint64_t source,
                             uint64_t offset) {
    return sx_write_file("write", "wb", path, text, source, offset);
}

uint64_t sx_runtime_fs_append(uint64_t path, uint64_t text, uint64_t source,
                             uint64_t offset) {
    return sx_write_file("append", "ab", path, text, source, offset);
}

uint64_t sx_runtime_sim_print_error(uint64_t text, uint64_t source,
                                    uint64_t offset) {
    (void)source;
    (void)offset;
    if (sx_design_failed()) return 1;
    fprintf(stderr, "%s\n", sx_runtime_string_utf8(text));
    return 0;
}

/* The value of test argument `name`, or null when it was not given. The last
 * one given counts. */
static const char *sx_argument(uint64_t name_handle) {
    const char *name = sx_runtime_string_utf8(name_handle);
    size_t length = strlen(name);
    for (int index = sx_argument_count; index-- > 0;) {
        const char *argument = sx_arguments[index];
        if (strncmp(argument, name, length)) continue;
        if (argument[length] == '=') return argument + length + 1;
        if (!argument[length]) return argument + length;
    }
    return 0;
}

uint64_t sx_runtime_env_has_arg(uint64_t name) {
    return sx_argument(name) != 0;
}

uint64_t sx_runtime_env_arg_text(uint64_t name) {
    const char *value = sx_argument(name);
    return value ? sx_runtime_string_from_utf8(value) : 0;
}

/* Per-process stacks of saved activations for recursive testbench
 * functions expanded with a frame (see the compiler's cfg_calls). */
typedef struct {
    uint64_t *words;
    size_t length;
    size_t capacity;
} sx_frame_stack;

static sx_frame_stack *sx_frame_stacks;
static size_t sx_frame_stack_count;

/* Saved words per process before recursion counts as runaway (32 MiB). */
#define SX_FRAME_STACK_LIMIT ((size_t)1 << 22)

static void sx_clear_frames(void) {
    for (size_t index = 0; index < sx_frame_stack_count; ++index)
        free(sx_frame_stacks[index].words);
    free(sx_frame_stacks);
    sx_frame_stacks = 0;
    sx_frame_stack_count = 0;
}

/* What the commit runs, the wiring, has the last stack together: none of it
 * waits with a frame in use. */
static sx_frame_stack *sx_current_frames(void) {
    const size_t own = sx_current_process < sx_process_count ? sx_current_process
                                                             : sx_process_count;
    if (!sx_frame_stacks) {
        sx_frame_stacks = calloc((size_t)sx_process_count + 1, sizeof(sx_frame_stack));
        if (!sx_frame_stacks) {
            sx_set_error("cannot allocate frame stacks");
            return 0;
        }
        sx_frame_stack_count = (size_t)sx_process_count + 1;
    }
    return &sx_frame_stacks[own];
}

uint64_t sx_runtime_frame_push(const uint64_t *words, uint32_t count) {
    sx_frame_stack *stack = sx_current_frames();
    if (!stack) return 0;
    if (stack->length + count > SX_FRAME_STACK_LIMIT) {
        sx_set_error("recursion in a testbench function is too deep");
        return 0;
    }
    if (stack->length + count > stack->capacity) {
        size_t capacity = stack->capacity ? stack->capacity * 2 : 256;
        while (capacity < stack->length + count) capacity *= 2;
        uint64_t *grown = realloc(stack->words, capacity * sizeof(uint64_t));
        if (!grown) {
            sx_set_error("cannot allocate a recursion frame");
            return 0;
        }
        stack->words = grown;
        stack->capacity = capacity;
    }
    memcpy(stack->words + stack->length, words, (size_t)count * sizeof(uint64_t));
    stack->length += count;
    return 0;
}

uint64_t sx_runtime_frame_pop(uint64_t *words, uint32_t count) {
    sx_frame_stack *stack = sx_current_frames();
    memset(words, 0, (size_t)count * sizeof(uint64_t));
    if (!stack) return 0;
    if (stack->length < count) {
        sx_set_error("a recursion frame stack underflowed");
        return 0;
    }
    stack->length -= count;
    memcpy(words, stack->words + stack->length, (size_t)count * sizeof(uint64_t));
    return 0;
}

/* Native stack bounds for recursive value functions, set per test. */
static char *sx_stack_base;
static size_t sx_stack_room;

/* A recursive value function's prologue: whether the native stack has room
 * for another frame. Recursion deep enough to exhaust it fails the test with
 * the function's name instead of crashing the executable. */
uint8_t sx_runtime_frame_room(const char *function) {
    char here;
    if (!sx_stack_base) return 1;
    size_t used = sx_stack_base > &here ? (size_t)(sx_stack_base - &here)
                                        : (size_t)(&here - sx_stack_base);
    if (used < sx_stack_room) return 1;
    sx_set_error("recursion in `%s` is too deep for the native stack", function);
    return 0;
}

/* The failure of a test which could not run, unlike one a test may expect. */
static int sx_not_run(int failed) { return 2 * failed; }

/* One run of a test, from `sx_sim_start` to `sx_sim_finish`. What the design
 * holds is in the globals of its object, so there is one at a time. */
typedef struct {
    sx_schedule schedule;
    /* Its processes, in `sx_test_process_ids`. */
    uint32_t begin, end;
    uint32_t initialization_cursor, initializer;
    int initializing;
    /* The groups run their members. */
    int grouped;
    /* Stimulus processes of the test which have not ended. */
    uint32_t foreground_running;
    /* Delta cycles since time last advanced or the design last settled. */
    uint64_t deltas;
    /* 0, or 1 for a test that failed, or 2 for one that could not run. */
    int result;
} sx_run;
static sx_run sx_this_run;

/* What a step of a run came to. */
typedef enum {
    /* There may be more to do at this time. */
    SX_RAN,
    /* There is not. */
    SX_SETTLED,
    /* The run is over; `result` says how. */
    SX_ENDED
} sx_progress;

/* Run the processes that are ready, and publish what they wrote. */
static sx_progress sx_delta_cycle(sx_run *run) {
    sx_schedule *schedule = &run->schedule;
    sx_process_state *state = schedule->state;
    uint32_t *resume_blocks = schedule->resume_blocks;
    int ran = 0;
    int finish = 0;
    uint64_t *ready = schedule->ready;
    /* The ready set does not change while its members run: what they wake
     * is ready in the next delta cycle. So a word of it is read once. */
    for (uint32_t first = sx_set_next(ready, 0); first < sx_process_count;
         first = sx_set_next(ready, (first | 63) + 1)) {
      uint64_t members = ready[first / 64];
      do {
        uint32_t process =
            (first & ~UINT32_C(63)) + (uint32_t)__builtin_ctzll(members);
        members &= members - 1;
        /* A process of hardware that may run takes none of the tests
         * below, before its run or after it: one branch each. */
        int plain = sx_plain(&state[process]);
        if (!plain) {
            if (state[process].stopped || state[process].suspended ||
                state[process].settling)
                continue;
        /* A process whose time has come runs in the first delta cycle
         * of that time, beside those an update due then wakes, as in
         * VHDL: it reads what they read. What it writes to a signal is
         * seen from the next delta cycle on, so the order changes
         * nothing. */
        }
        ran = 1;
        sx_current_process = process;
        sx_suspension_kind = SX_SUSPENSION_NONE;
        sx_process_entry entry = sx_process_entries[process];
        if (!entry) {
            run->result = sx_not_run(sx_fail_id("missing Process IR entry", process));
            return SX_ENDED;
        }
        uint8_t status =
            entry(resume_blocks[process], sx_process_contexts[process]);
        sx_current_process = UINT32_MAX;
        if (sx_design_failed()) {
            run->result = 1;
            return SX_ENDED;
        }
        /* Hardware that ran to its end is as it was: ready when woken. */
        if (plain & (status == SX_PROCESS_COMPLETED) &
            (sx_suspension_kind == SX_SUSPENSION_NONE))
            continue;
        if (status != SX_PROCESS_SUSPENDED && status != SX_PROCESS_SETTLING &&
            sx_suspension_kind != SX_SUSPENSION_NONE) {
            run->result = sx_not_run(sx_fail_id(
                "process registered a suspension but returned status", process));
            return SX_ENDED;
        }
        if (status == SX_PROCESS_COMPLETED) {
            state[process].stopped = sx_process_activations[process] != 1;
        } else if (status == SX_PROCESS_STOPPED) {
            /* `stop()` halts the test, which passes so far: every
             * process of it ends, not only the caller. A process
             * looping forever (a monitor, a free-running counter) kept
             * the test alive after the stimulus had stopped. */
            state[process].stopped = 1;
            finish = 1;
        } else if (status == SX_PROCESS_FINISHED) {
            state[process].stopped = 1;
            printf("finish at %llu fs\n", (unsigned long long)sx_now);
            finish = 1;
        } else if (status == SX_PROCESS_SUSPENDED) {
            if (sx_suspension_kind != SX_SUSPENSION_TIME &&
                sx_suspension_kind != SX_SUSPENSION_CONDITION) {
                run->result = sx_not_run(sx_fail_id(
                    "process suspended without a runtime resume record",
                    process));
                return SX_ENDED;
            }
            state[process].suspended = sx_suspension_kind;
            if (sx_suspension_kind == SX_SUSPENSION_CONDITION) {
                resume_blocks[process] = sx_condition_recheck_block;
            }
        } else if (status == SX_PROCESS_SETTLING) {
            if (sx_suspension_kind != SX_SUSPENSION_SETTLE) {
                run->result = sx_not_run(sx_fail_id(
                    "process settling without a settle runtime resume record",
                    process));
                return SX_ENDED;
            }
            sx_set_add(schedule->settling, process);
            state[process].settling = 1;
            resume_blocks[process] = sx_settle_resume_block;
        } else if (status == SX_PROCESS_UNSUPPORTED) {
            run->result = sx_not_run(sx_fail_process_block(
                "direct Process IR lowering is incomplete for process",
                process, resume_blocks[process]));
            return SX_ENDED;
        } else {
            run->result = sx_not_run(sx_fail_id("invalid Process IR entry status from process", process));
            return SX_ENDED;
        }
        sx_state_changed(schedule, process);
        if (state[process].stopped && sx_process_activations[process] == 0)
            --run->foreground_running;
      } while (members);
    }
    if (ran) {
        /* Most delta cycles have no transaction due. */
        if (sx_events && sx_events->due == sx_now &&
            sx_apply_due_events(schedule, schedule->next)) {
            run->result = 1;
            return SX_ENDED;
        }
        uint8_t changed = sx_publish();
        if (sx_design_failed()) {
            run->result = 1;
            return SX_ENDED;
        }
        if (finish) {
            sx_wave_sample(sx_now);
            return SX_ENDED;
        }
        /* A no-change commit is the fixed point even if a reactive entry
         * was conservatively queued once more from the previous delta.
         * Release foreground observers here so a self-sensitive clock
         * cannot keep them in the settling set forever. */
        if (!changed) {
            if (!run->initializing && sx_release_settling(schedule, schedule->next))
                run->deltas = 0;
        }
        /* Initialization uses the same continuation queue, but hardware
         * cannot observe a partially initialized root. A settle edge is
         * satisfied by publication alone at this earlier boundary. */
        if (run->initializing && run->initializer != UINT32_MAX &&
            !state[run->initializer].stopped) {
            if (sx_set_has(schedule->settling, run->initializer)) {
                sx_set_remove(schedule->settling, run->initializer);
                state[run->initializer].settling = 0;
                sx_set_add(schedule->next, run->initializer);
                run->deltas = 0;
            }
            if (changed && state[run->initializer].suspended == SX_SUSPENSION_CONDITION) {
                state[run->initializer].suspended = SX_SUSPENSION_NONE;
                sx_set_add(schedule->next, run->initializer);
            }
        }
        if (changed && !run->initializing)
            sx_wake(schedule, schedule->next);
        schedule->ready = schedule->next;
        schedule->next = ready;
        sx_set_clear(schedule->next);
        if (sx_delta_limit && ++run->deltas > sx_delta_limit) {
            run->result = sx_fail_delta_limit(schedule->ready);
            return SX_ENDED;
        }
        return SX_RAN;
    }
    return SX_SETTLED;
}

/* Go on with the start of the test: its next declaration, or after the last
 * all its processes. */
static sx_progress sx_start_next(sx_run *run) {
    sx_schedule *schedule = &run->schedule;
    sx_process_state *state = schedule->state;
    uint32_t *resume_blocks = schedule->resume_blocks;
    /* The declarations of the test that runs, one after the other in
     * the order of the object. Those of the other tests of the file
     * do not run, nor does their hardware: a test is a design of its
     * own, as a testbench of VHDL is elaborated by itself. */
    run->initializer = UINT32_MAX;
    while (run->initialization_cursor < sx_process_count) {
        uint32_t process = run->initialization_cursor++;
        if (sx_process_activations[process] != 2 ||
            state[process].unselected)
            continue;
        run->initializer = process;
        resume_blocks[process] = sx_process_initial_blocks[process];
        sx_set_add(schedule->ready, process);
        break;
    }
    if (run->initializer != UINT32_MAX) return SX_RAN;
    run->initializing = 0;
    /* What the initializers stored are the values the signals start
     * with, as VHDL's initial values: no event, and no old value
     * before them. A commit of nothing leaves the last one behind;
     * a clock declared high had a rising edge at time zero. */
    (void)sx_publish();
    if (sx_design_failed()) {
        run->result = 1;
        return SX_ENDED;
    }
    sx_process_start();
    /* The hardware of the test starts only now, after all its
     * declarations have run. */
    for (uint32_t process = 0; process < sx_process_count; ++process) {
        if (sx_process_activations[process] == 1 &&
            !state[process].unselected) {
            resume_blocks[process] = sx_process_initial_blocks[process];
            sx_set_add(schedule->ready, process);
        }
    }
    /* The processes of the test start with the hardware, in the
     * first delta cycle of time zero, as every process of VHDL runs
     * once at initialization: what one reads there is what the
     * signals start with, not what the design settles to. */
    for (uint32_t item = run->begin; item < run->end; ++item) {
        uint32_t process = sx_test_process_ids[item];
        if (sx_process_activations[process] == 0 && !state[process].stopped &&
            !state[process].suspended)
            sx_set_add(schedule->ready, process);
    }
    return SX_RAN;
}

/* Whether a test whose processes have ended has written all it scheduled.
 * Free-running reactive clocks may still have events forever, but they are
 * implementation support rather than a reason to keep the finished test
 * alive. */
static int sx_test_is_over(const sx_run *run) {
    if (run->initializing || run->foreground_running) return 0;
    for (sx_event *event = sx_events; event; event = event->next) {
        if (event->kind == SX_EVENT_WRITE && event->process < sx_process_count &&
            sx_process_activations[event->process] != 1)
            return 0;
    }
    return 1;
}

/* Apply what is due now, publish it and wake what waits for it. */
static sx_progress sx_apply_now(sx_run *run) {
    sx_schedule *schedule = &run->schedule;
    if (sx_apply_due_events(schedule, schedule->ready)) {
        run->result = 1;
        return SX_ENDED;
    }
    uint8_t changed = sx_publish();
    if (sx_design_failed()) {
        run->result = 1;
        return SX_ENDED;
    }
    if (changed && run->initializing && run->initializer != UINT32_MAX &&
        schedule->state[run->initializer].suspended == SX_SUSPENSION_CONDITION) {
        schedule->state[run->initializer].suspended = SX_SUSPENSION_NONE;
        sx_set_add(schedule->ready, run->initializer);
    }
    if (changed && !run->initializing) sx_wake(schedule, schedule->ready);
    return SX_RAN;
}

/* No event is left. What still waits for a condition waits forever. */
static void sx_out_of_events(sx_run *run) {
    const sx_schedule *schedule = &run->schedule;
    if (run->initializing) {
        run->result = sx_fail_process_block(
            "initializer has no future event for process", run->initializer,
            schedule->resume_blocks[run->initializer]);
        return;
    }
    for (uint32_t item = run->begin; item < run->end; ++item) {
        uint32_t process = sx_test_process_ids[item];
        if (schedule->state[process].suspended == SX_SUSPENSION_CONDITION) {
            run->result = sx_fail_process_block(
                "await condition has no future event for process", process,
                schedule->resume_blocks[process]);
            return;
        }
    }
}

/* Native code measures its recursion from the call into the simulator. */
static void sx_measure_stack(char *base) {
    struct rlimit limit;
    size_t size = (size_t)8 << 20;
    if (getrlimit(RLIMIT_STACK, &limit) == 0 && limit.rlim_cur != RLIM_INFINITY)
        size = (size_t)limit.rlim_cur;
    sx_stack_base = base;
    sx_stack_room = size - size / 4;
}

int sx_sim_start(uint32_t test) {
    char stack_base;
    sx_run *run = &sx_this_run;
    sx_schedule *schedule = &run->schedule;
    *run = (sx_run){.initializer = UINT32_MAX, .initializing = 1};
    sx_measure_stack(&stack_base);
    sx_clear_events();
    sx_clear_strings();
    sx_clear_frames();
    sx_clear_error();
    sx_now = 0;
    sx_sequence = 0;
    sx_current_process = UINT32_MAX;
    sx_suspension_kind = SX_SUSPENSION_NONE;
    sx_settle_resume_block = 0;
    sx_condition_recheck_block = 0;

    if (sx_process_abi_version != SX_PROCESS_ABI)
        return run->result = sx_not_run(sx_fail("unsupported Process IR runtime ABI"));
    if (test >= sx_test_count)
        return run->result = sx_not_run(sx_fail_id("invalid test descriptor", test));
    sx_running = 1;

    size_t bytes = sx_process_count ? (size_t)sx_process_count : 1;
    schedule->ready = sx_set_new();
    schedule->next = sx_set_new();
    schedule->settling = sx_set_new();
    schedule->plain = sx_set_new();
    schedule->state = calloc(bytes, sizeof(sx_process_state));
    schedule->resume_blocks = calloc(bytes, sizeof(uint32_t));
    if (!schedule->ready || !schedule->next || !schedule->settling ||
        !schedule->plain || !schedule->state || !schedule->resume_blocks ||
        !sx_group_waiters(sx_process_source_count)) {
        run->result = sx_not_run(sx_fail("cannot allocate Process IR ready queue"));
        return run->result;
    }
    sx_process_state *state = schedule->state;
    for (uint32_t process = 0; process < sx_process_count; ++process) {
        state[process].unselected = 1;
        state[process].foreground = sx_process_activations[process] != 1 &&
                                    sx_process_activations[process] != SX_GROUP;
    }
    uint32_t *resume_blocks = schedule->resume_blocks;

    /* A test draws the same numbers whichever ran before it. */
    sx_random_state = sx_random_start;
    sx_reset_test(sx_test_roots[test]);
    if (sx_error) {
        run->result = 1;
        return run->result;
    }
    sx_wave_begin_test();
    /* Reset initializes process storage and stages its input bindings. Publish
       those values and settle the initialized design before test stimulus
       starts, so no reactive process observes an uncommitted binding. */
    (void)sx_publish();
    if (sx_design_failed()) {
        run->result = 1;
        return run->result;
    }
    run->begin = sx_test_process_offsets[test];
    run->end = sx_test_process_offsets[test + 1];
    for (uint32_t item = run->begin; item < run->end; ++item) {
        uint32_t process = sx_test_process_ids[item];
        if (process >= sx_process_count) {
            run->result = sx_not_run(sx_fail_id("test references invalid process", process));
            return run->result;
        }
        /* A group waits for the second moment. */
        if (sx_process_activations[process] == SX_GROUP) continue;
        state[process].unselected = 0;
        sx_state_changed(schedule, process);
        if (sx_process_activations[process] == 0) ++run->foreground_running;
        resume_blocks[process] = sx_process_initial_blocks[process];
    }
    return 0;
}

void sx_sim_keep_on(void) { ++sx_this_run.foreground_running; }

int sx_sim_settle(void) {
    char stack_base;
    sx_run *run = &sx_this_run;
    sx_schedule *schedule = &run->schedule;
    sx_stack_base = &stack_base;
    for (;;) {
        sx_progress progress = sx_delta_cycle(run);
        if (progress == SX_ENDED) return 0;
        if (progress == SX_RAN) continue;

        run->deltas = 0;
        if (run->initializing && (run->initializer == UINT32_MAX ||
                                  schedule->state[run->initializer].stopped)) {
            if (sx_start_next(run) == SX_ENDED) return 0;
            continue;
        }
        /* A foreground drive resumes only after every reactive process it
         * awakened has reached quiescence at this simulation time. Keeping
         * this separate from a zero-delay event prevents the observer and DUT
         * from running in the same pre-commit batch. */
        if (!run->initializing && sx_release_settling(schedule, schedule->ready))
            continue;

        int over = sx_test_is_over(run);
        if (!over && sx_events && sx_events->due == sx_now) {
            /* The moment goes on, after `await 0ns`. */
            if (sx_apply_now(run) == SX_ENDED) return 0;
            continue;
        }
        /* A waveform records what a moment ends with. */
        if (!run->initializing) sx_wave_sample(sx_now);
        return !over;
    }
}

int sx_sim_next_due(uint64_t *time) {
    if (!sx_events) return 0;
    *time = sx_events->due;
    return 1;
}

int sx_sim_advance(uint64_t time) {
    char stack_base;
    sx_run *run = &sx_this_run;
    sx_stack_base = &stack_base;
    if (!run->grouped && !run->initializing) {
        /* In the first moment every process has run, and all have settled:
         * from here on the groups run their members. */
        run->grouped = 1;
        sx_start_groups(&run->schedule, run->begin, run->end);
    }
    sx_now = time;
    return sx_apply_now(run) != SX_ENDED;
}

/* Publish what came from outside beside what the last delta cycle published:
 * both changed in this one, so the events of both stay until the next. No
 * signal is written by both. */
static int sx_publish_beside(sx_run *run) {
    uint32_t before = sx_process_change_count;
    size_t bytes = before * sizeof(uint32_t);
    uint32_t *changes = malloc(bytes + 1);
    if (!changes) {
        run->result = sx_not_run(sx_fail("cannot allocate what changed"));
        return 0;
    }
    memcpy(changes, sx_process_changes, bytes);
    sx_process_change_count = 0;
    if (sx_apply_now(run) == SX_ENDED) {
        free(changes);
        return 0;
    }
    memcpy(sx_process_changes + sx_process_change_count, changes, bytes);
    sx_process_change_count += before;
    free(changes);
    return 1;
}

int sx_sim_publish(uint64_t time) {
    char stack_base;
    sx_run *run = &sx_this_run;
    sx_stack_base = &stack_base;
    if (time != sx_now) run->deltas = 0;
    sx_now = time;
    /* What came first is what the signals start with. */
    while (run->initializing) {
        sx_progress progress = sx_delta_cycle(run);
        if (progress == SX_SETTLED) progress = sx_start_next(run);
        if (progress == SX_ENDED) return 0;
    }
    return sx_publish_beside(run);
}

int sx_sim_run(void) {
    char stack_base;
    sx_run *run = &sx_this_run;
    sx_stack_base = &stack_base;
    sx_progress progress = sx_delta_cycle(run);
    if (progress == SX_ENDED) return -1;
    /* Nothing ran, so nothing ended the events of this delta cycle, nor
     * published what a tool put in it. */
    if (progress == SX_SETTLED && sx_apply_now(run) == SX_ENDED) return -1;
    return sx_set_next(run->schedule.ready, 0) < sx_process_count;
}

int sx_sim_step(uint64_t time) { return sx_sim_publish(time) ? sx_sim_run() : -1; }

int sx_sim_finish(void) {
    sx_run *run = &sx_this_run;
    sx_schedule *schedule = &run->schedule;
    sx_running = 0;
    sx_current_process = UINT32_MAX;
    sx_clear_events();
    sx_clear_strings();
    free(schedule->resume_blocks);
    free(schedule->state);
    free(schedule->plain);
    free(schedule->settling);
    free(schedule->next);
    free(schedule->ready);
    *schedule = (sx_schedule){0};
    return run->result;
}

int sx_runtime_run_test(uint32_t test) {
    if (sx_sim_start(test) == 0) {
        uint64_t due;
        while (sx_sim_settle()) {
            if (!sx_sim_next_due(&due)) {
                sx_out_of_events(&sx_this_run);
                break;
            }
            if (!sx_sim_advance(due)) break;
        }
    }
    return sx_sim_finish();
}
