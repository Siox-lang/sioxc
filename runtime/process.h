#ifndef SIOX_PROCESS_RUNTIME_H
#define SIOX_PROCESS_RUNTIME_H

#include <stdint.h>

/* How the compiler lays out a companion: so many groups after each other, one
 * bit for every element in each. The value plane has the lowest bit of an
 * element's code, and group `n` its bit `n + 1`. */
extern const uint32_t sx_companion_groups;

/* How many bits of a companion are one element's. */
static inline uint32_t sx_companion_bits(void) { return sx_companion_groups; }

/* Where the companion of `total` elements has bit `index` of `element`'s. */
static inline uint32_t sx_companion_bit(uint32_t total, uint32_t element,
                                        uint32_t index) {
    return index * total + element;
}

/* Run one immutable Process IR test descriptor. Zero means success, 1 that the
 * test failed, 2 that it could not run. */
int sx_runtime_run_test(uint32_t test);

/* The same run in steps, for a scheduler outside: another simulator, or a tool
 * that drives the design (siox-paper, docs/co-simulation.md). `sx_runtime_run_test`
 * is `start`, then `settle` and `advance` to what is due by turns, and
 * `finish`. One run at a time. Times are in femtoseconds. */

/* Reset the design and get test `test` ready to run. 0, or as
 * `sx_runtime_run_test` why it cannot. `sx_sim_finish` follows either way. */
int sx_sim_start(uint32_t test);
/* Do not end when the processes of the test have: whoever drives the design from
 * outside is one more, which never does. */
void sx_sim_keep_on(void);
/* Run every delta cycle of the present time. 0 once the run is over. */
int sx_sim_settle(void);
/* When something is due next, in `*time`; 0 if nothing is. */
int sx_sim_next_due(uint64_t *time);
/* Go on to `time`, no later than what is due next, and apply what is due then.
 * It may be the present, to publish what `sx_deposit` staged. 0 once the run
 * is over. */
int sx_sim_advance(uint64_t time);
/* One delta cycle at `time`, for a scheduler that has delta cycles too: the
 * processes run on what `sx_deposit` staged and on what the last step wrote,
 * and what they write is published. 1 if the next delta cycle has more to do,
 * 0 if not, -1 once the run is over. What was staged before the first step is
 * what the signals start with. Instead of `sx_sim_settle` and
 * `sx_sim_advance`. */
int sx_sim_step(uint64_t time);
/* The same in two parts, for who looks at the signals in between: first what
 * `sx_deposit` staged is published, beside what the last step wrote, 0 once the
 * run is over; then the processes run. The first call before the first step
 * gives the signals what they start with. */
int sx_sim_publish(uint64_t time);
int sx_sim_run(void);
/* End the run. What `sx_runtime_run_test` returns. */
int sx_sim_finish(void);
/* Give signal `signal` the value in `words`, the lowest word first: at the next
 * `sx_sim_advance`, together with what is due then. Only an object that is
 * driven from outside has it. */
void sx_deposit(uint32_t signal, const uint64_t *words);

/* Human-readable explanation for the most recent nonzero result. */
const char *sx_runtime_error(void);

/* Fail a test whose design still changes after `limit` delta cycles at one
 * simulation time; zero lets it run on. The default is 10000. */
void sx_runtime_stop_delta(uint64_t limit);

/* The test arguments `std::env::arg` reads, each `name=value` or `name`; they
 * must outlive the tests. */
void sx_runtime_arguments(const char *const *arguments, int count);

/* Current simulation time in femtoseconds. */
uint64_t sx_runtime_now(void);

/* Capture a narrow value, optional packed companion words and physical target
 * offset. The driver/root family plus each physical scalar lane identifies
 * the inertial waveform. Descriptor arrays are immutable object constants. */
void sx_runtime_schedule(uint32_t site, uint64_t delay, const uint64_t *words,
                         uint32_t word_count, uint32_t waveform,
                         uint32_t offset, uint32_t width, uint8_t reverse,
                         const uint32_t *lane_offsets,
                         const uint32_t *lane_widths, uint32_t lane_count);

/* The same for a delay computed at run time: a negative one fails the test. */
void sx_runtime_schedule_signed(uint32_t site, uint64_t delay, const uint64_t *words,
                                uint32_t word_count, uint32_t waveform,
                                uint32_t offset, uint32_t width, uint8_t reverse,
                                const uint32_t *lane_offsets,
                                const uint32_t *lane_widths, uint32_t lane_count);

/* Suspend the current process and enqueue its resume block after `delay`. */
void sx_runtime_suspend_time(uint32_t process, uint32_t resume_block,
                             uint64_t delay);
/* The same for a `time` computed at run time: a negative one fails the test. */
void sx_runtime_suspend_signed_time(uint32_t process, uint32_t resume_block,
                                    uint64_t delay);

/* Suspend until a design/storage change lets the emitted trigger block
 * re-evaluate its normalized condition. */
void sx_runtime_suspend_condition(uint32_t process, uint32_t recheck_block);

/* `await <condition> for <time>`: as `sx_runtime_suspend_condition`, and also
 * resume at `timeout_block` after `delay` unless a settle disarms the timer
 * first. The signed form rejects a negative computed time. */
void sx_runtime_suspend_condition_for(uint32_t process, uint32_t recheck_block,
                                      uint32_t timeout_block, uint64_t delay);
void sx_runtime_suspend_condition_for_signed(uint32_t process,
                                             uint32_t recheck_block,
                                             uint32_t timeout_block,
                                             uint64_t delay);

/* Resume the current foreground process after reactive delta cycles settle. */
void sx_runtime_settle(uint32_t process, uint32_t resume_block);
/* The condition of an `await <condition> for <time>` held: disarms the
 * await's timer, and the process goes on in the same delta cycle. Gives 1 if
 * the test failed. The signed form rejects a negative computed timeout. */
uint32_t sx_runtime_await_met(uint32_t process, uint64_t delay);
uint32_t sx_runtime_await_met_signed(uint32_t process, uint64_t delay);

/* Report source-level runtime operations emitted from Process IR. Assertions
 * return nonzero when they fail so the generated process entry can stop before
 * executing any later statement in the same basic block. */
uint8_t sx_runtime_assert(uint8_t condition, const char *message,
                          uint32_t file, uint32_t offset);
void sx_runtime_warn(uint8_t condition, const char *message,
                     uint32_t file, uint32_t offset);
void sx_runtime_print(const char *message);
/* Attach a source location to an error raised while evaluating a declaration
 * initializer. A successful initializer leaves the runtime untouched. */
void sx_runtime_note_location(uint32_t file, uint32_t offset);
/* Build a typed runtime message without design-specific generated source.
 * Numeric words are little-endian and `width` is the exact logical width. */
void sx_runtime_format_begin(void);
void sx_runtime_format_text(const char *text);
void sx_runtime_format_bytes(const char *text, uint64_t length);
uint64_t sx_runtime_format_length(void);
void sx_runtime_format_string(uint64_t handle);
void sx_runtime_format_unsigned(const uint64_t *words, uint32_t word_count,
                                uint32_t width);
void sx_runtime_format_signed(const uint64_t *words, uint32_t word_count,
                              uint32_t width);
void sx_runtime_format_unsigned_word(uint64_t word, uint32_t width);
void sx_runtime_format_signed_word(uint64_t word, uint32_t width);
/* The elements of the vector the next number is read from: `value` has the
 * lowest bit of each element's code and `rest` the higher ones, `groups` runs
 * of `width` bits. `symbols` has the character of each code, and the masks
 * tell which codes are no number and which are high impedance. A number with
 * such an element is written by its elements, not its value. */
void sx_runtime_format_elements(const uint64_t *value, const uint64_t *rest,
                                uint32_t width, uint32_t groups, const char *symbols,
                                uint64_t unknown, uint64_t impedance);
void sx_runtime_format_real(uint64_t bits);
void sx_runtime_format_char(uint32_t value);
/* How the next number is written: form 0 decimal, 1/2 scientific (e/E),
 * 3/4 hex (x/X), 5 binary, 6 octal; precision -1 for none; flags bit 0 `+`,
 * bit 1 `#` (radix prefix), bit 2 `?` (a real keeps its point). Reset once a
 * number consumes it. */
void sx_runtime_format_notation(uint32_t form, int32_t precision, uint32_t flags);
/* Pad everything written until the matching close to `width` characters
 * with `fill` (a Unicode scalar), align 0 left, 1 center, 2 right; `zero`
 * pads a number with zeros after its sign and radix prefix instead. */
void sx_runtime_format_open(uint32_t fill, uint32_t align, uint32_t width, uint32_t zero);
void sx_runtime_format_close(void);
const char *sx_runtime_format_end(void);
uint32_t sx_runtime_warning_count(void);

/* Reproducible testbench randomization. Values cross the fixed ABI as raw
 * words; `uniform` returns the IEEE-754 bit representation of an f64. */
void sx_runtime_seed(uint64_t seed);
uint64_t sx_runtime_rand(void);
uint64_t sx_runtime_randint(uint64_t left, uint64_t right);
uint64_t sx_runtime_uniform(void);

/* Runtime-owned UTF-8 strings and raw file values. Handles are nonzero and remain valid until
 * the current test finishes; the scheduler releases every allocation between
 * tests. Fixed values use the same low-word-first, low-byte-first packing on
 * every host. Paths have already been resolved against the source directory
 * by Process lowering. */
uint64_t sx_runtime_read_utf8(const char *path);
uint64_t sx_runtime_read_array(const char *path, uint64_t element_bytes);
uint8_t sx_runtime_read_utf8_fixed(const char *path, uint64_t *words,
                                   uint32_t word_count,
                                   uint32_t character_capacity);
uint8_t sx_runtime_read_binary(const char *path, uint64_t *words,
                               uint32_t word_count, uint32_t byte_capacity);
const char *sx_runtime_source_path(const char *directory, const char *path);
const char *sx_runtime_string_utf8(uint64_t handle);
uint8_t sx_runtime_frame_room(const char *function);
uint64_t sx_runtime_frame_push(const uint64_t *words, uint32_t count);
uint64_t sx_runtime_frame_pop(uint64_t *words, uint32_t count);
void sx_runtime_array_index_words(uint64_t handle, uint64_t index, uint64_t *words,
                                  uint32_t count, uint32_t labelled);
uint64_t sx_runtime_array_copy(uint64_t handle, uint64_t depth);
uint64_t sx_runtime_array_slice(uint64_t handle, uint64_t left, uint64_t right);
uint64_t sx_runtime_array_relabel(uint64_t handle, uint64_t left,
                                  uint64_t descending, uint64_t fresh);
uint64_t sx_runtime_array_bound(uint64_t handle, uint64_t which);
uint64_t sx_runtime_array_walk(uint64_t handle, const uint64_t *map, uint64_t length);
uint64_t sx_runtime_array_text(uint64_t handle, uint32_t kind, uint32_t width,
                               uint32_t debug);
uint64_t sx_runtime_array_from(const uint64_t *words, uint64_t count,
                               uint64_t width);
uint64_t sx_runtime_read_symbols(const char *path, const char *alphabet,
                                 const uint64_t *codes);
uint64_t sx_runtime_string_from_utf8(const char *text);
uint64_t sx_runtime_string_from_bytes(const char *text, uint64_t length);
uint64_t sx_runtime_array_push(uint64_t handle, const uint64_t *words,
                               uint32_t count);
uint64_t sx_runtime_array_resize(uint64_t handle, uint64_t length,
                                 uint64_t words);
void sx_runtime_array_store(uint64_t handle, uint64_t index,
                            const uint64_t *words, uint32_t count);
uint64_t sx_runtime_file_exists(const char *path);
uint64_t sx_runtime_string_length(uint64_t handle);
uint64_t sx_runtime_string_index(uint64_t handle, uint64_t index);
uint64_t sx_runtime_string_index_at(uint64_t handle, uint64_t index,
                                    uint32_t file, uint32_t offset);
/* Explicit UTF-8 byte length preserves embedded NUL characters. */
uint64_t sx_runtime_string_equals_utf8(uint64_t handle, const char *text,
                                       uint64_t length);
/* Two runtime strings by their text; an unset handle is the empty string. */
uint64_t sx_runtime_string_equals(uint64_t left, uint64_t right);

/* Read-only debugger snapshots borrow immutable content until test cleanup.
 * An unset/stale handle yields an empty view without changing runtime errors. */
void sx_runtime_debug_string(uint32_t root, uint64_t handle, uint64_t *length,
                             const uint32_t **data, uint64_t *byte_length,
                             const char **utf8);

#endif
