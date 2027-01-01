#define _GNU_SOURCE
#include "outside.h"
#include "process.h"

#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>

extern const uint32_t sx_outside_port_signals[];
/* The signal with the higher bits of each element's code, or UINT32_MAX. */
extern const uint32_t sx_outside_port_companions[];
/* The bits an element has in the port's own signal. */
extern const uint32_t sx_outside_port_fields[];
extern uint64_t sx_read_word(uint32_t signal, uint32_t word);

/* Room for the value and for the companion of the widest port. */
static uint64_t *sx_outside_value;
static uint64_t *sx_outside_rest;
static int sx_outside_failed;

/* The block and its place in the host, once it has one. */
static char *sx_outside_where;

const char *sx_outside_label(void) { return sx_outside_where ? sx_outside_where : sx_outside_name; }

void sx_outside_place_at(const char *path) {
    size_t room = strlen(sx_outside_name) + (path ? strlen(path) : 0) + 4;
    if (!path || !(sx_outside_where = malloc(room))) return;
    snprintf(sx_outside_where, room, "%s (%s)", sx_outside_name, path);
}

static int sx_outside_copy(int from, int to) {
    char part[1 << 16];
    for (ssize_t got; (got = read(from, part, sizeof part)) != 0;) {
        if (got < 0) return 0;
        for (ssize_t done = 0, put; done < got; done += put)
            if ((put = write(to, part + done, (size_t)(got - done))) <= 0) return 0;
    }
    return 1;
}

void *sx_outside_another(const char *name, const char **error) {
    Dl_info own;
    /* The loader takes a file it has loaded for the same library, so this is a
     * file of its own, in memory. It stays open: the next one would have its
     * name, by which the loader knows it too. */
    int from = dladdr(sx_outside_name, &own) ? open(own.dli_fname, O_RDONLY | O_CLOEXEC) : -1;
    int to = from < 0 ? -1 : memfd_create(sx_outside_name, MFD_CLOEXEC);
    int copied = to >= 0 && sx_outside_copy(from, to);
    *error = strerror(errno);
    if (from >= 0) close(from);
    if (!copied) {
        if (to >= 0) close(to);
        return 0;
    }
    char path[64];
    snprintf(path, sizeof path, "/proc/self/fd/%d", to);
    void *library = dlopen(path, RTLD_NOW | RTLD_LOCAL);
    void *found = library ? dlsym(library, name) : 0;
    if (!found) *error = dlerror();
    return found;
}

static size_t sx_outside_words(uint64_t bits) { return (size_t)((bits + 63) / 64); }

static int sx_outside_fail(void) {
    if (!sx_outside_failed) sx_outside_report(sx_outside_label(), sx_runtime_error());
    sx_outside_failed = 1;
    return 0;
}

int sx_outside_start(void) {
    size_t most = 1;
    for (uint32_t port = 0; port < sx_outside_port_count; ++port) {
        uint32_t field = sx_outside_port_fields[port];
        uint32_t each = field > sx_companion_bits() ? field : sx_companion_bits();
        size_t words = sx_outside_words((uint64_t)sx_outside_port_widths[port] * each);
        if (words > most) most = words;
    }
    sx_outside_value = malloc(most * sizeof(uint64_t));
    sx_outside_rest = malloc(most * sizeof(uint64_t));
    if (!sx_outside_value || !sx_outside_rest) {
        fprintf(stderr, "%s: no memory for its ports\n", sx_outside_label());
        return 1;
    }
    sx_outside_failed = 0;
    if (sx_sim_start(0)) return !sx_outside_fail();
    sx_sim_keep_on();
    return 0;
}

int sx_outside_step(uint64_t time) {
    int more = sx_outside_failed ? -1 : sx_sim_step(time);
    if (more < 0) (void)sx_outside_fail();
    return more;
}

int sx_outside_finish(void) {
    int result = sx_sim_finish();
    free(sx_outside_value);
    free(sx_outside_rest);
    sx_outside_value = 0;
    sx_outside_rest = 0;
    free(sx_outside_where);
    sx_outside_where = 0;
    return result || sx_outside_failed;
}

static uint64_t sx_outside_bit(const uint64_t *words, uint64_t at) {
    return words[at / 64] >> (at % 64) & 1u;
}

static void sx_outside_read(uint32_t signal, uint64_t bits, uint64_t *words) {
    for (uint32_t word = 0; word < sx_outside_words(bits); ++word)
        words[word] = sx_read_word(signal, word);
}

void sx_outside_get(uint32_t port, char *symbols) {
    uint32_t width = sx_outside_port_widths[port];
    uint32_t field = sx_outside_port_fields[port];
    uint32_t companion = sx_outside_port_companions[port];
    uint32_t groups = companion == UINT32_MAX ? 0 : sx_companion_bits();
    const char *known = sx_outside_port_symbols[port];
    size_t codes = strlen(known);
    sx_outside_read(sx_outside_port_signals[port], (uint64_t)width * field, sx_outside_value);
    if (groups) sx_outside_read(companion, (uint64_t)width * groups, sx_outside_rest);
    for (uint32_t element = 0; element < width; ++element) {
        uint64_t code = 0;
        for (uint32_t bit = 0; bit < field; ++bit)
            code |= sx_outside_bit(sx_outside_value, (uint64_t)element * field + bit) << bit;
        for (uint32_t group = 0; group < groups; ++group)
            code |= sx_outside_bit(sx_outside_rest, sx_companion_bit(width, element, group))
                    << (field + group);
        symbols[width - 1 - element] = code < codes ? known[code] : known[0];
    }
}

int sx_outside_put(uint32_t port, const char *symbols) {
    uint32_t width = sx_outside_port_widths[port];
    uint32_t field = sx_outside_port_fields[port];
    uint32_t companion = sx_outside_port_companions[port];
    uint32_t groups = companion == UINT32_MAX ? 0 : sx_companion_bits();
    const char *known = sx_outside_port_symbols[port];
    memset(sx_outside_value, 0, sx_outside_words((uint64_t)width * field) * sizeof(uint64_t));
    memset(sx_outside_rest, 0, sx_outside_words((uint64_t)width * groups) * sizeof(uint64_t));
    for (uint32_t element = 0; element < width; ++element) {
        char symbol = symbols[width - 1 - element];
        const char *found = symbol ? strchr(known, symbol) : 0;
        if (!found) return 0;
        uint64_t code = (uint64_t)(found - known);
        if (code >> (field + groups)) return 0;
        for (uint32_t bit = 0; bit < field; ++bit) {
            uint64_t at = (uint64_t)element * field + bit;
            sx_outside_value[at / 64] |= (code >> bit & 1u) << (at % 64);
        }
        for (uint32_t group = 0; group < groups; ++group) {
            uint64_t at = sx_companion_bit(width, element, group);
            sx_outside_rest[at / 64] |= (code >> (field + group) & 1u) << (at % 64);
        }
    }
    sx_deposit(sx_outside_port_signals[port], sx_outside_value);
    if (groups) sx_deposit(companion, sx_outside_rest);
    return 1;
}

/* The number at `place` of `list`: 0 if it has none there. */
static int sx_outside_at(const char *list, uint32_t place, uint64_t *number) {
    for (; *list; --place) {
        char *end;
        *number = strtoull(list, &end, 10);
        if (!place) return 1;
        list = end + (*end == ' ');
    }
    return 0;
}

static int sx_outside_find(const char *list, uint64_t wanted, uint32_t *place) {
    uint64_t number;
    for (*place = 0; sx_outside_at(list, *place, &number); ++*place)
        if (number == wanted) return 1;
    return 0;
}

int sx_outside_get_place(uint32_t port, uint32_t *place) {
    uint32_t field = sx_outside_port_fields[port];
    uint32_t companion = sx_outside_port_companions[port];
    uint64_t code = sx_read_word(sx_outside_port_signals[port], 0);
    if (companion != UINT32_MAX) code |= sx_read_word(companion, 0) << field;
    return sx_outside_find(sx_outside_port_codes[port], code, place);
}

int sx_outside_get_number(uint32_t port, uint64_t *number) {
    uint32_t place;
    return sx_outside_get_place(port, &place) &&
           sx_outside_at(sx_outside_port_numbers[port], place, number);
}

int sx_outside_put_number(uint32_t port, uint64_t number) {
    uint32_t place;
    return sx_outside_find(sx_outside_port_numbers[port], number, &place) &&
           sx_outside_put_place(port, place);
}

int sx_outside_put_place(uint32_t port, uint32_t place) {
    uint32_t field = sx_outside_port_fields[port];
    uint32_t companion = sx_outside_port_companions[port];
    uint64_t code;
    if (!sx_outside_at(sx_outside_port_codes[port], place, &code)) return 0;
    uint64_t low = field < 64 ? code & ((uint64_t)1 << field) - 1 : code;
    sx_deposit(sx_outside_port_signals[port], &low);
    if (companion != UINT32_MAX) {
        uint64_t rest = code >> field;
        sx_deposit(companion, &rest);
    }
    return 1;
}

uint64_t sx_outside_get_word(uint32_t port) {
    return sx_read_word(sx_outside_port_signals[port], 0);
}

void sx_outside_put_word(uint32_t port, uint64_t value) {
    sx_deposit(sx_outside_port_signals[port], &value);
}
