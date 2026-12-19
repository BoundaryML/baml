macro_rules! test_deserializer {
    ($name:ident, $raw_string:expr, $target_ty:expr, $db:expr, $($json:tt)+) => {
        #[test]
        fn $name() {
            let target_ty: $crate::sap_model::Ty<'_, &str> = $target_ty;
            let db: $crate::sap_model::TypeRefDb<'_, &str> = $db;
            let parsed = $crate::jsonish::parse($raw_string, ::core::default::Default::default(), true)
                .expect("jsonish::parse failed");
            let ctx = $crate::deserializer::coercer::ParsingContext::new(&db);

            let target_ty = db.resolve(&target_ty).unwrap();
            let result = $crate::sap_model::TyResolvedRef::coerce(&ctx, target_ty, &parsed);
            assert!(result.is_ok(), "Failed to parse: {:?}", result);
            let value = result.unwrap();
            assert!(value.is_some(), "Coercion returned None (no partial parse yet)");
            let value = value.unwrap();
            let json_value = ::serde_json::to_value(&value).unwrap();
            let expected = ::serde_json::json!($($json)+);
            assert_eq!(json_value, expected);
        }
    };
}

macro_rules! test_failing_deserializer {
    ($name:ident, $raw_string:expr, $target_ty:expr, $db:expr) => {
        #[test]
        fn $name() {
            let target_ty: $crate::sap_model::Ty<'_, &str> = $target_ty;
            let db: $crate::sap_model::TypeRefDb<'_, &str> = $db;
            let parsed =
                $crate::jsonish::parse($raw_string, ::core::default::Default::default(), true)
                    .expect("jsonish::parse failed");
            let ctx = $crate::deserializer::coercer::ParsingContext::new(&db);

            let target_ty = db.resolve(&target_ty).unwrap();
            let result = $crate::sap_model::TyResolvedRef::coerce(&ctx, target_ty, &parsed);
            match result {
                Ok(Some(v)) => {
                    let json = ::serde_json::to_value(&v).unwrap();
                    panic!("Parsing should have failed, got: {json}");
                }
                Ok(None) => {
                    panic!("Parsing should have failed, got: None");
                }
                Err(_) => {
                }
            }
        }
    };
}

macro_rules! test_partial_deserializer {
    ($name:ident, $raw_string:expr, $target_ty:expr, $db:expr, $($json:tt)+) => {
        #[test]
        fn $name() {
            let target_ty: $crate::sap_model::Ty<'_, &str> = $target_ty;
            let db: $crate::sap_model::TypeRefDb<'_, &str> = $db;
            let parsed = $crate::jsonish::parse($raw_string, ::core::default::Default::default(), false)
                .expect("jsonish::parse failed");
            let ctx = $crate::deserializer::coercer::ParsingContext::new(&db);

            let target_ty = db.resolve(&target_ty).unwrap();
            let result = $crate::sap_model::TyResolvedRef::coerce(&ctx, target_ty, &parsed);
            assert!(result.is_ok(), "Failed to parse: {:?}", result);
            let value = result.unwrap();
            assert!(value.is_some(), "Coercion returned None (no partial parse yet)");
            let value = value.unwrap();
            let json_value = ::serde_json::to_value(&value).unwrap();
            let expected = ::serde_json::json!($($json)+);
            assert_eq!(json_value, expected);
        }
    };
}

macro_rules! test_partial_none_deserializer {
    ($name:ident, $raw_string:expr, $target_ty:expr, $db:expr) => {
        #[test]
        fn $name() {
            let target_ty: $crate::sap_model::Ty<'_, &str> = $target_ty;
            let db: $crate::sap_model::TypeRefDb<'_, &str> = $db;

            let parsed =
                $crate::jsonish::parse($raw_string, ::core::default::Default::default(), false)
                    .expect("jsonish::parse failed");
            let ctx = $crate::deserializer::coercer::ParsingContext::new(&db);

            let target_ty = db.resolve(&target_ty).unwrap();
            let result = $crate::sap_model::TyResolvedRef::coerce(&ctx, target_ty, &parsed);
            match result {
                Ok(Some(v)) => {
                    let json = ::serde_json::to_value(&v).unwrap();
                    panic!("Parsing should have returned None, got: {json}");
                }
                Ok(None) => {
                }
                Err(err) => {
                    panic!("Parsing should have failed, got: {err:#?}");
                }
            }
        }
    };
}

#[allow(unused_macros)]
macro_rules! test_partial_failing_deserializer {
    ($name:ident, $raw_string:expr, $target_ty:expr, $db:expr) => {
        #[test]
        fn $name() {
            let target_ty: $crate::sap_model::Ty<'_, &str> = $target_ty;
            let db: $crate::sap_model::TypeRefDb<'_, &str> = $db;

            let parsed =
                $crate::jsonish::parse($raw_string, ::core::default::Default::default(), false)
                    .expect("jsonish::parse failed");
            let ctx = $crate::deserializer::coercer::ParsingContext::new(&db);

            let target_ty = db.resolve(&target_ty).unwrap();
            let result = $crate::sap_model::TyResolvedRef::coerce(&ctx, target_ty, &parsed);
            match result {
                Ok(Some(v)) => {
                    let json = ::serde_json::to_value(&v).unwrap();
                    panic!("Parsing should have failed, got: {json}");
                }
                Ok(None) => {
                    panic!("Parsing should have failed, got: None");
                }
                Err(_) => {
                }
            }
        }
    };
}
