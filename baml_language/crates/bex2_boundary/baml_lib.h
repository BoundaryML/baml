/*
 * baml_lib.h: the C API of a BAML program built with
 * `baml pack --native --shared`.
 *
 * A host loads the library, calls `baml_lib_init` once, then calls BAML
 * functions by id. Arguments and results cross as bytes in the format of
 * README.md (next to this file). The host never sees a pointer into BAML
 * memory: results are copied into buffers the host passes.
 *
 * Threads: every function may be called from any thread, at the same time,
 * including while `baml_lib_shutdown` runs (once it has started, they
 * report BAML_LIB_ERR_NOT_INITIALIZED or refuse the call). `baml_lib_init`
 * and `baml_lib_shutdown` are serialized with each other. Function ids and
 * type ids come from `baml_lib_describe`.
 *
 * Host stack: a calling thread needs at least 64 KiB of free stack. BAML code,
 * argument decoding and result encoding never run on the host thread's stack:
 * `call_sync` switches to a stack the library owns (on aarch64) or hands the
 * call to a library worker (elsewhere), and `baml_lib_init` runs the program's
 * global initialization on a stack the library owns.
 *
 * Loading: every library built this way exports the same names, so load each
 * with dlopen (RTLD_LOCAL); do not link two of them into one executable.
 * dlclose after baml_lib_shutdown is not supported (a runtime thread for I/O
 * outlives shutdown).
 *
 * Out-parameters: on an error return (a negative code), out-parameters hold
 * zeros where the function documents it, and are otherwise left untouched.
 *
 * fork: do not fork a process after baml_lib_init and use the library in the
 * child: the child has none of the worker threads, so a call that waits never
 * ends there. (Python's multiprocessing forks by default on Linux: use the
 * "spawn" start method.)
 */
#ifndef BAML_LIB_H
#define BAML_LIB_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Return codes. */
#define BAML_LIB_OK 0                    /* done */
#define BAML_LIB_TOO_SMALL 1             /* buffer too small; length reported, data kept */
#define BAML_LIB_EMPTY 2                 /* no event queued */
#define BAML_LIB_ALREADY 3               /* already initialized */
#define BAML_LIB_UNKNOWN_CALL 4          /* no such call (finished, or never started) */
#define BAML_LIB_UNKNOWN_HANDLE 5        /* no such handle (released, or never given out) */
#define BAML_LIB_ERR_NOT_INITIALIZED (-1)
#define BAML_LIB_ERR_INVALID_ARGUMENT (-2) /* null pointer with a non-zero length */
#define BAML_LIB_ERR_INIT_FAILED (-3)      /* init failed: program init threw, or a worker
                                              thread could not start; message returned */
#define BAML_LIB_ERR_INTERNAL (-4)         /* a bug in the library; it did not crash */

/* Call status (see the crate README, "Results"). */
#define BAML_LIB_RETURNED 0
#define BAML_LIB_THREW 1
#define BAML_LIB_PANICKED 2
#define BAML_LIB_EXITED 3
#define BAML_LIB_CANCELLED 4
#define BAML_LIB_TIMED_OUT 5
#define BAML_LIB_REFUSED 6

/* Call targets. */
#define BAML_LIB_TARGET_EXPORT 0   /* target = function id from describe */
#define BAML_LIB_TARGET_CALLABLE 1 /* target = handle of a function value; arguments are a
                                      u32 count then self-describing values; the result is
                                      self-describing (see README.md, "Calls through a
                                      function value") */

/* Event kinds. */
#define BAML_LIB_EVENT_FINISHED 1

typedef struct {
    uint32_t size;      /* sizeof(baml_lib_config); fields beyond it are not read */
    uint32_t workers;   /* worker threads; 0 = $BAML_WORKERS if set, else one per core (at most 64) */
    uint32_t max_calls; /* calls in flight; 0 = 16384. Calls over it end with BAML_LIB_REFUSED.
                           Tasks a call spawns are not counted */
} baml_lib_config;

typedef struct {
    uint64_t call;     /* call id (for baml_lib_take) */
    uint32_t status;   /* BAML_LIB_RETURNED, ... */
    uint32_t reserved;
    uint64_t len;      /* length of the result bytes */
} baml_lib_result;

typedef struct {
    uint64_t call;     /* call id returned by baml_lib_call */
    uint32_t kind;     /* BAML_LIB_EVENT_FINISHED */
    uint32_t status;   /* BAML_LIB_RETURNED, ... */
    uint64_t len;      /* length of the event bytes */
} baml_lib_event;

/*
 * Starts the library: creates the runtime, runs the program's global
 * initialization (on a library stack, with a stack limit: a too-deep
 * initializer fails with BAML_LIB_ERR_INIT_FAILED), and starts the workers.
 * `config` may be NULL. On BAML_LIB_ERR_INIT_FAILED, up to `err_cap` bytes of
 * a UTF-8 message are copied into `err` and its full length is stored in
 * `*err_len` (both may be NULL); on any other return `*err_len` is 0.
 */
int32_t baml_lib_init(const baml_lib_config *config, uint8_t *err, size_t err_cap,
                      size_t *err_len);

/*
 * Stops the workers and frees the runtime. New calls are refused at once.
 * Shutdown then blocks until every running call is blocked waiting or done:
 * a call that computes without waiting runs to its end first (cancellation
 * cannot stop it yet), so one that computes forever blocks shutdown, and any
 * baml_lib_init behind it, forever. Then it stops the workers. A thread
 * blocked in baml_lib_call_sync returns BAML_LIB_CANCELLED; async calls still
 * in flight end without an event. Remove the wake fd from your poll set
 * first: it is closed, and its number may be reused. baml_lib_init may be
 * called again after.
 */
void baml_lib_shutdown(void);

/*
 * The program's functions and types as JSON:
 *   {"format": 2,
 *    "functions": [{"id", "name", "doc", "params": [{"name", "type", "has_default"}], "returns"}],
 *    "types": [{"id", "name", "kind": "class"|"enum"|"interface"|"opaque",
 *               "fields": [{"name", "type"}] | "variants": ["Name", ...]}]}
 * A type is a JSON tree: {"kind": "int"}, {"kind": "list", "of": T},
 * {"kind": "map", "key": K, "value": V}, {"kind": "optional", "of": T},
 * {"kind": "tuple", "items": [...]}, {"kind": "union", "members": [...]},
 * {"kind": "class"|"enum", "id": N, "name": "..."}, {"kind": "literal", "value": v},
 * {"kind": "unknown"} (any value, self-describing), {"kind": "erased"} (a type
 * parameter or recursive alias the compiled code does not know at run time:
 * no value is accepted there), ...
 * Functions also carry "qualified_name", "throws" (a type), "type_params" (a
 * count), "method_of" (a type id or null: methods of the project's classes are
 * exported as "Class.method"; an instance method's first parameter is `self`),
 * "returns_type_param" / "returns_generic" and, per parameter, "type_param" (the
 * parameter's type is that type parameter) / "generic" (it mentions one; such
 * types are `unknown` and cross self-describing), and "may_wait" (true when the
 * function can sleep, await, spawn, do I/O or call a function value: such a
 * function is refused on targets that cannot switch tasks, today every target
 * but aarch64; when a class hook can wait, every function is marked, and the
 * refusal names the hook). Types also carry "qualified_name" and, for a
 * class, "type_params"; the list holds every class and enum the program
 * emits. "opaque" types cross as handles. A host cannot send an instance of a
 * generic class ("type_params" > 0). `baml pack --shared` leaves out (with a
 * warning) every generic function, and every function whose parameters or
 * result reach, through type arguments, class fields, lists, maps, optionals,
 * tuples, unions or interface type arguments, a generic class or an erased
 * type (a recursive alias such as `json`, a resource or prompt type).
 * Copies the JSON into `out` when `out` is non-NULL and it fits, and returns
 * its length (0 when not initialized). Call with out = NULL to ask the length.
 */
size_t baml_lib_describe(uint8_t *out, size_t cap);

/*
 * Counters as JSON ("calls_in_flight", "max_calls", "sync_inline",
 * "sync_submitted", "refused_full", "guests", "events_queued",
 * "results_kept", "handles"), copied like baml_lib_describe. For monitoring
 * and tests. The length can change between two calls: copy again while the
 * returned length is larger than `cap`.
 */
size_t baml_lib_stats(uint8_t *out, size_t cap);

/*
 * Forgets a handle (a function value, future or opaque object the library
 * returned). Using it afterwards is refused. Returns BAML_LIB_OK, or
 * BAML_LIB_UNKNOWN_HANDLE for an unknown or already released handle. Handles
 * never released live until baml_lib_shutdown.
 */
int32_t baml_lib_release(uint64_t handle);

/*
 * Copies the 32-byte interface digest (SHA-256) into `out` when `out` is
 * non-NULL and cap >= 32; returns 32 (0 when not initialized). It covers
 * everything a host relies on (the content of baml_lib_describe without doc
 * comments: ids, names, types, field order, defaults, flags). Generated code
 * compares it when it loads the library.
 */
size_t baml_lib_interface_digest(uint8_t *out, size_t cap);

/*
 * Starts an async call. Returns its call id at once; the result arrives as a
 * BAML_LIB_EVENT_FINISHED event (see baml_lib_next_event). A bad target or bad
 * arguments also arrive as an event, with status BAML_LIB_REFUSED.
 * `timeout_ms` > 0 sets a deadline that many milliseconds from now: the call
 * is cancelled then and ends with BAML_LIB_TIMED_OUT. Like baml_lib_cancel it
 * acts where the code waits. 0 = no deadline. baml_lib_call_sync takes it too.
 * Returns 0 when the library is not initialized or `args` is invalid (no
 * event follows). The event can be queued, and read by another thread,
 * before this returns the id: a host that reads events on several threads
 * registers the id under a lock held across this call, or keeps events for
 * ids it does not know yet.
 */
uint64_t baml_lib_call(uint32_t target_kind, uint64_t target, const uint8_t *args,
                       size_t args_len, uint64_t timeout_ms);

/*
 * Runs a call on the calling thread until it finishes or first waits (sleep,
 * I/O, await); a call that waits finishes on a library worker while this
 * thread blocks. Fills `*result`. Returns BAML_LIB_OK when the result bytes
 * were copied into `out`, or BAML_LIB_TOO_SMALL when they did not fit: then
 * `result->len` is the needed length and the bytes are kept for
 * baml_lib_take(result->call, ...). On a negative return `*result` is zeroed.
 */
int32_t baml_lib_call_sync(uint32_t target_kind, uint64_t target, const uint8_t *args,
                           size_t args_len, uint64_t timeout_ms, uint8_t *out, size_t out_cap,
                           baml_lib_result *result);

/*
 * Copies a result kept by baml_lib_call_sync into `out` and forgets it.
 * Returns BAML_LIB_TOO_SMALL (keeping it) when it does not fit, and
 * BAML_LIB_UNKNOWN_CALL when nothing is kept for `call`. `*len` (may be NULL)
 * receives the result length.
 */
int32_t baml_lib_take(uint64_t call, uint8_t *out, size_t cap, size_t *len);

/*
 * Requests cancellation of an async call. It ends with BAML_LIB_CANCELLED where
 * it next waits (sleep, I/O, await); code that only computes is not stopped
 * yet. Returns BAML_LIB_UNKNOWN_CALL when the call already finished (then its
 * event carries the result it finished with; BAML_LIB_OK means the event says
 * BAML_LIB_CANCELLED). A call_sync cannot be cancelled (its id is known only
 * when it returns).
 */
int32_t baml_lib_cancel(uint64_t call);

/*
 * A file descriptor that is readable exactly while at least one event is
 * queued. Wait on it (select, poll, epoll, kqueue, asyncio add_reader), then
 * call baml_lib_next_event until BAML_LIB_EMPTY. Never read from it yourself:
 * baml_lib_next_event drains it. Returns -1 when not initialized.
 */
int32_t baml_lib_wake_fd(void);

/*
 * Pops the next event into `*ev` and copies its bytes into `out`.
 * Returns BAML_LIB_EMPTY when no event is queued, or BAML_LIB_TOO_SMALL when
 * the bytes do not fit: `*ev` is filled (with the needed `len`) and the event
 * stays queued, so call again with a bigger buffer. With several threads
 * reading events, another thread may take that event first: the next call
 * can return a different one.
 */
int32_t baml_lib_next_event(baml_lib_event *ev, uint8_t *out, size_t cap);

#ifdef __cplusplus
}
#endif

#endif /* BAML_LIB_H */
