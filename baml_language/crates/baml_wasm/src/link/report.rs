//! Size attribution for a link ([`link_with_report`](super::link_with_report)).
//!
//! A [`LinkReport`] lists every function of both inputs and every data
//! symbol of the runtime with its size and whether the output keeps it, and
//! records for each kept item the reason it is live: a root (an export, the
//! start function, a table slot, data that is always kept) or the item whose
//! code, data, or initial value refers to it. Following reasons back to a
//! root gives a *retention chain* ([`LinkReport::chain`]), which explains
//! why a piece of the runtime is in a program that cannot run it.
//!
//! Function names come from the inputs' `name` sections, or else from the
//! runtime's symbol table; data symbol names from the symbol table. Rust
//! names are demangled. Sizes are input sizes: function bodies as `wasm-ld`
//! wrote them (with padded LEBs, so slightly larger than in the output) and
//! data symbols as the symbol table gives them.

use std::fmt::Write as _;

use rustc_hash::FxHashMap;
use wasmparser::{BinaryReader, Name, NameSectionReader};

use super::{
    LinkOptions, Which,
    merge::{DataPlan, Live, ROOT_NODE, Resolution, Why},
    parse::ParsedModule,
    relocs::TableRefs,
};

/// A function or data symbol in a [`LinkReport`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Node {
    /// A function, by index into [`LinkReport::functions`].
    Func(u32),
    /// A global, by index into [`LinkReport::globals`].
    Global(u32),
    /// A runtime data symbol, by index into [`LinkReport::data`].
    Data(u32),
}

/// Why an item is live.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reason {
    /// A kept export with this name.
    Export(String),
    /// The start function.
    Start,
    /// An element segment item that is a root.
    TableSlot,
    /// A constant expression of an element segment or table.
    ConstExpr,
    /// A data segment's offset expression.
    DataOffset,
    /// Static data that is always kept, or a custom section.
    KeptData,
    /// A word of the program's static data holds its address.
    ProgramData,
    /// Tree shaking is off.
    NoShake,
    /// Referred to by this item.
    By(Node),
}

/// A function of either input.
#[derive(Clone, Debug)]
pub struct FuncEntry {
    /// Demangled name, or `func[<index>]` / `program[<index>]`.
    pub name: String,
    /// The input that defines or imports it.
    pub which: Which,
    /// Body size in the input in bytes (0 for an import).
    pub body_bytes: u32,
    /// Whether the output keeps it.
    pub live: bool,
}

/// A runtime data symbol.
#[derive(Clone, Debug)]
pub struct DataEntry {
    /// Demangled name (`.Lanon.*` for anonymous constants).
    pub name: String,
    /// Absolute address.
    pub address: u32,
    /// Size in bytes.
    pub size: u32,
    /// Index of the runtime data segment that holds it.
    pub segment: u32,
    /// Whether it is live (its bytes are kept).
    pub live: bool,
}

/// What a link kept, how large it is, and why. See the [module
/// documentation](self).
#[derive(Clone, Debug)]
pub struct LinkReport {
    /// Every function in the linker's unified index space: runtime imports
    /// and definitions, then program definitions.
    pub functions: Vec<FuncEntry>,
    /// Global names (or `global[<index>]`) in the unified index space.
    pub globals: Vec<String>,
    /// Runtime data symbols with stored bytes, sorted by address. Empty when
    /// the runtime has no data-level relocation information.
    pub data: Vec<DataEntry>,
    /// Runtime data segments as `(name, address, bytes before, bytes
    /// after)`.
    pub segments: Vec<(String, u32, usize, usize)>,
    /// Whether static data was shaken by data symbol.
    pub data_symbols_used: bool,
    why_funcs: Vec<Reason>,
    why_globals: Vec<Reason>,
    why_data: Vec<Reason>,
    /// Immediate dominator of each node id (functions, globals, data), or
    /// `u32::MAX` for a node dominated only by the virtual root or not live.
    idom: Vec<u32>,
    /// Bytes (code and data) of each node's dominator subtree: what removing
    /// every reference to the node would remove.
    retained: Vec<u64>,
    /// Successors of each node id in the live reference graph; the last
    /// entry lists the roots.
    succ: Vec<Vec<u32>>,
    /// Size of each node id in bytes (0 if not live).
    sizes: Vec<u64>,
}

/// Demangles a Rust symbol name without its hash; other names are returned
/// unchanged.
fn demangle(name: &str) -> String {
    format!("{:#}", rustc_demangle::demangle(name))
}

/// The crate and module path (`crate::module`) a demangled name belongs to.
/// For `<A as B>::f` and `<A>::f` it is A's; generic arguments are ignored.
fn path_of(name: &str) -> (&str, &str) {
    let mut s = name.trim_start_matches(['<', '&', '*']);
    for p in ["const ", "mut ", "dyn ", "impl "] {
        s = s.strip_prefix(p).unwrap_or(s);
    }
    let s = s.trim_start_matches(['<', '&', '*', '(', '[']);
    let end = s
        .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == ':' || c == '$' || c == '.'))
        .unwrap_or(s.len());
    let path = &s[..end];
    let mut parts = path.split("::");
    let krate = parts.next().unwrap_or("");
    let module_end = match (parts.next(), parts.next()) {
        // `crate::module::item`: the module is the first two segments.
        (Some(m), Some(_)) => krate.len() + 2 + m.len(),
        // `crate::item`: the crate root.
        _ => krate.len(),
    };
    (krate, &path[..module_end.min(path.len())])
}

fn reason(w: Why, rt: &ParsedModule<'_>, pr: &ParsedModule<'_>) -> Reason {
    match w {
        Why::None => Reason::NoShake,
        Why::Export(which, i) => {
            let m = if which == Which::Runtime { rt } else { pr };
            Reason::Export(m.exports[i as usize].name.to_string())
        }
        Why::Start => Reason::Start,
        Why::TableSlot => Reason::TableSlot,
        Why::ConstExpr => Reason::ConstExpr,
        Why::DataOffset => Reason::DataOffset,
        Why::KeptData => Reason::KeptData,
        Why::ProgramData => Reason::ProgramData,
        Why::NoShake => Reason::NoShake,
        Why::Func(u) => Reason::By(Node::Func(u)),
        Why::Global(u) => Reason::By(Node::Global(u)),
        Why::Data(s) => Reason::By(Node::Data(s)),
    }
}

/// Function and global names from a `name` section, by index.
fn names(m: &ParsedModule<'_>) -> (FxHashMap<u32, String>, FxHashMap<u32, String>) {
    let mut funcs = FxHashMap::default();
    let mut globals = FxHashMap::default();
    if let Some((bytes, offset)) = m.name_section {
        for sub in NameSectionReader::new(BinaryReader::new(bytes, offset)).flatten() {
            match sub {
                Name::Function(map) => {
                    for n in map.into_iter().flatten() {
                        funcs.insert(n.index, n.name.to_string());
                    }
                }
                Name::Global(map) => {
                    for n in map.into_iter().flatten() {
                        globals.insert(n.index, n.name.to_string());
                    }
                }
                _ => {}
            }
        }
    }
    (funcs, globals)
}

/// Builds the report from the linker's intermediate results.
#[allow(clippy::too_many_arguments)]
pub(crate) fn build(
    rt: &ParsedModule<'_>,
    pr: &ParsedModule<'_>,
    _res: &Resolution,
    live: &Live,
    refs: Option<&TableRefs<'_>>,
    _options: &LinkOptions,
    plan: &[DataPlan],
) -> LinkReport {
    let (rt_fn, rt_gl) = names(rt);
    let (pr_fn, pr_gl) = names(pr);
    let n_rt = rt.num_funcs();
    let mut functions = Vec::with_capacity(live.funcs.len());
    for u in 0..u32::try_from(live.funcs.len()).expect("fits") {
        let (which, local) = match u.checked_sub(n_rt) {
            None => (Which::Runtime, u),
            Some(i) => (Which::Program, pr.num_func_imports + i),
        };
        let (m, table) = match which {
            Which::Runtime => (rt, &rt_fn),
            Which::Program => (pr, &pr_fn),
        };
        let raw = table
            .get(&local)
            .cloned()
            .or_else(|| {
                (which == Which::Runtime)
                    .then(|| {
                        refs.and_then(|r| r.func_names.get(&local))
                            .map(|s| (*s).to_string())
                    })
                    .flatten()
            })
            .unwrap_or_else(|| match which {
                Which::Runtime => format!("func[{local}]"),
                Which::Program => format!("program[{local}]"),
            });
        let body_bytes = m
            .body(local)
            .map_or(0, |b| u32::try_from(b.range().len()).expect("fits"));
        functions.push(FuncEntry {
            name: demangle(&raw),
            which,
            body_bytes,
            live: live.funcs[u as usize],
        });
    }
    let n_rt_g = rt.num_globals();
    let globals = (0..u32::try_from(live.globals.len()).expect("fits"))
        .map(|u| match u.checked_sub(n_rt_g) {
            None => rt_gl
                .get(&u)
                .cloned()
                .unwrap_or_else(|| format!("global[{u}]")),
            Some(i) => pr_gl
                .get(&(pr.num_global_imports + i))
                .cloned()
                .unwrap_or_else(|| format!("program global[{i}]")),
        })
        .collect();
    let graph = refs.and_then(|r| r.data.as_ref());
    let data: Vec<DataEntry> = graph.map_or_else(Vec::new, |g| {
        g.syms
            .iter()
            .enumerate()
            .map(|(i, s)| DataEntry {
                name: demangle(s.name),
                address: s.start,
                size: s.size,
                segment: s.segment,
                live: live.data.as_ref().is_some_and(|d| d[i]),
            })
            .collect()
    });
    let seg_names = segment_names(rt);
    let segments = plan
        .iter()
        .map(|p| {
            let d = &rt.data[p.segment];
            let addr = match &d.kind {
                wasmparser::DataKind::Active { offset_expr, .. } => {
                    rt.eval_i32(offset_expr).map_or(0, i32::cast_unsigned)
                }
                wasmparser::DataKind::Passive => 0,
            };
            (
                seg_names
                    .get(p.segment)
                    .cloned()
                    .unwrap_or_else(|| format!("segment {}", p.segment)),
                addr,
                d.data.len(),
                p.stored_bytes(rt),
            )
        })
        .collect();
    let nf = functions.len();
    let ng = live.globals.len();
    let sizes: Vec<u64> = functions
        .iter()
        .map(|e| if e.live { u64::from(e.body_bytes) } else { 0 })
        .chain(std::iter::repeat_n(0, ng))
        .chain(
            data.iter()
                .map(|e| if e.live { u64::from(e.size) } else { 0 }),
        )
        .collect();
    let mut is_live: Vec<bool> = live.funcs.clone();
    is_live.extend_from_slice(&live.globals);
    is_live.extend(data.iter().map(|e| e.live));
    let (idom, retained, succ) = dominators(&sizes, &is_live, &live.edges);
    let _ = nf;
    LinkReport {
        idom,
        retained,
        succ,
        sizes,
        functions,
        globals,
        data,
        segments,
        data_symbols_used: graph.is_some(),
        why_funcs: live.why_funcs.iter().map(|&w| reason(w, rt, pr)).collect(),
        why_globals: live
            .why_globals
            .iter()
            .map(|&w| reason(w, rt, pr))
            .collect(),
        why_data: live.why_data.iter().map(|&w| reason(w, rt, pr)).collect(),
    }
}

/// Immediate dominators over the live reference graph (with a virtual root
/// for [`ROOT_NODE`]) and the size of each dominator subtree, by the
/// Cooper-Harvey-Kennedy iteration.
fn dominators(
    sizes: &[u64],
    live: &[bool],
    edges: &[(u32, u32)],
) -> (Vec<u32>, Vec<u64>, Vec<Vec<u32>>) {
    const UNSEEN: u32 = u32::MAX;
    let n = sizes.len();
    let root = n;
    let mut succ: Vec<Vec<u32>> = vec![Vec::new(); n + 1];
    let mut pred: Vec<Vec<u32>> = vec![Vec::new(); n + 1];
    let id = |x: u32| if x == ROOT_NODE { root } else { x as usize };
    for &(a, b) in edges {
        let (a, b) = (id(a), id(b));
        if b < n && live[b] && (a == root || live[a]) && a != b {
            succ[a].push(u32::try_from(b).expect("fits"));
            pred[b].push(u32::try_from(a).expect("fits"));
        }
    }
    // Reverse postorder from the root.
    let mut order: Vec<usize> = Vec::new();
    let mut seen = vec![false; n + 1];
    let mut stack: Vec<(usize, usize)> = vec![(root, 0)];
    seen[root] = true;
    while let Some((v, i)) = stack.pop() {
        if let Some(&w) = succ[v].get(i) {
            stack.push((v, i + 1));
            let w = w as usize;
            if !seen[w] {
                seen[w] = true;
                stack.push((w, 0));
            }
        } else {
            order.push(v);
        }
    }
    order.reverse();
    let mut rpo = vec![UNSEEN; n + 1];
    for (i, &v) in order.iter().enumerate() {
        rpo[v] = u32::try_from(i).expect("fits");
    }
    let mut idom = vec![UNSEEN; n + 1];
    idom[root] = u32::try_from(root).expect("fits");
    let intersect = |idom: &[u32], mut a: usize, mut b: usize| {
        while a != b {
            while rpo[a] > rpo[b] {
                a = idom[a] as usize;
            }
            while rpo[b] > rpo[a] {
                b = idom[b] as usize;
            }
        }
        a
    };
    let mut changed = true;
    while changed {
        changed = false;
        for &v in order.iter().skip(1) {
            let mut new: Option<usize> = None;
            for &p in &pred[v] {
                let p = p as usize;
                if idom[p] == UNSEEN {
                    continue;
                }
                new = Some(match new {
                    None => p,
                    Some(x) => intersect(&idom, p, x),
                });
            }
            if let Some(x) = new
                && idom[v] != u32::try_from(x).expect("fits")
            {
                idom[v] = u32::try_from(x).expect("fits");
                changed = true;
            }
        }
    }
    let mut retained: Vec<u64> = sizes.to_vec();
    retained.push(0);
    for &v in order.iter().skip(1).rev() {
        let d = idom[v] as usize;
        if d != UNSEEN as usize && d != v {
            retained[d] += retained[v];
        }
    }
    retained.truncate(n);
    let idom = idom[..n]
        .iter()
        .map(|&d| if d as usize == root { UNSEEN } else { d })
        .collect();
    (idom, retained, succ)
}

/// Data segment names from the `linking` section's segment info.
fn segment_names(rt: &ParsedModule<'_>) -> Vec<String> {
    use wasmparser::{Linking, LinkingSectionReader};
    for c in &rt.customs {
        if c.name != "linking" {
            continue;
        }
        let Ok(reader) = LinkingSectionReader::new(BinaryReader::new(c.data, c.data_offset)) else {
            return Vec::new();
        };
        for sub in reader.subsections().flatten() {
            if let Linking::SegmentInfo(map) = sub {
                return map
                    .into_iter()
                    .flatten()
                    .map(|s| s.name.to_string())
                    .collect();
            }
        }
    }
    Vec::new()
}

impl LinkReport {
    fn node_id(&self, n: Node) -> usize {
        match n {
            Node::Func(f) => f as usize,
            Node::Global(g) => self.functions.len() + g as usize,
            Node::Data(s) => self.functions.len() + self.globals.len() + s as usize,
        }
    }

    fn node_of(&self, id: usize) -> Node {
        let nf = self.functions.len();
        let ng = self.globals.len();
        let to = |x: usize| u32::try_from(x).expect("fits");
        if id < nf {
            Node::Func(to(id))
        } else if id < nf + ng {
            Node::Global(to(id - nf))
        } else {
            Node::Data(to(id - nf - ng))
        }
    }

    /// Bytes of code and data that only `node` keeps alive: its dominator
    /// subtree in the reference graph, including itself. Removing every
    /// reference to `node` removes at least this much.
    pub fn retained_bytes(&self, node: Node) -> u64 {
        self.retained.get(self.node_id(node)).copied().unwrap_or(0)
    }

    /// The immediate dominator of `node`: the closest item every path from a
    /// root to `node` passes through. `None` if only the roots dominate it.
    pub fn dominator(&self, node: Node) -> Option<Node> {
        let d = *self.idom.get(self.node_id(node))?;
        (d != u32::MAX).then(|| self.node_of(d as usize))
    }

    /// Bytes of code and data that would no longer be reachable if nothing
    /// referred to any of `nodes`: a what-if for cutting several references
    /// at once, which [`LinkReport::retained_bytes`] cannot show when the
    /// nodes keep each other's code alive.
    pub fn bytes_if_unreferenced(&self, nodes: &[Node]) -> u64 {
        let n = self.sizes.len();
        let mut blocked = vec![false; n];
        for &x in nodes {
            blocked[self.node_id(x)] = true;
        }
        let mut seen = vec![false; n];
        let mut stack: Vec<usize> = self.succ[n].iter().map(|&x| x as usize).collect();
        let mut kept = 0u64;
        while let Some(v) = stack.pop() {
            if blocked[v] || std::mem::replace(&mut seen[v], true) {
                continue;
            }
            kept += self.sizes[v];
            stack.extend(self.succ[v].iter().map(|&x| x as usize));
        }
        self.sizes.iter().sum::<u64>() - kept
    }

    /// Live nodes with the largest [`LinkReport::retained_bytes`], largest
    /// first.
    pub fn largest_retainers(&self, n: usize) -> Vec<(Node, u64)> {
        let mut v: Vec<(Node, u64)> = (0..self.retained.len())
            .map(|i| (self.node_of(i), self.retained[i]))
            .filter(|&(node, r)| r > 0 && self.reason(node).is_some())
            .collect();
        v.sort_by_key(|&(_, r)| std::cmp::Reverse(r));
        v.truncate(n);
        v
    }

    /// Why `node` is live, or `None` if it is not.
    pub fn reason(&self, node: Node) -> Option<&Reason> {
        let live = match node {
            Node::Func(f) => self.functions.get(f as usize).is_some_and(|e| e.live),
            Node::Global(_) => true,
            Node::Data(s) => self.data.get(s as usize).is_some_and(|e| e.live),
        };
        if !live {
            return None;
        }
        match node {
            Node::Func(f) => self.why_funcs.get(f as usize),
            Node::Global(g) => self.why_globals.get(g as usize),
            Node::Data(s) => self.why_data.get(s as usize),
        }
    }

    /// The retention chain of `node`: `node`, the item that keeps it, the
    /// item that keeps that one, and so on, ending with the root's reason.
    /// Empty if `node` is not live.
    pub fn chain(&self, node: Node) -> Vec<(Node, Reason)> {
        let mut out = Vec::new();
        let mut cur = node;
        // Each item's reason was marked before it, so the chain ends; the
        // bound only guards against a malformed report.
        for _ in 0..10_000 {
            let Some(r) = self.reason(cur) else {
                break;
            };
            out.push((cur, r.clone()));
            match r {
                Reason::By(n) => cur = *n,
                _ => break,
            }
        }
        out
    }

    /// A one-line description of `node`.
    pub fn describe(&self, node: Node) -> String {
        match node {
            Node::Func(f) => {
                let e = &self.functions[f as usize];
                let side = match e.which {
                    Which::Runtime => "",
                    Which::Program => " (program)",
                };
                format!("fn {}{side} [{} B]", e.name, e.body_bytes)
            }
            Node::Global(g) => format!("global {}", self.globals[g as usize]),
            Node::Data(s) => {
                let e = &self.data[s as usize];
                format!("data {} @{:#x} [{} B]", e.name, e.address, e.size)
            }
        }
    }

    /// The retention chain of `node` as text, one item per line.
    pub fn format_chain(&self, node: Node) -> String {
        let chain = self.chain(node);
        if chain.is_empty() {
            return format!("{} is not live\n", self.describe(node));
        }
        let mut s = String::new();
        for (i, (n, r)) in chain.iter().enumerate() {
            let _ = write!(
                s,
                "{:indent$}{}",
                "",
                self.describe(*n),
                indent = i.min(12) * 2
            );
            match r {
                Reason::By(_) => s.push_str("  <-\n"),
                Reason::Export(name) => {
                    let _ = writeln!(s, "  <- root: export `{name}`");
                }
                other => {
                    let _ = writeln!(s, "  <- root: {other:?}");
                }
            }
        }
        s
    }

    /// Functions and data symbols whose name contains `pattern`.
    pub fn find(&self, pattern: &str) -> Vec<Node> {
        let mut out: Vec<Node> = self
            .functions
            .iter()
            .enumerate()
            .filter(|(_, e)| e.name.contains(pattern))
            .map(|(i, _)| Node::Func(u32::try_from(i).expect("fits")))
            .collect();
        out.extend(
            self.data
                .iter()
                .enumerate()
                .filter(|(_, e)| e.name.contains(pattern))
                .map(|(i, _)| Node::Data(u32::try_from(i).expect("fits"))),
        );
        out
    }

    /// The crate a live data symbol is attributed to: its own crate if it has
    /// a Rust name, else the crate of the first function in its retention
    /// chain (anonymous constants belong to the code that uses them).
    pub fn data_owner(&self, s: u32) -> String {
        let e = &self.data[s as usize];
        if !e.name.starts_with('.') {
            return path_of(&e.name).0.to_string();
        }
        for (n, _) in self.chain(Node::Data(s)) {
            if let Node::Func(f) = n {
                return path_of(&self.functions[f as usize].name).0.to_string();
            }
        }
        "(unattributed)".to_string()
    }

    /// Live runtime code bytes grouped by crate (`by_module = false`) or by
    /// crate and first module, largest first: `(name, bytes, functions)`.
    pub fn code_by_path(&self, by_module: bool) -> Vec<(String, u64, u32)> {
        let mut m: FxHashMap<&str, (u64, u32)> = FxHashMap::default();
        for e in self.functions.iter().filter(|e| e.live && e.body_bytes > 0) {
            let key = if e.which == Which::Program {
                "(program)"
            } else {
                let (k, md) = path_of(&e.name);
                if by_module { md } else { k }
            };
            let v = m.entry(key).or_default();
            v.0 += u64::from(e.body_bytes);
            v.1 += 1;
        }
        let mut v: Vec<_> = m
            .into_iter()
            .map(|(k, (b, n))| (k.to_string(), b, n))
            .collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        v
    }

    /// Live data bytes grouped by [`LinkReport::data_owner`], largest first:
    /// `(crate, bytes, symbols)`. Overlapping symbols are counted in full.
    pub fn data_by_crate(&self) -> Vec<(String, u64, u32)> {
        let mut m: FxHashMap<String, (u64, u32)> = FxHashMap::default();
        for (i, e) in self.data.iter().enumerate() {
            if e.live {
                let v = m
                    .entry(self.data_owner(u32::try_from(i).expect("fits")))
                    .or_default();
                v.0 += u64::from(e.size);
                v.1 += 1;
            }
        }
        let mut v: Vec<_> = m.into_iter().map(|(k, (b, n))| (k, b, n)).collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        v
    }

    /// Live runtime code bytes grouped by the root at the end of each
    /// function's retention chain (an export name, `TableSlot`, ...), largest
    /// first: `(root, bytes, functions)`. This shows which entry point pulls
    /// in how much code.
    pub fn code_by_root(&self) -> Vec<(String, u64, u32)> {
        let mut m: FxHashMap<String, (u64, u32)> = FxHashMap::default();
        for (i, e) in self.functions.iter().enumerate() {
            if !e.live || e.body_bytes == 0 || e.which == Which::Program {
                continue;
            }
            let chain = self.chain(Node::Func(u32::try_from(i).expect("fits")));
            let root = match chain.last() {
                Some((_, Reason::Export(n))) => format!("export {n}"),
                Some((_, r)) => format!("{r:?}"),
                None => "?".into(),
            };
            let v = m.entry(root).or_default();
            v.0 += u64::from(e.body_bytes);
            v.1 += 1;
        }
        let mut v: Vec<_> = m.into_iter().map(|(k, (b, n))| (k, b, n)).collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        v
    }

    /// A text report: totals, live code by crate, by module, and by root,
    /// the `top` largest live functions and data symbols with their
    /// retention chains, data by segment and by crate.
    pub fn render(&self, top: usize) -> String {
        let mut s = String::new();
        let live_rt: Vec<&FuncEntry> = self
            .functions
            .iter()
            .filter(|e| e.live && e.which == Which::Runtime && e.body_bytes > 0)
            .collect();
        let all_rt = self
            .functions
            .iter()
            .filter(|e| e.which == Which::Runtime && e.body_bytes > 0)
            .count();
        let code: u64 = live_rt.iter().map(|e| u64::from(e.body_bytes)).sum();
        let prog: u64 = self
            .functions
            .iter()
            .filter(|e| e.live && e.which == Which::Program)
            .map(|e| u64::from(e.body_bytes))
            .sum();
        let _ = writeln!(
            s,
            "runtime code kept: {} functions of {all_rt}, {code} bytes; program code {prog} bytes",
            live_rt.len()
        );
        let _ = writeln!(s, "\n== runtime data segments (bytes before -> stored) ==");
        for (name, addr, before, after) in &self.segments {
            let _ = writeln!(s, "{name:<12} @{addr:#x} {before:>9} -> {after:>9}");
        }
        if self.data_symbols_used {
            let live_d: u64 = self
                .data
                .iter()
                .filter(|e| e.live)
                .map(|e| u64::from(e.size))
                .sum();
            let all_d: u64 = self.data.iter().map(|e| u64::from(e.size)).sum();
            let _ = writeln!(
                s,
                "data symbols live: {} of {}, {live_d} of {all_d} bytes",
                self.data.iter().filter(|e| e.live).count(),
                self.data.len()
            );
        } else {
            let _ = writeln!(s, "(no data-symbol information: all data kept)");
        }
        let section = |s: &mut String, title: &str, rows: Vec<(String, u64, u32)>, n: usize| {
            let _ = writeln!(s, "\n== {title} ==");
            for (k, b, c) in rows.into_iter().take(n) {
                let _ = writeln!(s, "{b:>9} {c:>6}  {k}");
            }
        };
        section(
            &mut s,
            "live code by crate (bytes, functions)",
            self.code_by_path(false),
            top,
        );
        section(
            &mut s,
            "live code by module",
            self.code_by_path(true),
            top * 2,
        );
        section(
            &mut s,
            "live code by retention root",
            self.code_by_root(),
            top,
        );
        if self.data_symbols_used {
            section(
                &mut s,
                "live data by owning crate (bytes, symbols)",
                self.data_by_crate(),
                top,
            );
        }
        let _ = writeln!(
            s,
            "\n== largest dominator subtrees (bytes only this item keeps alive; own size; dominator) =="
        );
        for (node, r) in self.largest_retainers(top * 2) {
            let dom = self
                .dominator(node)
                .map_or_else(|| "root".to_string(), |d| self.describe(d));
            let _ = writeln!(
                s,
                "{r:>9}  {}\n           dominated by {dom}",
                self.describe(node)
            );
        }
        let mut fns: Vec<u32> = (0..u32::try_from(self.functions.len()).expect("fits"))
            .filter(|&i| {
                let e = &self.functions[i as usize];
                e.live && e.which == Which::Runtime
            })
            .collect();
        fns.sort_by_key(|&i| std::cmp::Reverse(self.functions[i as usize].body_bytes));
        let _ = writeln!(
            s,
            "\n== largest live runtime functions, with retention chains =="
        );
        for &f in fns.iter().take(top) {
            s.push_str(&self.format_chain(Node::Func(f)));
            s.push('\n');
        }
        if self.data_symbols_used {
            let mut ds: Vec<u32> = (0..u32::try_from(self.data.len()).expect("fits"))
                .filter(|&i| self.data[i as usize].live)
                .collect();
            ds.sort_by_key(|&i| std::cmp::Reverse(self.data[i as usize].size));
            let _ = writeln!(
                s,
                "\n== largest live data symbols, with retention chains =="
            );
            for &d in ds.iter().take(top) {
                s.push_str(&self.format_chain(Node::Data(d)));
                s.push('\n');
            }
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::path_of;

    #[test]
    fn paths_of_demangled_names() {
        assert_eq!(path_of("core::fmt::write"), ("core", "core::fmt"));
        assert_eq!(path_of("std_json::parse"), ("std_json", "std_json"));
        assert_eq!(
            path_of("<alloc::vec::Vec<u8> as core::fmt::Debug>::fmt"),
            ("alloc", "alloc::vec")
        );
        assert_eq!(path_of("<&str as core::fmt::Display>::fmt"), ("str", "str"));
        assert_eq!(path_of("func[12]"), ("func", "func"));
    }
}
