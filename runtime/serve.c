#include "serve.h"
#include "outside.h"
#include "process.h"
#include "wave.h"

#include <dlfcn.h>
#include <errno.h>
#include <stdlib.h>
#include <strings.h>

extern const uint32_t sx_object_scopes[];
/* The signal a value is in, from which bit on, and the bits of an element. */
extern const uint32_t sx_object_signals[];
extern const uint32_t sx_object_lows[];
extern const uint32_t sx_object_fields[];
/* The signal with the higher bits of the elements' codes, or UINT32_MAX. */
extern const uint32_t sx_object_companions[];
extern const uint32_t sx_object_companion_lows[];
/* Nonzero for a value that a connection computes. */
extern const uint32_t sx_object_wired[];
/* As those of a waveform: what is in a variant of an enum has a value while
 * each guard's tag has its value. */
extern const uint32_t sx_object_guard_offsets[];
extern const uint32_t sx_object_guard_tags[];
extern const uint64_t sx_object_guard_values[];
extern const uint32_t sx_object_signal_count;
extern const uint32_t sx_object_signal_widths[];

extern uint64_t sx_read_word(uint32_t signal, uint32_t word);
extern uint8_t sx_staged(uint32_t signal);
extern uint64_t sx_staged_word(uint32_t signal, uint32_t word);
extern uint32_t sx_process_change_count;
extern uint32_t sx_process_changes[];

sx_node *sx_serve_top;
int sx_serve_argc;
char **sx_serve_argv;
int sx_serve_by_cycle;

static uint64_t sx_time;
static uint32_t sx_cycle;
static uint64_t sx_calls_made;
static int sx_stopping;
static int sx_read_only;
/* Why the run failed, if that is by a tool. */
static char sx_failure[320];

static void *sx_need(size_t count, size_t size) {
    void *memory = calloc(count ? count : 1, size);
    if (!memory) {
        fprintf(stderr, "%s: no memory\n", sx_outside_name);
        exit(2);
    }
    return memory;
}

/* The tree. */

static sx_node *sx_node_new(sx_node_kind kind, const char *name, sx_node *parent, uint32_t entry) {
    sx_node *node = sx_need(1, sizeof *node);
    node->kind = kind;
    node->name = name;
    node->parent = parent;
    node->entry = entry;
    if (!parent) return node;
    if (parent->last)
        parent->last->next = node;
    else
        parent->first = node;
    parent->last = node;
    return node;
}

/* Put object `entry` in `scope`, `memory[1][3]` in the array `memory[1]` of the
 * array `memory`. The elements of an array follow each other. */
static void sx_node_object(sx_node *scope, uint32_t entry) {
    const char *name = sx_object_names[entry];
    sx_node *in = scope;
    int32_t label = 0;
    for (const char *at = strchr(name, '['); at; at = strchr(at + 1, '[')) {
        size_t length = (size_t)(at - name);
        sx_node *array = in->last;
        if (!array || array->kind != SX_ARRAY || strlen(array->name) != length ||
            memcmp(array->name, name, length)) {
            char *own = sx_need(length + 1, 1);
            memcpy(own, name, length);
            array = sx_node_new(SX_ARRAY, own, in, 0);
            array->label = label;
        }
        label = (int32_t)strtol(at + 1, 0, 10);
        in = array;
    }
    sx_node_new(SX_OBJECT, name, in, entry)->label = label;
}

static sx_node *sx_node_scope(sx_node **scopes, uint32_t scope) {
    if (scope == UINT32_MAX) return 0;
    if (!scopes[scope]) {
        sx_node *parent = sx_node_scope(scopes, sx_scope_parents[scope]);
        scopes[scope] = sx_node_new(SX_SCOPE, sx_scope_names[scope], parent, scope);
    }
    return scopes[scope];
}

/* A struct comes where its first value does, so all are as they are declared. */
static void sx_tree_new(void) {
    sx_node **scopes = sx_need(sx_scope_count, sizeof *scopes);
    for (uint32_t object = 0; object < sx_object_count; ++object)
        sx_node_object(sx_node_scope(scopes, sx_object_scopes[object]), object);
    for (uint32_t scope = 0; scope < sx_scope_count; ++scope) (void)sx_node_scope(scopes, scope);
    sx_serve_top = scopes[0];
    free(scopes);
}

sx_node *sx_serve_element(sx_node *node, int32_t label) {
    if (node->kind == SX_ARRAY) {
        for (sx_node *child = node->first; child; child = child->next)
            if (child->label == label) return child;
        return 0;
    }
    if (node->kind != SX_OBJECT || !sx_object_vectors[node->entry]) return 0;
    int64_t left = sx_object_lefts[node->entry], right = sx_object_rights[node->entry];
    int64_t element = left < right ? right - label : label - right;
    uint32_t count = sx_object_elements[node->entry];
    if (element < 0 || element >= count) return 0;
    if (!node->elements) {
        node->elements = sx_need(count, sizeof *node->elements);
        for (uint32_t at = 0; at < count; ++at) {
            sx_node *of = &node->elements[at];
            char name[16];
            *of = (sx_node){.kind = SX_ELEMENT, .parent = node, .entry = node->entry};
            of->element = at;
            of->label = (int32_t)(left < right ? right - at : right + at);
            snprintf(name, sizeof name, "[%d]", (int)of->label);
            char *own = sx_need(strlen(node->name) + strlen(name) + 1, 1);
            of->name = strcat(strcpy(own, node->name), name);
        }
    }
    return &node->elements[element];
}

/* The child of `node` whose name is the first `length` characters of `name`. */
static sx_node *sx_node_child(const sx_node *node, const char *name, size_t length) {
    for (sx_node *child = node->first; child; child = child->next)
        if (strlen(child->name) == length && !memcmp(child->name, name, length)) return child;
    return 0;
}

sx_node *sx_serve_find(const char *name) {
    size_t length = strlen(sx_serve_top->name);
    if (strncmp(name, sx_serve_top->name, length)) return 0;
    sx_node *node = sx_serve_top;
    for (name += length; node && *name; name += length) {
        if (*name == '.') {
            /* A scope of an array has its label in its name. */
            ++name;
            length = strcspn(name, ".");
            sx_node *whole = node->kind == SX_SCOPE ? sx_node_child(node, name, length) : 0;
            if (!whole && node->kind == SX_SCOPE) {
                length = strcspn(name, ".[");
                whole = sx_node_child(node, name, length);
            }
            node = whole;
        } else if (*name == '[') {
            char *end;
            long label = strtol(name + 1, &end, 10);
            if (end == name + 1 || *end != ']') return 0;
            node = sx_serve_element(node, (int32_t)label);
            length = (size_t)(end + 1 - name);
        } else {
            return 0;
        }
    }
    return node;
}

/* Values. What a tool wrote waits here until the next delta cycle, and a value
 * it keeps is written over what is staged at each commit. */

typedef struct sx_written {
    uint32_t signal;
    /* What the signal gets. */
    uint64_t *next;
    /* What it reads as until then, or null for the value it has. */
    uint64_t *shown;
    struct sx_written *after;
} sx_written;

typedef struct sx_force {
    uint32_t signal;
    uint64_t *mask, *value;
    /* What the design assigned last. */
    uint64_t *under;
    struct sx_force *next;
} sx_force;

static sx_written *sx_writes;
/* By signal, null where there is none. */
static sx_written **sx_write_of;
static sx_force *sx_forces;
static sx_force **sx_force_of;

static uint32_t sx_words(uint32_t signal) {
    return (sx_object_signal_widths[signal] + 63) / 64 + !sx_object_signal_widths[signal];
}

static int sx_bit_of(const uint64_t *words, uint64_t at) { return words[at / 64] >> (at % 64) & 1; }

static void sx_bit_to(uint64_t *words, uint64_t at, int bit) {
    uint64_t mask = UINT64_C(1) << (at % 64);
    words[at / 64] = bit ? words[at / 64] | mask : words[at / 64] & ~mask;
}

static int sx_signal_bit(uint32_t signal, uint64_t at) {
    const sx_written *write = sx_write_of[signal];
    if (write && write->shown) return sx_bit_of(write->shown, at);
    return sx_read_word(signal, (uint32_t)(at / 64)) >> (at % 64) & 1;
}

static uint64_t *sx_value_of(uint32_t signal) {
    uint64_t *words = sx_need(sx_words(signal), sizeof *words);
    for (uint32_t word = 0; word < sx_words(signal); ++word) words[word] = sx_read_word(signal, word);
    return words;
}

/* What is written to `signal`, from now on or already. */
static sx_written *sx_write(uint32_t signal, int now) {
    sx_written *write = sx_write_of[signal];
    if (!write) {
        write = sx_need(1, sizeof *write);
        write->signal = signal;
        write->next = sx_value_of(signal);
        const sx_force *force = sx_force_of[signal];
        if (force) memcpy(write->next, force->under, sx_words(signal) * sizeof *write->next);
        write->after = sx_writes;
        sx_writes = sx_write_of[signal] = write;
    }
    if (now && !write->shown) write->shown = sx_value_of(signal);
    return write;
}

static void sx_put_bit(uint32_t signal, uint64_t at, int bit, sx_put_how how) {
    sx_written *write = sx_write(signal, how != SX_PUT_DEPOSIT && !sx_serve_by_cycle);
    sx_force *force = sx_force_of[signal];
    if (how == SX_PUT_FORCE || how == SX_PUT_RELEASE) {
        if (!force) {
            if (how == SX_PUT_RELEASE) return;
            force = sx_need(1, sizeof *force);
            force->signal = signal;
            force->mask = sx_need(sx_words(signal), sizeof(uint64_t));
            force->value = sx_need(sx_words(signal), sizeof(uint64_t));
            force->under = sx_value_of(signal);
            force->next = sx_forces;
            sx_forces = sx_force_of[signal] = force;
        }
        sx_bit_to(force->mask, at, how == SX_PUT_FORCE);
        sx_bit_to(force->value, at, bit);
        if (how == SX_PUT_RELEASE) bit = sx_bit_of(force->under, at);
        if (write->shown) sx_bit_to(write->shown, at, bit);
        return;
    }
    sx_bit_to(write->next, at, bit);
    /* What is kept stays as it is. */
    if (write->shown && !(force && sx_bit_of(force->mask, at))) sx_bit_to(write->shown, at, bit);
}

/* Stage what was written. */
static void sx_stage_writes(void) {
    while (sx_writes) {
        sx_written *write = sx_writes;
        sx_writes = write->after;
        sx_write_of[write->signal] = 0;
        sx_deposit(write->signal, write->next);
        free(write->next);
        free(write->shown);
        free(write);
    }
}

/* Set while the processes of a delta cycle run, until they are to be published. */
static int sx_processing;
static int sx_run_all(sx_when when);

/* Every commit of the design comes here first: the linker is told so. */
extern uint8_t __real_sx_process_commit(void);
uint8_t __wrap_sx_process_commit(void);
uint8_t __wrap_sx_process_commit(void) {
    if (sx_processing) {
        sx_processing = 0;
        sx_run_all(SX_WHEN_PROCESSED);
        if (sx_serve_by_cycle) sx_stage_writes();
    }
    for (sx_force **link = &sx_forces, *force; (force = *link);) {
        uint32_t words = sx_words(force->signal);
        uint64_t kept = 0;
        for (uint32_t word = 0; word < words; ++word) kept |= force->mask[word];
        if (sx_staged(force->signal)) {
            uint64_t *given = sx_need(words, sizeof *given);
            for (uint32_t word = 0; word < words; ++word) {
                force->under[word] = sx_staged_word(force->signal, word);
                given[word] = (force->under[word] & ~force->mask[word]) |
                              (force->value[word] & force->mask[word]);
            }
            sx_deposit(force->signal, given);
            free(given);
        }
        if (kept) {
            link = &force->next;
            continue;
        }
        *link = force->next;
        sx_force_of[force->signal] = 0;
        free(force->mask);
        free(force->value);
        free(force->under);
        free(force);
    }
    return __real_sx_process_commit();
}

static int sx_node_active(const sx_node *node) {
    for (uint32_t guard = sx_object_guard_offsets[node->entry];
         guard < sx_object_guard_offsets[node->entry + 1]; ++guard)
        if (sx_read_word(sx_object_guard_tags[guard], 0) != sx_object_guard_values[guard]) return 0;
    return 1;
}

/* Where bit `bit` of the code of an element is. */
static uint64_t sx_code_bit(uint32_t object, uint32_t element, uint32_t bit, uint32_t *signal) {
    uint32_t field = sx_object_fields[object];
    if (bit < field) {
        *signal = sx_object_signals[object];
        return sx_object_lows[object] + (uint64_t)element * field + bit;
    }
    *signal = sx_object_companions[object];
    return sx_object_companion_lows[object] +
           sx_companion_bit(sx_object_elements[object], element, bit - field);
}

static uint32_t sx_code_bits(uint32_t object) {
    uint32_t companion = sx_object_companions[object] == UINT32_MAX ? 0 : sx_companion_bits();
    return sx_object_fields[object] + companion;
}

uint32_t sx_serve_length(const sx_node *node) {
    return node->kind == SX_ELEMENT ? 1 : sx_object_elements[node->entry];
}

void sx_serve_get(const sx_node *node, char *symbols) {
    uint32_t object = node->entry, length = sx_serve_length(node), signal;
    const char *known = sx_object_symbols[object];
    size_t codes = strlen(known);
    int active = sx_node_active(node);
    for (uint32_t at = 0; at < length; ++at) {
        uint64_t code = 0;
        for (uint32_t bit = 0; active && bit < sx_code_bits(object); ++bit) {
            uint64_t place = sx_code_bit(object, node->element + at, bit, &signal);
            code |= (uint64_t)sx_signal_bit(signal, place) << bit;
        }
        symbols[length - 1 - at] = code < codes ? known[code] : known[0];
    }
}

uint64_t sx_serve_get_word(const sx_node *node) {
    uint32_t object = node->entry, width = sx_object_fields[object];
    uint64_t value = 0;
    if (!sx_node_active(node)) return 0;
    for (uint32_t bit = 0; bit < width && bit < 64; ++bit)
        value |= (uint64_t)sx_signal_bit(sx_object_signals[object], sx_object_lows[object] + bit)
                 << bit;
    /* A number of fewer bits has its sign in the highest. */
    if (sx_object_signed[object] && width < 64 && value >> (width - 1) & 1)
        value |= ~UINT64_C(0) << width;
    return value;
}

static const char *sx_cannot_put(const sx_node *node, sx_put_how how) {
    if (sx_read_only) return "nothing can be written in a read-only callback";
    if (!sx_node_active(node)) return "it is in a variant that its enum does not have now";
    if (how == SX_PUT_FORCE && sx_object_wired[node->entry])
        return "a connection computes it, so it cannot be forced; force what it is computed from";
    return 0;
}

const char *sx_serve_put(sx_node *node, const char *symbols, sx_put_how how) {
    uint32_t object = node->entry, length = sx_serve_length(node), signal;
    const char *known = sx_object_symbols[object];
    const char *error = sx_cannot_put(node, how);
    if (error) return error;
    for (uint32_t at = 0; at < length; ++at)
        if (!symbols[at] || !strchr(known, symbols[at])) return "its type has no such value";
    for (uint32_t at = 0; at < length; ++at) {
        uint64_t code = (uint64_t)(strchr(known, symbols[length - 1 - at]) - known);
        for (uint32_t bit = 0; bit < sx_code_bits(object); ++bit) {
            uint64_t place = sx_code_bit(object, node->element + at, bit, &signal);
            sx_put_bit(signal, place, (int)(code >> bit & 1), how);
        }
    }
    return 0;
}

/* Whether a list of `Name=code:number` has this code. */
static int sx_enum_has(const char *list, uint64_t code) {
    while ((list = strchr(list, '='))) {
        char *end;
        if (strtoull(++list, &end, 10) == code) return 1;
        list = end;
    }
    return 0;
}

static const char *sx_outside_range(uint32_t object, int64_t number) {
    static char why[96];
    snprintf(why, sizeof why, "%lld is outside its range %lld..%lld", (long long)number,
             (long long)sx_object_lefts[object], (long long)sx_object_rights[object]);
    return why;
}

const char *sx_serve_put_word(sx_node *node, uint64_t value, sx_put_how how) {
    uint32_t object = node->entry;
    const char *error = sx_cannot_put(node, how);
    if (error) return error;
    if (sx_object_kinds[object] == SX_ENUM && !sx_enum_has(sx_object_symbols[object], value))
        return "its type has no such value";
    if (sx_object_kinds[object] == SX_INTEGER || sx_object_kinds[object] == SX_SMALL) {
        int64_t number = (int64_t)value;
        if (number < sx_object_lefts[object] || number > sx_object_rights[object])
            return sx_outside_range(object, number);
    }
    for (uint32_t bit = 0; bit < sx_object_fields[object]; ++bit)
        sx_put_bit(sx_object_signals[object], sx_object_lows[object] + (uint64_t)bit,
                   bit < 64 && value >> bit & 1, how);
    return 0;
}

/* Calls. */

/* Those of each kind that are asked for, in the order they run in. */
static sx_call *sx_calls[SX_WHEN_DUE + 1];
/* By signal, those for its changes. */
typedef struct sx_watch {
    sx_call *call;
    struct sx_watch *next;
} sx_watch;
static sx_watch **sx_watches;

static void sx_watch_signal(uint32_t signal, sx_call *call) {
    if (signal == UINT32_MAX) return;
    sx_watch *watch = sx_need(1, sizeof *watch);
    watch->call = call;
    sx_watch **end = &sx_watches[signal];
    while (*end) end = &(*end)->next;
    *end = watch;
}

static void sx_unwatch_signal(uint32_t signal, const sx_call *call) {
    if (signal == UINT32_MAX) return;
    for (sx_watch **link = &sx_watches[signal], *watch; (watch = *link);) {
        if (watch->call != call) {
            link = &watch->next;
            continue;
        }
        *link = watch->next;
        free(watch);
    }
}

/* Among those of its kind, by time and then by age. */
static void sx_call_list(sx_call *call) {
    sx_call **link = &sx_calls[call->when];
    while (*link && ((*link)->time < call->time ||
                     ((*link)->time == call->time && (*link)->number < call->number)))
        link = &(*link)->next;
    call->next = *link;
    *link = call;
}

sx_call *sx_serve_call(sx_when when, sx_node *node, uint64_t time, void (*run)(sx_call *),
                       void *own) {
    sx_call *call = sx_need(1, sizeof *call);
    *call = (sx_call){.run = run, .own = own, .when = when, .node = node, .time = time};
    call->number = sx_calls_made++;
    if (when == SX_WHEN_CHANGED) {
        sx_watch_signal(sx_object_signals[node->entry], call);
        if (sx_object_companions[node->entry] != sx_object_signals[node->entry])
            sx_watch_signal(sx_object_companions[node->entry], call);
        return call;
    }
    sx_call_list(call);
    return call;
}

static void sx_unwatch(sx_call *call) {
    sx_unwatch_signal(sx_object_signals[call->node->entry], call);
    sx_unwatch_signal(sx_object_companions[call->node->entry], call);
}

void sx_serve_remove(sx_call *call) {
    if (call->removed) return;
    call->removed = 1;
    /* One that waits to run in this round is freed after it. */
    if (call->when == SX_WHEN_CHANGED) {
        sx_unwatch(call);
        if (!call->queued) free(call);
        return;
    }
    for (sx_call **link = &sx_calls[call->when]; *link; link = &(*link)->next)
        if (*link == call) {
            *link = call->next;
            free(call);
            return;
        }
}

/* Whether a tool or a failure ended the run, and it does not go on until the end
 * of the delta cycle. */
static int sx_over(void) { return sx_stopping && (!sx_serve_by_cycle || *sx_failure); }

/* Run those of `calls` that are not removed in the meantime. */
static void sx_run_calls(sx_call *calls) {
    while (calls) {
        sx_call *call = calls;
        calls = call->next;
        call->next = 0;
        call->again = 0;
        if (!call->removed && (!sx_over() || call->when == SX_WHEN_ENDED)) call->run(call);
        call->queued = 0;
        if (call->removed || (call->when != SX_WHEN_CHANGED && !call->again))
            free(call);
        else if (call->when != SX_WHEN_CHANGED)
            sx_call_list(call);
    }
}

/* All that were asked for `when`; those that they ask for wait. */
static int sx_run_all(sx_when when) {
    sx_call *calls = sx_calls[when];
    sx_calls[when] = 0;
    sx_run_calls(calls);
    return calls != 0;
}

/* Those whose time has come. */
static int sx_run_due(void) {
    sx_call *calls = sx_calls[SX_WHEN_DUE], **end = &sx_calls[SX_WHEN_DUE];
    while (*end && (*end)->time <= sx_time) end = &(*end)->next;
    if (end == &sx_calls[SX_WHEN_DUE]) return 0;
    sx_calls[SX_WHEN_DUE] = *end;
    *end = 0;
    sx_run_calls(calls);
    return 1;
}

/* Those for the first `count` signals that changed, each once and in the order
 * they were asked for. */
static void sx_run_changed(uint32_t count) {
    sx_call *calls = 0;
    for (uint32_t change = 0; change < count; ++change) {
        uint32_t signal = sx_process_changes[change];
        if (signal >= sx_object_signal_count) continue;
        for (sx_watch *watch = sx_watches[signal]; watch; watch = watch->next) {
            sx_call *call = watch->call;
            if (call->queued) continue;
            call->queued = 1;
            sx_call **link = &calls;
            while (*link && (*link)->number < call->number) link = &(*link)->next;
            call->next = *link;
            *link = call;
        }
    }
    sx_run_calls(calls);
}

/* The simulation. */

uint64_t sx_serve_now(void) { return sx_time; }
uint32_t sx_serve_cycle(void) { return sx_cycle; }
void sx_serve_stop(void) { sx_stopping = 1; }

void sx_serve_fail(const char *why) {
    if (!*sx_failure) snprintf(sx_failure, sizeof sx_failure, "%s", why);
    sx_stopping = 1;
}

void sx_serve_refuse(const char *what, const char *why) {
    char message[sizeof sx_failure];
    if (sx_read_only) return;
    snprintf(message, sizeof message, "cannot write %s: %s", what, why);
    sx_serve_fail(message);
}

/* Everything of the present time. 0 once the run is over. */
static int sx_moment(void) {
    /* Whether the processes have something to do. */
    for (int more = 1;;) {
        if (sx_run_due() && sx_over()) return 0;
        if (more || sx_writes) {
            uint32_t before = sx_process_change_count;
            if (!sx_serve_by_cycle) sx_stage_writes();
            if (!sx_sim_publish(sx_time)) return 0;
            sx_run_changed(sx_process_change_count - before);
            if (sx_over()) return 0;
            sx_processing = 1;
            more = sx_sim_run();
            sx_processing = 0;
            if (more < 0 || sx_over()) return 0;
            if (more || sx_process_change_count) {
                /* That was one, and what it published is of the next. */
                if (sx_stopping) return 0;
                ++sx_cycle;
                more |= sx_serve_by_cycle;
            }
            sx_run_changed(sx_process_change_count);
        } else {
            int called = sx_run_all(SX_WHEN_SETTLED);
            if (!sx_serve_by_cycle) {
                if (!called) break;
            } else {
                if (!sx_writes) break;
                /* Nothing else is in the delta cycle that this makes. */
                if (sx_stopping) return 0;
                sx_stage_writes();
                ++sx_cycle;
                more = 1;
            }
        }
        if (sx_over()) return 0;
    }
    if (sx_over()) return 0;
    sx_wave_sample(sx_time);
    sx_read_only = 1;
    sx_run_all(SX_WHEN_READ_ONLY);
    sx_read_only = 0;
    return !sx_stopping;
}

/* When something happens next; 0 if nothing does. */
static int sx_next_time(uint64_t *time) {
    int due = sx_sim_next_due(time);
    const sx_call *call = sx_calls[SX_WHEN_DUE];
    if (call && (!due || call->time < *time)) *time = call->time;
    return due || call;
}

static int sx_simulate(void) {
    if (sx_sim_start(0)) {
        sx_outside_report(sx_outside_name, sx_runtime_error());
        return sx_sim_finish();
    }
    sx_sim_keep_on();
    /* The signals have what they start with before a tool looks at them. */
    int going = sx_sim_publish(0);
    if (going) {
        sx_run_all(SX_WHEN_STARTED);
        if (sx_serve_by_cycle) {
            sx_run_all(SX_WHEN_NEXT_TIME);
            sx_stage_writes();
        }
        going = !sx_over() && sx_moment();
    }
    for (uint64_t time; going && sx_next_time(&time);) {
        int later = time > sx_time;
        sx_time = time;
        sx_cycle = 0;
        if (later) sx_run_all(SX_WHEN_NEXT_TIME);
        /* What was put before the first delta cycle of a time is an event in it. */
        if (sx_serve_by_cycle) sx_stage_writes();
        going = !sx_over() && sx_moment();
    }
    const char *error = sx_runtime_error();
    if (!error && *sx_failure) error = sx_failure;
    if (error) sx_outside_report(sx_outside_name, error);
    sx_run_all(SX_WHEN_ENDED);
    return sx_sim_finish() || error;
}

static const char sx_usage[] =
    "--vpi LIB | --vhpi LIB [OPTIONS] [+PLUSARG ...]\n"
    "\n"
    "Simulates %s, driven by what it loads.\n"
    "\n"
    "  --vpi LIB              load a VPI library, such as cocotb's (repeatable)\n"
    "  --vhpi LIB             load a VHPI library (repeatable)\n"
    "  --arg NAME[=VALUE]     an argument, which std::env::arg(\"NAME\") reads\n"
    "  -o, --output PATH      write a waveform: VCD to a .vcd file, else FST\n"
    "  --stop-delta N         fail after N delta cycles at one time; 0 is no\n"
    "                         limit (default 10000)\n"
    "  -h, --help             print this\n";

/* The value of option `name` at `*at`, as `--name VALUE` or `--name=VALUE`;
 * null if it is another one. */
static const char *sx_option(const char *name, int argc, char **argv, int *at) {
    size_t length = strlen(name);
    if (strncmp(argv[*at], name, length)) return 0;
    if (argv[*at][length] == '=') return argv[*at] + length + 1;
    if (argv[*at][length]) return 0;
    if (++*at < argc) return argv[*at];
    fprintf(stderr, "%s requires a value\n", name);
    exit(2);
}

/* A library of a tool, and the list of what to call in it for an interface. */
typedef struct {
    const char *path, *interface, *list;
} sx_library;

/* 0, or it is reported. */
static int sx_library_load(const sx_library *library) {
    /* A file of this directory, not one of the system's. */
    char *here = sx_need(strlen(library->path) + 3, 1);
    strcat(strcpy(here, strchr(library->path, '/') ? "" : "./"), library->path);
    void *loaded = dlopen(here, RTLD_LAZY | RTLD_GLOBAL);
    free(here);
    if (!loaded) {
        fprintf(stderr, "cannot load %s: %s\n", library->path, dlerror());
        return 1;
    }
    void (**start)(void) = (void (**)(void))dlsym(loaded, library->list);
    if (!start) {
        fprintf(stderr, "%s is no %s library: it has no %s\n", library->path, library->interface,
                library->list);
        return 1;
    }
    for (; *start; ++start) (*start)();
    return 0;
}

int main(int argc, char **argv) {
    const char **arguments = sx_need((size_t)argc, sizeof *arguments);
    sx_library *libraries = sx_need((size_t)argc, sizeof *libraries);
    const char *wave = 0;
    int argument_count = 0, library_count = 0;
    for (int at = 1; at < argc; ++at) {
        const char *value;
        if ((value = sx_option("--vpi", argc, argv, &at))) {
            libraries[library_count++] = (sx_library){value, "VPI", "vlog_startup_routines"};
        } else if ((value = sx_option("--vhpi", argc, argv, &at))) {
            libraries[library_count++] = (sx_library){value, "VHPI", "vhpi_startup_routines"};
            sx_serve_by_cycle = 1;
        } else if ((value = sx_option("--arg", argc, argv, &at))) {
            arguments[argument_count++] = value;
        } else if ((value = sx_option("-o", argc, argv, &at)) ||
                   (value = sx_option("--output", argc, argv, &at))) {
            wave = value;
        } else if ((value = sx_option("--stop-delta", argc, argv, &at))) {
            char *end = 0;
            errno = 0;
            unsigned long long limit = *value >= '0' && *value <= '9' ? strtoull(value, &end, 10) : 0;
            if (!end || *end || errno) {
                fprintf(stderr, "--stop-delta requires a number of delta cycles; 0 is no limit\n");
                return 2;
            }
            sx_runtime_stop_delta(limit);
        } else if (!strcmp(argv[at], "-h") || !strcmp(argv[at], "--help")) {
            printf("Usage: %s ", argv[0]);
            printf(sx_usage, sx_outside_name);
            return 0;
        } else if (argv[at][0] != '+') {
            fprintf(stderr, "unexpected argument: %s; see --help\n", argv[at]);
            return 2;
        }
    }
    if (!library_count) {
        fprintf(stderr, "nothing drives %s: give a library with --vpi LIB or --vhpi LIB; see "
                        "--help\n",
                sx_outside_name);
        return 2;
    }
    sx_serve_argc = argc;
    sx_serve_argv = argv;
    sx_runtime_arguments(arguments, argument_count);
    sx_tree_new();
    sx_write_of = sx_need(sx_object_signal_count, sizeof *sx_write_of);
    sx_force_of = sx_need(sx_object_signal_count, sizeof *sx_force_of);
    sx_watches = sx_need(sx_object_signal_count, sizeof *sx_watches);
    if (wave) {
        const char *dot = strrchr(wave, '.');
        int vcd = dot && !strcasecmp(dot, ".vcd");
        if (!(vcd ? sx_wave_open_vcd(wave) : sx_wave_open_fst(wave))) return 2;
    }
    for (int at = 0; at < library_count; ++at)
        if (sx_library_load(&libraries[at])) return 2;
    int result = sx_simulate();
    sx_wave_close();
    fflush(0);
    return result ? 1 : 0;
}
