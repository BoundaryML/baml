/*
 * baml_lib.h: the C API of a BAML program built with
 * `baml build --native --shared`.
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
 * `call_sync` switches to a stack the library owns, and `baml_lib_init` runs
 * the program's global initialization on a stack the library owns.
 *
 * Platforms: on aarch64 (macOS, Linux) and x86-64 System V (Linux, macOS)
 * the runtime switches tasks: functions that sleep, await, spawn, do I/O or
 * call a function value (describe's "may_wait") run, async calls run on the
 * library's workers, and host functions work. On other targets (x86-64
 * Windows) it does not: every call runs to its end on the calling thread,
 * and a call of a function marked "may_wait", or one that passes a host
 * function, is refused (BAML_LIB_REFUSED, with a message).
 *
 * Loading: every library built this way exports the same names, so load each
 * with dlopen (RTLD_LOCAL); do not link two of them into one executable.
 * dlclose after baml_lib_shutdown is not supported (a runtime thread for I/O
 * outlives shutdown).
 *
 * Versions: the byte format is 6 (README.md). There is no binary
 * compatibility between library versions yet: the records, constants and
 * function signatures below can change from one library version to the
 * next, and a library cannot tell that a host was built for another. So a
 * host is built with the baml_lib.h of the library it loads, and right after
 * baml_lib_init, before any call, it checks two things, as generated code
 * does, and refuses the library when either differs:
 *   - `"format"` in baml_lib_describe is the format it was built for (6), so
 *     every tag, event kind, status and record it can receive is one it knows;
 *   - baml_lib_interface_digest is the digest it was generated against, so
 *     the function ids, type ids and layouts it encodes for are the library's.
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
#define BAML_LIB_HOST_CALL 6             /* call_sync / reply_sync: BAML called a host function */
#define BAML_LIB_UNKNOWN_REPLY 7         /* no such host call waiting (answered, or cancelled) */
#define BAML_LIB_WRONG_REPLY 8           /* the host call belongs to the other reply function:
                                            one call_sync / reply_sync returned is answered with
                                            baml_lib_reply_sync, an event with
                                            baml_lib_host_reply; nothing was delivered */
#define BAML_LIB_NOT_INSTANTIABLE 9      /* baml_lib_instantiate refused: message in `out` */
#define BAML_LIB_ERR_NOT_INITIALIZED (-1)
#define BAML_LIB_ERR_INVALID_ARGUMENT (-2) /* null pointer with a non-zero length */
#define BAML_LIB_ERR_INIT_FAILED (-3)      /* init failed: program init threw, or a worker
                                              thread could not start; message returned */
#define BAML_LIB_ERR_INTERNAL (-4)         /* a bug in the library; it did not crash */
#define BAML_LIB_ERR_TYPE_MISMATCH (-5)    /* handle kind, class id, or element type mismatch */
#define BAML_LIB_ERR_INDEX_OUT_OF_BOUNDS (-6) /* list/tuple/bytes index out of bounds */
#define BAML_LIB_ERR_KEY_NOT_FOUND (-7)    /* map key not found */
#define BAML_LIB_ERR_CYCLE (-8)            /* cyclic object graph rejected by snapshot */
#define BAML_LIB_ERR_INVALID_OPERATION (-9) /* invalid operation for handle kind or state */
#define BAML_LIB_ERR_FIELD_NOT_FOUND (-10) /* field index or name not found */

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
#define BAML_LIB_TARGET_OPTIONS 0x100 /* OR-ed into a target kind: the argument bytes start with
                                       an options block: u32 option bits, then the payload of
                                       each option that is set, in bit order (README.md, "Call
                                       options"). An unknown bit is refused */
#define BAML_LIB_TARGET_RETURN_HANDLE 0x200 /* OR-ed into a target kind: return Ref(T) handles for
                                               all handle-bearing types, deliver thrown BAML values
                                               as ref handles, and pass *Ref args to callbacks */
#define BAML_LIB_OPTION_CANCEL_TOKENS 1 /* bit 0: u32 count, then u64 handles of
                                         baml.spawn.CancelToken objects; any of them firing
                                         cancels the call (never the other way) */

/* Handle kinds (`baml_lib_handle_kind`, tag 12 / tag 19). */
#define BAML_LIB_HANDLE_KIND_FUNCTION 0
#define BAML_LIB_HANDLE_KIND_FUTURE 1
#define BAML_LIB_HANDLE_KIND_OBJECT 2
#define BAML_LIB_HANDLE_KIND_INSTANCE 3
#define BAML_LIB_HANDLE_KIND_LIST 4
#define BAML_LIB_HANDLE_KIND_MAP 5
#define BAML_LIB_HANDLE_KIND_BYTES 6
#define BAML_LIB_HANDLE_KIND_STRING 7
#define BAML_LIB_HANDLE_KIND_BIGINT 8
#define BAML_LIB_HANDLE_KIND_TUPLE 9

/* Event kinds (also `baml_lib_result.kind`). */
#define BAML_LIB_EVENT_FINISHED 1       /* a call finished: status and bytes as in README.md */
#define BAML_LIB_EVENT_HOST_CALL 2      /* BAML called host function `host_fn`; bytes = u32
                                           count, then the arguments self-describing; answer
                                           with baml_lib_host_reply(reply, ...). `call` is the
                                           call whose code made the host call (see
                                           baml_lib_event.call) */
#define BAML_LIB_EVENT_HOST_FN_DROPPED 3 /* the library let go of host function `host_fn`:
                                           its closure was collected, or the library never
                                           made one for an id in bytes it accepted. The same
                                           counting rule as HOST_VALUE_DROPPED: every host
                                           function id in bytes the library accepted (a call
                                           that got a call id, a reply that got OK) gets
                                           exactly one HOST_FN_DROPPED, whatever then happened
                                           to those bytes, and it is the last event that
                                           names the id (only malformed bytes are an
                                           exception). The host may forget that function once
                                           it has answered every host call to it it holds (a
                                           host call handed over earlier can still be
                                           waiting: answer it). `call` is the call that
                                           created the closure, or whose bytes carried the id */
#define BAML_LIB_EVENT_UNHANDLED 4      /* a task call `call` started failed and nobody
                                           awaited it; status THREW or PANICKED, bytes = the
                                           error self-describing (EXITED: the exit code as an
                                           8-byte little-endian i64; REFUSED: a message).
                                           Delivered when a subsequent GC observes that the
                                           failed task's future became unreachable without
                                           being awaited (not emitted during baml_lib_shutdown) */
#define BAML_LIB_EVENT_HOST_VALUE_DROPPED 5 /* the library let go of a host value:
                                           `host_fn` holds its token, `call` the call whose
                                           arguments or host reply brought it in; no bytes.
                                           Counting rule: every token in bytes the library
                                           accepted (a call that got a call id, a reply that
                                           got OK) gets exactly one dropped event, whatever
                                           then happened to those bytes; the dropped event for
                                           a token is the last event that names it. The only
                                           exception is malformed bytes: tokens after the
                                           point where parsing failed are not reported (bytes
                                           whose layout is unknown, the arguments of an
                                           unknown function id or target kind and a reply
                                           with an unknown status, are malformed from their
                                           first byte). A token crossing back out changes
                                           nothing: a host keeps a count per token and frees
                                           its object at zero. Objects alive at
                                           baml_lib_shutdown send none (README.md, "Host
                                           values") */
#define BAML_LIB_EVENT_SYSOP 6          /* a host-delegated sysop needs host action:
                                           `reply` holds the uint32_t op_id to answer with
                                           baml_lib_sysop_complete (or 0 for notifications),
                                           `host_fn` holds `(sysop_kind) | (verb << 32)`,
                                           and bytes hold the sysop request payload */

/* Sysop config flags (`baml_lib_config.sysop_flags`) and completion statuses
   (`baml_lib_sysop_complete`). */
#define BAML_LIB_SYSOP_POLICY_SET 1     /* apply `baml_lib_config.sysop_policy_mask` */
#define BAML_LIB_SYSOP_STATUS_DATA 0    /* response head / body chunk / env present */
#define BAML_LIB_SYSOP_STATUS_END 1     /* final chunk / EOF / env missing */
#define BAML_LIB_SYSOP_STATUS_ERROR 2   /* UTF-8 error message */
#define BAML_LIB_SYSOP_STATUS_TIMEOUT 3 /* "timeout" or "connect_timeout" */

/* Status of a host function's answer (baml_lib_host_reply, baml_lib_reply_sync). */
#define BAML_LIB_REPLY_RETURNED 0       /* bytes = the result, self-describing */
#define BAML_LIB_REPLY_THREW 1          /* bytes = a value BAML code receives as thrown */
#define BAML_LIB_REPLY_HOST_ERROR 2     /* an exception of the host's own: bytes =
                                           a baml.errors.HostCallable in the typed form:
                                           message, class_name, language (each u32 len +
                                           UTF-8), traceback (u8 present, then len + UTF-8),
                                           then the original exception as a host value: tag
                                           17, u64 token. The library builds the HostCallable
                                           and throws it in BAML; allowed where the declared
                                           throws type is HostCallable, a union with it, or
                                           not declared (README.md, "Host errors") */
#define BAML_LIB_REPLY_PANIC 3          /* the host function panicked: bytes = one
                                           self-describing value, exactly what the library
                                           hands a host as a panic value: a string, an
                                           instance (tag 10) of a listed baml.panics class,
                                           or a runtime panic in the tag 13 form of
                                           README.md, "Results" (DivisionByZero with no
                                           field, StackOverflow with `message`), so a host
                                           can pass on a panic it received unchanged. The
                                           library raises it in the waiting task as a panic:
                                           ordinary catch arms skip it, catch_all_panics
                                           catches it, and uncaught it ends the call
                                           Panicked with that value, whatever the throws
                                           type; baml.panics.Exit { code } ends it EXITED
                                           with that code, as baml.sys.exit does and as
                                           today's back end does when a callback lets an
                                           exit through. Any other value is a contract
                                           violation */

/* Self-describing tag of a union member (both directions): then the u32 index into the
   flat member list describe gives, then the value in that member's typed form. Only where
   the declared type is a union of two or more flat members. From the library it names
   the member that is the value's run-time type in:
   the arguments of a host call (BAML_LIB_EVENT_HOST_CALL / BAML_LIB_HOST_CALL bytes), the
   result and thrown value of a call with target kind 1, the thrown value of an exported
   function (status THREW), and list and tuple items and map keys and values inside those:
   only where the host can read the declared type in describe. Never inside an unlisted
   instance (tag 13, a class describe does not list: its fields are plain at any depth).
   A value no member takes is written plain; under `unknown` or a non-union type it never
   appears. To the library: README.md. */
#define BAML_LIB_TAG_MEMBER 16

/* Self-describing tag of a host value: then a u64 token the host chose.
   The same 9 bytes in the typed form, wherever the declared type is baml.host.Value. */
#define BAML_LIB_TAG_HOST_VALUE 17

/* Self-describing tag of a reflect.Type value (both directions, also under `unknown`):
   then len and the type's description as UTF-8 JSON, in the form describe writes types
   (a recursive alias as {"kind": "alias", "qualified_name"}). The same len + JSON, without
   the tag, is the typed form wherever the declared type is {"kind": "type"}. */
#define BAML_LIB_TAG_TYPE 18

/* Self-describing tag of a Bridge3 ref handle: u64 handle_id, u8 handle_kind, u32 type_id
   (UINT32_MAX for non-named handles). */
#define BAML_LIB_TAG_REF_HANDLE 19

typedef struct {
    uint32_t size;                /* sizeof(baml_lib_config); fields beyond it are not read */
    uint32_t workers;             /* worker threads; 0 = $BAML_WORKERS if set, else one per core (at most 64) */
    uint32_t max_calls;           /* calls in flight; 0 = 16384. Calls over it end with BAML_LIB_REFUSED.
                                     Tasks a call spawns are not counted */
    uint32_t sysop_flags;         /* bit 0 = BAML_LIB_SYSOP_POLICY_SET: apply sysop_policy_mask */
    uint64_t sysop_policy_mask;   /* 2 bits per SysopKind (0 = native, 1 = host_delegated, 2 = denied) */
    const uint8_t* env_overrides; /* optional UTF-8 JSON object {"K":"V"} for Rust-side env lookup */
    size_t env_overrides_len;     /* byte length of env_overrides (0 = none) */
} baml_lib_config;

typedef struct {
    uint64_t call;     /* call id (for baml_lib_take) */
    uint32_t status;   /* BAML_LIB_RETURNED, ... (kind FINISHED) */
    uint32_t kind;     /* BAML_LIB_EVENT_FINISHED or BAML_LIB_EVENT_HOST_CALL */
    uint64_t len;      /* length of the bytes (the result, or the host call's arguments) */
    uint64_t reply;    /* HOST_CALL: the id to answer with baml_lib_reply_sync */
    uint64_t host_fn;  /* HOST_CALL: the host function id */
} baml_lib_result;

typedef struct {
    uint64_t call;     /* call id returned by baml_lib_call (or by baml_lib_call_sync). For a
                          host call: the call whose code (or a task it spawned) runs the host
                          function, whichever call created it. Tasks outlive the call that
                          started them, so this can name a call that has already returned */
    uint32_t kind;     /* BAML_LIB_EVENT_* */
    uint32_t status;   /* FINISHED, UNHANDLED: BAML_LIB_RETURNED, ... */
    uint64_t len;      /* length of the event bytes */
    uint64_t reply;    /* HOST_CALL: the id to answer with baml_lib_host_reply */
    uint64_t host_fn;  /* HOST_CALL, HOST_FN_DROPPED: the host function id */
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
 * blocked in baml_lib_call_sync or baml_lib_reply_sync returns BAML_LIB_OK
 * with result.status BAML_LIB_CANCELLED; async calls still
 * in flight end without an event. Remove the wake fd from your poll set
 * first: it is closed, and its number may be reused. baml_lib_init may be
 * called again after.
 */
void baml_lib_shutdown(void);

/*
 * The program's functions and types as JSON:
 *   {"format": 5,
 *    "functions": [{"id", "name", "doc", "params": [{"name", "type", "has_default"}], "returns"}],
 *    "types": [{"id", "name", "kind": "class"|"enum"|"interface"|"opaque",
 *               "fields": [{"name", "type"}] | "variants": ["Name", ...]}]}
 * (and "kind": "host_value" for baml.host.Value)
 * A type is a JSON tree: {"kind": "int"}, {"kind": "list", "of": T},
 * {"kind": "map", "key": K, "value": V}, {"kind": "optional", "of": T},
 * {"kind": "tuple", "items": [...]}, {"kind": "union", "members": [...]}
 * (unions are always flat: no member is a union or optional, and null shows
 * as one optional around the union; README.md, "Unions and optionals"),
 * {"kind": "class"|"enum", "id": N, "name": "..."}, {"kind": "literal", "value": v}
 * (a bigint literal: {"kind": "literal", "value": "5", "bigint": true}, decimal),
 * {"kind": "host_value"} (baml.host.Value: tag 17 and a token),
 * {"kind": "function", "params", "returns", "throws", "exact"} (a whole
 * parameter or result) and {"kind": "function", "signature": {"params",
 * "returns", "throws", "exact"}} (anywhere else: a field, an element, a
 * member), {"kind": "future", "of", "throws"}: a function value or future in
 * any typed position is a handle issued under that position's type, called
 * (when "exact") and passed back where the same type is declared; under
 * {"kind": "unknown"} it carries no type and can only be released
 * (README.md, "Handles"),
 * {"kind": "type"} (a reflect.Type value: it crosses by description, the
 * JSON of a type in this same form, a recursive alias as {"kind": "alias",
 * "qualified_name"}; README.md, "Type values"),
 * {"kind": "unknown"} (any value, self-describing), {"kind": "erased"} (a type
 * parameter or recursive alias the compiled code does not know at run time:
 * no value is accepted there), ...
 * Functions also carry "qualified_name", "throws" (a type), "type_params" (a
 * count), "method_of" (a type id or null: methods of the project's classes are
 * exported as "Class.method", Class being the class's "qualified_name"
 * ("namespace.Class.method"); a free function in a namespace of the same name
 * can have the same "name": hosts key functions by "id" and resolve a method
 * by "method_of" and its method name; an instance method's first parameter is `self`;
 * a method of an `implements` block is "<Class as Interface>.method" and also
 * carries "class", "method", "interface" (with "args") and "default": true for
 * an interface's default body),
 * "returns_type_param" / "returns_generic" and, per parameter, "type_param" (the
 * parameter's type is that type parameter) / "generic" (it mentions one; such
 * types are `unknown` and cross self-describing), and "may_wait" (true when the
 * function can sleep, await, spawn, do I/O or call a function value: such a
 * function is refused on targets that cannot switch tasks (see Platforms
 * above); when a class hook can wait, every function is marked, and the
 * refusal names the hook). Types also carry "qualified_name" and, for a
 * class, "type_params"; the list holds every class and enum the program
 * emits; two can share a "name": hosts name types by "qualified_name", which
 * is unique. "opaque" types cross as handles: a Rust-backed class (`rust
 * class`); every other class crosses by its fields, a field whose name
 * starts with `_` included. When an exported signature has a function type, `unknown` or
 * baml.host.Value in it, the list also has baml.errors.HostCallable,
 * baml.host.Value and every baml.panics class, with its fields (a host can
 * build any of them for BAML_LIB_REPLY_PANIC). Generic functions, generic
 * methods and methods of generic classes are listed with "type_params" > 0
 * and "type_param_names"; a host calls them through baml_lib_instantiate (a
 * derived function per list of type arguments). An instantiated generic
 * class in a signature is {"kind": "class", "id": N, "args": [...]}.
 * A top-level "capabilities" list names what the library supports beyond
 * the format ("instantiate": baml_lib_instantiate; "call_options":
 * BAML_LIB_TARGET_OPTIONS); it is not part of the interface digest.
 * Copies the JSON into `out` when `out` is non-NULL and it fits, and returns
 * its length (0 when not initialized). Call with out = NULL to ask the length.
 */
size_t baml_lib_describe(uint8_t *out, size_t cap);

/*
 * Counters as JSON ("calls_in_flight", "max_calls", "sync_inline",
 * "sync_submitted", "refused_full", "guests", "events_queued",
 * "results_kept", "host_calls_waiting", "handles", "deadlines", "generation",
 * "derived_functions"),
 * copied like baml_lib_describe. For monitoring and tests. "deadlines" counts
 * calls whose deadline is armed (a call that finishes removes its own).
 * "generation" is the number of this library's
 * successful baml_lib_init in the process: it goes up at every successful
 * init and never repeats within a process, so a thread that waited across a
 * shutdown and a new init can tell (the wake fd's number may be reused).
 * The length can change between two calls: copy again while the returned
 * length is larger than `cap`.
 */
size_t baml_lib_stats(uint8_t *out, size_t cap);

/*
 * Gives back one count of a handle (a function value, future or opaque
 * object the library returned). One BAML object has one handle id while the
 * host holds it: every time the object crosses to the host (a result, a
 * thrown value, a host call's arguments) it carries the same id, and the
 * library counts one more for that id. The host releases once per id it
 * received (once per reference); when the last count is given back the
 * handle is forgotten, using it afterwards is refused, and a later crossing
 * of the object gets a new id. Passing a handle back to the library does not
 * change its count. Returns BAML_LIB_OK, or BAML_LIB_UNKNOWN_HANDLE for an
 * unknown or already released handle. Handles never released live until
 * baml_lib_shutdown.
 *
 * A handle named in bytes the library accepted (a call that got a call id, a
 * reply that got OK) stays valid until the library has read those bytes or
 * dropped them, whatever the host does to it meanwhile. The host may release
 * such a handle as soon as the call that handed over the bytes has returned
 * (baml_lib_call, baml_lib_host_reply; for baml_lib_call_sync and
 * baml_lib_reply_sync the bytes are read before they return, or kept by the
 * library as above). When that release gives back the last count, the slot
 * and its object stay until the library is done with those bytes (stats
 * "handles" counts it), but the id is released
 * for the host at once: anything that names it after the release (new
 * argument bytes, a new reply, a new target, through the sync or the async
 * functions) is refused as an unknown or released handle, the same as a
 * freed one; only bytes accepted before the release still resolve it. A
 * release after the last count returns BAML_LIB_UNKNOWN_HANDLE at once.
 *
 * After a call function returns a call id, the host may release every handle
 * that call named, its target included: the function value handle of a call
 * with target kind 1 is pinned the same way until the library has resolved
 * the target (a call through baml_lib_call_sync too, against a release from
 * another thread while it runs). A handle already released when the call is
 * submitted is refused, even while bytes accepted earlier still keep its
 * slot. Method calls name their receiver in the
 * argument bytes (`self`), so the bytes rule covers it.
 */
int32_t baml_lib_release(uint64_t handle);

/*
 * Completes or delivers a chunk for a host-delegated sysop (`BAML_LIB_EVENT_SYSOP`).
 * `status` is one of `BAML_LIB_SYSOP_STATUS_*`. Safe to call from any thread.
 */
int32_t baml_lib_sysop_complete(uint32_t op_id, uint32_t status, const uint8_t *data,
                                size_t data_len);

/*
 * Copies the 32-byte interface digest (SHA-256) into `out` when `out` is
 * non-NULL and cap >= 32; returns 32 (0 when not initialized). It covers
 * everything a host relies on (the content of baml_lib_describe without doc
 * comments and without "capabilities": ids, names, types, field order, flags, and each default value's
 * expression, token by token, so reformatting it changes nothing). A
 * function a default calls is not followed: changing that function's body
 * leaves the digest unchanged. Generated code
 * compares it when it loads the library.
 */
size_t baml_lib_interface_digest(uint8_t *out, size_t cap);

/*
 * Starts an async call. Returns its call id at once; the result arrives as a
 * BAML_LIB_EVENT_FINISHED event (see baml_lib_next_event). A bad target or bad
 * arguments also arrive as an event, with status BAML_LIB_REFUSED.
 * `timeout_ms` > 0 sets a deadline that many milliseconds from now: the call
 * is cancelled then and ends with BAML_LIB_TIMED_OUT. Like baml_lib_cancel it
 * acts where the code waits: a call that computes past its deadline to its
 * end without waiting reports its result (the status says what ended the
 * call; README.md, "Results"). 0 = no deadline. baml_lib_call_sync takes it too.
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
 * Returns BAML_LIB_HOST_CALL when the call needs a host function the host
 * passed: `result->kind` is BAML_LIB_EVENT_HOST_CALL, `host_fn` and `reply`
 * say which, and `out` holds the arguments. When they do not fit, the return
 * is BAML_LIB_TOO_SMALL with that same `result`, and the arguments are kept
 * for baml_lib_take(result->reply, ...); answering the host call forgets
 * them. Answer with baml_lib_reply_sync, which then keeps waiting for the
 * call. Every host call that the call's code makes (in its own task or one
 * it spawned, through a host function passed to it or to an earlier call)
 * comes back here, until the call's result has been returned; later ones are
 * events.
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
 * yet, and a call that runs to its end without waiting again reports its
 * result. Returns BAML_LIB_OK when the request reached the call (its event
 * then says BAML_LIB_CANCELLED, unless its code runs to its end without
 * waiting again), BAML_LIB_UNKNOWN_CALL when the call already finished (its
 * event carries the result it finished with). A call_sync
 * cannot be cancelled (its id is known only when it returns).
 */
int32_t baml_lib_cancel(uint64_t call);

/*
 * Answers a host call (a BAML_LIB_EVENT_HOST_CALL event), from any thread:
 * `status` BAML_LIB_REPLY_RETURNED, BAML_LIB_REPLY_THREW or
 * BAML_LIB_REPLY_PANIC with `bytes` one self-describing value, or
 * BAML_LIB_REPLY_HOST_ERROR with a HostCallable record. A returned value is checked against the result type of the
 * function type the BAML code declared, a thrown one against its throws
 * type: `throws never` accepts no throw, and a function type written
 * without a `throws` clause accepts any thrown value, as `unknown`; a host
 * error is accepted where that throws type accepts baml.errors.HostCallable.
 * An answer that does not fit, an unknown status, or bytes that do not
 * parse (a contract violation) are never given to BAML code: the call
 * running the host function ends with BAML_LIB_PANICKED and an instance of
 * baml.panics.HostContractViolation { message, class_name?, language? },
 * the message naming the host function and what was wrong (BAML code sees
 * a cancellation there, which only `catch_all_panics` catches; the call
 * still ends with the violation, and its tasks make no further host calls).
 * Returns
 * BAML_LIB_UNKNOWN_REPLY when the id is unknown or already answered (the
 * call was cancelled meanwhile, for example): the answer is dropped. Returns
 * BAML_LIB_WRONG_REPLY, delivering nothing, for a host call that
 * baml_lib_call_sync or baml_lib_reply_sync returned. A host that never
 * answers can cancel the call.
 */
int32_t baml_lib_host_reply(uint64_t reply, uint32_t status, const uint8_t *bytes, size_t len);

/*
 * Answers a host call that baml_lib_call_sync (or this function) returned
 * with BAML_LIB_HOST_CALL, as baml_lib_host_reply does, then waits for that
 * call on the calling thread, which may be any thread (not only the one
 * that called baml_lib_call_sync): returns and fills `*result` / `out` like
 * baml_lib_call_sync. When the call ended while the host call was
 * unanswered (its deadline passed, or another host reply was refused), the
 * answer is dropped and this returns how the call ended (BAML_LIB_TIMED_OUT,
 * ...). Such a call's end is kept until then: a host that holds a host call
 * of a sync call must answer it with this function, even after the deadline
 * (until it does, the call's state stays in the library). Host calls of the
 * call still queued when it ended are dropped, never returned.
 * BAML_LIB_UNKNOWN_REPLY when the id is unknown or already answered;
 * BAML_LIB_WRONG_REPLY, delivering nothing, for a host call that came as an
 * event (answer it with baml_lib_host_reply).
 */
int32_t baml_lib_reply_sync(uint64_t reply, uint32_t status, const uint8_t *bytes, size_t len,
                            uint8_t *out, size_t out_cap, baml_lib_result *result);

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

/*
 * Derives a function from a generic one (README.md, "Generic functions and
 * methods"): `func` is the generic function's id from describe, `type_args`
 * a UTF-8 JSON array with one type per type parameter, each written as
 * describe writes types. On BAML_LIB_OK, `*derived` is the derived
 * function's id (a call target like any function id: baml_lib_call,
 * baml_lib_call_sync, target kind 0) and `out` holds its description: a
 * describe function entry with the type parameters substituted, plus
 * "instance_of" (the generic function's id) and "type_args".
 * BAML_LIB_TOO_SMALL: `*derived` is set, `*out_len` is the description's
 * length, nothing was copied (ask again: the id is the same).
 * BAML_LIB_NOT_INSTANTIABLE: `*derived` is 0 and `out` holds a UTF-8 message
 * (truncated to `out_cap`, `*out_len` its full length). The same function and
 * type arguments give the same id every time, from any thread, until
 * baml_lib_shutdown.
 */
int32_t baml_lib_instantiate(uint64_t func, const uint8_t *type_args, size_t type_args_len,
                             uint64_t *derived, uint8_t *out, size_t out_cap, size_t *out_len);

/*
 * Bridge3 v1 handle operations (Format v6).
 *
 * Every variable-size output operation accepts a caller fast-path buffer
 * `(out, out_cap)` plus `out_len` and `out_take_id`:
 * - When the output fits in `out_cap`, bytes are copied directly into `out`,
 *   `*out_len` is set to the byte length, `*out_take_id` is 0, and BAML_LIB_OK
 *   is returned.
 * - When the output exceeds `out_cap`, the result is staged in the library's
 *   kept table under `*out_take_id`, `*out_len` is set to the required length,
 *   and BAML_LIB_TOO_SMALL is returned; retrieve it via `baml_lib_take(*out_take_id, ...)`.
 *
 * Structured error details from the last failed handle operation on the calling
 * thread are available as UTF-8 JSON via `baml_lib_last_error`.
 */
size_t baml_lib_last_error(uint8_t *out, size_t cap);

int32_t baml_lib_alloc(uint32_t type_id, const uint8_t *bytes, size_t len, uint64_t *out_handle);
int32_t baml_lib_alloc_typed(const uint8_t *type_json, size_t type_json_len, const uint8_t *bytes,
                             size_t len, uint64_t *out_handle);
int32_t baml_lib_snapshot(uint64_t handle, uint8_t *out, size_t out_cap, size_t *out_len,
                          uint64_t *out_take_id);

int32_t baml_lib_field_get(uint64_t handle, uint32_t expected_type_id, uint32_t field_idx,
                           uint8_t *out, size_t out_cap, size_t *out_len, uint64_t *out_take_id);
int32_t baml_lib_field_set(uint64_t handle, uint32_t expected_type_id, uint32_t field_idx,
                           const uint8_t *bytes, size_t len);
int32_t baml_lib_field_get_by_name(uint64_t handle, const uint8_t *name, size_t name_len,
                                   uint8_t *out, size_t out_cap, size_t *out_len,
                                   uint64_t *out_take_id);
int32_t baml_lib_field_set_by_name(uint64_t handle, const uint8_t *name, size_t name_len,
                                   const uint8_t *bytes, size_t len);

int32_t baml_lib_list_len(uint64_t handle, uint64_t *out_len);
int32_t baml_lib_list_get(uint64_t handle, uint64_t index, uint8_t *out, size_t out_cap,
                          size_t *out_len, uint64_t *out_take_id);
int32_t baml_lib_list_set(uint64_t handle, uint64_t index, const uint8_t *bytes, size_t len);
int32_t baml_lib_list_insert(uint64_t handle, uint64_t index, const uint8_t *bytes, size_t len);
int32_t baml_lib_list_push(uint64_t handle, const uint8_t *bytes, size_t len);
int32_t baml_lib_list_pop(uint64_t handle, uint8_t *out, size_t out_cap, size_t *out_len,
                          uint64_t *out_take_id);
int32_t baml_lib_list_remove(uint64_t handle, uint64_t index, uint8_t *out, size_t out_cap,
                             size_t *out_len, uint64_t *out_take_id);
int32_t baml_lib_list_slice(uint64_t handle, uint64_t start, uint64_t end, uint8_t *out,
                            size_t out_cap, size_t *out_len, uint64_t *out_take_id);
int32_t baml_lib_list_clear(uint64_t handle);

int32_t baml_lib_map_len(uint64_t handle, uint64_t *out_len);
int32_t baml_lib_map_has(uint64_t handle, const uint8_t *key, size_t key_len,
                         uint8_t *out_present);
int32_t baml_lib_map_get(uint64_t handle, const uint8_t *key, size_t key_len, uint8_t *out_present,
                         uint8_t *out, size_t out_cap, size_t *out_len, uint64_t *out_take_id);
int32_t baml_lib_map_set(uint64_t handle, const uint8_t *key, size_t key_len, const uint8_t *val,
                         size_t val_len);
int32_t baml_lib_map_delete(uint64_t handle, const uint8_t *key, size_t key_len,
                            uint8_t *out_present, uint8_t *out, size_t out_cap, size_t *out_len,
                            uint64_t *out_take_id);
int32_t baml_lib_map_keys(uint64_t handle, uint8_t *out, size_t out_cap, size_t *out_len,
                          uint64_t *out_take_id);
int32_t baml_lib_map_entries(uint64_t handle, uint8_t *out, size_t out_cap, size_t *out_len,
                             uint64_t *out_take_id);
int32_t baml_lib_map_clear(uint64_t handle);

int32_t baml_lib_bytes_len(uint64_t handle, uint64_t *out_len);
int32_t baml_lib_bytes_read_at(uint64_t handle, uint64_t offset, uint8_t *out, size_t out_cap,
                               size_t *out_read);
int32_t baml_lib_bytes_write_at(uint64_t handle, uint64_t offset, const uint8_t *data,
                                size_t data_len);

int32_t baml_lib_string_len(uint64_t handle, uint64_t *out_len);
int32_t baml_lib_string_read_utf8(uint64_t handle, uint8_t *out, size_t out_cap, size_t *out_len,
                                  uint64_t *out_take_id);

int32_t baml_lib_bigint_from_words(uint8_t negative, const uint8_t *le_mag, size_t le_mag_len,
                                   uint64_t *out_handle);
int32_t baml_lib_bigint_to_words(uint64_t handle, uint8_t *out_negative, uint8_t *out,
                                 size_t out_cap, size_t *out_len, uint64_t *out_take_id);

int32_t baml_lib_tuple_len(uint64_t handle, uint64_t *out_len);
int32_t baml_lib_tuple_get(uint64_t handle, uint64_t index, uint8_t *out, size_t out_cap,
                           size_t *out_len, uint64_t *out_take_id);

int32_t baml_lib_handle_retain(uint64_t handle);
int32_t baml_lib_handle_kind(uint64_t handle, uint8_t *out_kind);
int32_t baml_lib_handle_type_id(uint64_t handle, uint32_t *out_type_id);
int32_t baml_lib_handle_same(uint64_t a, uint64_t b, uint8_t *out_same);
int32_t baml_lib_handle_downgrade(uint64_t handle, uint64_t *out_weak);
int32_t baml_lib_handle_upgrade(uint64_t weak, uint64_t *out_handle);
int32_t baml_lib_handle_weak_release(uint64_t weak);
int32_t baml_lib_repr(uint64_t handle, uint8_t *out, size_t out_cap, size_t *out_len,
                      uint64_t *out_take_id);

int32_t baml_lib_future_await(uint64_t handle, uint32_t flags, uint64_t timeout_ms,
                              uint64_t *out_call);
int32_t baml_lib_future_cancel(uint64_t handle, uint8_t *out_cancelled);

#ifdef __cplusplus
}
#endif

#endif /* BAML_LIB_H */
