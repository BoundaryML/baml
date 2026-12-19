use bridge_ctypes::{Bounded, WIRE_NESTING_LIMIT};

use crate::{
    error::{EncodeError, EncodeErrorKind, Error, FaultKind, PathSegment},
    host::{HostShape, HostValue, Shape},
};

pub(crate) struct Tree<V> {
    pub value: V,
    pub shape: Shape<Tree<V>>,
}

pub(crate) const MAX_VALUE_DEPTH: usize = WIRE_NESTING_LIMIT / 2;

pub(crate) const NODE_BUDGET: usize = 1 << 20;

pub(crate) fn read<V: HostValue>(
    root: PathSegment,
    value: V,
    budget: &mut usize,
) -> Result<Tree<V>, Error<V::Error>> {
    let mut reader = Reader {
        path: vec![root],
        budget,
    };
    reader.node(value)
}

struct Reader<'b> {
    path: Vec<PathSegment>,
    budget: &'b mut usize,
}

impl Reader<'_> {
    fn fault<E>(&self, kind: FaultKind) -> Error<E> {
        Error::Value(EncodeError {
            path: self.path.clone(),
            kind: Box::new(EncodeErrorKind::Fault(kind)),
        })
    }

    fn node<V: HostValue>(&mut self, value: V) -> Result<Tree<V>, Error<V::Error>> {
        if self.path.len() > MAX_VALUE_DEPTH {
            return Err(self.fault(FaultKind::TooDeep {
                limit: WIRE_NESTING_LIMIT,
            }));
        }
        match self.budget.checked_sub(1) {
            Some(left) => *self.budget = left,
            None => {
                return Err(self.fault(FaultKind::TooLarge {
                    budget: NODE_BUDGET,
                }));
            }
        }
        let shape = match value.shape().map_err(Error::Host)? {
            HostShape::List(items) => {
                let mut read = Vec::new();
                for (index, item) in items.enumerate() {
                    let item = item.map_err(Error::Host)?;
                    read.push(self.within(PathSegment::Index(index), item)?);
                }
                Shape::List(read)
            }
            HostShape::Tuple { slots, items } => {
                let mut read = Vec::new();
                for (index, item) in items.enumerate() {
                    let item = item.map_err(Error::Host)?;
                    read.push(self.within(PathSegment::Index(index), item)?);
                }
                Shape::Tuple { slots, items: read }
            }
            HostShape::Map(entries) => {
                let mut read = Vec::new();
                for (index, entry) in entries.enumerate() {
                    let (key, item) = entry.map_err(Error::Host)?;
                    let key =
                        self.within(PathSegment::Key(Bounded::text(index.to_string())), key)?;
                    let item =
                        self.within(PathSegment::Key(Bounded::text(index.to_string())), item)?;
                    read.push((key, item));
                }
                Shape::Map(read)
            }
            HostShape::Instance {
                class,
                type_args,
                fields,
            } => {
                let mut read = Vec::new();
                for field in fields {
                    let (name, field) = field.map_err(Error::Host)?;
                    let field = self.within(PathSegment::Field(Bounded::text(&name)), field)?;
                    read.push((name, field));
                }
                Shape::Instance {
                    class,
                    type_args,
                    fields: read,
                }
            }
            HostShape::Null => Shape::Null,
            HostShape::Scalar(scalar) => Shape::Scalar(scalar),
            HostShape::EnumMember {
                enumeration,
                variant,
            } => Shape::EnumMember {
                enumeration,
                variant,
            },
            HostShape::Callable => Shape::Callable,
            HostShape::Leaf(kind) => Shape::Leaf(kind),
            HostShape::Other => Shape::Other,
        };
        Ok(Tree { value, shape })
    }

    fn within<V: HostValue>(
        &mut self,
        segment: PathSegment,
        value: V,
    ) -> Result<Tree<V>, Error<V::Error>> {
        self.path.push(segment);
        let tree = self.node(value);
        self.path.pop();
        tree
    }
}
