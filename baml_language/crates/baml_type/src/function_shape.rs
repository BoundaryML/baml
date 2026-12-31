//! What a function type says besides its types, and when one fits another.
//!
//! Two roads decide whether a function fits: the canonical algebra
//! ([`crate::normalize`]) and the inference engine, whose types still have
//! variables. Each relates the types its own way. Everything else is decided
//! here, once.

use baml_base::ownership::{CallKind, Hold, Lends};

use crate::{FunctionParamMode, Name};

/// A parameter of a function type, without its type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParamShape<'a> {
    pub name: Option<&'a Name>,
    pub mode: FunctionParamMode,
    pub hold: Hold,
}

/// A function type, without the types in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionShape<'a> {
    pub call: CallKind,
    pub params: Vec<ParamShape<'a>>,
    pub lends: Option<&'a Lends<u32>>,
}

/// What is left to compare once two shapes fit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionFit {
    /// The parameters that stand for each other.
    pub params: Vec<ParamPair>,
    /// The results must be exactly the same type, not only fit: the caller may
    /// change what it is lent.
    pub exact_result: bool,
}

/// A parameter of a function and the one of the expected type it stands for,
/// each by position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParamPair {
    pub actual: usize,
    pub expected: usize,
    /// The types must be exactly the same: the function may put another value
    /// there. Otherwise the parameter may accept more than is expected.
    pub exact: bool,
}

impl<'a> FunctionShape<'a> {
    pub fn new(
        call: CallKind,
        params: impl IntoIterator<Item = ParamShape<'a>>,
        lends: Option<&'a Lends<u32>>,
    ) -> Self {
        Self {
            call,
            params: params.into_iter().collect(),
            lends,
        }
    }

    /// Whether a function of this shape can stand where one of `expected` is
    /// asked for, and which types must then relate.
    ///
    /// It asks its caller for no more, and promises no less: whoever may call
    /// the expected function may call this one, each parameter is held the
    /// same way, and the same places stay lent.
    ///
    /// Required parameters pair by position and optional ones by name. The
    /// function may have optional parameters that the expected type leaves
    /// out.
    pub fn fit(&self, expected: &Self) -> Option<FunctionFit> {
        if self.call > expected.call {
            return None;
        }
        let required = |shape: &Self| {
            (0..shape.params.len())
                .filter(|&at| shape.params[at].mode == FunctionParamMode::Required)
                .collect::<Vec<_>>()
        };
        let (own, wanted) = (required(self), required(expected));
        if own.len() != wanted.len() {
            return None;
        }
        let mut pairs: Vec<(usize, usize)> = own.into_iter().zip(wanted).collect();
        for (at, param) in expected.params.iter().enumerate() {
            if param.mode == FunctionParamMode::Optional {
                // An unnamed optional parameter matches nothing.
                param.name?;
                let own = self
                    .params
                    .iter()
                    .position(|own| own.mode == param.mode && own.name == param.name)?;
                pairs.push((own, at));
            }
        }
        let params = pairs
            .into_iter()
            .map(|(actual, expected_at)| {
                let hold = self.params[actual].hold;
                (hold == expected.params[expected_at].hold).then_some(ParamPair {
                    actual,
                    expected: expected_at,
                    exact: hold == Hold::Mut,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        let own_position = |root: &u32| {
            params
                .iter()
                .find(|pair| u32::try_from(pair.expected) == Ok(*root))
                .and_then(|pair| u32::try_from(pair.actual).ok())
                .ok_or(())
        };
        let same_clause = match (self.lends, expected.lends) {
            (None, None) => true,
            (Some(own), Some(wanted)) => wanted
                .try_map_roots(own_position)
                .is_ok_and(|wanted| wanted.sorted() == *own),
            _ => false,
        };
        same_clause.then(|| FunctionFit {
            params,
            exact_result: self.lends.is_some_and(|lends| lends.mutable),
        })
    }

    /// Which parameters stand for each other when the two are the same but for
    /// the types in them, what the required parameters are called and where
    /// the optional ones are written; `None` when they are not.
    pub fn equal_params(&self, other: &Self) -> Option<Vec<ParamPair>> {
        if self.call != other.call || self.params.len() != other.params.len() {
            return None;
        }
        Some(self.fit(other)?.params)
    }

    /// Whether the two differ at most in the types in them and in what their
    /// parameters are called.
    pub fn same(&self, other: &Self) -> bool {
        self.call == other.call
            && self.lends == other.lends
            && self.params.len() == other.params.len()
            && self
                .params
                .iter()
                .zip(&other.params)
                .all(|(a, b)| (a.mode, a.hold) == (b.mode, b.hold))
    }
}

/// Who may call a method whose receiver is bound, and what it lends: it keeps
/// the receiver, so what it does with that decides who may call it.
///
/// `None` when it lends from the receiver. A clause names parameters, and the
/// receiver is none any more, so no type says that.
pub fn bind_receiver(
    call: CallKind,
    receiver: Hold,
    lends: Option<&Lends<u32>>,
) -> Option<(CallKind, Option<Box<Lends<u32>>>)> {
    let lends = lends
        .map(|lends| lends.try_map_roots(|root| root.checked_sub(1).ok_or(())))
        .transpose()
        .ok()?;
    Some((call.max(receiver.into()), lends.map(Box::new)))
}

/// `lends` as it is written for a function with parameters of these names. A
/// parameter without a name is written as [`unnamed_param`].
pub(crate) fn render_lends<'a>(
    lends: &Lends<u32>,
    params: impl IntoIterator<Item = Option<&'a Name>>,
) -> String {
    let names: Vec<_> = params.into_iter().collect();
    let Ok(named) = lends.try_map_roots(|&root| {
        Ok::<_, std::convert::Infallible>(
            usize::try_from(root)
                .ok()
                .and_then(|at| names.get(at).copied().flatten())
                .map_or_else(|| unnamed_param(root), ToString::to_string),
        )
    });
    named.to_string()
}

/// What a `lends` clause calls the parameter at `position` when the type does
/// not name it.
fn unnamed_param(position: u32) -> String {
    format!("$arg{position}")
}

#[cfg(test)]
mod tests {
    use baml_base::ownership::LentPlace;

    use super::*;

    fn lends_from(root: u32) -> Lends<u32> {
        Lends {
            mutable: false,
            places: vec![LentPlace {
                mutable: false,
                root,
                fields: vec![],
            }],
        }
    }

    #[test]
    fn what_a_method_does_with_its_receiver_decides_who_calls_its_value() {
        let call = |receiver| bind_receiver(CallKind::Shared, receiver, None).map(|(call, _)| call);
        assert_eq!(call(Hold::Look), Some(CallKind::Shared));
        assert_eq!(call(Hold::Mut), Some(CallKind::Mut));
        assert_eq!(call(Hold::Own), Some(CallKind::Once));
    }

    #[test]
    fn a_method_value_lends_from_its_parameters_and_not_from_the_receiver() {
        let lends = |root| {
            bind_receiver(CallKind::Shared, Hold::Look, Some(&lends_from(root)))
                .map(|(_, lends)| lends)
        };
        assert_eq!(lends(0), None);
        assert_eq!(lends(1), Some(Some(Box::new(lends_from(0)))));
    }

    #[test]
    fn equal_functions_pair_optional_parameters_by_name() {
        let names = ["item", "a", "b"].map(Name::new);
        let [item, a, b] = &names;
        let param = |name, mode| ParamShape {
            name: Some(name),
            mode,
            hold: Hold::Look,
        };
        let first = param(item, FunctionParamMode::Required);
        let [a, b] = [a, b].map(|name| param(name, FunctionParamMode::Optional));
        let shape =
            |params: &[_]| FunctionShape::new(CallKind::Shared, params.iter().copied(), None);
        let pairs = |left: &[_], right: &[_]| {
            shape(left).equal_params(&shape(right)).map(|pairs| {
                pairs
                    .iter()
                    .map(|pair| (pair.actual, pair.expected))
                    .collect::<Vec<_>>()
            })
        };
        assert_eq!(
            pairs(&[first, a, b], &[first, b, a]),
            Some(vec![(0, 0), (2, 1), (1, 2)])
        );
        // It fits, but it is another type.
        assert_eq!(pairs(&[first, a], &[first]), None);
        let once = FunctionShape::new(CallKind::Once, [first], None);
        assert!(shape(&[first]).fit(&once).is_some());
        assert_eq!(shape(&[first]).equal_params(&once), None);
    }
}
