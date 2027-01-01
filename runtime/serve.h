#ifndef SIOX_SERVE_H
#define SIOX_SERVE_H

#include <stdint.h>

/* A design that a tool drives, through one of the standard interfaces
 * (siox-paper, docs/co-simulation.md). What the tool sees of it is here: the
 * tree of its scopes and values, reading and writing them, and being called
 * when something happens. An interface is a file beside this one that gives
 * that its standard's names (`serve_vpi.c`). */

/* What the values of an object are. */
enum {
    SX_SYMBOLS = 0, /* a character of a list for each element */
    SX_INTEGER = 1, /* a whole number of 64 bits */
    SX_REAL = 2,
    SX_ENUM = 3,    /* one of the numbers in a list of names */
    SX_SMALL = 4    /* a whole number whose range fits in 32 bits */
};

/* The tables of the design object (src/llvm/process/objects.rs). */
extern const char sx_outside_name[];
extern const char sx_compiler_version[];
extern const uint32_t sx_scope_count;
extern const uint32_t sx_scope_parents[];
extern const char *const sx_scope_names[];
/* The entity of an instance; empty for a struct or a generate. */
extern const char *const sx_scope_entities[];
/* The ports of an instance, as they are declared: which are those of a scope,
 * their names, and for each 1 for an input, 2 for an output, 3 for both ways or
 * 0 where a view says it of each field. */
extern const uint32_t sx_scope_port_offsets[];
extern const char *const sx_port_names[];
extern const uint32_t sx_port_directions[];
extern const uint32_t sx_object_count;
extern const char *const sx_object_names[];
extern const uint32_t sx_object_kinds[];
extern const uint32_t sx_object_elements[];
/* Nonzero for a vector, also of one element. */
extern const uint32_t sx_object_vectors[];
/* The labels of its first and its last element as it is written, or the least
 * and the greatest value of a whole number. */
extern const int64_t sx_object_lefts[];
extern const int64_t sx_object_rights[];
extern const uint32_t sx_object_signed[];
/* The character of each code, or `Name=code:number` for each value of an
 * enum: what is stored, and its number in the source. */
extern const char *const sx_object_symbols[];
/* The name of its type, if that is an enum or a vector with a name. */
extern const char *const sx_object_types[];

typedef enum {
    SX_SCOPE,
    SX_ARRAY,  /* of values that are objects of their own */
    SX_OBJECT,
    SX_ELEMENT /* of a vector */
} sx_node_kind;

typedef struct sx_node {
    /* What an interface keeps with it. */
    void *own;
    sx_node_kind kind;
    /* The name in its scope, `memory[3]` for an element of an array. */
    const char *name;
    struct sx_node *parent, *first, *last, *next;
    /* Which scope or object of the tables. */
    uint32_t entry;
    /* The label of an element, and which it is of a vector, the last one 0. */
    int32_t label;
    uint32_t element;
    /* The elements of a vector, once one of them was asked for. */
    struct sx_node *elements;
} sx_node;

/* The block, as the root of its scopes. */
extern sx_node *sx_serve_top;
/* The scope or value with this full name, or null. */
sx_node *sx_serve_find(const char *name);
/* The element with a label of an array or a vector, or null. */
sx_node *sx_serve_element(sx_node *node, int32_t label);

/* How many characters the value of a node of SX_SYMBOLS has, and these, the
 * leftmost first, without a zero after them. */
uint32_t sx_serve_length(const sx_node *node);
void sx_serve_get(const sx_node *node, char *symbols);
/* A value of the other kinds. */
uint64_t sx_serve_get_word(const sx_node *node);

typedef enum {
    /* From the next delta cycle on. */
    SX_PUT_DEPOSIT,
    /* The same, but it can be read back at once. */
    SX_PUT_NOW,
    /* Keep it, whatever the design assigns. */
    SX_PUT_FORCE,
    /* Go back to what the design assigned last. */
    SX_PUT_RELEASE
} sx_put_how;
/* 0, or why the value cannot be written. */
const char *sx_serve_put(sx_node *node, const char *symbols, sx_put_how how);
const char *sx_serve_put_word(sx_node *node, uint64_t value, sx_put_how how);

/* Nonzero once a tool counts delta cycles, as those of VHDL do. What it puts is
 * then of the next one, together with what the processes of this one assign, and
 * reads as before until that; a run it ends completes this one. Else a put comes
 * before the processes, as in Verilog. */
extern int sx_serve_by_cycle;

/* When a tool is called. */
typedef enum {
    /* Before anything ran. */
    SX_WHEN_STARTED,
    /* After the last thing ran. */
    SX_WHEN_ENDED,
    /* After a delta cycle, or a put, that changed the signal of a node. */
    SX_WHEN_CHANGED,
    /* When the processes of a delta cycle have run. */
    SX_WHEN_PROCESSED,
    /* When nothing is left to do at this time. What is put then runs at the
     * same time. */
    SX_WHEN_SETTLED,
    /* The same after those, and nothing can be put. */
    SX_WHEN_READ_ONLY,
    /* When time went on, and with `sx_serve_by_cycle` at the first time. */
    SX_WHEN_NEXT_TIME,
    /* At a time. */
    SX_WHEN_DUE
} sx_when;

typedef struct sx_call {
    void (*run)(struct sx_call *call);
    void *own;
    sx_when when;
    sx_node *node;
    uint64_t time;
    /* The order they were asked for in. */
    uint64_t number;
    int removed, queued;
    /* Set by `run` to be called again: then, or at another `time`. */
    int again;
    struct sx_call *next;
} sx_call;

/* Have `run` called: once, or at each change until it is removed. One that ran
 * once is freed after it. Null without memory. */
sx_call *sx_serve_call(sx_when when, sx_node *node, uint64_t time, void (*run)(sx_call *),
                       void *own);
void sx_serve_remove(sx_call *call);

/* The present time, in femtoseconds. */
uint64_t sx_serve_now(void);
/* How many delta cycles came before this one at the present time. */
uint32_t sx_serve_cycle(void);
/* End the simulation after the present call. */
void sx_serve_stop(void);
/* `what` could not be put, for `why`: the run fails, as it does where the design
 * assigns a value out of range. A tool may not look at the error, and would go
 * on with a value it did not write. In a read-only call it is left to the tool. */
void sx_serve_refuse(const char *what, const char *why);
/* End the run at once, as failed. */
void sx_serve_fail(const char *why);

/* The arguments of the program. */
extern int sx_serve_argc;
extern char **sx_serve_argv;

#endif
