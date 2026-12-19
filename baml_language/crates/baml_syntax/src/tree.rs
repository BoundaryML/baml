use std::{
    marker::PhantomData,
    num::NonZeroU32,
    ops::{Index, Range},
};

use text_size::TextSize;

use crate::{
    nodes::NodeKind,
    token::{Token, TokenIdx, TokenSet},
};

pub struct Id<T: NodeMarker> {
    raw: u32,
    ty: PhantomData<fn() -> T>,
}

impl<T: NodeMarker> Id<T> {
    pub(crate) fn from_raw(raw: u32) -> Self {
        Self {
            raw,
            ty: PhantomData,
        }
    }

    pub fn raw(self) -> u32 {
        self.raw
    }
}

impl<T: NodeMarker> Clone for Id<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T: NodeMarker> Copy for Id<T> {}
impl<T: NodeMarker> PartialEq for Id<T> {
    fn eq(&self, other: &Self) -> bool {
        self.raw == other.raw
    }
}
impl<T: NodeMarker> Eq for Id<T> {}
impl<T: NodeMarker> PartialOrd for Id<T> {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl<T: NodeMarker> Ord for Id<T> {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.raw.cmp(&other.raw)
    }
}
impl<T: NodeMarker> std::hash::Hash for Id<T> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.raw.hash(state);
    }
}
impl<T: NodeKindOf> std::fmt::Debug for Id<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}#{}", T::NAME, self.raw)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TokenRange {
    start: TokenIdx,
    end: TokenIdx,
}

impl TokenRange {
    pub fn new(start: TokenIdx, end: TokenIdx) -> Self {
        debug_assert!(start <= end, "a token range runs forward");
        Self { start, end }
    }

    pub fn start(self) -> TokenIdx {
        self.start
    }

    pub fn end(self) -> TokenIdx {
        self.end
    }

    pub fn is_empty(self) -> bool {
        self.start == self.end
    }

    pub fn as_range(self) -> Range<TokenIdx> {
        self.start..self.end
    }

    pub fn iter(self) -> impl Iterator<Item = TokenIdx> {
        (self.start.0..self.end.0).map(TokenIdx)
    }
}

impl<A> Walk<A> for TokenRange {
    fn walk(&self, _arena: &A, field: &'static str, visitor: &mut dyn Visitor) {
        visitor.range(field, *self);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Missing {
    at: TextSize,
}

impl Missing {
    pub(crate) fn new(at: TextSize) -> Self {
        Self { at }
    }

    pub fn at(self) -> TextSize {
        self.at
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AnyNodeId {
    kind: NodeKind,
    raw: u32,
}

impl AnyNodeId {
    pub fn of<T: NodeKindOf>(id: Id<T>) -> Self {
        Self {
            kind: T::KIND,
            raw: id.raw,
        }
    }

    pub fn kind(self) -> NodeKind {
        self.kind
    }

    pub fn raw(self) -> u32 {
        self.raw
    }

    pub(crate) fn as_typed<T: NodeKindOf>(self) -> Id<T> {
        debug_assert_eq!(self.kind, T::KIND);
        Id::from_raw(self.raw)
    }

    pub fn cast<T: NodeKindOf>(self) -> Option<Id<T>> {
        (self.kind == T::KIND).then(|| Id::from_raw(self.raw))
    }
}

pub(crate) mod sealed {
    pub trait Sealed {}
}

pub trait NodeKindOf: NodeMarker + 'static {
    const KIND: NodeKind;
    const NAME: &'static str;
}

pub trait NodeMarker: sealed::Sealed {}

pub trait PoolItem: sealed::Sealed {}

pub trait Visitor {
    fn node(&mut self, field: &'static str, id: AnyNodeId);
    fn token(&mut self, field: &'static str, token: TokenIdx);
    fn separator(&mut self, field: &'static str, token: TokenIdx) {
        self.token(field, token);
    }
    fn unseparated(&mut self, _field: &'static str) {}
    fn range(&mut self, field: &'static str, range: TokenRange);
    fn missing(&mut self, field: &'static str, missing: Missing);
}

pub trait Walk<A> {
    fn walk(&self, arena: &A, field: &'static str, visitor: &mut dyn Visitor);
}

pub trait NodeFields<A> {
    fn walk_fields(&self, arena: &A, visitor: &mut dyn Visitor);
}

pub trait AnyNode {
    fn any_node_id(&self) -> Option<AnyNodeId>;
}

pub trait NodeUnion: AnyNode {
    fn node_id(&self) -> AnyNodeId;
}

pub trait NodeIdOf {
    fn node_id(&self) -> AnyNodeId;
}

impl<T: NodeKindOf> NodeIdOf for Id<T> {
    fn node_id(&self) -> AnyNodeId {
        AnyNodeId::of(*self)
    }
}

pub trait AnyNodeIdOf {
    fn any_node_id(&self) -> Option<AnyNodeId>;
}

impl<T: NodeKindOf> AnyNodeIdOf for Id<T> {
    fn any_node_id(&self) -> Option<AnyNodeId> {
        Some(AnyNodeId::of(*self))
    }
}

impl<S: TokenSet> AnyNodeIdOf for Token<S> {
    fn any_node_id(&self) -> Option<AnyNodeId> {
        None
    }
}

pub trait TreeWalk {
    fn kind_name(&self, id: AnyNodeId) -> &'static str;
    fn span(&self, id: AnyNodeId) -> TokenRange;
    fn walk_node(&self, id: AnyNodeId, visitor: &mut dyn Visitor);
}

impl<A, T: NodeKindOf> Walk<A> for Id<T> {
    fn walk(&self, _arena: &A, field: &'static str, visitor: &mut dyn Visitor) {
        visitor.node(field, AnyNodeId::of(*self));
    }
}

impl<A, S: TokenSet> Walk<A> for Token<S> {
    fn walk(&self, _arena: &A, field: &'static str, visitor: &mut dyn Visitor) {
        visitor.token(field, self.idx);
    }
}

impl<A, W: Walk<A>> Walk<A> for Option<W> {
    fn walk(&self, arena: &A, field: &'static str, visitor: &mut dyn Visitor) {
        if let Some(inner) = self {
            inner.walk(arena, field, visitor);
        }
    }
}

impl<A, W: Walk<A>> Walk<A> for Result<W, Missing> {
    fn walk(&self, arena: &A, field: &'static str, visitor: &mut dyn Visitor) {
        match self {
            Ok(inner) => inner.walk(arena, field, visitor),
            Err(missing) => visitor.missing(field, *missing),
        }
    }
}

pub struct PoolIdx<T: PoolItem> {
    raw: u32,
    ty: PhantomData<fn() -> T>,
}

impl<T: PoolItem> PoolIdx<T> {
    pub(crate) fn from_raw(raw: u32) -> Self {
        Self {
            raw,
            ty: PhantomData,
        }
    }

    pub fn index(self) -> usize {
        self.raw as usize
    }
}

impl<T: PoolItem> Clone for PoolIdx<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T: PoolItem> Copy for PoolIdx<T> {}
impl<T: PoolItem> PartialEq for PoolIdx<T> {
    fn eq(&self, other: &Self) -> bool {
        self.raw == other.raw
    }
}
impl<T: PoolItem> Eq for PoolIdx<T> {}
impl<T: PoolItem> std::hash::Hash for PoolIdx<T> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.raw.hash(state);
    }
}
impl<T: PoolItem> std::fmt::Debug for PoolIdx<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "pool#{}", self.raw)
    }
}

pub struct List<T: PoolItem> {
    start: PoolIdx<T>,
    len: u32,
}

impl<T: PoolItem> List<T> {
    pub(crate) fn from_raw(start: PoolIdx<T>, len: u32) -> Self {
        Self { start, len }
    }

    pub fn len(self) -> usize {
        self.len as usize
    }

    pub fn is_empty(self) -> bool {
        self.len == 0
    }

    pub fn get<A: HasPool<T>>(self, arena: &A) -> &[T] {
        &arena.pool()[self.start.index()..self.start.index() + self.len()]
    }
}

impl<T: PoolItem> Clone for List<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T: PoolItem> Copy for List<T> {}
impl<T: PoolItem> PartialEq for List<T> {
    fn eq(&self, other: &Self) -> bool {
        self.start == other.start && self.len == other.len
    }
}
impl<T: PoolItem> Eq for List<T> {}
impl<T: PoolItem> std::hash::Hash for List<T> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        (self.start, self.len).hash(state);
    }
}
impl<T: PoolItem> std::fmt::Debug for List<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "List[{}..{}]", self.start.raw, self.start.raw + self.len)
    }
}

impl<A: HasPool<T>, T: PoolItem + Walk<A>> Walk<A> for List<T> {
    fn walk(&self, arena: &A, field: &'static str, visitor: &mut dyn Visitor) {
        for item in self.get(arena) {
            item.walk(arena, field, visitor);
        }
    }
}

pub struct List1<T: PoolItem> {
    start: PoolIdx<T>,
    len: NonZeroU32,
}

impl<T: PoolItem> List1<T> {
    pub(crate) fn from_raw(start: PoolIdx<T>, len: NonZeroU32) -> Self {
        Self { start, len }
    }

    pub fn as_list(self) -> List<T> {
        List::from_raw(self.start, self.len.get())
    }
}

impl<T: PoolItem> Clone for List1<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T: PoolItem> Copy for List1<T> {}
impl<T: PoolItem> PartialEq for List1<T> {
    fn eq(&self, other: &Self) -> bool {
        self.start == other.start && self.len == other.len
    }
}
impl<T: PoolItem> Eq for List1<T> {}
impl<T: PoolItem> std::hash::Hash for List1<T> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        (self.start, self.len).hash(state);
    }
}
impl<T: PoolItem> std::fmt::Debug for List1<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.as_list().fmt(f)
    }
}

impl<A: HasPool<T>, T: PoolItem + Walk<A>> Walk<A> for List1<T> {
    fn walk(&self, arena: &A, field: &'static str, visitor: &mut dyn Visitor) {
        self.as_list().walk(arena, field, visitor);
    }
}

pub type Sep1<T, S> = List1<SepItem<T, S>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SepItem<T, S: TokenSet> {
    pub item: T,
    pub sep: Option<Token<S>>,
}

impl<A, T: Walk<A>, S: TokenSet> Walk<A> for SepItem<T, S> {
    fn walk(&self, arena: &A, field: &'static str, visitor: &mut dyn Visitor) {
        self.item.walk(arena, field, visitor);
        match self.sep {
            Some(sep) => visitor.separator(field, sep.idx),
            None => visitor.unseparated(field),
        }
    }
}

pub type Sep<T, S> = List<SepItem<T, S>>;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NodeArena<T: NodeMarker> {
    nodes: Vec<T>,
    spans: Vec<TokenRange>,
}

impl<T: NodeMarker> Default for NodeArena<T> {
    fn default() -> Self {
        Self {
            nodes: Vec::new(),
            spans: Vec::new(),
        }
    }
}

impl<T: NodeMarker> NodeArena<T> {
    pub(crate) fn alloc(&mut self, node: T, span: TokenRange) -> Id<T> {
        let raw = u32::try_from(self.nodes.len())
            .unwrap_or_else(|_| unreachable!("a file never has 2^32 nodes of one kind"));
        self.nodes.push(node);
        self.spans.push(span);
        Id::from_raw(raw)
    }

    pub fn span(&self, id: Id<T>) -> TokenRange {
        self.spans[id.raw as usize]
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    pub fn heap_bytes(&self) -> usize {
        self.nodes.capacity() * size_of::<T>() + self.spans.capacity() * size_of::<TokenRange>()
    }

    pub(crate) fn truncate(&mut self, len: usize) {
        self.nodes.truncate(len);
        self.spans.truncate(len);
    }

    pub fn ids(&self) -> impl Iterator<Item = Id<T>> {
        (0..self.nodes.len()).map(|i| {
            Id::from_raw(u32::try_from(i).unwrap_or_else(|_| unreachable!("bounded by the arena")))
        })
    }
}

impl<T: NodeMarker> Index<Id<T>> for NodeArena<T> {
    type Output = T;
    fn index(&self, id: Id<T>) -> &T {
        &self.nodes[id.raw as usize]
    }
}

pub trait HasArena<T: NodeMarker> {
    fn arena(&self) -> &NodeArena<T>;
    fn arena_mut(&mut self) -> &mut NodeArena<T>;
}

pub trait HasPool<T: PoolItem> {
    fn pool(&self) -> &[T];
    fn pool_mut(&mut self) -> &mut Vec<T>;
}

pub(crate) fn alloc_list<A: HasPool<T>, T: PoolItem>(
    arenas: &mut A,
    items: impl IntoIterator<Item = T>,
) -> List<T> {
    let pool = arenas.pool_mut();
    let start = pool.len();
    pool.extend(items);
    let len = u32::try_from(pool.len() - start)
        .unwrap_or_else(|_| unreachable!("bounded by the pool length"));
    let start = PoolIdx::from_raw(
        u32::try_from(start).unwrap_or_else(|_| unreachable!("a file never has 2^32 list items")),
    );
    List::from_raw(start, len)
}

pub(crate) fn alloc_list1<A: HasPool<T>, T: PoolItem>(
    arenas: &mut A,
    first: T,
    rest: impl IntoIterator<Item = T>,
) -> List1<T> {
    let list = alloc_list(arenas, std::iter::once(first).chain(rest));
    let len = NonZeroU32::new(list.len).unwrap_or_else(|| unreachable!("`first` was appended"));
    List1::from_raw(list.start, len)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Bogus {
    tokens: TokenRange,
}

impl Bogus {
    pub(crate) fn new(tokens: TokenRange) -> Self {
        Self { tokens }
    }
}

impl sealed::Sealed for Bogus {}
impl NodeMarker for Bogus {}

impl<A> NodeFields<A> for Bogus {
    fn walk_fields(&self, arena: &A, visitor: &mut dyn Visitor) {
        self.tokens.walk(arena, "tokens", visitor);
    }
}
