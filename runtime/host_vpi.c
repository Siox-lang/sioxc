#include "outside.h"
#include "vpi.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

/* The block inside a Verilog simulation. Its module there calls `$siox_NAME`
 * with the ports and `siox_again` when an input changed: with the clock, before
 * any `<=` is carried out, as a register of Verilog reads its inputs. The call
 * runs one delta cycle and gives what the outputs become, and the module
 * assigns them with `<=`. If the block has more to do, `siox_again` changes the
 * same way, for another call after that. */

/* The arguments of the call: the ports, then the signal for another call. */
static vpiHandle *sx_vpi_ports;
/* Room for the widest port, and a zero. */
static char *sx_vpi_symbols;
static char sx_vpi_task[256];
static int sx_vpi_started;
static int sx_vpi_stopped;
static uint32_t sx_vpi_turn;

/* Runs the instance of one library. */
typedef void (*sx_vpi_runner)(void);

static void sx_vpi_fail(const char *what, const char *name) {
    if (!sx_vpi_stopped) {
        vpi_printf("%s: %s%s\n", sx_outside_label(), what, name);
        if (vpip_set_return_value) vpip_set_return_value(1);
        vpi_control(vpiFinish, 1);
    }
    sx_vpi_stopped = 1;
}

/* The present time in femtoseconds. */
static uint64_t sx_vpi_now(void) {
    s_vpi_time time = {.type = vpiSimTime};
    vpi_get_time(0, &time);
    uint64_t now = (uint64_t)time.high << 32 | time.low;
    for (int32_t digits = vpi_get(vpiTimePrecision, 0); digits > -15; --digits) now *= 10;
    return now;
}

/* A Verilog value in the characters of a port, and back. A type without an
 * unknown value takes 0 for one, as the two-state types of SystemVerilog do. */
static char sx_vpi_given(const char *symbols, char symbol) {
    if (!strcmp(symbols, "FT")) return symbol == '1' ? 'T' : 'F';
    if (strlen(symbols) == 2) return symbol == '1' ? '1' : '0';
    if (symbol == 'x' || symbol == 'X') return 'X';
    if (symbol == 'z' || symbol == 'Z') return 'Z';
    return symbol;
}

static char sx_vpi_taken(char symbol) {
    switch (symbol) {
    case '0': case 'L': case 'F': return '0';
    case '1': case 'H': case 'T': return '1';
    case 'Z': return 'z';
    default: return 'x';
    }
}

static int sx_vpi_read(uint32_t port) {
    s_vpi_value value = {.format = vpiBinStrVal};
    if (sx_outside_port_kinds[port] == SX_OUTSIDE_REAL) {
        uint64_t bits;
        value.format = vpiRealVal;
        vpi_get_value(sx_vpi_ports[port], &value);
        memcpy(&bits, &value.value.real, sizeof bits);
        sx_outside_put_word(port, bits);
        return 1;
    }
    vpi_get_value(sx_vpi_ports[port], &value);
    const char *digits = value.value.str;
    if (!digits) return 0;
    if (sx_outside_port_kinds[port] == SX_OUTSIDE_INTEGER) {
        uint64_t word = 0;
        for (; *digits; ++digits) word = word << 1 | (*digits == '1');
        sx_outside_put_word(port, word);
        return 1;
    }
    if (sx_outside_port_kinds[port] == SX_OUTSIDE_ENUM) {
        /* An unknown value is what an unset one of the type is. */
        if (strpbrk(digits, "xXzZ"))
            return sx_outside_put_place(port, sx_outside_port_defaults[port]);
        return sx_outside_put_number(port, strtoull(digits, 0, 2));
    }
    uint32_t width = sx_outside_port_widths[port];
    if (strlen(digits) != width) return 0;
    for (uint32_t element = 0; element < width; ++element)
        sx_vpi_symbols[element] = sx_vpi_given(sx_outside_port_symbols[port], digits[element]);
    return sx_outside_put(port, sx_vpi_symbols);
}

static void sx_vpi_digits(uint64_t word, uint32_t width) {
    for (uint32_t bit = 0; bit < width; ++bit)
        sx_vpi_symbols[width - 1 - bit] = word >> bit & 1u ? '1' : '0';
}

static void sx_vpi_write(uint32_t port) {
    s_vpi_value value = {.format = vpiBinStrVal};
    uint32_t width = sx_outside_port_widths[port];
    if (sx_outside_port_kinds[port] == SX_OUTSIDE_REAL) {
        uint64_t bits = sx_outside_get_word(port);
        value.format = vpiRealVal;
        memcpy(&value.value.real, &bits, sizeof bits);
    } else {
        if (sx_outside_port_kinds[port] == SX_OUTSIDE_INTEGER) {
            width = 64;
            sx_vpi_digits(sx_outside_get_word(port), width);
        } else if (sx_outside_port_kinds[port] == SX_OUTSIDE_ENUM) {
            uint64_t number = 0;
            (void)sx_outside_get_number(port, &number);
            width = (uint32_t)vpi_get(vpiSize, sx_vpi_ports[port]);
            sx_vpi_digits(number, width);
        } else {
            sx_outside_get(port, sx_vpi_symbols);
            for (uint32_t element = 0; element < width; ++element)
                sx_vpi_symbols[element] = sx_vpi_taken(sx_vpi_symbols[element]);
        }
        sx_vpi_symbols[width] = 0;
        value.value.str = sx_vpi_symbols;
    }
    vpi_put_value(sx_vpi_ports[port], &value, 0, vpiNoDelay);
}

/* Find the arguments at the first call. */
static int sx_vpi_start(vpiHandle call) {
    uint32_t count = sx_outside_port_count, widest = 64;
    for (uint32_t port = 0; port < count; ++port)
        if (sx_outside_port_widths[port] > widest) widest = sx_outside_port_widths[port];
    sx_vpi_ports = calloc((size_t)count + 1, sizeof *sx_vpi_ports);
    sx_vpi_symbols = malloc((size_t)widest + 1);
    if (!sx_vpi_ports || !sx_vpi_symbols) {
        sx_vpi_fail("no memory for its ports", "");
        return 0;
    }
    vpiHandle arguments = vpi_iterate(vpiArgument, call);
    for (uint32_t port = 0; port <= count; ++port) {
        sx_vpi_ports[port] = arguments ? vpi_scan(arguments) : 0;
        int symbols = port < count && sx_outside_port_kinds[port] == SX_OUTSIDE_SYMBOLS;
        if (!sx_vpi_ports[port] ||
            (symbols &&
             vpi_get(vpiSize, sx_vpi_ports[port]) != (int32_t)sx_outside_port_widths[port])) {
            sx_vpi_fail("its Verilog module is not the one sioxc wrote", "");
            return 0;
        }
    }
    sx_vpi_started = 1;
    if (!sx_outside_start()) return 1;
    sx_vpi_fail("the block did not start", "");
    return 0;
}

/* Run one delta cycle of this library's instance. */
static void sx_vpi_step(void) {
    if (sx_vpi_stopped) return;
    for (uint32_t port = 0; port < sx_outside_port_count; ++port)
        if (sx_outside_port_inputs[port] && !sx_vpi_read(port)) {
            sx_vpi_fail(sx_outside_port_kinds[port] == SX_OUTSIDE_ENUM
                            ? "a value that its type does not have, at port "
                            : "cannot read port ",
                        sx_outside_port_names[port]);
            return;
        }
    int more = sx_outside_step(sx_vpi_now());
    if (more < 0) {
        sx_vpi_fail("the block failed", "");
        return;
    }
    for (uint32_t port = 0; port < sx_outside_port_count; ++port)
        if (!sx_outside_port_inputs[port]) sx_vpi_write(port);
    if (more) {
        s_vpi_value value = {.format = vpiBinStrVal};
        char turn[2] = {(char)('0' + (sx_vpi_turn = !sx_vpi_turn)), 0};
        value.value.str = turn;
        vpi_put_value(sx_vpi_ports[sx_outside_port_count], &value, 0, vpiNoDelay);
    }
}

static int32_t sx_vpi_end(s_cb_data *data) {
    (void)data;
    if (sx_vpi_started) sx_outside_finish();
    free(sx_vpi_ports);
    free(sx_vpi_symbols);
    sx_vpi_ports = 0;
    sx_vpi_symbols = 0;
    sx_vpi_started = 0;
    sx_vpi_stopped = 1;
    return 0;
}

/* Be the instance that makes `call`, and give what runs it; a copy of the
 * library is called from the first. */
sx_vpi_runner sx_vpi_attach(vpiHandle call) {
    vpiHandle scope = vpi_handle(vpiScope, call);
    sx_outside_place_at(scope ? vpi_get_str(vpiFullName, scope) : 0);
    s_cb_data end = {.reason = cbEndOfSimulation, .cb_rtn = sx_vpi_end};
    vpi_register_cb(&end);
    (void)sx_vpi_start(call);
    return sx_vpi_step;
}

/* The task: each instance of the module has a call of its own. */
static int32_t sx_vpi_called(char *data) {
    (void)data;
    static int taken;
    vpiHandle call = vpi_handle(vpiSysTfCall, 0);
    sx_vpi_runner run;
    *(void **)&run = vpi_get_userdata(call);
    if (!run) {
        const char *error = 0;
        sx_vpi_runner (*attach)(vpiHandle) = sx_vpi_attach;
        if (taken) *(void **)&attach = sx_outside_another("sx_vpi_attach", &error);
        taken = 1;
        if (!attach) {
            sx_vpi_fail("no copy of its library for another instance: ", error);
            return 0;
        }
        run = attach(call);
        vpi_put_userdata(call, *(void **)&run);
    }
    run();
    return 0;
}

static void sx_vpi_register(void) {
    snprintf(sx_vpi_task, sizeof sx_vpi_task, "$siox_%s", sx_outside_name);
    s_vpi_systf_data task = {.type = vpiSysTask, .tfname = sx_vpi_task, .calltf = sx_vpi_called};
    vpi_register_systf(&task);
}

/* What the host looks up in a library. */
void (*vlog_startup_routines[])(void) = {sx_vpi_register, 0};
