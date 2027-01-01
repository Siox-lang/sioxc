#define SX_SERVE_VPI
#include "serve.h"
#include "vpi.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

/* The Verilog Procedural Interface to a Siox design, for a tool such as cocotb
 * (`serve.h` has the design). An instance is a module, a vector or a scalar a
 * reg, and a struct or a generate a generate scope, as Verilog-2005 has no
 * structs. A value has the four states of Verilog: `U`, `X`, `W` and `-` read
 * as x, `L` as 0 and `H` as 1; they can be written by their own names. */

typedef enum { SX_NODE, SX_RANGE, SX_LEFT, SX_RIGHT, SX_ITERATOR, SX_CALLBACK } sx_item_kind;

/* What a handle points to. */
typedef struct {
    sx_item_kind kind;
    sx_node *node;
} sx_item;

typedef struct {
    sx_item item;
    size_t count, at;
    vpiHandle found[];
} sx_iterator;

typedef struct {
    sx_item item;
    sx_call *call;
    s_cb_data data;
    s_vpi_time time;
    s_vpi_value value;
    /* The value when it was last called for a change. */
    char *last;
    int running, removed;
} sx_callback;

/* A write that waits for its time. */
typedef struct sx_later {
    sx_call *call;
    sx_node *node;
    uint64_t bits;
    char *text;
    struct sx_later *next;
} sx_later;
static sx_later *sx_laters;

static s_vpi_error_info sx_vpi_error;
static char sx_vpi_message[256];
/* What a call returned last as text or as a vector. */
static char *sx_vpi_text;
static size_t sx_vpi_room;
static char *sx_vpi_digits;
static size_t sx_vpi_digit_room;

static void *sx_vpi_need(void *old, size_t size) {
    void *memory = realloc(old, size ? size : 1);
    if (!memory) {
        fprintf(stderr, "%s: no memory\n", sx_outside_name);
        exit(2);
    }
    return memory;
}

static char *sx_vpi_buffer(char **buffer, size_t *room, size_t size) {
    if (size > *room) {
        *buffer = sx_vpi_need(*buffer, size);
        *room = size;
    }
    return *buffer;
}

static void sx_vpi_fail(const char *what, const char *why) {
    snprintf(sx_vpi_message, sizeof sx_vpi_message, "%s: %s", what, why);
    sx_vpi_error = (s_vpi_error_info){.state = vpiRun,
                                      .level = vpiError,
                                      .message = sx_vpi_message,
                                      .product = "siox",
                                      .code = "",
                                      .file = ""};
}

static void sx_vpi_fail_number(const char *function, int32_t number) {
    char why[64];
    snprintf(why, sizeof why, "%d is not supported here", (int)number);
    sx_vpi_fail(function, why);
}

/* Each call but `vpi_chk_error` forgets the error of the one before it. */
static void sx_vpi_enter(void) { sx_vpi_error.level = 0; }

/* The handles of a node: its own, its range, and the bounds of that. */
static vpiHandle sx_vpi_handle(sx_node *node, sx_item_kind kind) {
    if (!node) return 0;
    if (!node->own) {
        sx_item *items = sx_vpi_need(0, (SX_RIGHT + 1) * sizeof *items);
        for (int of = SX_NODE; of <= SX_RIGHT; ++of) items[of] = (sx_item){(sx_item_kind)of, node};
        node->own = items;
    }
    return (vpiHandle)((sx_item *)node->own + kind);
}

static sx_item *sx_vpi_item(vpiHandle handle) { return (sx_item *)handle; }

static sx_node *sx_vpi_node(vpiHandle handle) {
    return handle && sx_vpi_item(handle)->kind == SX_NODE ? sx_vpi_item(handle)->node : 0;
}

static int sx_vpi_is_value(const sx_node *node) {
    return node && (node->kind == SX_OBJECT || node->kind == SX_ELEMENT);
}

static uint32_t sx_vpi_kind(const sx_node *node) { return sx_object_kinds[node->entry]; }

static int32_t sx_vpi_type(const sx_node *node) {
    switch (node->kind) {
    case SX_SCOPE: return *sx_scope_entities[node->entry] ? vpiModule : vpiGenScope;
    case SX_ARRAY: return vpiRegArray;
    case SX_ELEMENT: return vpiRegBit;
    case SX_OBJECT: break;
    }
    switch (sx_vpi_kind(node)) {
    case SX_REAL: return vpiRealVar;
    case SX_ENUM: return vpiEnumVar;
    case SX_SMALL: return vpiIntegerVar;
    default: return vpiReg;
    }
}

static const char *sx_vpi_type_name(const sx_item *item) {
    if (item->kind == SX_RANGE) return "vpiRange";
    if (item->kind == SX_LEFT || item->kind == SX_RIGHT) return "vpiConstant";
    if (item->kind == SX_ITERATOR) return "vpiIterator";
    if (item->kind == SX_CALLBACK) return "vpiCallback";
    switch (sx_vpi_type(item->node)) {
    case vpiModule: return "vpiModule";
    case vpiGenScope: return "vpiGenScope";
    case vpiRegArray: return "vpiRegArray";
    case vpiRegBit: return "vpiRegBit";
    case vpiRealVar: return "vpiRealVar";
    case vpiEnumVar: return "vpiEnumVar";
    case vpiIntegerVar: return "vpiIntegerVar";
    default: return "vpiReg";
    }
}

/* The bits of a value; a whole number of 64 bits is a vector of these, as it
 * would lose its upper half as an integer of Verilog. */
static uint32_t sx_vpi_size(const sx_node *node) {
    if (node->kind == SX_ELEMENT) return 1;
    if (node->kind == SX_ARRAY) {
        uint32_t count = 0;
        for (const sx_node *child = node->first; child; child = child->next) ++count;
        return count;
    }
    if (node->kind != SX_OBJECT) return 0;
    switch (sx_vpi_kind(node)) {
    case SX_SYMBOLS: return sx_object_elements[node->entry];
    case SX_INTEGER: return 64;
    case SX_REAL: return 1;
    default: return 32;
    }
}

static int sx_vpi_is_vector(const sx_node *node) {
    return node->kind == SX_OBJECT &&
           (sx_vpi_kind(node) == SX_INTEGER || sx_object_vectors[node->entry]);
}

static int sx_vpi_has_range(const sx_node *node) {
    return node->kind == SX_ARRAY || sx_vpi_is_vector(node);
}

static int32_t sx_vpi_bound(const sx_node *node, int left) {
    if (node->kind == SX_ARRAY) return left ? node->first->label : node->last->label;
    if (sx_vpi_kind(node) == SX_INTEGER) return left ? 63 : 0;
    return (int32_t)(left ? sx_object_lefts[node->entry] : sx_object_rights[node->entry]);
}

/* Find a value of an enum in its list of `Name=code:number`, by its number or
 * else by its code, and give both. What a tool sees is the number, as the
 * source has it, in the 32 bits of an `int`. */
static const char *sx_vpi_enum_value(const sx_node *node, int by_number, uint64_t *code,
                                     uint64_t *number) {
    for (const char *at = sx_object_symbols[node->entry]; *at;) {
        char *end;
        uint64_t stored = strtoull(at + strcspn(at, "=") + 1, &end, 10);
        uint64_t written = (uint64_t)strtoll(end + 1, &end, 10);
        if (by_number ? (uint32_t)written == (uint32_t)*number : stored == *code) {
            *code = stored;
            *number = written;
            return at;
        }
        at = end + (*end == ' ');
    }
    return 0;
}

/* The value as digits 0, 1, x and z, the first the leftmost, and a zero. */
static char *sx_vpi_bits(const sx_node *node) {
    uint32_t size = sx_vpi_size(node);
    char *bits = sx_vpi_buffer(&sx_vpi_digits, &sx_vpi_digit_room, (size_t)size + 1);
    bits[size] = 0;
    if (sx_vpi_kind(node) != SX_SYMBOLS) {
        uint64_t value = sx_serve_get_word(node), code = value;
        if (sx_vpi_kind(node) == SX_ENUM) (void)sx_vpi_enum_value(node, 0, &code, &value);
        for (uint32_t bit = 0; bit < size; ++bit)
            bits[size - 1 - bit] = bit < 64 && value >> bit & 1 ? '1' : '0';
        return bits;
    }
    sx_serve_get(node, bits);
    for (uint32_t at = 0; at < size; ++at) switch (bits[at]) {
        case '0': case 'L': case 'F': bits[at] = '0'; break;
        case '1': case 'H': case 'T': bits[at] = '1'; break;
        case 'Z': bits[at] = 'z'; break;
        default: bits[at] = 'x';
        }
    return bits;
}

/* Write digits as those: as many as the value has. */
static const char *sx_vpi_put_bits(sx_node *node, char *bits, sx_put_how how) {
    uint32_t size = sx_vpi_size(node);
    if (sx_vpi_kind(node) != SX_SYMBOLS) {
        uint64_t value = 0;
        for (uint32_t at = 0; at < size; ++at)
            value = value << 1 | (bits[at] == '1' || bits[at] == 'H' || bits[at] == 'h');
        if (sx_vpi_kind(node) == SX_SMALL) value = (uint64_t)(int64_t)(int32_t)value;
        if (sx_vpi_kind(node) == SX_ENUM) {
            uint64_t number = value;
            /* A code that no value has is refused. */
            if (!sx_vpi_enum_value(node, 1, &value, &number)) value = UINT64_MAX;
        }
        return sx_serve_put_word(node, value, how);
    }
    const char *known = sx_object_symbols[node->entry];
    int truth = !strcmp(known, "FT"), two = strlen(known) == 2;
    for (uint32_t at = 0; at < size; ++at) {
        char digit = bits[at] >= 'a' && bits[at] <= 'z' ? (char)(bits[at] - 32) : bits[at];
        /* A type of two values has 0 for an unknown one. */
        if (two) digit = (digit == '1' || digit == 'H') ? '1' : '0';
        if (truth) digit = digit == '1' ? 'T' : 'F';
        bits[at] = digit;
    }
    return sx_serve_put(node, bits, how);
}

/* Handles. */

static int sx_vpi_matches(int32_t wanted, const sx_node *parent, const sx_node *node) {
    int32_t type = sx_vpi_type(node);
    if (wanted == vpiInternalScope) return node->kind == SX_SCOPE;
    if (parent->kind == SX_ARRAY) return wanted == vpiReg || wanted == vpiMemoryWord;
    if (wanted == vpiVariables)
        return type == vpiIntegerVar || type == vpiRealVar || type == vpiEnumVar;
    return type == wanted;
}

vpiHandle vpi_iterate(int32_t type, vpiHandle reference) {
    sx_vpi_enter();
    sx_node *node = sx_vpi_node(reference);
    if (reference && !node) return 0;
    size_t count = 0;
    sx_iterator *all = 0;
    for (int fill = 0; fill < 2; ++fill) {
        if (fill && !count) return 0;
        if (fill) {
            all = sx_vpi_need(0, sizeof *all + count * sizeof *all->found);
            *all = (sx_iterator){.item = {SX_ITERATOR, node}, .count = count};
        }
        count = 0;
        if (!node) {
            if (type != vpiModule && type != vpiInstance) return 0;
            if (fill) all->found[0] = sx_vpi_handle(sx_serve_top, SX_NODE);
            count = 1;
        } else if (type == vpiRange) {
            if (!sx_vpi_has_range(node)) return 0;
            if (fill) all->found[0] = sx_vpi_handle(node, SX_RANGE);
            count = 1;
        } else if (node->kind == SX_OBJECT) {
            if (!sx_object_vectors[node->entry] || (type != vpiRegBit && type != vpiBit)) return 0;
            int32_t left = sx_vpi_bound(node, 1);
            int32_t step = left < sx_vpi_bound(node, 0) ? 1 : -1;
            for (; count < sx_object_elements[node->entry]; ++count)
                if (fill)
                    all->found[count] = sx_vpi_handle(
                        sx_serve_element(node, left + step * (int32_t)count), SX_NODE);
        } else {
            for (sx_node *child = node->first; child; child = child->next) {
                if (!sx_vpi_matches(type, node, child)) continue;
                if (fill) all->found[count] = sx_vpi_handle(child, SX_NODE);
                ++count;
            }
        }
    }
    return (vpiHandle)all;
}

vpiHandle vpi_scan(vpiHandle iterator) {
    sx_vpi_enter();
    sx_iterator *all = (sx_iterator *)iterator;
    if (!all || all->item.kind != SX_ITERATOR) {
        sx_vpi_fail("vpi_scan", "not an iterator");
        return 0;
    }
    if (all->at < all->count) return all->found[all->at++];
    free(all);
    return 0;
}

vpiHandle vpi_handle(int32_t type, vpiHandle reference) {
    sx_vpi_enter();
    sx_item *item = sx_vpi_item(reference);
    if (item && (type == vpiLeftRange || type == vpiRightRange) &&
        (item->kind == SX_RANGE || (item->kind == SX_NODE && sx_vpi_has_range(item->node))))
        return sx_vpi_handle(item->node, type == vpiLeftRange ? SX_LEFT : SX_RIGHT);
    if (item && item->kind == SX_NODE && type == vpiParent)
        return sx_vpi_handle(item->node->parent, SX_NODE);
    if (item && item->kind == SX_NODE && (type == vpiScope || type == vpiModule)) {
        sx_node *node = item->node->parent;
        while (node && (node->kind != SX_SCOPE ||
                        (type == vpiModule && sx_vpi_type(node) != vpiModule)))
            node = node->parent;
        return sx_vpi_handle(node, SX_NODE);
    }
    sx_vpi_fail_number("vpi_handle", type);
    return 0;
}

vpiHandle vpi_handle_by_index(vpiHandle object, int32_t index) {
    sx_vpi_enter();
    sx_node *node = sx_vpi_node(object);
    return node ? sx_vpi_handle(sx_serve_element(node, index), SX_NODE) : 0;
}

/* The full name of a node, in the text that calls return. */
static char *sx_vpi_full_name(const sx_node *node) {
    size_t length = 1;
    const sx_node *outer = node;
    /* The name of an element of an array or a vector begins with that of the
     * array. */
    for (const sx_node *at = node; at; at = outer) {
        length += strlen(at->name) + 1;
        for (outer = at->parent; outer && outer->kind != SX_SCOPE;) outer = outer->parent;
    }
    char *text = sx_vpi_buffer(&sx_vpi_text, &sx_vpi_room, length);
    char *end = text + length - 1;
    *end = 0;
    for (const sx_node *at = node; at; at = outer) {
        size_t own = strlen(at->name);
        end -= own;
        memcpy(end, at->name, own);
        for (outer = at->parent; outer && outer->kind != SX_SCOPE;) outer = outer->parent;
        if (outer) *--end = '.';
    }
    return end;
}

vpiHandle vpi_handle_by_name(const char *name, vpiHandle scope) {
    sx_vpi_enter();
    sx_node *within = sx_vpi_node(scope);
    if (!within) return sx_vpi_handle(sx_serve_find(name), SX_NODE);
    const char *full = sx_vpi_full_name(within);
    size_t size = strlen(full) + strlen(name) + 2;
    char *whole = sx_vpi_need(0, size);
    snprintf(whole, size, "%s.%s", full, name);
    sx_node *found = sx_serve_find(whole);
    free(whole);
    return sx_vpi_handle(found, SX_NODE);
}

int32_t vpi_free_object(vpiHandle object) {
    sx_vpi_enter();
    /* The others are part of the design, or end by themselves. */
    if (object && sx_vpi_item(object)->kind == SX_ITERATOR) free(object);
    return 1;
}

int32_t vpi_release_handle(vpiHandle object) { return vpi_free_object(object); }

int32_t vpi_compare_objects(vpiHandle one, vpiHandle other) {
    sx_vpi_enter();
    return one == other;
}

/* Properties. */

int32_t vpi_get(int32_t property, vpiHandle object) {
    sx_vpi_enter();
    /* A femtosecond is the time step of every design. */
    if (property == vpiTimePrecision || property == vpiTimeUnit) return -15;
    const sx_item *item = sx_vpi_item(object);
    if (!item) {
        sx_vpi_fail_number("vpi_get without an object", property);
        return vpiUndefined;
    }
    if (item->kind != SX_NODE) {
        switch (property) {
        case vpiType:
            return item->kind == SX_RANGE      ? vpiRange
                   : item->kind == SX_ITERATOR ? vpiIterator
                   : item->kind == SX_CALLBACK ? vpiCallback
                                               : vpiConstant;
        case vpiConstType: return vpiDecConst;
        case vpiSigned: return 1;
        case vpiSize: return item->kind == SX_RANGE ? (int32_t)sx_vpi_size(item->node) : 32;
        }
    } else {
        const sx_node *node = item->node;
        switch (property) {
        case vpiType: return sx_vpi_type(node);
        case vpiSize: return (int32_t)sx_vpi_size(node);
        case vpiTopModule: return node == sx_serve_top;
        case vpiVector: return sx_vpi_is_vector(node);
        case vpiScalar: return sx_vpi_is_value(node) && !sx_vpi_is_vector(node);
        case vpiArray: return node->kind == SX_ARRAY;
        case vpiPacked: return 0;
        case vpiSigned: return node->kind == SX_OBJECT && sx_object_signed[node->entry];
        }
    }
    sx_vpi_fail_number("vpi_get", property);
    return vpiUndefined;
}

static char *sx_vpi_copied(const char *text) {
    size_t size = strlen(text) + 1;
    return memcpy(sx_vpi_buffer(&sx_vpi_text, &sx_vpi_room, size), text, size);
}

char *vpi_get_str(int32_t property, vpiHandle object) {
    sx_vpi_enter();
    const sx_item *item = sx_vpi_item(object);
    if (item && property == vpiType) return sx_vpi_copied(sx_vpi_type_name(item));
    if (item && item->kind == SX_NODE) {
        const sx_node *node = item->node;
        if (property == vpiName) return sx_vpi_copied(node->name);
        if (property == vpiFullName) return sx_vpi_full_name(node);
        if (property == vpiDefName && node->kind == SX_SCOPE)
            return sx_vpi_copied(sx_scope_entities[node->entry]);
    }
    sx_vpi_fail_number("vpi_get_str", property);
    return 0;
}

int32_t vpi_get_vlog_info(s_vpi_vlog_info *info) {
    sx_vpi_enter();
    *info = (s_vpi_vlog_info){sx_serve_argc, sx_serve_argv, "siox", sx_compiler_version};
    return 1;
}

int32_t vpi_chk_error(s_vpi_error_info *info) {
    if (info && sx_vpi_error.level) *info = sx_vpi_error;
    return sx_vpi_error.level;
}

/* Values. */

/* Digits of `each` bits: x or z where all of its bits are, and X or Z where
 * some are, as `%h` has it. */
static char *sx_vpi_grouped(const char *bits, unsigned each) {
    size_t size = strlen(bits), count = (size + each - 1) / each;
    char *text = sx_vpi_buffer(&sx_vpi_text, &sx_vpi_room, count + 1);
    size_t first = size - (count - 1) * each;
    for (size_t digit = 0; digit < count; ++digit) {
        size_t length = digit ? each : first;
        unsigned value = 0, unknown = 0, impedance = 0;
        for (size_t at = 0; at < length; ++at, ++bits) {
            value = value << 1 | (*bits == '1');
            unknown += *bits == 'x';
            impedance += *bits == 'z';
        }
        text[digit] = unknown == length     ? 'x'
                      : unknown             ? 'X'
                      : impedance == length ? 'z'
                      : impedance           ? 'Z'
                                            : "0123456789abcdef"[value];
    }
    text[count] = 0;
    return text;
}

/* The number in decimal digits, however long. */
static char *sx_vpi_decimal(const sx_node *node, const char *bits) {
    size_t size = strlen(bits);
    char *text = sx_vpi_buffer(&sx_vpi_text, &sx_vpi_room, size + 3);
    if (strspn(bits, "01") != size) {
        int all_z = strspn(bits, "z") == size;
        strcpy(text, strspn(bits, "x") == size ? "x" : all_z ? "z" : strchr(bits, 'x') ? "X" : "Z");
        return text;
    }
    int negative = sx_object_signed[node->entry] && *bits == '1' && node->kind == SX_OBJECT;
    /* The amount of a negative number is its complement and one more: the bits
     * up to the lowest one stay. */
    const char *lowest = negative ? strrchr(bits, '1') : bits;
    char *end = text + size + 2, *digits = end - 1;
    *end = 0;
    *digits = '0';
    for (const char *bit = bits; *bit; ++bit) {
        unsigned carry = (*bit == '1') != (negative && bit < lowest);
        for (char *digit = end; digit-- != digits;) {
            unsigned twice = 2u * (unsigned)(*digit - '0') + carry;
            *digit = (char)('0' + twice % 10);
            carry = twice / 10;
        }
        if (carry) *--digits = '1';
    }
    if (negative) *--digits = '-';
    return digits;
}

static int32_t sx_vpi_integer(const char *bits) {
    size_t size = strlen(bits);
    uint32_t value = 0;
    for (size_t at = size > 32 ? size - 32 : 0; at < size; ++at)
        value = value << 1 | (bits[at] == '1');
    return (int32_t)value;
}

static s_vpi_vecval *sx_vpi_vector(const char *bits) {
    size_t size = strlen(bits), count = (size + 31) / 32;
    s_vpi_vecval *words = (s_vpi_vecval *)(void *)sx_vpi_buffer(&sx_vpi_text, &sx_vpi_room,
                                                                count * sizeof *words);
    memset(words, 0, count * sizeof *words);
    for (size_t at = 0; at < size; ++at) {
        char digit = bits[size - 1 - at];
        words[at / 32].aval |= (uint32_t)(digit == '1' || digit == 'x') << (at % 32);
        words[at / 32].bval |= (uint32_t)(digit == 'z' || digit == 'x') << (at % 32);
    }
    return words;
}

/* Eight bits are a character; those that are zero are left out. */
static char *sx_vpi_characters(const char *bits) {
    size_t size = strlen(bits), count = (size + 7) / 8, used = 0;
    char *text = sx_vpi_buffer(&sx_vpi_text, &sx_vpi_room, count + 1);
    for (size_t at = 0, end = size - (count - 1) * 8; at < size; end += 8) {
        unsigned value = 0;
        for (; at < end; ++at) value = value << 1 | (bits[at] == '1');
        if (value) text[used++] = (char)value;
    }
    text[used] = 0;
    return text;
}

/* The name of the value that an enum has. */
static char *sx_vpi_variant(const sx_node *node) {
    uint64_t code = sx_serve_get_word(node), number;
    const char *found = sx_vpi_enum_value(node, 0, &code, &number);
    size_t length = found ? strcspn(found, "=") : 0;
    char *text = sx_vpi_buffer(&sx_vpi_text, &sx_vpi_room, length + 1);
    if (found) memcpy(text, found, length);
    text[length] = 0;
    return text;
}

static double sx_vpi_real(const sx_node *node) {
    double value;
    uint64_t word = sx_serve_get_word(node);
    if (sx_vpi_kind(node) != SX_REAL) return (double)(int64_t)word;
    memcpy(&value, &word, sizeof value);
    return value;
}

void vpi_get_value(vpiHandle object, s_vpi_value *value) {
    sx_vpi_enter();
    const sx_item *item = sx_vpi_item(object);
    if (item && (item->kind == SX_LEFT || item->kind == SX_RIGHT)) {
        int32_t bound = sx_vpi_bound(item->node, item->kind == SX_LEFT);
        if (value->format == vpiObjTypeVal) value->format = vpiIntVal;
        if (value->format == vpiIntVal) {
            value->value.integer = bound;
        } else if (value->format == vpiDecStrVal) {
            value->value.str = sx_vpi_buffer(&sx_vpi_text, &sx_vpi_room, 16);
            snprintf(value->value.str, 16, "%d", (int)bound);
        } else {
            sx_vpi_fail_number("vpi_get_value of a bound", value->format);
            value->value.other = 0;
        }
        return;
    }
    sx_node *node = sx_vpi_node(object);
    if (!sx_vpi_is_value(node)) {
        sx_vpi_fail("vpi_get_value", "it has no value");
        value->value.other = 0;
        return;
    }
    uint32_t kind = sx_vpi_kind(node);
    if (value->format == vpiObjTypeVal)
        value->format = kind == SX_REAL                    ? vpiRealVal
                        : kind != SX_SYMBOLS && kind != SX_INTEGER ? vpiIntVal
                        : sx_vpi_is_vector(node)           ? vpiVectorVal
                                                           : vpiScalarVal;
    if (kind == SX_REAL && value->format != vpiRealVal) {
        double real = sx_vpi_real(node);
        if (value->format == vpiIntVal) {
            value->value.integer = (int32_t)(real < 0 ? real - 0.5 : real + 0.5);
        } else {
            sx_vpi_fail_number("vpi_get_value of a real", value->format);
            value->value.other = 0;
        }
        return;
    }
    const char *bits = sx_vpi_bits(node);
    switch (value->format) {
    case vpiBinStrVal: value->value.str = (char *)bits; break;
    case vpiOctStrVal: value->value.str = sx_vpi_grouped(bits, 3); break;
    case vpiHexStrVal: value->value.str = sx_vpi_grouped(bits, 4); break;
    case vpiDecStrVal: value->value.str = sx_vpi_decimal(node, bits); break;
    case vpiIntVal: value->value.integer = sx_vpi_integer(bits); break;
    case vpiVectorVal: value->value.vector = sx_vpi_vector(bits); break;
    case vpiStringVal:
        value->value.str = kind == SX_ENUM ? sx_vpi_variant(node) : sx_vpi_characters(bits);
        break;
    case vpiRealVal:
        value->value.real = kind == SX_SYMBOLS ? sx_vpi_integer(bits) : sx_vpi_real(node);
        break;
    case vpiScalarVal: {
        char last = bits[strlen(bits) - 1];
        value->value.scalar = last == '0' ? vpi0 : last == '1' ? vpi1 : last == 'z' ? vpiZ : vpiX;
        break;
    }
    case vpiSuppressVal: break;
    default:
        sx_vpi_fail_number("vpi_get_value", value->format);
        value->value.other = 0;
    }
}

/* The digits of a number in text, `each` bits a digit, for `size` bits. One
 * that is too short goes on with its first digit if that is x or z, else with
 * zeros. */
static int sx_vpi_spread(char *bits, uint32_t size, const char *text, unsigned each) {
    size_t at = size;
    char fill = '0';
    for (const char *digit = text + strlen(text); digit-- != text;) {
        if (*digit == '_') continue;
        unsigned value = 0;
        char same = 0;
        if (*digit >= '0' && *digit <= '9') value = (unsigned)(*digit - '0');
        else if (each == 4 && strchr("abcdefABCDEF", *digit)) value = (unsigned)(*digit & 7) + 9;
        else if (strchr("xXzZ", *digit) || (each == 1 && strchr("uUwWlLhH-", *digit))) same = *digit;
        else return 0;
        if (!same && value >> each) return 0;
        for (unsigned bit = 0; bit < each && at; ++bit)
            bits[--at] = same ? same : value >> bit & 1 ? '1' : '0';
        fill = same && strchr("xXzZ", same) ? same : '0';
    }
    while (at) bits[--at] = fill;
    return 1;
}

static int sx_vpi_from_decimal(char *bits, uint32_t size, const char *text) {
    int negative = *text == '-';
    text += negative;
    if (!*text || strspn(text, "0123456789") != strlen(text)) return 0;
    char *left = sx_vpi_need(0, strlen(text) + 1);
    strcpy(left, text);
    int borrow = negative;
    for (uint32_t at = size; at-- != 0;) {
        unsigned rest = 0;
        for (char *digit = left; *digit; ++digit) {
            rest = rest * 10 + (unsigned)(*digit - '0');
            *digit = (char)('0' + rest / 2);
            rest %= 2;
        }
        /* The complement, and one more. */
        int bit = negative ? (int)!rest + borrow : (int)rest;
        borrow = negative && bit == 2;
        bits[at] = bit & 1 ? '1' : '0';
    }
    free(left);
    return 1;
}

/* Make digits of any form of a value. */
static const char *sx_vpi_digits_of(char *bits, uint32_t size, const s_vpi_value *value) {
    int good = 1;
    bits[size] = 0;
    switch (value->format) {
    case vpiBinStrVal: good = sx_vpi_spread(bits, size, value->value.str, 1); break;
    case vpiOctStrVal: good = sx_vpi_spread(bits, size, value->value.str, 3); break;
    case vpiHexStrVal: good = sx_vpi_spread(bits, size, value->value.str, 4); break;
    case vpiDecStrVal: good = sx_vpi_from_decimal(bits, size, value->value.str); break;
    case vpiIntVal:
        for (uint32_t at = 0; at < size; ++at)
            bits[size - 1 - at] = value->value.integer >> (at < 31 ? at : 31) & 1 ? '1' : '0';
        break;
    case vpiScalarVal: {
        static const char digits[] = "01zxHL-";
        memset(bits, '0', size);
        good = value->value.scalar >= vpi0 && value->value.scalar <= vpiDontCare;
        if (good) bits[size - 1] = digits[value->value.scalar];
        break;
    }
    case vpiVectorVal:
        for (uint32_t at = 0; at < size; ++at) {
            const s_vpi_vecval *word = &value->value.vector[at / 32];
            unsigned state = (word->aval >> (at % 32) & 1) | (word->bval >> (at % 32) & 1) << 1;
            bits[size - 1 - at] = "01zx"[state];
        }
        break;
    case vpiStringVal: {
        const char *text = value->value.str;
        size_t length = strlen(text);
        for (uint32_t at = 0; at < size; ++at) {
            unsigned character = at / 8 < length ? (unsigned char)text[length - 1 - at / 8] : 0;
            bits[size - 1 - at] = character >> (at % 8) & 1 ? '1' : '0';
        }
        break;
    }
    default: return "this form of value is not supported";
    }
    return good ? 0 : "the text is no value";
}

static const char *sx_vpi_put(sx_node *node, uint64_t word, char *text, sx_put_how how) {
    return text ? sx_vpi_put_bits(node, text, how) : sx_serve_put_word(node, word, how);
}

static void sx_vpi_forget_later(sx_later *later) {
    for (sx_later **link = &sx_laters; *link; link = &(*link)->next)
        if (*link == later) {
            *link = later->next;
            break;
        }
    free(later->text);
    free(later);
}

static void sx_vpi_put_later(sx_call *call) {
    sx_later *later = call->own;
    const char *error = sx_vpi_put(later->node, later->bits, later->text, SX_PUT_DEPOSIT);
    if (error) sx_serve_refuse(sx_vpi_full_name(later->node), error);
    sx_vpi_forget_later(later);
}

static uint64_t sx_vpi_delay(const s_vpi_time *time) {
    if (!time) return 0;
    if (time->type == vpiScaledRealTime) return time->real > 0 ? (uint64_t)(time->real + 0.5) : 0;
    return (uint64_t)time->high << 32 | time->low;
}

vpiHandle vpi_put_value(vpiHandle object, s_vpi_value *value, s_vpi_time *time, int32_t flags) {
    sx_vpi_enter();
    sx_node *node = sx_vpi_node(object);
    int32_t way = flags & ~vpiReturnEvent;
    if (!sx_vpi_is_value(node)) {
        sx_vpi_fail("vpi_put_value", "it has no value");
        return 0;
    }
    if (way < vpiNoDelay || way > vpiReleaseFlag) {
        sx_vpi_fail_number("vpi_put_value with flag", way);
        return 0;
    }
    const char *error = 0;
    char *text = 0;
    uint64_t word = 0;
    if (sx_vpi_kind(node) == SX_REAL) {
        double real = value->value.real;
        if (value->format == vpiIntVal) real = value->value.integer;
        else if (value->format != vpiRealVal && way != vpiReleaseFlag)
            error = "a real is written as one";
        memcpy(&word, &real, sizeof word);
    } else if (way == vpiReleaseFlag) {
        text = strcpy(sx_vpi_need(0, (size_t)sx_vpi_size(node) + 1), sx_vpi_bits(node));
    } else {
        s_vpi_value whole = {.format = vpiIntVal};
        if (value->format == vpiRealVal) {
            double real = value->value.real;
            whole.value.integer = (int32_t)(real < 0 ? real - 0.5 : real + 0.5);
            value = &whole;
        }
        text = sx_vpi_need(0, (size_t)sx_vpi_size(node) + 1);
        error = sx_vpi_digits_of(text, sx_vpi_size(node), value);
    }
    uint64_t delay = way >= vpiInertialDelay && way <= vpiPureTransportDelay ? sx_vpi_delay(time) : 0;
    uint64_t due = sx_serve_now() + delay;
    /* What it was to become is replaced: all of it, or what comes no sooner. */
    for (sx_later *later = sx_laters, *next; !error && later; later = next) {
        next = later->next;
        if (later->node != node ||
            !(way == vpiInertialDelay || (way == vpiTransportDelay && later->call->time >= due)))
            continue;
        sx_serve_remove(later->call);
        sx_vpi_forget_later(later);
    }
    if (!error && delay) {
        sx_later *later = sx_vpi_need(0, sizeof *later);
        *later = (sx_later){.node = node, .bits = word, .text = text, .next = sx_laters};
        later->call = sx_serve_call(SX_WHEN_DUE, node, due, sx_vpi_put_later, later);
        sx_laters = later;
        text = 0;
    } else if (!error) {
        error = sx_vpi_put(node, word, text,
                           way == vpiForceFlag     ? SX_PUT_FORCE
                           : way == vpiReleaseFlag ? SX_PUT_RELEASE
                           : way == vpiNoDelay     ? SX_PUT_NOW
                                                   : SX_PUT_DEPOSIT);
    }
    free(text);
    if (error) {
        const char *name = sx_vpi_full_name(node);
        sx_vpi_fail(name, error);
        sx_serve_refuse(name, error);
    }
    /* What was forced has this value once it is released. */
    if (!error && way == vpiReleaseFlag && value && value->format != vpiSuppressVal)
        vpi_get_value(object, value);
    return 0;
}

/* Time and control. */

static void sx_vpi_tell_time(s_vpi_time *time) {
    uint64_t now = sx_serve_now();
    time->high = (uint32_t)(now >> 32);
    time->low = (uint32_t)now;
    time->real = (double)now;
}

void vpi_get_time(vpiHandle object, s_vpi_time *time) {
    (void)object;
    sx_vpi_enter();
    sx_vpi_tell_time(time);
}

int32_t vpi_control(int32_t operation, ...) {
    sx_vpi_enter();
    /* There is nobody to go on after a stop. */
    if (operation == vpiFinish || operation == vpiStop) {
        sx_serve_stop();
        return 1;
    }
    sx_vpi_fail_number("vpi_control", operation);
    return 0;
}

int32_t vpi_vprintf(const char *format, va_list arguments) { return vprintf(format, arguments); }

int32_t vpi_printf(const char *format, ...) {
    va_list arguments;
    va_start(arguments, format);
    int32_t length = vpi_vprintf(format, arguments);
    va_end(arguments);
    return length;
}

int32_t vpi_flush(void) { return fflush(stdout); }

vpiHandle vpi_register_systf(const s_vpi_systf_data *task) {
    sx_vpi_enter();
    sx_vpi_fail(task && task->tfname ? task->tfname : "vpi_register_systf",
                "Siox has no system tasks");
    return 0;
}

/* Callbacks. */

static void sx_vpi_free_callback(sx_callback *callback) {
    free(callback->last);
    free(callback);
}

/* The value a callback for changes compares: another of the nine values can be
 * the same one of four. A real has no such digits. Whether it changed. */
static int sx_vpi_note(sx_callback *callback) {
    const sx_node *node = callback->item.node;
    char number[24];
    const char *now = number;
    if (sx_vpi_kind(node) == SX_REAL)
        snprintf(number, sizeof number, "%llx", (unsigned long long)sx_serve_get_word(node));
    else
        now = sx_vpi_bits(node);
    if (callback->last && !strcmp(callback->last, now)) return 0;
    callback->last = strcpy(sx_vpi_need(callback->last, strlen(now) + 1), now);
    return 1;
}

static void sx_vpi_run(sx_call *call) {
    sx_callback *callback = call->own;
    int again = call->when == SX_WHEN_CHANGED;
    if (again && !sx_vpi_note(callback)) return;
    s_cb_data data = callback->data;
    s_vpi_time time = callback->time;
    s_vpi_value value = callback->value;
    sx_vpi_tell_time(&time);
    if (data.time) data.time = &time;
    if (again && data.value) {
        data.value = &value;
        if (value.format != vpiSuppressVal) vpi_get_value(data.obj, &value);
    }
    callback->running = 1;
    data.cb_rtn(&data);
    callback->running = 0;
    if (!again || callback->removed) sx_vpi_free_callback(callback);
}

vpiHandle vpi_register_cb(s_cb_data *data) {
    sx_vpi_enter();
    sx_when when;
    uint64_t time = 0;
    sx_node *node = 0;
    switch (data->reason) {
    case cbValueChange:
        when = SX_WHEN_CHANGED;
        node = sx_vpi_node(data->obj);
        if (sx_vpi_is_value(node)) break;
        sx_vpi_fail("vpi_register_cb", "only a value can change");
        return 0;
    case cbReadWriteSynch: when = SX_WHEN_SETTLED; break;
    case cbReadOnlySynch: when = SX_WHEN_READ_ONLY; break;
    case cbNextSimTime: when = SX_WHEN_NEXT_TIME; break;
    case cbAfterDelay:
        when = SX_WHEN_DUE;
        time = sx_serve_now() + sx_vpi_delay(data->time);
        break;
    case cbEndOfCompile:
    case cbStartOfSimulation: when = SX_WHEN_STARTED; break;
    case cbEndOfSimulation: when = SX_WHEN_ENDED; break;
    default:
        sx_vpi_fail_number("vpi_register_cb for reason", data->reason);
        return 0;
    }
    sx_callback *callback = sx_vpi_need(0, sizeof *callback);
    *callback = (sx_callback){.item = {SX_CALLBACK, node}, .data = *data};
    if (data->time) callback->time = *data->time;
    if (data->value) callback->value = *data->value;
    callback->call = sx_serve_call(when, node, time, sx_vpi_run, callback);
    if (when == SX_WHEN_CHANGED) (void)sx_vpi_note(callback);
    return (vpiHandle)callback;
}

int32_t vpi_remove_cb(vpiHandle handle) {
    sx_vpi_enter();
    sx_callback *callback = (sx_callback *)handle;
    if (!callback || callback->item.kind != SX_CALLBACK) {
        sx_vpi_fail("vpi_remove_cb", "not a callback");
        return 0;
    }
    if (callback->removed) return 1;
    callback->removed = 1;
    sx_serve_remove(callback->call);
    if (!callback->running) sx_vpi_free_callback(callback);
    return 1;
}
