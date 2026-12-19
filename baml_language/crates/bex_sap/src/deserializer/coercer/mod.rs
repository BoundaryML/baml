mod array_helper;
mod coerce_array;
mod coerce_class;
mod coerce_enum;
mod coerce_literal;
mod coerce_map;
mod coerce_primitive;
mod coerce_shaped;
mod coerce_stream_state;
mod coerce_tuple;
mod coerce_ty;
mod coerce_union;
mod match_string;

use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    marker::PhantomData,
};

use crate::{
    baml_value::ValueWithMeta,
    deserializer::types::DeserializerMeta,
    jsonish,
    sap_model::{FromLiteral, TypeIdent, TypeName, TypeRefDb, TypeValue},
};

#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) enum VisitedType<'t, N> {
    Class(&'t N),
    Array(*const ()),
    Tuple(*const ()),
}

pub type Rejections<N> = HashMap<(N, String), String>;

pub fn shape_key<N: TypeIdent>(value: &crate::baml_value::BamlValue<'_, '_, '_, N>) -> String {
    let mut key = String::new();
    write_shape_key(value, &mut key);
    key
}

fn write_shape_key<N: TypeIdent>(
    value: &crate::baml_value::BamlValue<'_, '_, '_, N>,
    out: &mut String,
) {
    use std::fmt::Write;

    use crate::baml_value::BamlValue;
    let json = |text: &str| serde_json::to_string(text).unwrap_or_default();
    match value {
        BamlValue::Bigint(bigint) => {
            let _ = write!(out, "{}n", bigint.value);
        }
        BamlValue::Enum(variant) => {
            let _ = write!(out, "{}.{}", variant.name, variant.value);
        }
        BamlValue::Array(array) => {
            out.push('[');
            for (index, item) in array.value.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_shape_key(&item.value, out);
            }
            out.push(']');
        }
        BamlValue::Tuple(tuple) => {
            out.push('(');
            for (index, item) in tuple.value.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_shape_key(&item.value, out);
            }
            out.push(')');
        }
        BamlValue::Map(map) => {
            out.push('{');
            for (index, (key, item)) in map.value.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                let _ = write!(out, "{}:", json(key));
                write_shape_key(&item.value, out);
            }
            out.push('}');
        }
        BamlValue::Class(class) => {
            let _ = write!(out, "{}{{", class.name);
            for (index, (field, item)) in class.value.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                let _ = write!(out, "{}:", json(field));
                write_shape_key(&item.value, out);
            }
            out.push('}');
        }
        BamlValue::Shaped(shaped) => {
            let _ = write!(out, "{}(", shaped.name);
            write_shape_key(&shaped.value.value, out);
            out.push(')');
        }
        BamlValue::String(_)
        | BamlValue::Int(_)
        | BamlValue::Float(_)
        | BamlValue::Bool(_)
        | BamlValue::Null(_)
        | BamlValue::Media(_)
        | BamlValue::StreamState(_) => {
            out.push_str(&serde_json::to_string(value).unwrap_or_default());
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScopeStep {
    Field { name: String, key: String },
    Index(usize),
    Key(String),
    Implied(Option<String>),
}

impl std::fmt::Display for ScopeStep {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Field { name, .. } => f.write_str(name),
            Self::Index(index) => write!(f, "{index}"),
            Self::Key(key) => f.write_str(key),
            Self::Implied(None) => f.write_str("<implied>"),
            Self::Implied(Some(field)) => write!(f, "<implied:{field}>"),
        }
    }
}

pub(crate) fn scope_text(scope: &[ScopeStep]) -> String {
    if scope.is_empty() {
        return "<root>".to_string();
    }
    scope
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(".")
}

pub fn json_path(scope: &[ScopeStep]) -> String {
    use std::fmt::Write;
    let mut path = String::new();
    for step in scope {
        let _ = match step {
            ScopeStep::Field { key, .. } => write!(path, ".{key}"),
            ScopeStep::Index(index) => write!(path, "[{index}]"),
            ScopeStep::Key(key) => write!(path, "[{key:?}]"),
            ScopeStep::Implied(_) => Ok(()),
        };
    }
    path
}

pub struct ParsingContext<'s, 'v, 't, N: TypeIdent> {
    pub scope: Vec<ScopeStep>,
    visited_during_coerce: HashSet<(VisitedType<'t, N>, *const jsonish::Value<'s>)>,
    visited_during_try_cast: HashSet<(VisitedType<'t, N>, *const jsonish::Value<'s>)>,
    pub db: &'t TypeRefDb<'t, N>,
    pub union_variant_hint: Option<usize>,
    pub rejections: Option<&'t Rejections<N>>,
    _phantom: PhantomData<&'v ()>,
}

impl<'s, 'v, 't, N: TypeIdent> ParsingContext<'s, 'v, 't, N> {
    pub fn new(db: &'t TypeRefDb<'t, N>) -> Self {
        ParsingContext {
            scope: Vec::new(),
            visited_during_coerce: HashSet::new(),
            visited_during_try_cast: HashSet::new(),
            db,
            union_variant_hint: None,
            rejections: None,
            _phantom: PhantomData,
        }
    }

    #[must_use]
    pub fn with_rejections(mut self, rejections: &'t Rejections<N>) -> Self {
        self.rejections = Some(rejections);
        self
    }

    pub(crate) fn rejection(&self, name: &N, key: &str) -> Option<&'t str> {
        self.rejections?
            .get(&(name.clone(), key.to_string()))
            .map(String::as_str)
    }

    pub(crate) fn enter_scope(&self, step: ScopeStep) -> Self {
        let mut new_scope = self.scope.clone();
        new_scope.push(step);
        ParsingContext {
            scope: new_scope,
            visited_during_coerce: self.visited_during_coerce.clone(),
            visited_during_try_cast: self.visited_during_try_cast.clone(),
            db: self.db,
            union_variant_hint: None,
            rejections: self.rejections,
            _phantom: PhantomData,
        }
    }

    pub(crate) fn enter_scope_with_hint(&self, step: ScopeStep, hint: Option<usize>) -> Self {
        let mut new_scope = self.scope.clone();
        new_scope.push(step);
        ParsingContext {
            scope: new_scope,
            visited_during_coerce: self.visited_during_coerce.clone(),
            visited_during_try_cast: self.visited_during_try_cast.clone(),
            db: self.db,
            union_variant_hint: hint,
            rejections: self.rejections,
            _phantom: PhantomData,
        }
    }

    pub(crate) fn is_visiting(
        &self,
        ty: &VisitedType<'t, N>,
        value: &'v jsonish::Value<'s>,
        is_coerce: bool,
    ) -> bool {
        let ptr_pair = (ty.clone(), ::core::ptr::from_ref(value));
        if is_coerce {
            self.visited_during_coerce.contains(&ptr_pair)
        } else {
            self.visited_during_try_cast.contains(&ptr_pair)
        }
    }

    pub(crate) fn visit(
        &self,
        ty: VisitedType<'t, N>,
        value: &'v jsonish::Value<'s>,
        is_coerce: bool,
    ) -> Self {
        let ptr_pair = (ty, ::core::ptr::from_ref(value));
        let mut new_visited_coerce = self.visited_during_coerce.clone();
        let mut new_visited_try_cast = self.visited_during_try_cast.clone();
        if is_coerce {
            new_visited_coerce.insert(ptr_pair);
        } else {
            new_visited_try_cast.insert(ptr_pair);
        }
        ParsingContext {
            scope: self.scope.clone(),
            visited_during_coerce: new_visited_coerce,
            visited_during_try_cast: new_visited_try_cast,
            db: self.db,
            union_variant_hint: None,
            rejections: self.rejections,
            _phantom: PhantomData,
        }
    }

    pub(crate) fn error_too_many_matches<T: std::fmt::Display>(
        &self,
        target: &impl TryTypeName<'t, N>,
        options: impl IntoIterator<Item = T>,
    ) -> ParsingError {
        let got = options.into_iter().fold(String::new(), |acc, f| {
            if acc.is_empty() {
                return f.to_string();
            }
            format!("{acc}, {f}")
        });
        match target.error_type_resolution(self) {
            Ok(ty) => ParsingError {
                reason: format!("Too many matches for {ty}. Got: {got}"),
                scope: self.scope.clone(),
                causes: Vec::new(),
            },
            Err(ident) => ParsingError {
                reason: format!("Failed to resolve type {ident}"),
                scope: self.scope.clone(),
                causes: vec![ParsingError {
                    reason: format!("Too many matches for <UNRESOLVED>. Got: {got}"),
                    scope: self.scope.clone(),
                    causes: Vec::new(),
                }],
            },
        }
    }

    pub(crate) fn error_merge_multiple<'a>(
        &self,
        summary: &str,
        error: impl IntoIterator<Item = &'a ParsingError>,
    ) -> ParsingError {
        ParsingError {
            reason: summary.to_string(),
            scope: self.scope.clone(),
            causes: error.into_iter().cloned().collect(),
        }
    }

    pub(crate) fn error_unexpected_empty_array(
        &self,
        target: &impl TryTypeName<'t, N>,
    ) -> ParsingError {
        match target.error_type_resolution(self) {
            Ok(ty) => ParsingError {
                reason: format!("Expected {ty}, got empty array"),
                scope: self.scope.clone(),
                causes: Vec::new(),
            },
            Err(ident) => ParsingError {
                reason: format!("Failed to resolve type {ident}"),
                scope: self.scope.clone(),
                causes: vec![ParsingError {
                    reason: "Expected <UNRESOLVED>, got empty array".to_string(),
                    scope: self.scope.clone(),
                    causes: Vec::new(),
                }],
            },
        }
    }

    pub(crate) fn error_unexpected_null(&self, target: &impl TryTypeName<'t, N>) -> ParsingError {
        match target.error_type_resolution(self) {
            Ok(ty) => ParsingError {
                reason: format!("Expected {ty}, got null"),
                scope: self.scope.clone(),
                causes: Vec::new(),
            },
            Err(ident) => ParsingError {
                reason: format!("Failed to resolve type {ident}"),
                scope: self.scope.clone(),
                causes: vec![ParsingError {
                    reason: "Expected <UNRESOLVED>, got null".to_string(),
                    scope: self.scope.clone(),
                    causes: Vec::new(),
                }],
            },
        }
    }

    pub(crate) fn error_uninhabited(&self) -> ParsingError {
        ParsingError {
            reason: "Expected no value: a parse builds none of this type, which has no \
                     JSON form or no values, or is an interface"
                .to_string(),
            scope: self.scope.clone(),
            causes: Vec::new(),
        }
    }

    pub(crate) fn error_image_not_supported(&self) -> ParsingError {
        ParsingError {
            reason: "Image type is not supported here".to_string(),
            scope: self.scope.clone(),
            causes: Vec::new(),
        }
    }

    pub(crate) fn error_audio_not_supported(&self) -> ParsingError {
        ParsingError {
            reason: "Audio type is not supported here".to_string(),
            scope: self.scope.clone(),
            causes: Vec::new(),
        }
    }

    pub(crate) fn error_pdf_not_supported(&self) -> ParsingError {
        ParsingError {
            reason: "Pdf type is not supported here".to_string(),
            scope: self.scope.clone(),
            causes: Vec::new(),
        }
    }

    pub(crate) fn error_video_not_supported(&self) -> ParsingError {
        ParsingError {
            reason: "Video type is not supported here".to_string(),
            scope: self.scope.clone(),
            causes: Vec::new(),
        }
    }

    pub(crate) fn error_map_must_have_supported_key(
        &self,
        key_type: &impl TryTypeName<'t, N>,
    ) -> ParsingError {
        match key_type.error_type_resolution(self) {
            Ok(key_type) => ParsingError {
            reason: format!(
                "Maps may only have strings, enums or literal strings for keys, but got {key_type}",
            ),
            scope: self.scope.clone(),
            causes: Vec::new(),
        },
            Err(ident) => ParsingError {
                reason: format!("Failed to resolve type {ident}"),
                scope: self.scope.clone(),
                causes: vec![
                    ParsingError {
                        reason: "Maps may only have strings, enums or literal strings for keys, but got <UNRESOLVED>".to_string(),
                        scope: self.scope.clone(),
                        causes: Vec::new(),
                    }
                ],
            },
        }
    }

    pub(crate) fn error_missing_required_field(
        &self,
        unparsed: Vec<(impl AsRef<str>, ParsingError)>,
        missing: Vec<impl AsRef<str>>,
        _item: Option<&crate::jsonish::Value>,
    ) -> ParsingError {
        ParsingError {
            reason: format!(
                "Failed while parsing required fields: missing={}, unparsed={}",
                missing.len(),
                unparsed.len()
            ),
            scope: self.scope.clone(),
            causes: missing
                .into_iter()
                .map(|k| ParsingError {
                    scope: self.scope.clone(),
                    reason: format!("Missing required field: {}", k.as_ref()),
                    causes: Vec::new(),
                })
                .chain(unparsed.into_iter().map(|(k, e)| ParsingError {
                    scope: self.scope.clone(),
                    reason: format!("Failed to parse field {}: {}", k.as_ref(), e),
                    causes: vec![e],
                }))
                .collect(),
        }
    }

    pub(crate) fn error_unexpected_type<T: std::fmt::Display + std::fmt::Debug>(
        &self,
        target: &impl TryTypeName<'t, N>,
        got: &T,
    ) -> ParsingError {
        match target.error_type_resolution(self) {
            Ok(ty) => ParsingError {
                reason: format!("Expected {ty}, got {got:?}."),
                scope: self.scope.clone(),
                causes: Vec::new(),
            },
            Err(ident) => ParsingError {
                reason: format!("Failed to resolve type {ident}"),
                scope: self.scope.clone(),
                causes: vec![ParsingError {
                    reason: format!("Expected <UNRESOLVED>, got {got:?}."),
                    scope: self.scope.clone(),
                    causes: Vec::new(),
                }],
            },
        }
    }

    pub(crate) fn error_rejected_shape(&self, name: &N, message: &str) -> ParsingError {
        ParsingError {
            reason: format!("{name} rejected the value: {message}"),
            scope: self.scope.clone(),
            causes: Vec::new(),
        }
    }

    pub(crate) fn error_internal<T: std::fmt::Display>(&self, error: T) -> ParsingError {
        ParsingError {
            reason: format!("Internal error: {error}"),
            scope: self.scope.clone(),
            causes: Vec::new(),
        }
    }

    pub(crate) fn error_circular_reference(
        &self,
        cls: &str,
        value: &jsonish::Value,
    ) -> ParsingError {
        ParsingError {
            reason: format!("Circular reference detected for class-value pair {cls} <-> {value}"),
            scope: self.scope.clone(),
            causes: Vec::new(),
        }
    }

    pub(crate) fn error_integer_out_of_bounds(&self, int: &serde_json::Number) -> ParsingError {
        ParsingError {
            reason: format!("Integer was out of bounds: {int}"),
            scope: self.scope.clone(),
            causes: Vec::new(),
        }
    }

    pub fn error_type_resolution(&self, ident: &N) -> ParsingError {
        ParsingError {
            reason: format!("Failed to resolve type {ident}"),
            scope: self.scope.clone(),
            causes: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ParsingError {
    pub scope: Vec<ScopeStep>,
    pub reason: String,
    pub causes: Vec<ParsingError>,
}

impl ParsingError {
    #[allow(clippy::must_use_candidate)]
    #[must_use]
    pub fn with_cause(mut self, cause: ParsingError) -> Self {
        self.causes.push(cause);
        self
    }

    #[must_use]
    pub fn located(&self) -> (&ParsingError, String) {
        let mut error = self;
        while let [cause] = error.causes.as_slice() {
            error = cause;
        }
        (error, json_path(&error.scope))
    }
}

impl std::fmt::Display for ParsingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", scope_text(&self.scope), self.reason)?;
        for cause in &self.causes {
            write!(f, "\n  - {}", format!("{cause}").replace('\n', "\n  "))?;
        }
        Ok(())
    }
}

impl std::error::Error for ParsingError {}

pub trait TypeCoercer<'s, 'v, 't, N: TypeIdent>:
    TypeValue<'s, 'v, 't> + FromLiteral<'s, 'v, 't, N>
where
    's: 'v,
{
    #[allow(clippy::type_complexity)]
    fn coerce(
        ctx: &ParsingContext<'s, 'v, 't, N>,
        target: &'t Self,
        value: &'v crate::jsonish::Value<'s>,
    ) -> Result<
        Option<
            ValueWithMeta<<Self as TypeValue<'s, 'v, 't>>::Value, DeserializerMeta<'s, 'v, 't, N>>,
        >,
        ParsingError,
    >;

    fn try_cast(
        ctx: &ParsingContext<'s, 'v, 't, N>,
        target: &'t Self,
        value: &'v crate::jsonish::Value<'s>,
    ) -> Option<
        ValueWithMeta<<Self as TypeValue<'s, 'v, 't>>::Value, DeserializerMeta<'s, 'v, 't, N>>,
    >;
}

pub(crate) trait TryTypeName<'t, N: TypeIdent> {
    fn error_type_resolution(
        &self,
        ctx: &ParsingContext<'_, '_, 't, N>,
    ) -> Result<Cow<'static, str>, &'t N>;
}
impl<'t, T: TypeName, N: TypeIdent> TryTypeName<'t, N> for T {
    fn error_type_resolution(
        &self,
        _ctx: &ParsingContext<'_, '_, 't, N>,
    ) -> Result<Cow<'static, str>, &'t N> {
        Ok(self.type_name())
    }
}
