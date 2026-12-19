---
title: "Faster Garbage Collection in BAML"
description: "How we halved GC pause times in the latest BAML release"
slug: parallel-gc
date: December 19, 2026
isPublished: true
tags: ["Engineering"]
author:
  name: Philip Blair
---

BAML was already fast, but now it is even faster.

Garbage collection in BAML used to do all of its work on one core. Now it splits that work across several cores, so your programs wait for less time.

<BarChart
  title="Longest GC pause (ms)"
  labelSize={12}
  bars={[
    [{ label: "live-heap", value: 42.2 }, { label: "live-heap", value: 11.5, highlight: true }],
    [{ label: "cycles-into-live", value: 27.5 }, { label: "cycles-into-live", value: 9.9, highlight: true }],
    [{ label: "alloc-high", value: 14.4 }, { label: "alloc-high", value: 7.5, highlight: true }],
    [{ label: "streams", value: 12.5 }, { label: "streams", value: 3.9, highlight: true }],
    [{ label: "alloc-low", value: 7.65 }, { label: "alloc-low", value: 3.41, highlight: true }],
    [{ label: "old-gen-writes", value: 6.32 }, { label: "old-gen-writes", value: 1.72, highlight: true }],
  ]}
>
Impact of parallel GC on garbage collection stress tests[^1]: single-threaded GC (outline) vs. parallel GC (hatched)
</BarChart>

The overall impact of this will of course vary from program to program, but the [baml-in-baml compiler](https://github.com/BoundaryML/baml-in-baml) (which is a good proxy for a realistic heavy program) now runs **5% faster**. Individual stress tests designed to put pressure on the garbage collector had wall clock times decrease **up to 44%**.

## Garbage collection in BAML, explained

Like many modern programming languages, BAML's runtime automatically manages memory allocations for heap-allocated objects. When an object is no longer
needed by a program, its memory footprint is automatically reclaimed in a process known as **garbage collection**. While traditionally associated with
significant overhead, modern garbage collectors are efficient enough that their runtime performance impact is not so much worse than programming languages
with manual memory management (such as C/C++). Moreover, automatic memory management largely removes the ability for users to inadvertently
cause memory corruption in their code.

BAML uses what is called a _tracing_ garbage collector, which traverses
the heap beginning at objects which are known to still be reachable and frees anything it is unable to find a path to. The advantage of tracing GC over
_reference counting_ (the common alternative, used in languages like Python and PHP) is that it is able to natively handle cycles of pointers and achieve
a higher throughput.

Within the world of tracing garbage collection, there are many design options, each with different trade-offs. BAML uses what is
called a _stop-the-world generational_ GC. "Generational" refers to the approach of allocating new objects in a designated memory
region (often called the "nursery") and copying any nursery object which survives multiple scans into a separate "mature" memory space;
this is because in most programs most objects die young. Promoting the survivors reduces memory fragmentation, and we can also
scan the nursery more frequently without re-traversing mature objects, improving performance.

"Stop-the-world" refers to the idea that when a garbage collection scan is running, the BAML program stops. This is a deliberate
design decision, as a _concurrent_ garbage collector (which runs alongside the main program) requires more involved read and write 
barriers which would add complexity to the BAML FFI and introduce their own overhead. Some programs might benefit from a concurrent
GC, so BAML may visit the idea of adding support for it in the future, but for the time being the language has adopted a simpler approach.

What this means is that garbage collection pauses become a performance bottleneck in BAML code, since every millisecond spent cleaning up
is a millisecond not spent computing.

## Stopping the world, but faster

The good news is that stopping the world means that there is a lot of compute available to use. Previously, BAML's garbage collector
ran on a single core, which meant that large object graphs in memory needed to be traversed serially.

<AnimatedSvg
  src="/blog/parallel-gc/serial-mark.svg"
  alt="A heap of 16 objects reachable from the roots, in four subtrees, plus three unreachable objects. One GC thread marks the reachable objects one at a time, then frees the unreachable ones; the GC pause bar grows the whole time."
/>

In the latest release of BAML, the garbage collection is now what is called a _parallel_ GC, which means that we leverage multiple threads
during both the traversal and copying portions of garbage collection.

<AnimatedSvg
  src="/blog/parallel-gc/parallel-mark.svg"
  alt="The same heap traced by four GC threads, one per subtree, all marking at once. The unreachable objects are freed after a quarter of the time, and the GC pause bar is about a quarter as long as the dashed one-thread pause."
/>

Naturally, this comes at the expense of a bit more compute. In the baml-in-baml project, we observe an increase of around 2.5% more CPU utilization, 
with the  heaviest stress-test workloads climbing to around 15-30% more overhead (the price of completing 24-44% faster). For small and short-lived
programs which benefit less from the changes, the running time and CPU usage are both within around 1% of the baseline.

This works out-of-the-box, with no extra configuration necessary, but users can revert back to the prior behavior by setting `BAML_GC_THREADS=1`.

[^1]: All numbers in this blog post were collected on a late 2023 MacBook Pro with an M3 Pro (6 performance cores, 6 efficiency	cores).
