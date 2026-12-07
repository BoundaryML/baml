// Package bamllib is the runtime of Go packages generated with
// `backend = "native"`: it calls a BAML program built with
// `baml pack --native --shared` through its baml_lib_* C functions. Code
// outside generated packages should not need it.
//
// Platforms: darwin and linux, on amd64 and arm64. On other targets the
// package builds and loading a library fails with a clear error. Calls go
// through a pure-Go loader (github.com/ebitengine/purego) by default, which
// needs no C compiler; the build tag bamllib_cgo uses cgo instead. The
// module needs Go 1.25 (purego's minimum).
//
// Library: generated packages look for lib<project>.<dylib|so> next to the
// executable (the name `baml pack --native --shared` gives it), unless
// $BAML_LIBRARY names a file or native.Load is called first. One library per
// process; every package that loads the same file shares it.
//
// Calls: a function that can never wait runs on the calling goroutine's
// thread (a bounded number at once); one that can wait is started
// asynchronously and the goroutine waits on a channel, holding no thread.
// Config.AsyncOnly (or BAML_LIBRARY_ASYNC_ONLY=1) sends every call the
// second way.
//
// Deadlines and cancellation end the wait, not the work: the call returns
// ctx.Err(), and BAML code that only computes keeps running in the library
// until it finishes (the library cannot interrupt it yet). The library also
// refuses deadlines of its own today, so a deadline is enforced in Go.
package bamllib
