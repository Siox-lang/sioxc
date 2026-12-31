#ifndef SIOX_OUTSIDE_RUNTIME_H
#define SIOX_OUTSIDE_RUNTIME_H

#include <stdint.h>
#include <stdio.h>
#include <string.h>

/* A design that another simulator hosts: one block, and the ports by which the
 * host drives it. The tables are part of the design object; the code here is
 * the same for every host (siox-paper, docs/co-simulation.md). */

/* How a port's value is handed over. */
enum {
    SX_OUTSIDE_SYMBOLS = 0, /* a character for each element */
    SX_OUTSIDE_INTEGER = 1,
    SX_OUTSIDE_REAL = 2
};

extern const char sx_outside_name[];
extern const uint32_t sx_outside_port_count;
/* As the block's shell in the host's language names it. */
extern const char *const sx_outside_port_names[];
extern const uint32_t sx_outside_port_inputs[];
extern const uint32_t sx_outside_port_kinds[];
/* How many elements a port has. */
extern const uint32_t sx_outside_port_widths[];
/* Nonzero for a port that is a vector, also one of a single element. */
extern const uint32_t sx_outside_port_vectors[];
/* The character of each code an element can have. */
extern const char *const sx_outside_port_symbols[];

/* Say `error` of the run, or that it failed. The block is an instance of a
 * generated test (src/cosim.rs), of which the user knows nothing. */
static inline void sx_outside_report(const char *error) {
    static const char instance[] = "SioxOutsideHost.siox_block";
    fprintf(stderr, "%s: ", sx_outside_name);
    if (!error) error = "failed";
    for (const char *at; (at = strstr(error, instance)); error = at + sizeof instance - 1)
        fprintf(stderr, "%.*s%s", (int)(at - error), error, sx_outside_name);
    fprintf(stderr, "%s\n", error);
}

/* Get the block ready to run. 0, or why it cannot is reported. */
int sx_outside_start(void);
/* One delta cycle of the block at `time`, no earlier than before, on the inputs
 * put since the last one; those before the first are what they start with. 1 if
 * the next delta cycle has more to do, 0 if not, -1 once the block failed, and
 * that is reported. */
int sx_outside_step(uint64_t time);
/* Nonzero if the block failed. */
int sx_outside_finish(void);

/* The elements of a port as characters, the leftmost first, and no zero after
 * them. An input with a character that its type does not have is refused: 0. */
void sx_outside_get(uint32_t port, char *symbols);
int sx_outside_put(uint32_t port, const char *symbols);
/* A port of the kinds that are one number: an integer, or the bits of a real. */
uint64_t sx_outside_get_word(uint32_t port);
void sx_outside_put_word(uint32_t port, uint64_t value);

#endif
