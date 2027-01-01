#include "outside.h"
#include "vhpi.h"

#include <stdlib.h>
#include <string.h>

/* The block inside a VHDL simulation. Its delta cycles are the host's: it runs
 * one in each where an input changed or its own last one left more to do, and
 * what that wrote to an output the host has in the next. So its signals change
 * when those of the same VHDL would. Hardware has no delays of its own
 * (E-P003), so nothing else makes it run. */

static const char sx_std_logic[] = "UX01ZWLH-";

static vhpiHandleT *sx_host_ports;
/* The value each output last gave to the host. */
static char **sx_host_given;
/* Room for the widest port, as characters and as the host's numbers. */
static char *sx_host_symbols;
static uint32_t *sx_host_numbers;
/* A signal of the shell: its change makes the host have a next delta cycle. */
static vhpiHandleT sx_host_again;
static uint32_t sx_host_turn;
/* One when the block runs at the end of this delta cycle. */
static int sx_host_waiting;
static int sx_host_stopped;
/* The host's unit of time in femtoseconds. */
static uint64_t sx_host_unit = 1;

static void sx_host_end_of_processes(const vhpiCbDataT *data);

static void sx_host_fail(const char *what, const char *name) {
    if (!sx_host_stopped) vhpi_assert(vhpiFailure, "%s: %s%s", sx_outside_label(), what, name);
    sx_host_stopped = 1;
}

static uint64_t sx_host_now(void) {
    vhpiTimeT time = {0, 0};
    long cycles = 0;
    vhpi_get_time(&time, &cycles);
    return ((uint64_t)(uint32_t)time.high << 32 | time.low) * sx_host_unit;
}

static vhpiHandleT sx_host_call(int32_t reason, void (*routine)(const vhpiCbDataT *),
                                vhpiHandleT object, int32_t flags) {
    vhpiCbDataT data = {.reason = reason, .cb_rtn = routine, .obj = object};
    vhpiHandleT callback = vhpi_register_cb(&data, flags);
    if (!callback && flags) sx_host_fail("the simulator refused a callback", "");
    return callback;
}

/* The host's number of a character: of `std_logic`, or of `bit` and `boolean`. */
static int sx_host_is_logic(uint32_t port) { return strlen(sx_outside_port_symbols[port]) > 2; }

static int sx_host_read(uint32_t port) {
    uint32_t width = sx_outside_port_widths[port];
    vhpiValueT value = {0};
    if (sx_outside_port_kinds[port] == SX_OUTSIDE_INTEGER) {
        value.format = vhpiIntVal;
        if (vhpi_get_value(sx_host_ports[port], &value)) return 0;
        sx_outside_put_word(port, (uint64_t)(int64_t)value.value.intg);
        return 1;
    }
    if (sx_outside_port_kinds[port] == SX_OUTSIDE_REAL) {
        uint64_t bits;
        value.format = vhpiRealVal;
        if (vhpi_get_value(sx_host_ports[port], &value)) return 0;
        memcpy(&bits, &value.value.real, sizeof bits);
        sx_outside_put_word(port, bits);
        return 1;
    }
    if (sx_outside_port_kinds[port] == SX_OUTSIDE_ENUM) {
        value.format = vhpiEnumVal;
        return !vhpi_get_value(sx_host_ports[port], &value) &&
               sx_outside_put_place(port, value.value.enumv);
    }
    int vector = sx_outside_port_vectors[port] != 0;
    int logic = sx_host_is_logic(port);
    if (vector) {
        value.format = vhpiLogicVecVal;
        value.bufSize = (size_t)width * sizeof(uint32_t);
        value.value.enumvs = sx_host_numbers;
    } else {
        value.format = logic ? vhpiLogicVal : vhpiEnumVal;
    }
    if (vhpi_get_value(sx_host_ports[port], &value)) return 0;
    if (!vector) sx_host_numbers[0] = value.value.enumv;
    for (uint32_t element = 0; element < width; ++element) {
        uint32_t number = sx_host_numbers[element];
        if (number >= (logic ? sizeof sx_std_logic - 1 : 2)) return 0;
        sx_host_symbols[element] =
            logic ? sx_std_logic[number] : sx_outside_port_symbols[port][number];
    }
    return sx_outside_put(port, sx_host_symbols);
}

static int sx_host_write(uint32_t port) {
    uint32_t width = sx_outside_port_widths[port];
    vhpiValueT value = {0};
    if (sx_outside_port_kinds[port] == SX_OUTSIDE_ENUM) {
        uint32_t place;
        if (!sx_outside_get_place(port, &place)) return 0;
        if (!memcmp(sx_host_given[port], &place, sizeof place)) return 1;
        memcpy(sx_host_given[port], &place, sizeof place);
        value.format = vhpiEnumVal;
        value.value.enumv = place;
        return !vhpi_put_value(sx_host_ports[port], &value, vhpiDepositPropagate);
    }
    if (sx_outside_port_kinds[port] != SX_OUTSIDE_SYMBOLS) {
        uint64_t word = sx_outside_get_word(port);
        if (!memcmp(sx_host_given[port], &word, sizeof word)) return 1;
        memcpy(sx_host_given[port], &word, sizeof word);
        if (sx_outside_port_kinds[port] == SX_OUTSIDE_REAL) {
            value.format = vhpiRealVal;
            memcpy(&value.value.real, &word, sizeof word);
        } else {
            int64_t number = (int64_t)word;
            if (number < INT32_MIN || number > INT32_MAX) {
                sx_host_fail("a value that no VHDL integer has, at port ",
                             sx_outside_port_names[port]);
                return 1;
            }
            value.format = vhpiIntVal;
            value.value.intg = (int32_t)number;
        }
        return !vhpi_put_value(sx_host_ports[port], &value, vhpiDepositPropagate);
    }
    sx_outside_get(port, sx_host_symbols);
    if (!memcmp(sx_host_given[port], sx_host_symbols, width)) return 1;
    memcpy(sx_host_given[port], sx_host_symbols, width);
    int logic = sx_host_is_logic(port);
    const char *known = logic ? sx_std_logic : sx_outside_port_symbols[port];
    for (uint32_t element = 0; element < width; ++element) {
        const char *found = strchr(known, sx_host_symbols[element]);
        if (!found) return 0;
        sx_host_numbers[element] = (uint32_t)(found - known);
    }
    if (sx_outside_port_vectors[port]) {
        value.format = vhpiLogicVecVal;
        value.bufSize = (size_t)width * sizeof(uint32_t);
        value.numElems = (int32_t)width;
        value.value.enumvs = sx_host_numbers;
    } else {
        value.format = logic ? vhpiLogicVal : vhpiEnumVal;
        value.value.enumv = sx_host_numbers[0];
    }
    return !vhpi_put_value(sx_host_ports[port], &value, vhpiDepositPropagate);
}

/* Run at the end of this delta cycle, once whatever asks for it. */
static void sx_host_wake(const vhpiCbDataT *data) {
    (void)data;
    if (sx_host_waiting || sx_host_stopped) return;
    sx_host_waiting = 1;
    sx_host_call(vhpiCbEndOfProcesses, sx_host_end_of_processes, 0, 0);
}

static void sx_host_end_of_processes(const vhpiCbDataT *data) {
    (void)data;
    sx_host_waiting = 0;
    if (sx_host_stopped) return;
    for (uint32_t port = 0; port < sx_outside_port_count; ++port)
        if (sx_outside_port_inputs[port] && !sx_host_read(port))
            return sx_host_fail("cannot read port ", sx_outside_port_names[port]);
    int more = sx_outside_step(sx_host_now());
    if (more < 0) return sx_host_fail("the block failed", "");
    for (uint32_t port = 0; port < sx_outside_port_count; ++port)
        if (!sx_outside_port_inputs[port] && !sx_host_write(port))
            return sx_host_fail("cannot write port ", sx_outside_port_names[port]);
    if (more) {
        vhpiValueT value = {.format = vhpiLogicVal};
        value.value.enumv = sx_host_turn = !sx_host_turn;
        if (vhpi_put_value(sx_host_again, &value, vhpiDepositPropagate))
            sx_host_fail("the simulator refused another delta cycle", "");
    }
}

static int sx_host_same(const char *left, const char *right, size_t length) {
    for (size_t at = 0; at < length; ++at) {
        unsigned char a = (unsigned char)left[at], b = (unsigned char)right[at];
        if (a >= 'a' && a <= 'z') a = (unsigned char)(a - 'a' + 'A');
        if (b >= 'a' && b <= 'z') b = (unsigned char)(b - 'a' + 'A');
        if (a != b) return 0;
    }
    return 1;
}

/* The instances of the block in the host's design. */
typedef struct {
    vhpiHandleT *at;
    size_t count, room;
} sx_host_blocks;

static void sx_host_find(vhpiHandleT region, sx_host_blocks *found) {
    static const char suffix[] = "-SIOX";
    vhpiHandleT unit = vhpi_handle(vhpiDesignUnit, region);
    const char *name = unit ? (const char *)vhpi_get_str(vhpiNameP, unit) : 0;
    size_t length = strlen(sx_outside_name);
    if (name && strlen(name) == length + sizeof suffix - 1 &&
        sx_host_same(name, sx_outside_name, length) &&
        sx_host_same(name + length, suffix, sizeof suffix - 1)) {
        if (found->count == found->room) {
            found->room = found->room ? 2 * found->room : 8;
            vhpiHandleT *more = realloc(found->at, found->room * sizeof *more);
            if (!more) return sx_host_fail("no memory for its instances", "");
            found->at = more;
        }
        found->at[found->count++] = region;
    }
    vhpiHandleT regions = vhpi_iterator(vhpiInternalRegions, region);
    if (!regions) return;
    for (vhpiHandleT below; !sx_host_stopped && (below = vhpi_scan(regions));)
        sx_host_find(below, found);
}

static void sx_host_end(const vhpiCbDataT *data);

/* Be the block at `block`; a copy of the library is called from the first. */
void sx_host_attach(vhpiHandleT block) {
    sx_outside_place_at((const char *)vhpi_get_str(vhpiFullNameP, block));
    sx_host_call(vhpiCbEndOfSimulation, sx_host_end, 0, 0);
    vhpiPhysT unit = vhpi_get_phys(vhpiResolutionLimitP, 0);
    sx_host_unit = (uint64_t)(uint32_t)unit.high << 32 | unit.low;
    if (!sx_host_unit) sx_host_unit = 1;

    uint32_t widest = 1, count = sx_outside_port_count;
    for (uint32_t port = 0; port < count; ++port)
        if (sx_outside_port_widths[port] > widest) widest = sx_outside_port_widths[port];
    sx_host_ports = calloc(count + 1, sizeof *sx_host_ports);
    sx_host_given = calloc(count + 1, sizeof *sx_host_given);
    sx_host_symbols = calloc(widest, 1);
    sx_host_numbers = calloc(widest, sizeof *sx_host_numbers);
    if (!sx_host_ports || !sx_host_given || !sx_host_symbols || !sx_host_numbers)
        return sx_host_fail("no memory for its ports", "");
    for (uint32_t port = 0; port < count; ++port) {
        const char *name = sx_outside_port_names[port];
        uint32_t width = sx_outside_port_widths[port];
        sx_host_ports[port] = vhpi_handle_by_name(name, block);
        if (!sx_host_ports[port]) return sx_host_fail("its VHDL entity has no port ", name);
        if (sx_outside_port_kinds[port] == SX_OUTSIDE_SYMBOLS &&
            vhpi_get(vhpiSizeP, sx_host_ports[port]) != (int32_t)width)
            return sx_host_fail("its VHDL entity has another width of port ", name);
        /* No value looks like this one, so the first is given to the host. */
        size_t room = width > sizeof(uint64_t) ? width : sizeof(uint64_t);
        sx_host_given[port] = malloc(room);
        if (!sx_host_given[port]) return sx_host_fail("no memory for its ports", "");
        memset(sx_host_given[port], 0x7f, room);
        if (sx_outside_port_inputs[port])
            sx_host_call(vhpiCbValueChange, sx_host_wake, sx_host_ports[port], vhpiReturnCb);
    }
    sx_host_again = vhpi_handle_by_name("siox_again", block);
    if (!sx_host_again) return sx_host_fail("its VHDL architecture is not the one sioxc wrote", "");
    sx_host_turn = 0;
    sx_host_call(vhpiCbValueChange, sx_host_wake, sx_host_again, vhpiReturnCb);
    if (sx_outside_start()) return sx_host_fail("the block did not start", "");
    sx_host_wake(0);
}

static void sx_host_start(const vhpiCbDataT *data) {
    (void)data;
    sx_host_blocks blocks = {0};
    sx_host_find(vhpi_handle(vhpiRootInst, 0), &blocks);
    /* Without the block the plugin has nothing to do. */
    for (size_t block = 0; block < blocks.count && !sx_host_stopped; ++block) {
        const char *error = 0;
        void (*attach)(vhpiHandleT) = sx_host_attach;
        if (block) *(void **)&attach = sx_outside_another("sx_host_attach", &error);
        if (attach) attach(blocks.at[block]);
        else sx_host_fail("no copy of its library for another instance: ", error);
    }
    free(blocks.at);
}

static void sx_host_end(const vhpiCbDataT *data) {
    (void)data;
    if (!sx_host_ports) return;
    sx_outside_finish();
    for (uint32_t port = 0; port < sx_outside_port_count; ++port)
        if (sx_host_given) free(sx_host_given[port]);
    free(sx_host_given);
    free(sx_host_ports);
    free(sx_host_symbols);
    free(sx_host_numbers);
    sx_host_given = 0;
    sx_host_ports = 0;
    sx_host_symbols = 0;
    sx_host_numbers = 0;
}

static void sx_host_register(void) {
    sx_host_call(vhpiCbStartOfSimulation, sx_host_start, 0, 0);
}

/* What the host looks up in a plugin. */
void (*vhpi_startup_routines[])(void) = {sx_host_register, 0};
