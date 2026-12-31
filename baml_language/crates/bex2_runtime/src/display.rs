//! Turning BAML values into display text: `string.from`, `${…}`, logging, and
//! the rendering of uncaught errors, on native and wasm alike.
//!
//! One [`Formatter`] walks a value. It stops at a class or enum with a custom
//! `ToString` hook ([`Formatted::Hook`]); `resumable::FormatDriver` runs the
//! hook and continues the walk.

use std::{borrow::Cow, fmt::Write as _, sync::atomic::Ordering};

use bex2_abi::{OSWorker, value_as_raw_ptr, value_layout};
use bex2_heap_types::{
    CellObject, ClassObject, EnumVariantObject, ObjectLayout, Ref, TypeObject, Value,
};

use crate::{
    json_encode::write_bigint,
    ops::{
        HookKind, MAX_RECURSION_DEPTH, NeedsResumable, format_float, instance_class_ref,
        is_concrete_media_class, read_bytes_slice, read_str,
    },
    value_walk::{
        ActiveContainers, HookLookup, Roots, WorkerRoots, array_element, instance_field,
        tuple_element,
    },
};

/// The most values the copy of an error under its traceback shows, and the most
/// bytes any text shows of one `uint8array`.
const MAX_NODES: usize = 256;

/// The most text one container shows, so that shared structure cannot blow it
/// up. A string on its own is never cut.
const FORMAT_MAX_BYTES: usize = 64 * 1024;

/// The deepest value the copy of an error under its traceback shows.
const TRACEBACK_MAX_DEPTH: usize = 33;

/// How far a [`Formatter`] got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Formatted {
    /// The text is complete.
    Done,
    /// The instance or enum variant at this root has a custom `ToString` hook, which must run
    /// before the walk can go on.
    Hook(usize),
}

/// A container the walk is inside of. `root` is its first root: leaving it
/// drops that root and everything above.
struct Frame {
    root: usize,
    /// The next child to visit.
    next: usize,
    kind: FrameKind,
}

enum FrameKind {
    Cell,
    Array,
    Tuple,
    /// Child `2 * i` is key `i` and child `2 * i + 1` its value, at root
    /// `first` plus that number.
    Map {
        first: usize,
        len: usize,
    },
    Instance,
}

#[derive(Clone, Copy)]
struct Task {
    val: Value,
    skip_hook: bool,
    /// Inside a container, where strings are quoted.
    nested: bool,
}

/// The walk. Holds no values, only root indices, so it can outlive a call that
/// collects garbage.
pub(crate) struct Formatter {
    out: String,
    hooks: HookLookup,
    /// For the copy of an error under its traceback, which should stay short:
    /// writes `user.Point` rather than `Point`, stops after [`MAX_NODES`]
    /// values or at [`TRACEBACK_MAX_DEPTH`], and cuts a long string instead of
    /// leaving it out.
    in_traceback: bool,
    frames: Vec<Frame>,
    active: ActiveContainers,
    /// Values left before the text is cut. Only runs out `in_traceback`.
    nodes: usize,
    /// Bytes left before the text is cut. Not charged for a value on its own.
    bytes: usize,
    /// The value whose hook is running, and whether it was nested.
    waiting: Option<(usize, bool)>,
}

impl Formatter {
    pub(crate) fn new(hooks: HookLookup) -> Self {
        Self {
            out: String::new(),
            hooks,
            in_traceback: false,
            frames: Vec::new(),
            active: ActiveContainers::new(),
            nodes: usize::MAX,
            bytes: FORMAT_MAX_BYTES,
            waiting: None,
        }
    }

    /// What stands for a cycle or for anything left out.
    fn elided(&self) -> &'static str {
        if self.in_traceback { "…" } else { "<...>" }
    }

    /// The copy of an error says once that it was cut, not in every container
    /// around that point.
    fn just_cut(&self) -> bool {
        self.in_traceback
            && self
                .out
                .trim_end_matches([']', ')', '}', ',', ' '])
                .ends_with(self.elided())
    }

    fn max_depth(&self) -> usize {
        if self.in_traceback {
            TRACEBACK_MAX_DEPTH
        } else {
            MAX_RECURSION_DEPTH
        }
    }

    pub(crate) fn take_text(&mut self) -> String {
        std::mem::take(&mut self.out)
    }

    /// The walk is not inside any container.
    pub(crate) fn at_top(&self) -> bool {
        self.frames.is_empty()
    }

    /// Starts formatting `val`; `skip_hook` ignores a hook on `val` itself.
    pub(crate) fn start(
        &mut self,
        w: &mut OSWorker,
        roots: &impl Roots,
        val: Value,
        skip_hook: bool,
    ) -> Formatted {
        self.run(
            w,
            roots,
            Some(Task {
                val,
                skip_hook,
                nested: false,
            }),
        )
    }

    /// Continues after a hook returned `text`.
    pub(crate) fn resume(&mut self, w: &mut OSWorker, roots: &impl Roots, text: &str) -> Formatted {
        if let Some((root, _)) = self.waiting.take() {
            roots.truncate(w, root);
        }
        self.leaf(text);
        self.run(w, roots, None)
    }

    /// Continues when the instance turned out to have no hook to run.
    pub(crate) fn resume_without_hook(
        &mut self,
        w: &mut OSWorker,
        roots: &impl Roots,
    ) -> Formatted {
        let (root, nested) = self.waiting.take().unwrap_or_default();
        let val = roots.get(w, root);
        roots.truncate(w, root);
        self.run(
            w,
            roots,
            Some(Task {
                val,
                skip_hook: true,
                nested,
            }),
        )
    }

    /// Writes a value with no parts, or [`Self::elided`] if it no longer fits.
    fn leaf(&mut self, s: &str) {
        if self.in_traceback {
            if self.nodes == 0 {
                return self.elide();
            }
            self.nodes -= 1;
            if s.len() > self.bytes {
                self.out.push_str(&s[..s.floor_char_boundary(self.bytes)]);
                self.out.push_str(self.elided());
                self.bytes = 0;
                return;
            }
        }
        if self.frames.is_empty() {
            self.out.push_str(s);
        } else if s.len() <= self.bytes {
            self.bytes -= s.len();
            self.out.push_str(s);
        } else {
            self.bytes = 0;
            self.out.push_str(self.elided());
        }
    }

    /// Writes the text around a container's children.
    fn glue(&mut self, s: &str) {
        self.bytes = self.bytes.saturating_sub(s.len());
        self.out.push_str(s);
    }

    fn elide(&mut self) {
        if !self.frames.is_empty() {
            self.bytes = self.bytes.saturating_sub(self.elided().len());
        }
        if self.in_traceback && self.nodes == 0 {
            // Say so once, not for every value left.
            self.bytes = 0;
        }
        self.out.push_str(self.elided());
    }

    fn run(&mut self, w: &mut OSWorker, roots: &impl Roots, task: Option<Task>) -> Formatted {
        let mut task = task;
        loop {
            if let Some(t) = task.take()
                && let Some(hook) = self.visit(w, roots, t)
            {
                return hook;
            }
            let Some(frame) = self.frames.last_mut() else {
                return Formatted::Done;
            };
            let i = frame.next;
            frame.next += 1;
            let container = roots.get(w, frame.root);
            // SAFETY (whole match): `container` is the live object the frame
            // was made for.
            let (child, close) = match frame.kind {
                FrameKind::Cell => (None, ""),
                FrameKind::Array => (unsafe { array_element(container, i) }, "]"),
                FrameKind::Tuple => (
                    unsafe { tuple_element(container, i) },
                    if unsafe {
                        tuple_element(container, 0).is_some()
                            && tuple_element(container, 1).is_none()
                    } {
                        ",)"
                    } else {
                        ")"
                    },
                ),
                FrameKind::Map { first, len } => {
                    if i > 0 && i % 2 == 0 {
                        // The `: ` of the entry just written.
                        self.bytes = self.bytes.saturating_sub(2);
                    }
                    ((i < 2 * len).then(|| roots.get(w, first + i)), "}")
                }
                FrameKind::Instance => {
                    let cls = unsafe { instance_class_ref(container).unwrap_unchecked() };
                    let val = (i < cls.fields().len())
                        .then(|| unsafe { instance_field(container, cls, i) });
                    (val, " }")
                }
            };
            let kind = &self.frames[self.frames.len() - 1].kind;
            let is_map_value = matches!(kind, FrameKind::Map { .. }) && i % 2 == 1;
            let is_instance = matches!(kind, FrameKind::Instance);
            let Some(val) = child else {
                self.leave(w, roots, close);
                continue;
            };
            if is_map_value {
                self.out.push_str(": ");
            } else if self.bytes == 0 {
                if !self.just_cut() {
                    if i > 0 {
                        self.out.push_str(", ");
                    }
                    self.out.push_str(self.elided());
                }
                self.leave(w, roots, close);
                continue;
            } else if i > 0 {
                self.glue(", ");
            }
            if is_instance {
                // SAFETY: as above.
                let cls = unsafe { instance_class_ref(container).unwrap_unchecked() };
                self.glue(&cls.fields()[i].name);
                self.glue(": ");
            }
            task = Some(Task {
                val,
                skip_hook: false,
                nested: true,
            });
        }
    }

    fn leave(&mut self, w: &mut OSWorker, roots: &impl Roots, close: &str) {
        self.out.push_str(close);
        if let Some(frame) = self.frames.pop() {
            if !matches!(frame.kind, FrameKind::Cell) {
                self.active.leave(w, roots);
            }
            roots.truncate(w, frame.root);
        }
    }

    /// Writes a leaf or opens a container.
    fn visit(&mut self, w: &mut OSWorker, roots: &impl Roots, task: Task) -> Option<Formatted> {
        let mut task = task;
        while let Some(next) = self.visit_one(w, roots, task) {
            match next {
                Ok(inner) => task = inner,
                Err(hook) => return Some(hook),
            }
        }
        None
    }

    /// `Some(Ok(_))` is the content of a cell, to visit next.
    fn visit_one(
        &mut self,
        w: &mut OSWorker,
        roots: &impl Roots,
        task: Task,
    ) -> Option<Result<Task, Formatted>> {
        let Task {
            val,
            skip_hook,
            nested,
        } = task;
        let depth = self.frames.len();
        if depth >= self.max_depth() || (depth > 0 && self.bytes == 0) {
            self.elide();
            return None;
        }
        if val.is_null() {
            self.leaf("null");
            return None;
        }
        if val.is_omitted() {
            self.leaf("<omitted>");
            return None;
        }
        if let Some(b) = val.as_boolean() {
            self.leaf(if b { "true" } else { "false" });
            return None;
        }
        if let Some(i) = val.as_int() {
            self.leaf(&i.to_string());
            return None;
        }
        if let Some(f) = val.as_float() {
            self.leaf(&format_float(f));
            return None;
        }
        // SAFETY (whole function): `val` is live, and each arm reads it as the
        // object its layout names.
        let Some(layout) = (unsafe { value_layout(val) }) else {
            self.leaf(&format!("<immediate tag={:?}>", val.header().type_tag()));
            return None;
        };
        match layout {
            ObjectLayout::SmallString | ObjectLayout::String | ObjectLayout::StringSlice => {
                let s = unsafe { read_str(val) }.unwrap_or_default();
                if !nested {
                    self.leaf(s);
                } else if self.in_traceback {
                    // Escaping makes it no shorter, so this is all that fits.
                    let s = &s[..s.floor_char_boundary(self.bytes)];
                    self.leaf(&format!("{s:?}"));
                } else if s.len() + 2 > self.bytes {
                    // Does not fit even before escaping.
                    self.bytes = 0;
                    self.out.push_str(self.elided());
                } else {
                    self.leaf(&format!("{s:?}"));
                }
            }
            ObjectLayout::BigInt => {
                let mut digits = String::new();
                unsafe { write_bigint(val, &mut digits) };
                self.leaf(&digits);
            }
            ObjectLayout::EnumVariant | ObjectLayout::RustInstance
                if !skip_hook && self.hooks.has_hook(w, val, HookKind::ToString) =>
            {
                let root = roots.push(w, val);
                self.waiting = Some((root, nested));
                return Some(Err(Formatted::Hook(root)));
            }
            ObjectLayout::EnumVariant => {
                let ev = unsafe { &*value_as_raw_ptr(val).cast::<EnumVariantObject>() };
                self.leaf(&ev.name);
            }
            ObjectLayout::Type => {
                let ty = unsafe { &*value_as_raw_ptr(val).cast::<TypeObject>() };
                self.leaf(&ty.ty.to_string());
            }
            ObjectLayout::Bytes => self.bytes_leaf(val),
            ObjectLayout::Closure
            | ObjectLayout::BoundMethod
            | ObjectLayout::RawFunction
            | ObjectLayout::RealizedFunction
            | ObjectLayout::HostClosure => self.leaf("<function>"),
            ObjectLayout::Future => self.leaf("<future>"),
            ObjectLayout::RustInstance => {
                let cls = unsafe { instance_class_ref(val).unwrap_unchecked() };
                self.leaf(&self.class_name(&cls));
            }
            ObjectLayout::Cell => {
                if self.nodes == 0 {
                    self.elide();
                    return None;
                }
                self.nodes -= 1;
                let root = roots.push(w, val);
                // The push may have moved the cell.
                let cell = value_as_raw_ptr(roots.get(w, root)).cast::<CellObject>();
                let inner = unsafe { &*cell }.value.get_relaxed();
                self.push_frame(root, FrameKind::Cell);
                return Some(Ok(Task {
                    val: inner,
                    skip_hook,
                    nested,
                }));
            }
            ObjectLayout::Instance
            | ObjectLayout::Array
            | ObjectLayout::Tuple
            | ObjectLayout::Map => {
                return self.container(w, roots, task, layout).map(Err);
            }
            other => self.leaf(&format!("<object layout={other:?}>")),
        }
        None
    }

    fn container(
        &mut self,
        w: &mut OSWorker,
        roots: &impl Roots,
        task: Task,
        layout: ObjectLayout,
    ) -> Option<Formatted> {
        let root = roots.push(w, task.val);
        if !self.active.enter(w, roots, root) {
            roots.truncate(w, root);
            self.elide();
            return None;
        }
        if self.nodes == 0 {
            self.active.leave(w, roots);
            roots.truncate(w, root);
            self.elide();
            return None;
        }
        self.nodes -= 1;
        let kind = match layout {
            ObjectLayout::Array => {
                self.glue("[");
                FrameKind::Array
            }
            ObjectLayout::Tuple => {
                self.glue("(");
                FrameKind::Tuple
            }
            ObjectLayout::Map => {
                let (first, len) = roots.push_map_entries(w, root);
                self.glue("{");
                FrameKind::Map { first, len }
            }
            _ => {
                let inst = roots.get(w, root);
                // SAFETY: a live rooted instance.
                let cls = unsafe { instance_class_ref(inst).unwrap_unchecked() };
                let hook = !task.skip_hook && self.hooks.has_hook(w, inst, HookKind::ToString);
                let bare = cls.fields().is_empty() || is_concrete_media_class(cls);
                if hook || bare {
                    self.active.leave(w, roots);
                }
                if hook {
                    self.waiting = Some((root, task.nested));
                    return Some(Formatted::Hook(root));
                }
                if bare {
                    roots.truncate(w, root);
                    self.leaf(&self.class_name(&cls));
                    return None;
                }
                self.glue(&self.class_name(&cls));
                self.glue(" { ");
                FrameKind::Instance
            }
        };
        self.push_frame(root, kind);
        None
    }

    fn class_name<'a>(&self, cls: &'a Ref<'_, ClassObject>) -> Cow<'a, str> {
        if self.in_traceback {
            Cow::Owned(qualified_class_name(*cls))
        } else {
            Cow::Borrowed(cls.name())
        }
    }

    fn push_frame(&mut self, root: usize, kind: FrameKind) {
        self.frames.push(Frame {
            root,
            next: 0,
            kind,
        });
    }

    /// Writes a `uint8array` as `[1, 2, 3]`, cut at [`MAX_NODES`] bytes.
    fn bytes_leaf(&mut self, val: Value) {
        // SAFETY: `val` is a live `Bytes`.
        let bytes = unsafe { read_bytes_slice(val) }.unwrap_or_default();
        let fits = if self.frames.is_empty() {
            usize::MAX
        } else {
            self.bytes / 3 + 1
        };
        let limit = bytes.len().min(MAX_NODES).min(fits);
        let mut text = String::with_capacity(limit * 4 + 2);
        text.push('[');
        for (i, b) in bytes.iter().take(limit).enumerate() {
            if i > 0 {
                text.push_str(", ");
            }
            let _ = write!(text, "{}", b.load(Ordering::Relaxed));
        }
        if bytes.len() > limit {
            if limit > 0 {
                text.push_str(", ");
            }
            text.push_str(self.elided());
        }
        text.push(']');
        self.leaf(&text);
    }
}

fn qualified_class_name(cls_ref: Ref<'_, ClassObject>) -> String {
    let pkg: Option<String> = cls_ref.package().and_then(|p| {
        let pkg_ref = unsafe { p.as_ref() };
        let name: &str = &pkg_ref.claimed_name;
        (!name.is_empty()).then(|| name.to_owned())
    });
    let ns = cls_ref
        .namespace_path()
        .as_deref()
        .filter(|s| !s.is_empty());
    let name: &str = cls_ref.name();
    match (pkg.as_deref(), ns) {
        (Some(p), Some(n)) => format!("{p}.{n}.{name}"),
        (Some(p), None) => format!("{p}.{name}"),
        (None, Some(n)) => format!("{n}.{name}"),
        (None, None) => name.to_owned(),
    }
}

fn format_with(
    w: &mut OSWorker,
    val: Value,
    hooks: HookLookup,
    skip_top_hook: bool,
) -> Result<String, NeedsResumable> {
    let roots = WorkerRoots::new(w);
    let mut formatter = Formatter::new(hooks);
    let res = formatter.start(w, &roots, val, skip_top_hook);
    roots.truncate(w, 0);
    match res {
        Formatted::Done => Ok(formatter.take_text()),
        Formatted::Hook(_) => Err(NeedsResumable),
    }
}

/// Formats `val`, or fails if a custom `ToString` hook would have to run.
/// `skip_top_hook` ignores a hook on `val` itself.
///
/// # Safety
/// `val` must be a live value.
pub(crate) unsafe fn format_value_fast(
    w: &mut OSWorker,
    val: Value,
    skip_top_hook: bool,
) -> Result<String, NeedsResumable> {
    format_with(w, val, HookLookup::all(), skip_top_hook)
}

/// Formats a non-hooked [`Value`] into a human-readable Rust `String`.
///
/// # Safety
/// `val` must be a live value.
pub unsafe fn format_value_to_string(w: &mut OSWorker, val: Value) -> Option<String> {
    unsafe { format_value_fast(w, val, false) }.ok()
}

/// Formats a caught error for `baml.errors.Context.to_string()`: no custom hooks,
/// and qualified class names (`user.ns.MyError`, `baml.panics.DivisionByZero`).
///
/// # Safety
/// `val` must be a live value.
pub(crate) unsafe fn format_error_in_context(w: &mut OSWorker, val: Value) -> String {
    let roots = WorkerRoots::new(w);
    let mut formatter = Formatter::new(HookLookup::none());
    formatter.in_traceback = true;
    formatter.nodes = MAX_NODES;
    formatter.start(w, &roots, val, false);
    roots.truncate(w, 0);
    formatter.take_text()
}

/// Formats `val` by its structure alone, for places where no BAML code can run.
///
/// # Safety
/// `val` must be a live value.
pub(crate) unsafe fn format_value_without_hooks(w: &mut OSWorker, val: Value) -> String {
    format_with(w, val, HookLookup::none(), false).unwrap_or_default()
}
