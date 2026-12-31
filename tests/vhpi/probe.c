/* A VHPI library that looks at `probe.siox` or `probe.vhd`, for `tests/vhpi.rs`.
 * It says what it finds, and NVC says the same of the design in VHDL. With PROBE
 * in the environment it looks at `own.siox`, which has what VHDL has not, or does
 * there what is refused. */
#define SX_SERVE_VHPI
#include "../../runtime/vhpi.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static const char *text(const unsigned char *found) { return found ? (const char *)found : "none"; }

static const char *error_of(void) {
    vhpiErrorInfoT error;
    return vhpi_check_error(&error) ? "refused" : "done";
}

static vhpiHandleT named(const char *name) {
    vhpiHandleT found = vhpi_handle_by_name(name, 0);
    if (!found) printf("no %s\n", name);
    return found;
}

static unsigned long long now(void) {
    vhpiTimeT time;
    vhpi_get_time(&time, 0);
    return (unsigned long long)(uint32_t)time.high << 32 | time.low;
}

static long cycle(void) {
    vhpiTimeT time;
    long cycles = 0;
    vhpi_get_time(&time, &cycles);
    return cycles;
}

/* What it is. */

static void show_type(vhpiHandleT object) {
    vhpiHandleT base = vhpi_handle(vhpiBaseType, object);
    printf(" %s", text(vhpi_get_str(vhpiKindStrP, base)));
    if (vhpi_get(vhpiKindP, base) == vhpiEnumTypeDeclK) {
        vhpiHandleT all = vhpi_iterator(vhpiEnumLiterals, base), one;
        printf(" of %d", vhpi_get(vhpiNumLiteralsP, base));
        while (all && (one = vhpi_scan(all))) printf(" %s", text(vhpi_get_str(vhpiStrValP, one)));
    }
    if (vhpi_get(vhpiKindP, base) == vhpiArrayTypeDeclK)
        printf(" in %d", vhpi_get(vhpiNumDimensionsP, base));
    vhpiHandleT all = vhpi_iterator(vhpiConstraints, vhpi_handle(vhpiSubtype, object)), range;
    while (all && (range = vhpi_scan(all)))
        printf(" [%d %s %d]", vhpi_get(vhpiLeftBoundP, range),
               vhpi_get(vhpiIsUpP, range) == 1 ? "to" : "downto", vhpi_get(vhpiRightBoundP, range));
}

static void show_parts(vhpiHandleT object, int depth) {
    static const vhpiOneToManyT parts[] = {vhpiPortDecls, vhpiSigDecls, vhpiSelectedNames,
                                           vhpiIndexedNames, vhpiInternalRegions};
    for (unsigned part = 0; part < sizeof parts / sizeof *parts; ++part) {
        vhpiHandleT all = vhpi_iterator(parts[part], object), one;
        while (all && (one = vhpi_scan(all))) {
            int region = parts[part] == vhpiInternalRegions;
            printf("%*s%s", 2 * depth, "", text(vhpi_get_str(vhpiCaseNameP, one)));
            printf(" %s", text(vhpi_get_str(vhpiFullCaseNameP, one)));
            printf(" %s", text(vhpi_get_str(vhpiKindStrP, one)));
            if (parts[part] == vhpiPortDecls) printf(" mode %d", vhpi_get(vhpiModeP, one));
            if (!region) {
                printf(" size %d", vhpi_get(vhpiSizeP, one));
                show_type(one);
            }
            printf("\n");
            /* The elements of a vector are all the same. */
            vhpiHandleT type = vhpi_handle(vhpiBaseType, one);
            vhpiHandleT element = region ? 0 : vhpi_handle(vhpiElemType, type);
            if (region || !element || vhpi_get(vhpiKindP, vhpi_handle(vhpiBaseType, element)) !=
                                          vhpiEnumTypeDeclK)
                show_parts(one, depth + 1);
        }
    }
}

static void show_design(void) {
    vhpiHandleT root = vhpi_handle(vhpiRootInst, 0);
    vhpiHandleT unit = vhpi_handle(vhpiDesignUnit, root);
    vhpiHandleT entity = vhpi_handle(vhpiPrimaryUnit, unit);
    vhpiPhysT unit_of_time = vhpi_get_phys(vhpiResolutionLimitP, 0);
    printf("limit %d %u\n", unit_of_time.high, unit_of_time.low);
    printf("%s", text(vhpi_get_str(vhpiCaseNameP, root)));
    printf(" %s", text(vhpi_get_str(vhpiKindStrP, root)));
    printf(" of %s", text(vhpi_get_str(vhpiKindStrP, unit)));
    printf(" of %s", text(vhpi_get_str(vhpiCaseNameP, entity)));
    printf(" %s\n", text(vhpi_get_str(vhpiKindStrP, entity)));
    show_parts(root, 1);
    printf("found %s\n", text(vhpi_get_str(vhpiFullCaseNameP, named("Probe.u0.held"))));
    printf("found %s\n", text(vhpi_get_str(vhpiFullCaseNameP, named(":probe:U0:HELD"))));
    printf("same %d\n", vhpi_compare_handles(named("Probe.u0.held"), named("Probe:u0:held")));
    named("Probe.nothing");
    printf("nothing %s\n", error_of());
    vhpiHandleT element = vhpi_handle_by_index(vhpiIndexedNames, named("Probe.up"), 1);
    printf("element %s", text(vhpi_get_str(vhpiCaseNameP, element)));
    printf(" of %s\n", text(vhpi_get_str(vhpiCaseNameP, vhpi_handle(vhpiPrefix, element))));
    printf("element %s\n", vhpi_handle_by_index(vhpiIndexedNames, named("Probe.up"), 4) ? "4" : "none");
}

/* Values. */

static const char *bits_of(vhpiHandleT object) {
    static unsigned char symbols[128];
    vhpiValueT value = {.format = vhpiBinStrVal, .bufSize = sizeof symbols, .value.str = symbols};
    return !object || vhpi_get_value(object, &value) ? "none" : (const char *)symbols;
}

static const char *bits(const char *name) { return bits_of(named(name)); }

static void show(const char *what, vhpiHandleT object) {
    unsigned char symbols[128] = "";
    uint32_t numbers[80] = {0};
    vhpiValueT value = {.format = vhpiObjTypeVal, .bufSize = sizeof numbers, .value.enumvs = numbers};
    int result = vhpi_get_value(object, &value);
    printf("%s: %d as %d", what, result, value.format);
    switch (value.format) {
    case vhpiLogicVal: printf(" %u", value.value.enumv); break;
    case vhpiSmallEnumVal: printf(" %u", value.value.smallenumv); break;
    case vhpiIntVal: printf(" %d", value.value.intg); break;
    case vhpiRealVal: printf(" %g", value.value.real); break;
    case vhpiLogicVecVal:
        printf(" of %d", value.numElems);
        for (int at = 0; at < value.numElems; ++at) printf(" %u", numbers[at]);
        break;
    default: break;
    }
    value = (vhpiValueT){.format = vhpiStrVal, .bufSize = sizeof symbols, .value.str = symbols};
    if (!vhpi_get_value(object, &value)) printf(" \"%s\"", symbols);
    value = (vhpiValueT){.format = vhpiBinStrVal, .bufSize = 2, .value.str = symbols};
    result = vhpi_get_value(object, &value);
    printf(" binary %d", result);
    printf(" %s\n", result == 0 ? (const char *)symbols : "none");
}

static void put_as(vhpiHandleT object, vhpiValueT value, vhpiPutValueModeT mode) {
    int result = vhpi_put_value(object, &value, mode);
    if (result) printf("put %d %s\n", result, error_of());
}

static void put_bits(const char *name, const char *symbols, vhpiPutValueModeT mode) {
    uint32_t numbers[80];
    size_t length = strlen(symbols);
    for (size_t at = 0; at < length; ++at)
        numbers[at] = (uint32_t)(strchr("UX01ZWLH-", symbols[at]) - "UX01ZWLH-");
    vhpiValueT value = {.format = vhpiLogicVecVal, .bufSize = length * sizeof *numbers,
                        .numElems = (int32_t)length, .value.enumvs = numbers};
    put_as(named(name), value, mode);
}

static void put_logic(const char *name, char symbol) {
    vhpiValueT value = {.format = vhpiLogicVal,
                        .value.enumv = (uint32_t)(strchr("UX01ZWLH-", symbol) - "UX01ZWLH-")};
    put_as(named(name), value, vhpiDepositPropagate);
}

static void put_number(const char *name, vhpiFormatT format, int32_t number) {
    vhpiValueT value = {.format = format, .value.intg = number};
    put_as(named(name), value, vhpiDepositPropagate);
}

/* Calls. */

static vhpiHandleT later(int32_t reason, uint32_t delay, void (*run)(const vhpiCbDataT *),
                         const char *what) {
    vhpiTimeT time = {.low = delay};
    vhpiCbDataT data = {.reason = reason, .cb_rtn = run, .user_data = (char *)what};
    if (reason == vhpiCbAfterDelay || reason == vhpiCbRepAfterDelay) data.time = &time;
    vhpiHandleT call = vhpi_register_cb(&data, vhpiReturnCb);
    if (!call) printf("cannot register %s\n", what);
    return call;
}

static void finish(const vhpiCbDataT *data) {
    (void)data;
    later(vhpiCbAfterDelay, 5, finish, "never");
    printf("%llu finish %d\n", now(), vhpi_control(vhpiFinish));
}

static void tell(const vhpiCbDataT *data) {
    /* A text is there until the next call. */
    printf("%llu +%ld %s: clk %s", now(), cycle(), (const char *)data->user_data, bits("Probe.clk"));
    printf(" first %s", bits("Probe.first"));
    printf(" q %s", bits("Probe.q"));
    printf(" any %s\n", bits("Probe.any"));
}

static void changed(const vhpiCbDataT *data) {
    printf("%llu +%ld changed %s to %s\n", (unsigned long long)data->time->low, cycle(),
           (const char *)data->user_data, bits_of(data->obj));
}

static vhpiHandleT watch(const char *name, void (*run)(const vhpiCbDataT *)) {
    static vhpiTimeT time;
    vhpiCbDataT data = {.reason = vhpiCbValueChange, .cb_rtn = run, .obj = named(name), .time = &time,
                        .user_data = (char *)name};
    return vhpi_register_cb(&data, vhpiReturnCb);
}

static vhpiHandleT watched[4], repeated[5];

static void clock(const vhpiCbDataT *data) {
    static int ticks;
    (void)data;
    put_logic("Probe.clk", ticks % 2 ? '0' : '1');
    if (++ticks < 16) later(vhpiCbAfterDelay, 5, clock, "clock");
    later(vhpiCbNextTimeStep, 0, tell, "next time");
}

/* A put in a call for a change is of the next delta cycle, as what a process
 * assigns, and so is not what the registers of this one read. */
static void follow(const vhpiCbDataT *data) {
    (void)data;
    put_bits("Probe.d", !strcmp(bits("Probe.clk"), "1") ? "00001010" : "00000101", vhpiDepositPropagate);
}

static void again(const vhpiCbDataT *data) {
    tell(data);
    if (now() != 80) return;
    static int times;
    /* Another delta cycle, and this call after it. */
    if (times++ < 2) put_bits("Probe.up", times == 1 ? "0011" : "1100", vhpiDepositPropagate);
}

static void read_only(const vhpiCbDataT *data) {
    tell(data);
    if (now() == 80) put_logic("Probe.clk", 'X');
}

static void each_20(const vhpiCbDataT *data) {
    tell(data);
    if (now() == 90) printf("removed %d\n", vhpi_remove_cb(repeated[4]));
}

/* A put when time went on. */
static void at_once(const vhpiCbDataT *data) {
    (void)data;
    printf("%llu +%ld put\n", now(), cycle());
    put_bits("Probe.up", now() ? "1111" : "UW-L", vhpiDepositPropagate);
}

static void order(const vhpiCbDataT *data) {
    (void)data;
    printf("%llu +%ld order\n", now(), cycle());
    repeated[0] = later(vhpiCbRepLastKnownDeltaCycle, 0, again, "last known");
    repeated[1] = later(vhpiCbRepEndOfTimeStep, 0, read_only, "end of time");
    repeated[2] = later(vhpiCbRepNextTimeStep, 0, tell, "each time");
    repeated[3] = later(vhpiCbRepEndOfProcesses, 0, tell, "end of processes");
    repeated[4] = later(vhpiCbRepAfterDelay, 20, each_20, "each 20");
    watched[0] = watch("Probe.clk", changed);
    watched[1] = watch("Probe.d", changed);
    watched[2] = watch("Probe.q", changed);
}

static void force(const vhpiCbDataT *data) {
    (void)data;
    put_bits("Probe.first", "10101010", vhpiForcePropagate);
    printf("%llu forced %s\n", now(), bits("Probe.first"));
}

static void release(const vhpiCbDataT *data) {
    (void)data;
    put_bits("Probe.first", "11110000", vhpiRelease);
    printf("%llu released %s\n", now(), bits("Probe.first"));
    for (int at = 1; at < 4; ++at) printf("removed %d\n", vhpi_remove_cb(watched[at]));
    for (int at = 2; at < 4; ++at) printf("removed %d\n", vhpi_remove_cb(repeated[at]));
}

static void follow_clock(const vhpiCbDataT *data) {
    (void)data;
    watch("Probe.clk", follow);
    later(vhpiCbNextTimeStep, 0, at_once, "put");
}

static void values(const vhpiCbDataT *data) {
    (void)data;
    static const char *const names[] = {
        "Probe.clk", "Probe.d", "Probe.up", "Probe.wide", "Probe.level", "Probe.count", "Probe.digit",
        "Probe.enabled", "Probe.bits", "Probe.mode", "Probe.any"};
    printf("%llu +%ld values\n", now(), cycle());
    for (unsigned at = 0; at < sizeof names / sizeof *names; ++at) show(names[at], named(names[at]));
    vhpiHandleT valid = vhpi_scan(vhpi_iterator(vhpiSelectedNames, named("Probe.link")));
    vhpiHandleT buses = vhpi_handle_by_index(vhpiIndexedNames, named("Probe.buses"), 1);
    show("valid", valid);
    show("buses(1).valid", vhpi_scan(vhpi_iterator(vhpiSelectedNames, buses)));
    show("memory(3)", vhpi_handle_by_index(vhpiIndexedNames, named("Probe.memory"), 3));
    show("d(7)", vhpi_handle_by_index(vhpiIndexedNames, named("Probe.d"), 0));
    show("modes(0)", vhpi_handle_by_index(vhpiIndexedNames, named("Probe.modes"), 0));
    show("numbers(1)", vhpi_handle_by_index(vhpiIndexedNames, named("Probe.numbers"), 1));
}

static void start(const vhpiCbDataT *data) {
    (void)data;
    show_design();
    values(data);
    static const char wide[] = "11010000000000000000000000000000000100000000000000000000000000000000Z1";
    put_logic("Probe.clk", '0');
    put_bits("Probe.d", "00000011", vhpiDepositPropagate);
    printf("not yet %s\n", bits("Probe.d"));
    put_bits("Probe.wide", wide, vhpiDepositPropagate);
    put_number("Probe.count", vhpiIntVal, -77);
    put_number("Probe.digit", vhpiIntVal, 7);
    put_number("Probe.enabled", vhpiEnumVal, 1);
    put_number("Probe.mode", vhpiEnumVal, 2);
    put_as(named("Probe.level"), (vhpiValueT){.format = vhpiRealVal, .value.real = -2.5},
           vhpiDepositPropagate);
    uint32_t both[] = {0, 1};
    put_as(named("Probe.bits"),
           (vhpiValueT){.format = vhpiLogicVecVal, .bufSize = sizeof both, .value.enumvs = both},
           vhpiDepositPropagate);
    vhpiValueT weak = {.format = vhpiLogicVal, .value.enumv = 7};
    put_as(vhpi_scan(vhpi_iterator(vhpiSelectedNames, named("Probe.link"))), weak, vhpiDepositPropagate);
    later(vhpiCbNextTimeStep, 0, tell, "next time");
    later(vhpiCbNextTimeStep, 0, at_once, "put");
    watched[3] = watch("Probe.up", changed);
    later(vhpiCbEndOfProcesses, 0, tell, "processes once");
    later(vhpiCbLastKnownDeltaCycle, 0, tell, "last known once");
    later(vhpiCbEndOfTimeStep, 0, values, "values");
    later(vhpiCbAfterDelay, 10, order, "order");
    /* A clock edge, and then the values it gave the registers. */
    later(vhpiCbAfterDelay, 5, clock, "clock");
    later(vhpiCbAfterDelay, 6, values, "values");
    later(vhpiCbAfterDelay, 22, follow_clock, "follow");
    later(vhpiCbAfterDelay, 32, force, "force");
    later(vhpiCbAfterDelay, 72, release, "release");
    later(vhpiCbAfterDelay, 80, tell, "timer");
    later(vhpiCbAfterDelay, 100, finish, "finish");
}

/* What VHDL has not. */

static void show_long(void) {
    vhpiValueT value = {.format = vhpiIntVal};
    int narrow = vhpi_get_value(named("Own.big"), &value);
    vhpiErrorInfoT error = {.message = "none"};
    vhpi_check_error(&error);
    value.format = vhpiLongIntVal;
    int wide = vhpi_get_value(named("Own.big"), &value);
    printf("big %d %d %lld: %s\n", narrow, wide, (long long)value.value.longintg, error.message);
}

static void own_later(const vhpiCbDataT *data) {
    (void)data;
    show_long();
    show("Own.mode", named("Own.mode"));
    show("Own.q", named("Own.q"));
    printf("wires %s", bits("Own.wires(1).valid"));
    printf(" %s\n", bits("Own.high.wire.valid"));
}

static void own(const vhpiCbDataT *data) {
    const char *what = getenv("PROBE");
    (void)data;
    if (!strcmp(what, "siox")) {
        /* A name in another case, where it is the only one. */
        printf("%s", text(vhpi_get_str(vhpiCaseNameP, named("OWN.D"))));
        printf(" %s", text(vhpi_get_str(vhpiCaseNameP, named("OWN.d"))));
        printf(" %s\n", text(vhpi_get_str(vhpiCaseNameP, named("own.ELSE"))));
        show_parts(vhpi_handle(vhpiRootInst, 0), 0);
        put_as(named("Own.big"), (vhpiValueT){.format = vhpiLongIntVal, .value.longintg = 5000000000},
               vhpiDepositPropagate);
        put_number("Own.mode", vhpiEnumVal, 2);
        put_bits("Own.d", "00100001", vhpiDepositPropagate);
        later(vhpiCbEndOfTimeStep, 0, own_later, "own");
        return;
    }
    later(vhpiCbAfterDelay, 5, finish, "finish");
    printf("writes\n");
    if (!strcmp(what, "range")) put_number("Own.digit", vhpiIntVal, 12);
    if (!strcmp(what, "enum")) put_number("Own.mode", vhpiEnumVal, 3);
    if (!strcmp(what, "state")) put_number("Own.D", vhpiLogicVal, 9);
    if (!strcmp(what, "length")) put_bits("Own.d", "0101", vhpiDepositPropagate);
    if (!strcmp(what, "force")) put_bits("Own.q", "00000000", vhpiForcePropagate);
}

static void begin(void) {
    int alone = getenv("PROBE") != 0;
    later(vhpiCbStartOfSimulation, 0, alone ? own : start, "start");
    if (alone) return;
    later(vhpiCbEndOfSimulation, 0, tell, "ended");
}

void (*vhpi_startup_routines[])(void) = {begin, 0};
