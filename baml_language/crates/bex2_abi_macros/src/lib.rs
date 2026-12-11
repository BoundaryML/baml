//! The attribute behind the list of runtime functions in
//! `bex2_abi::runtime_functions`.

use proc_macro::TokenStream;
use proc_macro2::{Punct, Spacing, TokenStream as TokenStream2};
use quote::{ToTokens, format_ident, quote};
use syn::{
    Attribute, Error, FnArg, ForeignItem, ForeignItemFn, Ident, ItemForeignMod, Pat, Result,
    ReturnType, Token, Type, ext::IdentExt, parenthesized, parse_macro_input,
    punctuated::Punctuated, spanned::Spanned,
};

/// Turns a block of C function declarations into the tables of the runtime
/// functions compiled code calls. The block itself declares nothing.
///
/// Every function says what a call can do to the calling task, with one of:
///
/// - `#[anchored]`
/// - `#[never_safepoint]`
/// - `#[suspends]`, or `#[suspends(resumes_with(A, B))]` when the task is
///   resumed with values. The declaration returns nothing, as the Rust
///   function does.
///
/// `#[declared_if(condition)]` makes the backend declare a function only when
/// that field of `RuntimeConditions` is set.
///
/// A function `baml_rt_name` becomes the field `name` of both tables. The
/// functions are taken in the order of their names, whatever order they are
/// declared in, so moving a declaration changes nothing.
#[proc_macro_attribute]
pub fn runtime_functions(arguments: TokenStream, item: TokenStream) -> TokenStream {
    if !arguments.is_empty() {
        return Error::new(
            TokenStream2::from(arguments).span(),
            "`runtime_functions` takes no arguments",
        )
        .to_compile_error()
        .into();
    }
    let block = parse_macro_input!(item as ItemForeignMod);
    RuntimeFunction::parse_block(block)
        .map(|functions| expand(&functions))
        .unwrap_or_else(Error::into_compile_error)
        .into()
}

/// One declaration of the block.
struct RuntimeFunction {
    docs: Vec<Attribute>,
    /// What both tables call it.
    field: Ident,
    /// The symbol.
    name: Ident,
    parameters: Vec<Parameter>,
    call: Call,
    /// The field of `RuntimeConditions` that decides whether the backend
    /// declares it.
    condition: Option<Ident>,
}

struct Parameter {
    name: Ident,
    ty: Type,
}

/// What a call can do to the calling task, and what compiled code receives
/// from it.
enum Call {
    Anchored { returns: Option<Type> },
    NeverSafepoint { returns: Option<Type> },
    Suspends { resumes_with: Vec<Type> },
}

/// The attribute that says what a call can do, before the declaration's
/// return type is known.
enum ClassAttribute {
    Anchored,
    NeverSafepoint,
    Suspends { resumes_with: Vec<Type> },
}

const SYMBOL_PREFIX: &str = "baml_rt_";

impl RuntimeFunction {
    fn parse_block(block: ItemForeignMod) -> Result<Vec<Self>> {
        if block.unsafety.is_none() || block.abi.name.as_ref().is_none_or(|abi| abi.value() != "C")
        {
            return Err(Error::new(
                block.abi.span(),
                "the runtime functions are declared in an `unsafe extern \"C\"` block",
            ));
        }
        if let Some(attribute) = block.attrs.first() {
            return Err(Error::new(
                attribute.span(),
                "an attribute on the block would be dropped",
            ));
        }
        let mut functions = block
            .items
            .into_iter()
            .map(|item| match item {
                ForeignItem::Fn(function) => Self::parse(function),
                other => Err(Error::new(other.span(), "only functions are declared here")),
            })
            .collect::<Result<Vec<_>>>()?;
        // A function's number is its place in this order.
        functions.sort_by_cached_key(|function| function.name.to_string());
        match functions
            .windows(2)
            .find(|pair| pair[0].name == pair[1].name)
        {
            Some(pair) => Err(Error::new(
                pair[1].name.span(),
                "this runtime function is declared twice",
            )),
            None => Ok(functions),
        }
    }

    fn parse(function: ForeignItemFn) -> Result<Self> {
        let signature = function.sig;
        if let Some(variadic) = &signature.variadic {
            return Err(Error::new(
                variadic.span(),
                "a runtime function takes a fixed number of arguments",
            ));
        }
        if !signature.generics.params.is_empty() {
            return Err(Error::new(
                signature.generics.span(),
                "a runtime function is not generic",
            ));
        }

        let mut docs = Vec::new();
        let mut class = None;
        let mut condition = None;
        for attribute in function.attrs {
            if attribute.path().is_ident("doc") {
                docs.push(attribute);
            } else if attribute.path().is_ident("declared_if") {
                if condition
                    .replace(attribute.parse_args::<Ident>()?)
                    .is_some()
                {
                    return Err(Error::new(attribute.span(), "more than one `declared_if`"));
                }
            } else {
                let parsed = ClassAttribute::parse(&attribute)?;
                if class.replace(parsed).is_some() {
                    return Err(Error::new(
                        attribute.span(),
                        "a runtime function has one of `anchored`, `never_safepoint` and `suspends`",
                    ));
                }
            }
        }
        let class = class.ok_or_else(|| {
            Error::new(
                signature.ident.span(),
                "say what a call can do: `#[anchored]`, `#[never_safepoint]` or `#[suspends]`",
            )
        })?;

        let returns = match signature.output {
            ReturnType::Default => None,
            ReturnType::Type(_, ty) => Some(*ty),
        };
        let call = match (class, returns) {
            (ClassAttribute::Anchored, returns) => Call::Anchored { returns },
            (ClassAttribute::NeverSafepoint, returns) => Call::NeverSafepoint { returns },
            (ClassAttribute::Suspends { resumes_with }, None) => Call::Suspends { resumes_with },
            (ClassAttribute::Suspends { .. }, Some(returns)) => {
                return Err(Error::new(
                    returns.span(),
                    "a function that suspends returns nothing as a Rust function: \
                     say what the task is resumed with in `#[suspends(resumes_with(..))]`",
                ));
            }
        };

        let parameters = signature
            .inputs
            .into_iter()
            .map(|argument| match argument {
                FnArg::Typed(argument) => match *argument.pat {
                    Pat::Ident(pattern) => Ok(Parameter {
                        name: pattern.ident,
                        ty: *argument.ty,
                    }),
                    other => Err(Error::new(other.span(), "name the argument")),
                },
                FnArg::Receiver(receiver) => Err(Error::new(
                    receiver.span(),
                    "a runtime function has no receiver",
                )),
            })
            .collect::<Result<_>>()?;

        Ok(Self {
            docs,
            field: field_of(&signature.ident)?,
            name: signature.ident,
            parameters,
            call,
            condition,
        })
    }
}

impl RuntimeFunction {
    /// How the declaration spells its types, with no spaces: what a change
    /// to the declaration changes, whatever the formatting.
    fn signature(&self) -> String {
        let spelled = |ty: &Type| {
            let mut spelling = ty.to_token_stream().to_string();
            spelling.retain(|character| !character.is_whitespace());
            spelling
        };
        let list = |types: &mut dyn Iterator<Item = &Type>| {
            types.map(spelled).collect::<Vec<_>>().join(",")
        };
        format!(
            "({})->({})",
            list(&mut self.parameters.iter().map(|parameter| &parameter.ty)),
            list(&mut self.call.received().into_iter()),
        )
    }

    /// What `RuntimeFunctionId` calls it: the field's name in the case of
    /// a variant.
    fn variant(&self) -> Ident {
        let field = self.field.unraw().to_string();
        let name: String = field
            .split('_')
            .flat_map(|word| {
                let mut letters = word.chars();
                let first = letters.next().map(|first| first.to_ascii_uppercase());
                first.into_iter().chain(letters)
            })
            .collect();
        Ident::new(&name, self.field.span())
    }
}

impl ClassAttribute {
    fn parse(attribute: &Attribute) -> Result<Self> {
        let path = attribute.path();
        if path.is_ident("anchored") {
            attribute.meta.require_path_only()?;
            Ok(Self::Anchored)
        } else if path.is_ident("never_safepoint") {
            attribute.meta.require_path_only()?;
            Ok(Self::NeverSafepoint)
        } else if path.is_ident("suspends") {
            let mut resumes_with = Vec::new();
            if attribute.meta.require_path_only().is_err() {
                attribute.parse_nested_meta(|meta| {
                    if !meta.path.is_ident("resumes_with") {
                        return Err(meta.error("expected `resumes_with(..)`"));
                    }
                    let types;
                    parenthesized!(types in meta.input);
                    resumes_with.extend(Punctuated::<Type, Token![,]>::parse_terminated(&types)?);
                    Ok(())
                })?;
            }
            Ok(Self::Suspends { resumes_with })
        } else {
            Err(Error::new(
                attribute.span(),
                "expected `anchored`, `never_safepoint`, `suspends` or `declared_if`",
            ))
        }
    }
}

impl Call {
    /// The variant of `RuntimeFunctionClass`.
    fn class(&self) -> Ident {
        match self {
            Self::Anchored { .. } => format_ident!("Anchored"),
            Self::NeverSafepoint { .. } => format_ident!("NeverSafepoint"),
            Self::Suspends { .. } => format_ident!("Suspends"),
        }
    }

    /// What the Rust function returns.
    fn returns(&self) -> Option<&Type> {
        match self {
            Self::Anchored { returns } | Self::NeverSafepoint { returns } => returns.as_ref(),
            Self::Suspends { .. } => None,
        }
    }

    /// What compiled code receives from a call.
    fn received(&self) -> Vec<&Type> {
        match self {
            Self::Anchored { returns } | Self::NeverSafepoint { returns } => {
                returns.iter().collect()
            }
            Self::Suspends { resumes_with } => resumes_with.iter().collect(),
        }
    }
}

/// `name` of the symbol `baml_rt_name`, as a raw identifier if `name` is a
/// keyword.
fn field_of(symbol: &Ident) -> Result<Ident> {
    let symbol_name = symbol.to_string();
    let name = symbol_name.strip_prefix(SYMBOL_PREFIX).ok_or_else(|| {
        Error::new(
            symbol.span(),
            format!("a runtime function is named `{SYMBOL_PREFIX}*`"),
        )
    })?;
    if syn::parse_str::<Ident>(name).is_ok() {
        return Ok(Ident::new(name, symbol.span()));
    }
    // A keyword, if it can be written raw. `self` and its like cannot, and
    // neither can what is no identifier at all.
    syn::parse_str::<Ident>(&format!("r#{name}"))
        .map(|_| Ident::new_raw(name, symbol.span()))
        .map_err(|_| {
            Error::new(
                symbol.span(),
                format!("`{name}` cannot be the name of a field"),
            )
        })
}

fn expand(functions: &[RuntimeFunction]) -> TokenStream2 {
    let table_fields = functions.iter().map(|function| {
        let RuntimeFunction { docs, field, .. } = function;
        match &function.condition {
            None => quote! { #(#docs)* pub #field: T },
            Some(_) => quote! { #(#docs)* pub #field: Option<T> },
        }
    });
    let field_names = functions.iter().map(|function| function.field.to_string());
    let descriptors = functions.iter().map(|function| {
        let name = function.name.to_string();
        let signature = function.signature();
        let parameters = function.parameters.iter().map(|parameter| &parameter.ty);
        let received = function.call.received();
        let class = function.call.class();
        quote! {
            RuntimeFunction {
                name: #name,
                signature: #signature,
                parameters: &[#(AbiValue::of::<#parameters>()),*],
                returns: &[#(AbiValue::of::<#received>()),*],
                class: RuntimeFunctionClass::#class,
            }
        }
    });
    let declarations = functions.iter().enumerate().map(|(index, function)| {
        let field = &function.field;
        let declared = quote! { declare(&RuntimeFunction::ALL[#index])? };
        match &function.condition {
            None => quote! { #field: #declared },
            Some(condition) => quote! {
                #field: if conditions.#condition { Some(#declared) } else { None }
            },
        }
    });
    let declared = functions.iter().map(|function| {
        let field = &function.field;
        match &function.condition {
            None => quote! { Some(&self.#field) },
            Some(_) => quote! { self.#field.as_ref() },
        }
    });
    let pointer_fields = functions.iter().map(|function| {
        let RuntimeFunction { docs, field, .. } = function;
        let parameters = function.parameters.iter().map(|Parameter { name, ty }| {
            quote! { #name: #ty }
        });
        let returns = function.call.returns().map(|ty| quote! { -> #ty });
        quote! { #(#docs)* pub #field: unsafe extern "C" fn(#(#parameters),*) #returns }
    });
    let pointers = functions.iter().map(|function| {
        let RuntimeFunction { field, name, .. } = function;
        quote! { #field: #name }
    });
    let variants: Vec<_> = functions.iter().map(RuntimeFunction::variant).collect();
    let id_variants = functions.iter().zip(&variants).map(|(function, variant)| {
        let docs = &function.docs;
        quote! { #(#docs)* #variant }
    });
    let addresses = functions.iter().zip(&variants).map(|(function, variant)| {
        let field = &function.field;
        quote! { RuntimeFunctionId::#variant => self.#field as usize }
    });
    let dollar = Punct::new('$', Spacing::Alone);

    quote! {
        impl RuntimeFunction {
            /// Every runtime function compiled code calls, in the order of
            /// their names, which is the order of [`RuntimeFunctionId`].
            pub const ALL: &'static [RuntimeFunction] = &[#(#descriptors),*];
        }

        /// One of the runtime's own functions that compiled code calls. In
        /// the order of the functions' names, whatever order they are
        /// declared in.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        #[repr(u16)]
        pub enum RuntimeFunctionId {
            #(#id_variants,)*
        }

        impl RuntimeFunctionId {
            /// Every id, in order.
            pub const ALL: &'static [Self] = &[#(Self::#variants),*];
        }

        /// One `T` for each runtime function compiled code calls. A
        /// conditional function has one only if it was declared.
        #[derive(Debug, Clone)]
        pub struct RuntimeFunctions<T> {
            #(#table_fields,)*
        }

        impl<T> RuntimeFunctions<T> {
            /// Every field's name, in the order of [`RuntimeFunction::ALL`].
            pub const FIELD_NAMES: &'static [&'static str] = &[#(#field_names),*];

            /// Calls `declare` for each function whose condition holds, in
            /// the order of [`RuntimeFunction::ALL`].
            pub fn declare<E>(
                conditions: RuntimeConditions,
                mut declare: impl FnMut(&'static RuntimeFunction) -> Result<T, E>,
            ) -> Result<Self, E> {
                Ok(Self {
                    #(#declarations,)*
                })
            }

            /// What was declared, in the order of [`RuntimeFunction::ALL`].
            pub fn iter(&self) -> impl Iterator<Item = &T> {
                [#(#declared),*].into_iter().flatten()
            }
        }

        /// The runtime's function for each declaration, typed as declared.
        /// The runtime makes one with
        /// `bex2_abi::runtime_function_pointers!()`.
        #[derive(Clone, Copy)]
        pub struct RuntimeFunctionPointers {
            #(#pointer_fields,)*
        }

        impl RuntimeFunctionPointers {
            /// Where the function `id` is.
            pub fn address(&self, id: RuntimeFunctionId) -> usize {
                match id {
                    #(#addresses,)*
                }
            }
        }

        /// A `RuntimeFunctionPointers` of the functions declared, which
        /// have to be in scope where this is used. It compiles only if each
        /// has the signature declared.
        #[macro_export]
        macro_rules! runtime_function_pointers {
            () => {
                #dollar crate::runtime_functions::RuntimeFunctionPointers {
                    #(#pointers,)*
                }
            };
        }
    }
}
