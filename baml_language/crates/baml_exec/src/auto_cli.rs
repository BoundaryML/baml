use anyhow::{Context, Result};
use bex_engine::{BexExternalValue, RuntimeTy};

pub fn is_auto_cli_primitive(ty: &RuntimeTy) -> bool {
    match ty {
        RuntimeTy::String
        | RuntimeTy::Int
        | RuntimeTy::Float
        | RuntimeTy::Bool
        | RuntimeTy::Null
        | RuntimeTy::Enum(..) => true,
        RuntimeTy::Union(..) if ty.is_nullable_union() => is_auto_cli_primitive(&ty.strip_null()),
        _ => false,
    }
}

pub fn parse_cli_value(raw: &str, ty: &RuntimeTy) -> Result<BexExternalValue> {
    match ty {
        RuntimeTy::String => Ok(BexExternalValue::String(raw.into())),

        RuntimeTy::Int => {
            let v: i64 = raw
                .parse()
                .with_context(|| format!("expected integer, got `{raw}`"))?;
            Ok(BexExternalValue::Int(v))
        }

        RuntimeTy::Float => {
            let v: f64 = raw
                .parse()
                .with_context(|| format!("expected float, got `{raw}`"))?;
            Ok(BexExternalValue::Float(v))
        }

        RuntimeTy::Bool => match raw {
            "true" => Ok(BexExternalValue::Bool(true)),
            "false" => Ok(BexExternalValue::Bool(false)),
            _ => anyhow::bail!("expected `true` or `false`, got `{raw}`"),
        },

        RuntimeTy::Null => {
            if raw == "null" {
                Ok(BexExternalValue::Null)
            } else {
                anyhow::bail!("expected `null`, got `{raw}`")
            }
        }

        RuntimeTy::Union(..) if ty.is_nullable_union() => {
            if raw == "null" {
                Ok(BexExternalValue::Null)
            } else {
                parse_cli_value(raw, &ty.strip_null())
            }
        }

        RuntimeTy::Enum(type_name) => Ok(BexExternalValue::Variant {
            enum_name: type_name.display_name().to_string(),
            variant_name: raw.to_string(),
        }),

        _ => anyhow::bail!(
            "type `{ty}` can't be passed through auto-CLI; \
             deliver it via `--json-args '{{ \"<param>\": ... }}'` \
             (or `--json-args @file` / `--json-args -` for stdin)"
        ),
    }
}

#[cfg(test)]
mod tests {
    use baml_type::TypeName;

    use super::*;

    fn ty_string() -> RuntimeTy {
        RuntimeTy::String
    }
    fn ty_int() -> RuntimeTy {
        RuntimeTy::Int
    }
    fn ty_bool() -> RuntimeTy {
        RuntimeTy::Bool
    }
    fn ty_float() -> RuntimeTy {
        RuntimeTy::Float
    }
    fn ty_null() -> RuntimeTy {
        RuntimeTy::Null
    }
    fn ty_optional(inner: RuntimeTy) -> RuntimeTy {
        RuntimeTy::optional(inner)
    }
    fn ty_enum(name: &str) -> RuntimeTy {
        RuntimeTy::Enum(TypeName::local(name.into()))
    }
    fn ty_list(elem: RuntimeTy) -> RuntimeTy {
        RuntimeTy::List(Box::new(elem))
    }
    fn ty_class(name: &str) -> RuntimeTy {
        RuntimeTy::Class(TypeName::local(name.into()), Box::new([]))
    }

    fn assert_string(raw: &BexExternalValue, expected: &str) {
        match raw {
            BexExternalValue::String(s) => assert_eq!(s, expected),
            other => panic!("expected String, got {other:?}"),
        }
    }

    #[test]
    fn parse_cli_value_string_is_primitive() {
        assert_string(&parse_cli_value("hello", &ty_string()).unwrap(), "hello");
    }

    #[test]
    fn parse_cli_value_int_parses_signed() {
        let raw = parse_cli_value("-42", &ty_int()).unwrap();
        match raw {
            BexExternalValue::Int(v) => assert_eq!(v, -42),
            other => panic!("got {other:?}"),
        }
    }

    #[test]
    fn parse_cli_value_int_rejects_non_integer() {
        assert!(parse_cli_value("3.14", &ty_int()).is_err());
        assert!(parse_cli_value("abc", &ty_int()).is_err());
    }

    #[test]
    fn parse_cli_value_float_parses() {
        let raw = parse_cli_value("2.5", &ty_float()).unwrap();
        match raw {
            BexExternalValue::Float(v) => {
                assert!((v - 2.5).abs() < 1e-9);
            }
            other => panic!("got {other:?}"),
        }
    }

    #[test]
    fn parse_cli_value_bool_requires_true_or_false() {
        assert!(matches!(
            parse_cli_value("true", &ty_bool()).unwrap(),
            BexExternalValue::Bool(true)
        ));
        assert!(matches!(
            parse_cli_value("false", &ty_bool()).unwrap(),
            BexExternalValue::Bool(false)
        ));
        assert!(parse_cli_value("yes", &ty_bool()).is_err());
        assert!(parse_cli_value("1", &ty_bool()).is_err());
    }

    #[test]
    fn parse_cli_value_null_accepts_literal_null_only() {
        assert!(matches!(
            parse_cli_value("null", &ty_null()).unwrap(),
            BexExternalValue::Null
        ));
        assert!(parse_cli_value("None", &ty_null()).is_err());
    }

    #[test]
    fn parse_cli_value_optional_null_is_null() {
        let raw = parse_cli_value("null", &ty_optional(ty_int())).unwrap();
        assert!(matches!(raw, BexExternalValue::Null));
    }

    #[test]
    fn parse_cli_value_optional_unwraps_inner() {
        let raw = parse_cli_value("7", &ty_optional(ty_int())).unwrap();
        assert!(matches!(raw, BexExternalValue::Int(7)));
    }

    #[test]
    fn parse_cli_value_enum_constructs_variant_verbatim() {
        let raw = parse_cli_value("Concise", &ty_enum("Style")).unwrap();
        match raw {
            BexExternalValue::Variant {
                enum_name,
                variant_name,
            } => {
                assert_eq!(enum_name, "Style");
                assert_eq!(variant_name, "Concise");
            }
            other => panic!("got {other:?}"),
        }
    }

    #[test]
    fn parse_cli_value_list_rejected_with_json_args_hint() {
        let err = parse_cli_value("[1, 2, 3]", &ty_list(ty_int())).unwrap_err();
        let msg = format!("{err}");
        assert!(
            msg.contains("can't be passed through auto-CLI"),
            "got: {msg}"
        );
        assert!(msg.contains("--json-args"), "got: {msg}");
    }

    #[test]
    fn parse_cli_value_class_rejected_with_json_args_hint() {
        let err = parse_cli_value(r#"{"x": 1}"#, &ty_class("Foo")).unwrap_err();
        let msg = format!("{err}");
        assert!(
            msg.contains("can't be passed through auto-CLI"),
            "got: {msg}"
        );
        assert!(msg.contains("--json-args"), "got: {msg}");
    }

    #[test]
    fn parse_cli_value_media_rejected_with_json_args_hint() {
        let ty = RuntimeTy::Class(TypeName::from_dotted_path("baml.media.Image"), Box::new([]));
        let err = parse_cli_value("/tmp/cat.png", &ty).unwrap_err();
        let msg = format!("{err}");
        assert!(
            msg.contains("can't be passed through auto-CLI"),
            "got: {msg}"
        );
        assert!(msg.contains("--json-args"), "got: {msg}");
    }

    #[test]
    fn parse_cli_value_engine_internal_type_rejected() {
        let ty = RuntimeTy::Function {
            params: Box::new([]),
            ret: Box::new(RuntimeTy::Int),
            throws: Box::new(RuntimeTy::Never),
        };
        let err = parse_cli_value("anything", &ty).unwrap_err();
        let msg = format!("{err}");
        assert!(
            msg.contains("can't be passed through auto-CLI"),
            "got: {msg}"
        );
    }

    #[test]
    fn is_auto_cli_primitive_recognizes_scalars() {
        assert!(is_auto_cli_primitive(&ty_string()));
        assert!(is_auto_cli_primitive(&ty_int()));
        assert!(is_auto_cli_primitive(&ty_float()));
        assert!(is_auto_cli_primitive(&ty_bool()));
        assert!(is_auto_cli_primitive(&ty_null()));
        assert!(is_auto_cli_primitive(&ty_enum("Color")));
    }

    #[test]
    fn is_auto_cli_primitive_rejects_structural() {
        assert!(!is_auto_cli_primitive(&ty_class("User")));
        assert!(!is_auto_cli_primitive(&ty_list(ty_int())));
    }

    #[test]
    fn is_auto_cli_primitive_unwraps_optional() {
        assert!(is_auto_cli_primitive(&ty_optional(ty_string())));
        assert!(!is_auto_cli_primitive(&ty_optional(ty_class("User"))));
    }
}
