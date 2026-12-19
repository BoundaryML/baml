#include "baml_bridge/cffi/v1/baml_type.pb.h"

#include <algorithm>
#include <type_traits>
#include "google/protobuf/io/coded_stream.h"
#include "google/protobuf/generated_message_tctable_impl.h"
#include "google/protobuf/extension_set.h"
#include "google/protobuf/generated_message_util.h"
#include "google/protobuf/wire_format_lite.h"
#include "google/protobuf/io/zero_copy_stream_impl_lite.h"

#include "google/protobuf/port_def.inc"
PROTOBUF_PRAGMA_INIT_SEG
namespace _pb = ::google::protobuf;
namespace _pbi = ::google::protobuf::internal;
namespace _fl = ::google::protobuf::internal::field_layout;
namespace baml_bridge {
namespace cffi {
namespace v1 {

inline constexpr BamlTyUnknown::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : _cached_size_{0} {}

template <typename>
PROTOBUF_CONSTEXPR BamlTyUnknown::BamlTyUnknown(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlTyUnknown_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlTyUnknownDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlTyUnknownDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlTyUnknownDefaultTypeInternal() {}
  union {
    BamlTyUnknown _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlTyUnknownDefaultTypeInternal _BamlTyUnknown_default_instance_;

inline constexpr BamlTyTypeVar::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : _cached_size_{0},
        name_(
            &::google::protobuf::internal::fixed_address_empty_string,
            ::_pbi::ConstantInitialized()),
        index_{0u} {}

template <typename>
PROTOBUF_CONSTEXPR BamlTyTypeVar::BamlTyTypeVar(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlTyTypeVar_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlTyTypeVarDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlTyTypeVarDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlTyTypeVarDefaultTypeInternal() {}
  union {
    BamlTyTypeVar _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlTyTypeVarDefaultTypeInternal _BamlTyTypeVar_default_instance_;

inline constexpr BamlTyResource::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : _cached_size_{0} {}

template <typename>
PROTOBUF_CONSTEXPR BamlTyResource::BamlTyResource(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlTyResource_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlTyResourceDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlTyResourceDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlTyResourceDefaultTypeInternal() {}
  union {
    BamlTyResource _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlTyResourceDefaultTypeInternal _BamlTyResource_default_instance_;

inline constexpr BamlTyPromptAst::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : _cached_size_{0} {}

template <typename>
PROTOBUF_CONSTEXPR BamlTyPromptAst::BamlTyPromptAst(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlTyPromptAst_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlTyPromptAstDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlTyPromptAstDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlTyPromptAstDefaultTypeInternal() {}
  union {
    BamlTyPromptAst _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlTyPromptAstDefaultTypeInternal _BamlTyPromptAst_default_instance_;

inline constexpr BamlTyPrimitive::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : _cached_size_{0},
        kind_{static_cast< ::baml_bridge::cffi::v1::BamlTyPrimitiveKind >(0)} {}

template <typename>
PROTOBUF_CONSTEXPR BamlTyPrimitive::BamlTyPrimitive(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlTyPrimitive_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlTyPrimitiveDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlTyPrimitiveDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlTyPrimitiveDefaultTypeInternal() {}
  union {
    BamlTyPrimitive _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlTyPrimitiveDefaultTypeInternal _BamlTyPrimitive_default_instance_;

inline constexpr BamlTyNever::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : _cached_size_{0} {}

template <typename>
PROTOBUF_CONSTEXPR BamlTyNever::BamlTyNever(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlTyNever_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlTyNeverDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlTyNeverDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlTyNeverDefaultTypeInternal() {}
  union {
    BamlTyNever _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlTyNeverDefaultTypeInternal _BamlTyNever_default_instance_;

inline constexpr BamlTyMetaType::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : _cached_size_{0} {}

template <typename>
PROTOBUF_CONSTEXPR BamlTyMetaType::BamlTyMetaType(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlTyMetaType_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlTyMetaTypeDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlTyMetaTypeDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlTyMetaTypeDefaultTypeInternal() {}
  union {
    BamlTyMetaType _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlTyMetaTypeDefaultTypeInternal _BamlTyMetaType_default_instance_;

inline constexpr BamlTyMedia::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : _cached_size_{0},
        kind_{static_cast< ::baml_bridge::cffi::v1::BamlTyMediaKind >(0)} {}

template <typename>
PROTOBUF_CONSTEXPR BamlTyMedia::BamlTyMedia(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlTyMedia_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlTyMediaDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlTyMediaDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlTyMediaDefaultTypeInternal() {}
  union {
    BamlTyMedia _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlTyMediaDefaultTypeInternal _BamlTyMedia_default_instance_;

inline constexpr BamlTyLiteral::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : literal_{},
        _cached_size_{0},
        _oneof_case_{} {}

template <typename>
PROTOBUF_CONSTEXPR BamlTyLiteral::BamlTyLiteral(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlTyLiteral_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlTyLiteralDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlTyLiteralDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlTyLiteralDefaultTypeInternal() {}
  union {
    BamlTyLiteral _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlTyLiteralDefaultTypeInternal _BamlTyLiteral_default_instance_;

inline constexpr BamlTyEnumVariant::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : _cached_size_{0},
        variant_(
            &::google::protobuf::internal::fixed_address_empty_string,
            ::_pbi::ConstantInitialized()),
        head_{},
        _oneof_case_{} {}

template <typename>
PROTOBUF_CONSTEXPR BamlTyEnumVariant::BamlTyEnumVariant(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlTyEnumVariant_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlTyEnumVariantDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlTyEnumVariantDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlTyEnumVariantDefaultTypeInternal() {}
  union {
    BamlTyEnumVariant _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlTyEnumVariantDefaultTypeInternal _BamlTyEnumVariant_default_instance_;

inline constexpr BamlTyEnum::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : head_{},
        _cached_size_{0},
        _oneof_case_{} {}

template <typename>
PROTOBUF_CONSTEXPR BamlTyEnum::BamlTyEnum(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlTyEnum_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlTyEnumDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlTyEnumDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlTyEnumDefaultTypeInternal() {}
  union {
    BamlTyEnum _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlTyEnumDefaultTypeInternal _BamlTyEnum_default_instance_;

inline constexpr BamlTy::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : ty_{},
        _cached_size_{0},
        _oneof_case_{} {}

template <typename>
PROTOBUF_CONSTEXPR BamlTy::BamlTy(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlTy_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlTyDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlTyDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlTyDefaultTypeInternal() {}
  union {
    BamlTy _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlTyDefaultTypeInternal _BamlTy_default_instance_;

inline constexpr BamlTyAssociatedBinding::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : _cached_size_{0},
        name_(
            &::google::protobuf::internal::fixed_address_empty_string,
            ::_pbi::ConstantInitialized()),
        ty_{nullptr} {}

template <typename>
PROTOBUF_CONSTEXPR BamlTyAssociatedBinding::BamlTyAssociatedBinding(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlTyAssociatedBinding_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlTyAssociatedBindingDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlTyAssociatedBindingDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlTyAssociatedBindingDefaultTypeInternal() {}
  union {
    BamlTyAssociatedBinding _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlTyAssociatedBindingDefaultTypeInternal _BamlTyAssociatedBinding_default_instance_;

inline constexpr BamlTyAssociatedTypeProjection::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : _cached_size_{0},
        member_(
            &::google::protobuf::internal::fixed_address_empty_string,
            ::_pbi::ConstantInitialized()),
        base_{nullptr},
        interface_{nullptr} {}

template <typename>
PROTOBUF_CONSTEXPR BamlTyAssociatedTypeProjection::BamlTyAssociatedTypeProjection(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlTyAssociatedTypeProjection_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlTyAssociatedTypeProjectionDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlTyAssociatedTypeProjectionDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlTyAssociatedTypeProjectionDefaultTypeInternal() {}
  union {
    BamlTyAssociatedTypeProjection _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlTyAssociatedTypeProjectionDefaultTypeInternal _BamlTyAssociatedTypeProjection_default_instance_;

inline constexpr BamlTyClass::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : type_args_{},
        head_{},
        _cached_size_{0},
        _oneof_case_{} {}

template <typename>
PROTOBUF_CONSTEXPR BamlTyClass::BamlTyClass(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlTyClass_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlTyClassDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlTyClassDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlTyClassDefaultTypeInternal() {}
  union {
    BamlTyClass _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlTyClassDefaultTypeInternal _BamlTyClass_default_instance_;

inline constexpr BamlTyFunction::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : _cached_size_{0},
        generic_params_{},
        params_{},
        ret_{nullptr},
        throws_{nullptr} {}

template <typename>
PROTOBUF_CONSTEXPR BamlTyFunction::BamlTyFunction(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlTyFunction_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlTyFunctionDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlTyFunctionDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlTyFunctionDefaultTypeInternal() {}
  union {
    BamlTyFunction _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlTyFunctionDefaultTypeInternal _BamlTyFunction_default_instance_;

inline constexpr BamlTyFunctionParam::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : _cached_size_{0},
        name_(
            &::google::protobuf::internal::fixed_address_empty_string,
            ::_pbi::ConstantInitialized()),
        ty_{nullptr},
        mode_{static_cast< ::baml_bridge::cffi::v1::BamlTyFunctionParamMode >(0)} {}

template <typename>
PROTOBUF_CONSTEXPR BamlTyFunctionParam::BamlTyFunctionParam(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlTyFunctionParam_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlTyFunctionParamDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlTyFunctionParamDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlTyFunctionParamDefaultTypeInternal() {}
  union {
    BamlTyFunctionParam _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlTyFunctionParamDefaultTypeInternal _BamlTyFunctionParam_default_instance_;

inline constexpr BamlTyFuture::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : _cached_size_{0},
        value_{nullptr},
        error_{nullptr} {}

template <typename>
PROTOBUF_CONSTEXPR BamlTyFuture::BamlTyFuture(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlTyFuture_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlTyFutureDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlTyFutureDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlTyFutureDefaultTypeInternal() {}
  union {
    BamlTyFuture _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlTyFutureDefaultTypeInternal _BamlTyFuture_default_instance_;

inline constexpr BamlTyInterface::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : type_args_{},
        bindings_{},
        head_{},
        _cached_size_{0},
        _oneof_case_{} {}

template <typename>
PROTOBUF_CONSTEXPR BamlTyInterface::BamlTyInterface(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlTyInterface_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlTyInterfaceDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlTyInterfaceDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlTyInterfaceDefaultTypeInternal() {}
  union {
    BamlTyInterface _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlTyInterfaceDefaultTypeInternal _BamlTyInterface_default_instance_;

inline constexpr BamlTyList::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : _cached_size_{0},
        item_{nullptr} {}

template <typename>
PROTOBUF_CONSTEXPR BamlTyList::BamlTyList(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlTyList_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlTyListDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlTyListDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlTyListDefaultTypeInternal() {}
  union {
    BamlTyList _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlTyListDefaultTypeInternal _BamlTyList_default_instance_;

inline constexpr BamlTyMap::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : _cached_size_{0},
        key_{nullptr},
        value_{nullptr} {}

template <typename>
PROTOBUF_CONSTEXPR BamlTyMap::BamlTyMap(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlTyMap_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlTyMapDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlTyMapDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlTyMapDefaultTypeInternal() {}
  union {
    BamlTyMap _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlTyMapDefaultTypeInternal _BamlTyMap_default_instance_;

inline constexpr BamlTyOptional::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : _cached_size_{0},
        inner_{nullptr} {}

template <typename>
PROTOBUF_CONSTEXPR BamlTyOptional::BamlTyOptional(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlTyOptional_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlTyOptionalDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlTyOptionalDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlTyOptionalDefaultTypeInternal() {}
  union {
    BamlTyOptional _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlTyOptionalDefaultTypeInternal _BamlTyOptional_default_instance_;

inline constexpr BamlTyTuple::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : items_{},
        _cached_size_{0} {}

template <typename>
PROTOBUF_CONSTEXPR BamlTyTuple::BamlTyTuple(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlTyTuple_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlTyTupleDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlTyTupleDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlTyTupleDefaultTypeInternal() {}
  union {
    BamlTyTuple _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlTyTupleDefaultTypeInternal _BamlTyTuple_default_instance_;

inline constexpr BamlTyTypeAlias::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : type_args_{},
        head_{},
        _cached_size_{0},
        _oneof_case_{} {}

template <typename>
PROTOBUF_CONSTEXPR BamlTyTypeAlias::BamlTyTypeAlias(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlTyTypeAlias_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlTyTypeAliasDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlTyTypeAliasDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlTyTypeAliasDefaultTypeInternal() {}
  union {
    BamlTyTypeAlias _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlTyTypeAliasDefaultTypeInternal _BamlTyTypeAlias_default_instance_;

inline constexpr BamlTyUnion::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : options_{},
        _cached_size_{0} {}

template <typename>
PROTOBUF_CONSTEXPR BamlTyUnion::BamlTyUnion(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlTyUnion_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlTyUnionDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlTyUnionDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlTyUnionDefaultTypeInternal() {}
  union {
    BamlTyUnion _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlTyUnionDefaultTypeInternal _BamlTyUnion_default_instance_;
}
}
}
namespace baml_bridge {
namespace cffi {
namespace v1 {
PROTOBUF_CONSTINIT const uint32_t BamlTyPrimitiveKind_internal_data_[] = {
    524288u, 0u, };
static ::google::protobuf::internal::ExplicitlyConstructed<::std::string>
    BamlTyPrimitiveKind_strings[8] = {};

static const char BamlTyPrimitiveKind_names[] = {
    "BAML_TY_PRIMITIVE_BIGINT"
    "BAML_TY_PRIMITIVE_BOOL"
    "BAML_TY_PRIMITIVE_BYTES"
    "BAML_TY_PRIMITIVE_FLOAT"
    "BAML_TY_PRIMITIVE_INT"
    "BAML_TY_PRIMITIVE_NULL"
    "BAML_TY_PRIMITIVE_STRING"
    "BAML_TY_PRIMITIVE_UNSPECIFIED"
};

static const ::google::protobuf::internal::EnumEntry BamlTyPrimitiveKind_entries[] = {
    {{&BamlTyPrimitiveKind_names[0], 24}, 7},
    {{&BamlTyPrimitiveKind_names[24], 22}, 4},
    {{&BamlTyPrimitiveKind_names[46], 23}, 6},
    {{&BamlTyPrimitiveKind_names[69], 23}, 3},
    {{&BamlTyPrimitiveKind_names[92], 21}, 2},
    {{&BamlTyPrimitiveKind_names[113], 22}, 5},
    {{&BamlTyPrimitiveKind_names[135], 24}, 1},
    {{&BamlTyPrimitiveKind_names[159], 29}, 0},
};

static const int BamlTyPrimitiveKind_entries_by_number[] = {
    7,
    6,
    4,
    3,
    1,
    5,
    2,
    0,
};

const ::std::string& BamlTyPrimitiveKind_Name(BamlTyPrimitiveKind value) {
  static const bool kDummy = ::google::protobuf::internal::InitializeEnumStrings(
      BamlTyPrimitiveKind_entries, BamlTyPrimitiveKind_entries_by_number, 8,
      BamlTyPrimitiveKind_strings);
  (void)kDummy;

  int idx = ::google::protobuf::internal::LookUpEnumName(BamlTyPrimitiveKind_entries,
                                  BamlTyPrimitiveKind_entries_by_number,
                                  8, value);
  return idx == -1 ? ::google::protobuf::internal::GetEmptyString() : BamlTyPrimitiveKind_strings[idx].get();
}

bool BamlTyPrimitiveKind_Parse(::absl::string_view name, BamlTyPrimitiveKind* PROTOBUF_NONNULL value) {
  int int_value;
  bool success = ::google::protobuf::internal::LookUpEnumValue(
      BamlTyPrimitiveKind_entries, 8, name, &int_value);
  if (success) {
    *value = static_cast<BamlTyPrimitiveKind>(int_value);
  }
  return success;
}
PROTOBUF_CONSTINIT const uint32_t BamlTyMediaKind_internal_data_[] = {
    393216u, 0u, };
static ::google::protobuf::internal::ExplicitlyConstructed<::std::string>
    BamlTyMediaKind_strings[6] = {};

static const char BamlTyMediaKind_names[] = {
    "BAML_TY_MEDIA_KIND_AUDIO"
    "BAML_TY_MEDIA_KIND_GENERIC"
    "BAML_TY_MEDIA_KIND_IMAGE"
    "BAML_TY_MEDIA_KIND_PDF"
    "BAML_TY_MEDIA_KIND_UNSPECIFIED"
    "BAML_TY_MEDIA_KIND_VIDEO"
};

static const ::google::protobuf::internal::EnumEntry BamlTyMediaKind_entries[] = {
    {{&BamlTyMediaKind_names[0], 24}, 2},
    {{&BamlTyMediaKind_names[24], 26}, 5},
    {{&BamlTyMediaKind_names[50], 24}, 1},
    {{&BamlTyMediaKind_names[74], 22}, 4},
    {{&BamlTyMediaKind_names[96], 30}, 0},
    {{&BamlTyMediaKind_names[126], 24}, 3},
};

static const int BamlTyMediaKind_entries_by_number[] = {
    4,
    2,
    0,
    5,
    3,
    1,
};

const ::std::string& BamlTyMediaKind_Name(BamlTyMediaKind value) {
  static const bool kDummy = ::google::protobuf::internal::InitializeEnumStrings(
      BamlTyMediaKind_entries, BamlTyMediaKind_entries_by_number, 6,
      BamlTyMediaKind_strings);
  (void)kDummy;

  int idx = ::google::protobuf::internal::LookUpEnumName(BamlTyMediaKind_entries,
                                  BamlTyMediaKind_entries_by_number,
                                  6, value);
  return idx == -1 ? ::google::protobuf::internal::GetEmptyString() : BamlTyMediaKind_strings[idx].get();
}

bool BamlTyMediaKind_Parse(::absl::string_view name, BamlTyMediaKind* PROTOBUF_NONNULL value) {
  int int_value;
  bool success = ::google::protobuf::internal::LookUpEnumValue(
      BamlTyMediaKind_entries, 6, name, &int_value);
  if (success) {
    *value = static_cast<BamlTyMediaKind>(int_value);
  }
  return success;
}
PROTOBUF_CONSTINIT const uint32_t BamlTyFunctionParamMode_internal_data_[] = {
    196608u, 0u, };
static ::google::protobuf::internal::ExplicitlyConstructed<::std::string>
    BamlTyFunctionParamMode_strings[3] = {};

static const char BamlTyFunctionParamMode_names[] = {
    "BAML_TY_FUNCTION_PARAM_MODE_OPTIONAL"
    "BAML_TY_FUNCTION_PARAM_MODE_REQUIRED"
    "BAML_TY_FUNCTION_PARAM_MODE_UNSPECIFIED"
};

static const ::google::protobuf::internal::EnumEntry BamlTyFunctionParamMode_entries[] = {
    {{&BamlTyFunctionParamMode_names[0], 36}, 2},
    {{&BamlTyFunctionParamMode_names[36], 36}, 1},
    {{&BamlTyFunctionParamMode_names[72], 39}, 0},
};

static const int BamlTyFunctionParamMode_entries_by_number[] = {
    2,
    1,
    0,
};

const ::std::string& BamlTyFunctionParamMode_Name(BamlTyFunctionParamMode value) {
  static const bool kDummy = ::google::protobuf::internal::InitializeEnumStrings(
      BamlTyFunctionParamMode_entries, BamlTyFunctionParamMode_entries_by_number, 3,
      BamlTyFunctionParamMode_strings);
  (void)kDummy;

  int idx = ::google::protobuf::internal::LookUpEnumName(BamlTyFunctionParamMode_entries,
                                  BamlTyFunctionParamMode_entries_by_number,
                                  3, value);
  return idx == -1 ? ::google::protobuf::internal::GetEmptyString() : BamlTyFunctionParamMode_strings[idx].get();
}

bool BamlTyFunctionParamMode_Parse(::absl::string_view name, BamlTyFunctionParamMode* PROTOBUF_NONNULL value) {
  int int_value;
  bool success = ::google::protobuf::internal::LookUpEnumValue(
      BamlTyFunctionParamMode_entries, 3, name, &int_value);
  if (success) {
    *value = static_cast<BamlTyFunctionParamMode>(int_value);
  }
  return success;
}

class BamlTy::_Internal {
 public:
  static constexpr ::int32_t kOneofCaseOffset =
      PROTOBUF_FIELD_OFFSET(::baml_bridge::cffi::v1::BamlTy, _impl_._oneof_case_);
};

void BamlTy::set_allocated_primitive(::baml_bridge::cffi::v1::BamlTyPrimitive* PROTOBUF_NULLABLE primitive) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_ty();
  if (primitive) {
    ::google::protobuf::Arena* submessage_arena = primitive->GetArena();
    if (message_arena != submessage_arena) {
      primitive = ::google::protobuf::internal::GetOwnedMessage(message_arena, primitive, submessage_arena);
    }
    set_has_primitive();
    _impl_.ty_.primitive_ = primitive;
  }
}
void BamlTy::set_allocated_class_ty(::baml_bridge::cffi::v1::BamlTyClass* PROTOBUF_NULLABLE class_ty) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_ty();
  if (class_ty) {
    ::google::protobuf::Arena* submessage_arena = class_ty->GetArena();
    if (message_arena != submessage_arena) {
      class_ty = ::google::protobuf::internal::GetOwnedMessage(message_arena, class_ty, submessage_arena);
    }
    set_has_class_ty();
    _impl_.ty_.class_ty_ = class_ty;
  }
}
void BamlTy::set_allocated_enum_(::baml_bridge::cffi::v1::BamlTyEnum* PROTOBUF_NULLABLE enum_) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_ty();
  if (enum_) {
    ::google::protobuf::Arena* submessage_arena = enum_->GetArena();
    if (message_arena != submessage_arena) {
      enum_ = ::google::protobuf::internal::GetOwnedMessage(message_arena, enum_, submessage_arena);
    }
    set_has_enum_();
    _impl_.ty_.enum__ = enum_;
  }
}
void BamlTy::set_allocated_list(::baml_bridge::cffi::v1::BamlTyList* PROTOBUF_NULLABLE list) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_ty();
  if (list) {
    ::google::protobuf::Arena* submessage_arena = list->GetArena();
    if (message_arena != submessage_arena) {
      list = ::google::protobuf::internal::GetOwnedMessage(message_arena, list, submessage_arena);
    }
    set_has_list();
    _impl_.ty_.list_ = list;
  }
}
void BamlTy::set_allocated_map(::baml_bridge::cffi::v1::BamlTyMap* PROTOBUF_NULLABLE map) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_ty();
  if (map) {
    ::google::protobuf::Arena* submessage_arena = map->GetArena();
    if (message_arena != submessage_arena) {
      map = ::google::protobuf::internal::GetOwnedMessage(message_arena, map, submessage_arena);
    }
    set_has_map();
    _impl_.ty_.map_ = map;
  }
}
void BamlTy::set_allocated_optional(::baml_bridge::cffi::v1::BamlTyOptional* PROTOBUF_NULLABLE optional) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_ty();
  if (optional) {
    ::google::protobuf::Arena* submessage_arena = optional->GetArena();
    if (message_arena != submessage_arena) {
      optional = ::google::protobuf::internal::GetOwnedMessage(message_arena, optional, submessage_arena);
    }
    set_has_optional();
    _impl_.ty_.optional_ = optional;
  }
}
void BamlTy::set_allocated_union_(::baml_bridge::cffi::v1::BamlTyUnion* PROTOBUF_NULLABLE union_) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_ty();
  if (union_) {
    ::google::protobuf::Arena* submessage_arena = union_->GetArena();
    if (message_arena != submessage_arena) {
      union_ = ::google::protobuf::internal::GetOwnedMessage(message_arena, union_, submessage_arena);
    }
    set_has_union_();
    _impl_.ty_.union__ = union_;
  }
}
void BamlTy::set_allocated_literal(::baml_bridge::cffi::v1::BamlTyLiteral* PROTOBUF_NULLABLE literal) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_ty();
  if (literal) {
    ::google::protobuf::Arena* submessage_arena = literal->GetArena();
    if (message_arena != submessage_arena) {
      literal = ::google::protobuf::internal::GetOwnedMessage(message_arena, literal, submessage_arena);
    }
    set_has_literal();
    _impl_.ty_.literal_ = literal;
  }
}
void BamlTy::set_allocated_type_alias(::baml_bridge::cffi::v1::BamlTyTypeAlias* PROTOBUF_NULLABLE type_alias) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_ty();
  if (type_alias) {
    ::google::protobuf::Arena* submessage_arena = type_alias->GetArena();
    if (message_arena != submessage_arena) {
      type_alias = ::google::protobuf::internal::GetOwnedMessage(message_arena, type_alias, submessage_arena);
    }
    set_has_type_alias();
    _impl_.ty_.type_alias_ = type_alias;
  }
}
void BamlTy::set_allocated_unknown(::baml_bridge::cffi::v1::BamlTyUnknown* PROTOBUF_NULLABLE unknown) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_ty();
  if (unknown) {
    ::google::protobuf::Arena* submessage_arena = unknown->GetArena();
    if (message_arena != submessage_arena) {
      unknown = ::google::protobuf::internal::GetOwnedMessage(message_arena, unknown, submessage_arena);
    }
    set_has_unknown();
    _impl_.ty_.unknown_ = unknown;
  }
}
void BamlTy::set_allocated_media(::baml_bridge::cffi::v1::BamlTyMedia* PROTOBUF_NULLABLE media) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_ty();
  if (media) {
    ::google::protobuf::Arena* submessage_arena = media->GetArena();
    if (message_arena != submessage_arena) {
      media = ::google::protobuf::internal::GetOwnedMessage(message_arena, media, submessage_arena);
    }
    set_has_media();
    _impl_.ty_.media_ = media;
  }
}
void BamlTy::set_allocated_interface(::baml_bridge::cffi::v1::BamlTyInterface* PROTOBUF_NULLABLE interface) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_ty();
  if (interface) {
    ::google::protobuf::Arena* submessage_arena = interface->GetArena();
    if (message_arena != submessage_arena) {
      interface = ::google::protobuf::internal::GetOwnedMessage(message_arena, interface, submessage_arena);
    }
    set_has_interface();
    _impl_.ty_.interface_ = interface;
  }
}
void BamlTy::set_allocated_enum_variant(::baml_bridge::cffi::v1::BamlTyEnumVariant* PROTOBUF_NULLABLE enum_variant) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_ty();
  if (enum_variant) {
    ::google::protobuf::Arena* submessage_arena = enum_variant->GetArena();
    if (message_arena != submessage_arena) {
      enum_variant = ::google::protobuf::internal::GetOwnedMessage(message_arena, enum_variant, submessage_arena);
    }
    set_has_enum_variant();
    _impl_.ty_.enum_variant_ = enum_variant;
  }
}
void BamlTy::set_allocated_function(::baml_bridge::cffi::v1::BamlTyFunction* PROTOBUF_NULLABLE function) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_ty();
  if (function) {
    ::google::protobuf::Arena* submessage_arena = function->GetArena();
    if (message_arena != submessage_arena) {
      function = ::google::protobuf::internal::GetOwnedMessage(message_arena, function, submessage_arena);
    }
    set_has_function();
    _impl_.ty_.function_ = function;
  }
}
void BamlTy::set_allocated_future(::baml_bridge::cffi::v1::BamlTyFuture* PROTOBUF_NULLABLE future) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_ty();
  if (future) {
    ::google::protobuf::Arena* submessage_arena = future->GetArena();
    if (message_arena != submessage_arena) {
      future = ::google::protobuf::internal::GetOwnedMessage(message_arena, future, submessage_arena);
    }
    set_has_future();
    _impl_.ty_.future_ = future;
  }
}
void BamlTy::set_allocated_meta_type(::baml_bridge::cffi::v1::BamlTyMetaType* PROTOBUF_NULLABLE meta_type) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_ty();
  if (meta_type) {
    ::google::protobuf::Arena* submessage_arena = meta_type->GetArena();
    if (message_arena != submessage_arena) {
      meta_type = ::google::protobuf::internal::GetOwnedMessage(message_arena, meta_type, submessage_arena);
    }
    set_has_meta_type();
    _impl_.ty_.meta_type_ = meta_type;
  }
}
void BamlTy::set_allocated_resource(::baml_bridge::cffi::v1::BamlTyResource* PROTOBUF_NULLABLE resource) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_ty();
  if (resource) {
    ::google::protobuf::Arena* submessage_arena = resource->GetArena();
    if (message_arena != submessage_arena) {
      resource = ::google::protobuf::internal::GetOwnedMessage(message_arena, resource, submessage_arena);
    }
    set_has_resource();
    _impl_.ty_.resource_ = resource;
  }
}
void BamlTy::set_allocated_prompt_ast(::baml_bridge::cffi::v1::BamlTyPromptAst* PROTOBUF_NULLABLE prompt_ast) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_ty();
  if (prompt_ast) {
    ::google::protobuf::Arena* submessage_arena = prompt_ast->GetArena();
    if (message_arena != submessage_arena) {
      prompt_ast = ::google::protobuf::internal::GetOwnedMessage(message_arena, prompt_ast, submessage_arena);
    }
    set_has_prompt_ast();
    _impl_.ty_.prompt_ast_ = prompt_ast;
  }
}
void BamlTy::set_allocated_type_var(::baml_bridge::cffi::v1::BamlTyTypeVar* PROTOBUF_NULLABLE type_var) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_ty();
  if (type_var) {
    ::google::protobuf::Arena* submessage_arena = type_var->GetArena();
    if (message_arena != submessage_arena) {
      type_var = ::google::protobuf::internal::GetOwnedMessage(message_arena, type_var, submessage_arena);
    }
    set_has_type_var();
    _impl_.ty_.type_var_ = type_var;
  }
}
void BamlTy::set_allocated_associated_type_projection(::baml_bridge::cffi::v1::BamlTyAssociatedTypeProjection* PROTOBUF_NULLABLE associated_type_projection) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_ty();
  if (associated_type_projection) {
    ::google::protobuf::Arena* submessage_arena = associated_type_projection->GetArena();
    if (message_arena != submessage_arena) {
      associated_type_projection = ::google::protobuf::internal::GetOwnedMessage(message_arena, associated_type_projection, submessage_arena);
    }
    set_has_associated_type_projection();
    _impl_.ty_.associated_type_projection_ = associated_type_projection;
  }
}
void BamlTy::set_allocated_never(::baml_bridge::cffi::v1::BamlTyNever* PROTOBUF_NULLABLE never) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_ty();
  if (never) {
    ::google::protobuf::Arena* submessage_arena = never->GetArena();
    if (message_arena != submessage_arena) {
      never = ::google::protobuf::internal::GetOwnedMessage(message_arena, never, submessage_arena);
    }
    set_has_never();
    _impl_.ty_.never_ = never;
  }
}
void BamlTy::set_allocated_tuple(::baml_bridge::cffi::v1::BamlTyTuple* PROTOBUF_NULLABLE tuple) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_ty();
  if (tuple) {
    ::google::protobuf::Arena* submessage_arena = tuple->GetArena();
    if (message_arena != submessage_arena) {
      tuple = ::google::protobuf::internal::GetOwnedMessage(message_arena, tuple, submessage_arena);
    }
    set_has_tuple();
    _impl_.ty_.tuple_ = tuple;
  }
}
BamlTy::BamlTy(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTy_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE BamlTy::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::BamlTy& from_msg)
      : ty_{},
        _cached_size_{0},
        _oneof_case_{from._oneof_case_[0]} {}

BamlTy::BamlTy(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const BamlTy& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTy_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  BamlTy* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);
  switch (ty_case()) {
    case TY_NOT_SET:
      break;
      case kPrimitive:
        _impl_.ty_.primitive_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_.primitive_);
        break;
      case kClassTy:
        _impl_.ty_.class_ty_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_.class_ty_);
        break;
      case kEnum:
        _impl_.ty_.enum__ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_.enum__);
        break;
      case kList:
        _impl_.ty_.list_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_.list_);
        break;
      case kMap:
        _impl_.ty_.map_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_.map_);
        break;
      case kOptional:
        _impl_.ty_.optional_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_.optional_);
        break;
      case kUnion:
        _impl_.ty_.union__ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_.union__);
        break;
      case kLiteral:
        _impl_.ty_.literal_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_.literal_);
        break;
      case kTypeAlias:
        _impl_.ty_.type_alias_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_.type_alias_);
        break;
      case kUnknown:
        _impl_.ty_.unknown_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_.unknown_);
        break;
      case kMedia:
        _impl_.ty_.media_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_.media_);
        break;
      case kInterface:
        _impl_.ty_.interface_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_.interface_);
        break;
      case kEnumVariant:
        _impl_.ty_.enum_variant_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_.enum_variant_);
        break;
      case kFunction:
        _impl_.ty_.function_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_.function_);
        break;
      case kFuture:
        _impl_.ty_.future_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_.future_);
        break;
      case kMetaType:
        _impl_.ty_.meta_type_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_.meta_type_);
        break;
      case kResource:
        _impl_.ty_.resource_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_.resource_);
        break;
      case kPromptAst:
        _impl_.ty_.prompt_ast_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_.prompt_ast_);
        break;
      case kTypeVar:
        _impl_.ty_.type_var_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_.type_var_);
        break;
      case kAssociatedTypeProjection:
        _impl_.ty_.associated_type_projection_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_.associated_type_projection_);
        break;
      case kNever:
        _impl_.ty_.never_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_.never_);
        break;
      case kTuple:
        _impl_.ty_.tuple_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_.tuple_);
        break;
  }

}
PROTOBUF_NDEBUG_INLINE BamlTy::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : ty_{},
        _cached_size_{0},
        _oneof_case_{} {}

inline void BamlTy::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
}
BamlTy::~BamlTy() {
  SharedDtor(*this);
}
inline void BamlTy::SharedDtor(MessageLite& self) {
  BamlTy& this_ = static_cast<BamlTy&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  if (this_.has_ty()) {
    this_.clear_ty();
  }
  this_._impl_.~Impl_();
}

void BamlTy::clear_ty() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  switch (ty_case()) {
    case kPrimitive: {
      if (GetArena() == nullptr) {
        delete _impl_.ty_.primitive_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.ty_.primitive_ != nullptr) {
          _impl_.ty_.primitive_->Clear();
        }
      }
      break;
    }
    case kClassTy: {
      if (GetArena() == nullptr) {
        delete _impl_.ty_.class_ty_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.ty_.class_ty_ != nullptr) {
          _impl_.ty_.class_ty_->Clear();
        }
      }
      break;
    }
    case kEnum: {
      if (GetArena() == nullptr) {
        delete _impl_.ty_.enum__;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.ty_.enum__ != nullptr) {
          _impl_.ty_.enum__->Clear();
        }
      }
      break;
    }
    case kList: {
      if (GetArena() == nullptr) {
        delete _impl_.ty_.list_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.ty_.list_ != nullptr) {
          _impl_.ty_.list_->Clear();
        }
      }
      break;
    }
    case kMap: {
      if (GetArena() == nullptr) {
        delete _impl_.ty_.map_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.ty_.map_ != nullptr) {
          _impl_.ty_.map_->Clear();
        }
      }
      break;
    }
    case kOptional: {
      if (GetArena() == nullptr) {
        delete _impl_.ty_.optional_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.ty_.optional_ != nullptr) {
          _impl_.ty_.optional_->Clear();
        }
      }
      break;
    }
    case kUnion: {
      if (GetArena() == nullptr) {
        delete _impl_.ty_.union__;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.ty_.union__ != nullptr) {
          _impl_.ty_.union__->Clear();
        }
      }
      break;
    }
    case kLiteral: {
      if (GetArena() == nullptr) {
        delete _impl_.ty_.literal_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.ty_.literal_ != nullptr) {
          _impl_.ty_.literal_->Clear();
        }
      }
      break;
    }
    case kTypeAlias: {
      if (GetArena() == nullptr) {
        delete _impl_.ty_.type_alias_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.ty_.type_alias_ != nullptr) {
          _impl_.ty_.type_alias_->Clear();
        }
      }
      break;
    }
    case kUnknown: {
      if (GetArena() == nullptr) {
        delete _impl_.ty_.unknown_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.ty_.unknown_ != nullptr) {
          _impl_.ty_.unknown_->Clear();
        }
      }
      break;
    }
    case kMedia: {
      if (GetArena() == nullptr) {
        delete _impl_.ty_.media_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.ty_.media_ != nullptr) {
          _impl_.ty_.media_->Clear();
        }
      }
      break;
    }
    case kInterface: {
      if (GetArena() == nullptr) {
        delete _impl_.ty_.interface_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.ty_.interface_ != nullptr) {
          _impl_.ty_.interface_->Clear();
        }
      }
      break;
    }
    case kEnumVariant: {
      if (GetArena() == nullptr) {
        delete _impl_.ty_.enum_variant_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.ty_.enum_variant_ != nullptr) {
          _impl_.ty_.enum_variant_->Clear();
        }
      }
      break;
    }
    case kFunction: {
      if (GetArena() == nullptr) {
        delete _impl_.ty_.function_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.ty_.function_ != nullptr) {
          _impl_.ty_.function_->Clear();
        }
      }
      break;
    }
    case kFuture: {
      if (GetArena() == nullptr) {
        delete _impl_.ty_.future_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.ty_.future_ != nullptr) {
          _impl_.ty_.future_->Clear();
        }
      }
      break;
    }
    case kMetaType: {
      if (GetArena() == nullptr) {
        delete _impl_.ty_.meta_type_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.ty_.meta_type_ != nullptr) {
          _impl_.ty_.meta_type_->Clear();
        }
      }
      break;
    }
    case kResource: {
      if (GetArena() == nullptr) {
        delete _impl_.ty_.resource_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.ty_.resource_ != nullptr) {
          _impl_.ty_.resource_->Clear();
        }
      }
      break;
    }
    case kPromptAst: {
      if (GetArena() == nullptr) {
        delete _impl_.ty_.prompt_ast_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.ty_.prompt_ast_ != nullptr) {
          _impl_.ty_.prompt_ast_->Clear();
        }
      }
      break;
    }
    case kTypeVar: {
      if (GetArena() == nullptr) {
        delete _impl_.ty_.type_var_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.ty_.type_var_ != nullptr) {
          _impl_.ty_.type_var_->Clear();
        }
      }
      break;
    }
    case kAssociatedTypeProjection: {
      if (GetArena() == nullptr) {
        delete _impl_.ty_.associated_type_projection_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.ty_.associated_type_projection_ != nullptr) {
          _impl_.ty_.associated_type_projection_->Clear();
        }
      }
      break;
    }
    case kNever: {
      if (GetArena() == nullptr) {
        delete _impl_.ty_.never_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.ty_.never_ != nullptr) {
          _impl_.ty_.never_->Clear();
        }
      }
      break;
    }
    case kTuple: {
      if (GetArena() == nullptr) {
        delete _impl_.ty_.tuple_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.ty_.tuple_ != nullptr) {
          _impl_.ty_.tuple_->Clear();
        }
      }
      break;
    }
    case TY_NOT_SET: {
      break;
    }
  }
  _impl_._oneof_case_[0] = TY_NOT_SET;
}


inline void* PROTOBUF_NONNULL BamlTy::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlTy(arena);
}
constexpr auto BamlTy::InternalNewImpl_() {
  return ::google::protobuf::internal::MessageCreator::ZeroInit(sizeof(BamlTy),
                                            alignof(BamlTy));
}
constexpr auto BamlTy::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<27>{
      {
          &_BamlTy_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlTy::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlTy>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlTy::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlTy>(), &BamlTy::ByteSizeLong,
              &BamlTy::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlTy, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlTy",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<27> BamlTy_class_data_ =
    BamlTy::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlTy::GetClassData() const {
  return BamlTy_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<0, 22, 22, 0, 2>
BamlTy::_table_ = {
  {
    0,
    0,
    25, 0,
    offsetof(decltype(_table_), field_lookup_table),
    4263018496,
    offsetof(decltype(_table_), field_entries),
    22,
    22,
    offsetof(decltype(_table_), aux_entries),
    BamlTy_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTy>(),
    #endif
  }, {{
    {::_pbi::TcParser::MiniParse, {}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(BamlTy, _impl_.ty_.primitive_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlTy, _impl_.ty_.class_ty_), _Internal::kOneofCaseOffset + 0, 1,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlTy, _impl_.ty_.enum__), _Internal::kOneofCaseOffset + 0, 2,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlTy, _impl_.ty_.list_), _Internal::kOneofCaseOffset + 0, 3,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlTy, _impl_.ty_.map_), _Internal::kOneofCaseOffset + 0, 4,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlTy, _impl_.ty_.optional_), _Internal::kOneofCaseOffset + 0, 5,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlTy, _impl_.ty_.union__), _Internal::kOneofCaseOffset + 0, 6,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlTy, _impl_.ty_.literal_), _Internal::kOneofCaseOffset + 0, 7,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlTy, _impl_.ty_.type_alias_), _Internal::kOneofCaseOffset + 0, 8,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlTy, _impl_.ty_.unknown_), _Internal::kOneofCaseOffset + 0, 9,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlTy, _impl_.ty_.media_), _Internal::kOneofCaseOffset + 0, 10,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlTy, _impl_.ty_.interface_), _Internal::kOneofCaseOffset + 0, 11,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlTy, _impl_.ty_.enum_variant_), _Internal::kOneofCaseOffset + 0, 12,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlTy, _impl_.ty_.function_), _Internal::kOneofCaseOffset + 0, 13,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlTy, _impl_.ty_.future_), _Internal::kOneofCaseOffset + 0, 14,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlTy, _impl_.ty_.meta_type_), _Internal::kOneofCaseOffset + 0, 15,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlTy, _impl_.ty_.resource_), _Internal::kOneofCaseOffset + 0, 16,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlTy, _impl_.ty_.prompt_ast_), _Internal::kOneofCaseOffset + 0, 17,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlTy, _impl_.ty_.type_var_), _Internal::kOneofCaseOffset + 0, 18,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlTy, _impl_.ty_.associated_type_projection_), _Internal::kOneofCaseOffset + 0, 19,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlTy, _impl_.ty_.never_), _Internal::kOneofCaseOffset + 0, 20,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlTy, _impl_.ty_.tuple_), _Internal::kOneofCaseOffset + 0, 21,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
  }},
  {{
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyPrimitive>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyClass>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyEnum>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyList>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyMap>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyOptional>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyUnion>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyLiteral>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyTypeAlias>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyUnknown>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyMedia>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyInterface>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyEnumVariant>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyFunction>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyFuture>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyMetaType>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyResource>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyPromptAst>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyTypeVar>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyAssociatedTypeProjection>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyNever>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyTuple>()},
  }},
  {{
  }},
};
PROTOBUF_NOINLINE void BamlTy::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  clear_ty();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlTy::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlTy& this_ = static_cast<const BamlTy&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlTy::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlTy& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  switch (this_.ty_case()) {
    case kPrimitive: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          1, *this_._impl_.ty_.primitive_, this_._impl_.ty_.primitive_->GetCachedSize(), target,
          stream);
      break;
    }
    case kClassTy: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          2, *this_._impl_.ty_.class_ty_, this_._impl_.ty_.class_ty_->GetCachedSize(), target,
          stream);
      break;
    }
    case kEnum: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          3, *this_._impl_.ty_.enum__, this_._impl_.ty_.enum__->GetCachedSize(), target,
          stream);
      break;
    }
    case kList: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          4, *this_._impl_.ty_.list_, this_._impl_.ty_.list_->GetCachedSize(), target,
          stream);
      break;
    }
    case kMap: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          5, *this_._impl_.ty_.map_, this_._impl_.ty_.map_->GetCachedSize(), target,
          stream);
      break;
    }
    case kOptional: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          6, *this_._impl_.ty_.optional_, this_._impl_.ty_.optional_->GetCachedSize(), target,
          stream);
      break;
    }
    case kUnion: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          7, *this_._impl_.ty_.union__, this_._impl_.ty_.union__->GetCachedSize(), target,
          stream);
      break;
    }
    case kLiteral: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          8, *this_._impl_.ty_.literal_, this_._impl_.ty_.literal_->GetCachedSize(), target,
          stream);
      break;
    }
    case kTypeAlias: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          9, *this_._impl_.ty_.type_alias_, this_._impl_.ty_.type_alias_->GetCachedSize(), target,
          stream);
      break;
    }
    case kUnknown: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          10, *this_._impl_.ty_.unknown_, this_._impl_.ty_.unknown_->GetCachedSize(), target,
          stream);
      break;
    }
    case kMedia: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          11, *this_._impl_.ty_.media_, this_._impl_.ty_.media_->GetCachedSize(), target,
          stream);
      break;
    }
    case kInterface: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          12, *this_._impl_.ty_.interface_, this_._impl_.ty_.interface_->GetCachedSize(), target,
          stream);
      break;
    }
    case kEnumVariant: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          13, *this_._impl_.ty_.enum_variant_, this_._impl_.ty_.enum_variant_->GetCachedSize(), target,
          stream);
      break;
    }
    case kFunction: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          14, *this_._impl_.ty_.function_, this_._impl_.ty_.function_->GetCachedSize(), target,
          stream);
      break;
    }
    case kFuture: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          15, *this_._impl_.ty_.future_, this_._impl_.ty_.future_->GetCachedSize(), target,
          stream);
      break;
    }
    case kMetaType: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          17, *this_._impl_.ty_.meta_type_, this_._impl_.ty_.meta_type_->GetCachedSize(), target,
          stream);
      break;
    }
    case kResource: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          18, *this_._impl_.ty_.resource_, this_._impl_.ty_.resource_->GetCachedSize(), target,
          stream);
      break;
    }
    case kPromptAst: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          19, *this_._impl_.ty_.prompt_ast_, this_._impl_.ty_.prompt_ast_->GetCachedSize(), target,
          stream);
      break;
    }
    case kTypeVar: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          22, *this_._impl_.ty_.type_var_, this_._impl_.ty_.type_var_->GetCachedSize(), target,
          stream);
      break;
    }
    case kAssociatedTypeProjection: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          23, *this_._impl_.ty_.associated_type_projection_, this_._impl_.ty_.associated_type_projection_->GetCachedSize(), target,
          stream);
      break;
    }
    case kNever: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          24, *this_._impl_.ty_.never_, this_._impl_.ty_.never_->GetCachedSize(), target,
          stream);
      break;
    }
    case kTuple: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          25, *this_._impl_.ty_.tuple_, this_._impl_.ty_.tuple_->GetCachedSize(), target,
          stream);
      break;
    }
    default:
      break;
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    target = stream->WriteRaw(
        this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).data(),
        static_cast<int>(this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size()), target);
  }
  return target;
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::size_t BamlTy::ByteSizeLong(const MessageLite& base) {
  const BamlTy& this_ = static_cast<const BamlTy&>(base);
#else
::size_t BamlTy::ByteSizeLong() const {
  const BamlTy& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  switch (this_.ty_case()) {
    case kPrimitive: {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.ty_.primitive_);
      break;
    }
    case kClassTy: {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.ty_.class_ty_);
      break;
    }
    case kEnum: {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.ty_.enum__);
      break;
    }
    case kList: {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.ty_.list_);
      break;
    }
    case kMap: {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.ty_.map_);
      break;
    }
    case kOptional: {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.ty_.optional_);
      break;
    }
    case kUnion: {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.ty_.union__);
      break;
    }
    case kLiteral: {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.ty_.literal_);
      break;
    }
    case kTypeAlias: {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.ty_.type_alias_);
      break;
    }
    case kUnknown: {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.ty_.unknown_);
      break;
    }
    case kMedia: {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.ty_.media_);
      break;
    }
    case kInterface: {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.ty_.interface_);
      break;
    }
    case kEnumVariant: {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.ty_.enum_variant_);
      break;
    }
    case kFunction: {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.ty_.function_);
      break;
    }
    case kFuture: {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.ty_.future_);
      break;
    }
    case kMetaType: {
      total_size += 2 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.ty_.meta_type_);
      break;
    }
    case kResource: {
      total_size += 2 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.ty_.resource_);
      break;
    }
    case kPromptAst: {
      total_size += 2 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.ty_.prompt_ast_);
      break;
    }
    case kTypeVar: {
      total_size += 2 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.ty_.type_var_);
      break;
    }
    case kAssociatedTypeProjection: {
      total_size += 2 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.ty_.associated_type_projection_);
      break;
    }
    case kNever: {
      total_size += 2 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.ty_.never_);
      break;
    }
    case kTuple: {
      total_size += 2 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.ty_.tuple_);
      break;
    }
    case TY_NOT_SET: {
      break;
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void BamlTy::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlTy*>(&to_msg);
  auto& from = static_cast<const BamlTy&>(from_msg);
  ::google::protobuf::Arena* arena = _this->GetArena();
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  if (const uint32_t oneof_from_case = from._impl_._oneof_case_[0]) {
    const uint32_t oneof_to_case = _this->_impl_._oneof_case_[0];
    const bool oneof_needs_init = oneof_to_case != oneof_from_case;
    if (oneof_needs_init) {
      if (oneof_to_case != 0) {
        _this->clear_ty();
      }
      _this->_impl_._oneof_case_[0] = oneof_from_case;
    }

    switch (oneof_from_case) {
      case kPrimitive: {
        if (oneof_needs_init) {
          _this->_impl_.ty_.primitive_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_.primitive_);
        } else {
          _this->_impl_.ty_.primitive_->CheckTypeAndMergeFrom(*from._impl_.ty_.primitive_);
        }
        break;
      }
      case kClassTy: {
        if (oneof_needs_init) {
          _this->_impl_.ty_.class_ty_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_.class_ty_);
        } else {
          _this->_impl_.ty_.class_ty_->CheckTypeAndMergeFrom(*from._impl_.ty_.class_ty_);
        }
        break;
      }
      case kEnum: {
        if (oneof_needs_init) {
          _this->_impl_.ty_.enum__ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_.enum__);
        } else {
          _this->_impl_.ty_.enum__->CheckTypeAndMergeFrom(*from._impl_.ty_.enum__);
        }
        break;
      }
      case kList: {
        if (oneof_needs_init) {
          _this->_impl_.ty_.list_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_.list_);
        } else {
          _this->_impl_.ty_.list_->CheckTypeAndMergeFrom(*from._impl_.ty_.list_);
        }
        break;
      }
      case kMap: {
        if (oneof_needs_init) {
          _this->_impl_.ty_.map_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_.map_);
        } else {
          _this->_impl_.ty_.map_->CheckTypeAndMergeFrom(*from._impl_.ty_.map_);
        }
        break;
      }
      case kOptional: {
        if (oneof_needs_init) {
          _this->_impl_.ty_.optional_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_.optional_);
        } else {
          _this->_impl_.ty_.optional_->CheckTypeAndMergeFrom(*from._impl_.ty_.optional_);
        }
        break;
      }
      case kUnion: {
        if (oneof_needs_init) {
          _this->_impl_.ty_.union__ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_.union__);
        } else {
          _this->_impl_.ty_.union__->CheckTypeAndMergeFrom(*from._impl_.ty_.union__);
        }
        break;
      }
      case kLiteral: {
        if (oneof_needs_init) {
          _this->_impl_.ty_.literal_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_.literal_);
        } else {
          _this->_impl_.ty_.literal_->CheckTypeAndMergeFrom(*from._impl_.ty_.literal_);
        }
        break;
      }
      case kTypeAlias: {
        if (oneof_needs_init) {
          _this->_impl_.ty_.type_alias_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_.type_alias_);
        } else {
          _this->_impl_.ty_.type_alias_->CheckTypeAndMergeFrom(*from._impl_.ty_.type_alias_);
        }
        break;
      }
      case kUnknown: {
        if (oneof_needs_init) {
          _this->_impl_.ty_.unknown_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_.unknown_);
        } else {
          _this->_impl_.ty_.unknown_->CheckTypeAndMergeFrom(*from._impl_.ty_.unknown_);
        }
        break;
      }
      case kMedia: {
        if (oneof_needs_init) {
          _this->_impl_.ty_.media_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_.media_);
        } else {
          _this->_impl_.ty_.media_->CheckTypeAndMergeFrom(*from._impl_.ty_.media_);
        }
        break;
      }
      case kInterface: {
        if (oneof_needs_init) {
          _this->_impl_.ty_.interface_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_.interface_);
        } else {
          _this->_impl_.ty_.interface_->CheckTypeAndMergeFrom(*from._impl_.ty_.interface_);
        }
        break;
      }
      case kEnumVariant: {
        if (oneof_needs_init) {
          _this->_impl_.ty_.enum_variant_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_.enum_variant_);
        } else {
          _this->_impl_.ty_.enum_variant_->CheckTypeAndMergeFrom(*from._impl_.ty_.enum_variant_);
        }
        break;
      }
      case kFunction: {
        if (oneof_needs_init) {
          _this->_impl_.ty_.function_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_.function_);
        } else {
          _this->_impl_.ty_.function_->CheckTypeAndMergeFrom(*from._impl_.ty_.function_);
        }
        break;
      }
      case kFuture: {
        if (oneof_needs_init) {
          _this->_impl_.ty_.future_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_.future_);
        } else {
          _this->_impl_.ty_.future_->CheckTypeAndMergeFrom(*from._impl_.ty_.future_);
        }
        break;
      }
      case kMetaType: {
        if (oneof_needs_init) {
          _this->_impl_.ty_.meta_type_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_.meta_type_);
        } else {
          _this->_impl_.ty_.meta_type_->CheckTypeAndMergeFrom(*from._impl_.ty_.meta_type_);
        }
        break;
      }
      case kResource: {
        if (oneof_needs_init) {
          _this->_impl_.ty_.resource_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_.resource_);
        } else {
          _this->_impl_.ty_.resource_->CheckTypeAndMergeFrom(*from._impl_.ty_.resource_);
        }
        break;
      }
      case kPromptAst: {
        if (oneof_needs_init) {
          _this->_impl_.ty_.prompt_ast_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_.prompt_ast_);
        } else {
          _this->_impl_.ty_.prompt_ast_->CheckTypeAndMergeFrom(*from._impl_.ty_.prompt_ast_);
        }
        break;
      }
      case kTypeVar: {
        if (oneof_needs_init) {
          _this->_impl_.ty_.type_var_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_.type_var_);
        } else {
          _this->_impl_.ty_.type_var_->CheckTypeAndMergeFrom(*from._impl_.ty_.type_var_);
        }
        break;
      }
      case kAssociatedTypeProjection: {
        if (oneof_needs_init) {
          _this->_impl_.ty_.associated_type_projection_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_.associated_type_projection_);
        } else {
          _this->_impl_.ty_.associated_type_projection_->CheckTypeAndMergeFrom(*from._impl_.ty_.associated_type_projection_);
        }
        break;
      }
      case kNever: {
        if (oneof_needs_init) {
          _this->_impl_.ty_.never_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_.never_);
        } else {
          _this->_impl_.ty_.never_->CheckTypeAndMergeFrom(*from._impl_.ty_.never_);
        }
        break;
      }
      case kTuple: {
        if (oneof_needs_init) {
          _this->_impl_.ty_.tuple_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_.tuple_);
        } else {
          _this->_impl_.ty_.tuple_->CheckTypeAndMergeFrom(*from._impl_.ty_.tuple_);
        }
        break;
      }
      case TY_NOT_SET:
        break;
    }
  }
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlTy::CopyFrom(const BamlTy& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlTy::InternalSwap(BamlTy* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_.ty_, other->_impl_.ty_);
  swap(_impl_._oneof_case_[0], other->_impl_._oneof_case_[0]);
}

class BamlTyPrimitive::_Internal {
 public:
  using HasBits =
      decltype(::std::declval<BamlTyPrimitive>()._impl_._has_bits_);
  static constexpr ::int32_t kHasBitsOffset =
      8 * PROTOBUF_FIELD_OFFSET(BamlTyPrimitive, _impl_._has_bits_);
};

BamlTyPrimitive::BamlTyPrimitive(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyPrimitive_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
BamlTyPrimitive::BamlTyPrimitive(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlTyPrimitive& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyPrimitive_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(arena),
#endif
      _impl_(from._impl_) {
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
}
PROTOBUF_NDEBUG_INLINE BamlTyPrimitive::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : _cached_size_{0} {}

inline void BamlTyPrimitive::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
  _impl_.kind_ = {};
}
BamlTyPrimitive::~BamlTyPrimitive() {
  SharedDtor(*this);
}
inline void BamlTyPrimitive::SharedDtor(MessageLite& self) {
  BamlTyPrimitive& this_ = static_cast<BamlTyPrimitive&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  this_._impl_.~Impl_();
}

inline void* PROTOBUF_NONNULL BamlTyPrimitive::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlTyPrimitive(arena);
}
constexpr auto BamlTyPrimitive::InternalNewImpl_() {
  return ::google::protobuf::internal::MessageCreator::ZeroInit(sizeof(BamlTyPrimitive),
                                            alignof(BamlTyPrimitive));
}
constexpr auto BamlTyPrimitive::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<36>{
      {
          &_BamlTyPrimitive_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlTyPrimitive::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlTyPrimitive>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlTyPrimitive::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlTyPrimitive>(), &BamlTyPrimitive::ByteSizeLong,
              &BamlTyPrimitive::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlTyPrimitive, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlTyPrimitive",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<36> BamlTyPrimitive_class_data_ =
    BamlTyPrimitive::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlTyPrimitive::GetClassData() const {
  return BamlTyPrimitive_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<0, 1, 0, 0, 2>
BamlTyPrimitive::_table_ = {
  {
    PROTOBUF_FIELD_OFFSET(BamlTyPrimitive, _impl_._has_bits_),
    0,
    1, 0,
    offsetof(decltype(_table_), field_lookup_table),
    4294967294,
    offsetof(decltype(_table_), field_entries),
    1,
    0,
    offsetof(decltype(_table_), field_names),
    BamlTyPrimitive_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyPrimitive>(),
    #endif
  }, {{
    {::_pbi::TcParser::FastV32S1,
     {8, 0, 0, PROTOBUF_FIELD_OFFSET(BamlTyPrimitive, _impl_.kind_)}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(BamlTyPrimitive, _impl_.kind_), _Internal::kHasBitsOffset + 0, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kOpenEnum)},
  }},
  {{
  }},
};
PROTOBUF_NOINLINE void BamlTyPrimitive::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _impl_.kind_ = 0;
  _impl_._has_bits_.Clear();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlTyPrimitive::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlTyPrimitive& this_ = static_cast<const BamlTyPrimitive&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlTyPrimitive::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlTyPrimitive& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  if ((this_._impl_._has_bits_[0] & 0x00000001u) != 0) {
    if (this_._internal_kind() != 0) {
      target = stream->EnsureSpace(target);
      target = ::_pbi::WireFormatLite::WriteEnumToArray(
          1, this_._internal_kind(), target);
    }
  }

  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    target = stream->WriteRaw(
        this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).data(),
        static_cast<int>(this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size()), target);
  }
  return target;
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::size_t BamlTyPrimitive::ByteSizeLong(const MessageLite& base) {
  const BamlTyPrimitive& this_ = static_cast<const BamlTyPrimitive&>(base);
#else
::size_t BamlTyPrimitive::ByteSizeLong() const {
  const BamlTyPrimitive& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

   {
    cached_has_bits = this_._impl_._has_bits_[0];
    if ((cached_has_bits & 0x00000001u) != 0) {
      if (this_._internal_kind() != 0) {
        total_size += 1 +
                      ::_pbi::WireFormatLite::EnumSize(this_._internal_kind());
      }
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void BamlTyPrimitive::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlTyPrimitive*>(&to_msg);
  auto& from = static_cast<const BamlTyPrimitive&>(from_msg);
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = from._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000001u) != 0) {
    if (from._internal_kind() != 0) {
      _this->_impl_.kind_ = from._impl_.kind_;
    }
  }
  _this->_impl_._has_bits_[0] |= cached_has_bits;
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlTyPrimitive::CopyFrom(const BamlTyPrimitive& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlTyPrimitive::InternalSwap(BamlTyPrimitive* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_._has_bits_[0], other->_impl_._has_bits_[0]);
  swap(_impl_.kind_, other->_impl_.kind_);
}

class BamlTyClass::_Internal {
 public:
  static constexpr ::int32_t kOneofCaseOffset =
      PROTOBUF_FIELD_OFFSET(::baml_bridge::cffi::v1::BamlTyClass, _impl_._oneof_case_);
};

BamlTyClass::BamlTyClass(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyClass_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE BamlTyClass::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::BamlTyClass& from_msg)
      : type_args_{visibility, arena, from.type_args_},
        head_{},
        _cached_size_{0},
        _oneof_case_{from._oneof_case_[0]} {}

BamlTyClass::BamlTyClass(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const BamlTyClass& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyClass_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  BamlTyClass* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);
  switch (head_case()) {
    case HEAD_NOT_SET:
      break;
      case kName:
        new (&_impl_.head_.name_) decltype(_impl_.head_.name_){arena, from._impl_.head_.name_};
        break;
      case kLive:
        _impl_.head_.live_ = from._impl_.head_.live_;
        break;
      case kAnonymousLabel:
        new (&_impl_.head_.anonymous_label_) decltype(_impl_.head_.anonymous_label_){arena, from._impl_.head_.anonymous_label_};
        break;
  }

}
PROTOBUF_NDEBUG_INLINE BamlTyClass::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : type_args_{visibility, arena},
        head_{},
        _cached_size_{0},
        _oneof_case_{} {}

inline void BamlTyClass::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
}
BamlTyClass::~BamlTyClass() {
  SharedDtor(*this);
}
inline void BamlTyClass::SharedDtor(MessageLite& self) {
  BamlTyClass& this_ = static_cast<BamlTyClass&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  if (this_.has_head()) {
    this_.clear_head();
  }
  this_._impl_.~Impl_();
}

void BamlTyClass::clear_head() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  switch (head_case()) {
    case kName: {
      _impl_.head_.name_.Destroy();
      break;
    }
    case kLive: {
      break;
    }
    case kAnonymousLabel: {
      _impl_.head_.anonymous_label_.Destroy();
      break;
    }
    case HEAD_NOT_SET: {
      break;
    }
  }
  _impl_._oneof_case_[0] = HEAD_NOT_SET;
}


inline void* PROTOBUF_NONNULL BamlTyClass::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlTyClass(arena);
}
constexpr auto BamlTyClass::InternalNewImpl_() {
  constexpr auto arena_bits = ::google::protobuf::internal::EncodePlacementArenaOffsets({
      PROTOBUF_FIELD_OFFSET(BamlTyClass, _impl_.type_args_) +
          decltype(BamlTyClass::_impl_.type_args_)::
              InternalGetArenaOffset(
                  ::google::protobuf::MessageLite::internal_visibility()),
  });
  if (arena_bits.has_value()) {
    return ::google::protobuf::internal::MessageCreator::ZeroInit(
        sizeof(BamlTyClass), alignof(BamlTyClass), *arena_bits);
  } else {
    return ::google::protobuf::internal::MessageCreator(&BamlTyClass::PlacementNew_,
                                 sizeof(BamlTyClass),
                                 alignof(BamlTyClass));
  }
}
constexpr auto BamlTyClass::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<32>{
      {
          &_BamlTyClass_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlTyClass::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlTyClass>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlTyClass::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlTyClass>(), &BamlTyClass::ByteSizeLong,
              &BamlTyClass::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlTyClass, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlTyClass",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<32> BamlTyClass_class_data_ =
    BamlTyClass::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlTyClass::GetClassData() const {
  return BamlTyClass_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<0, 4, 1, 59, 2>
BamlTyClass::_table_ = {
  {
    0,
    0,
    4, 0,
    offsetof(decltype(_table_), field_lookup_table),
    4294967280,
    offsetof(decltype(_table_), field_entries),
    4,
    1,
    offsetof(decltype(_table_), aux_entries),
    BamlTyClass_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyClass>(),
    #endif
  }, {{
    {::_pbi::TcParser::FastMtR1,
     {18, 63, 0, PROTOBUF_FIELD_OFFSET(BamlTyClass, _impl_.type_args_)}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(BamlTyClass, _impl_.head_.name_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kUtf8String | ::_fl::kRepAString)},
    {PROTOBUF_FIELD_OFFSET(BamlTyClass, _impl_.type_args_), 0, 0,
    (0 | ::_fl::kFcRepeated | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlTyClass, _impl_.head_.live_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kUInt64)},
    {PROTOBUF_FIELD_OFFSET(BamlTyClass, _impl_.head_.anonymous_label_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kUtf8String | ::_fl::kRepAString)},
  }},
  {{
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTy>()},
  }},
  {{
    "\37\4\0\0\17\0\0\0"
    "baml_bridge.cffi.v1.BamlTyClass"
    "name"
    "anonymous_label"
  }},
};
PROTOBUF_NOINLINE void BamlTyClass::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _impl_.type_args_.Clear();
  clear_head();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlTyClass::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlTyClass& this_ = static_cast<const BamlTyClass&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlTyClass::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlTyClass& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  if (this_.head_case() == kName) {
    const ::std::string& _s = this_._internal_name();
    ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
        _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.BamlTyClass.name");
    target = stream->WriteStringMaybeAliased(1, _s, target);
  }

  for (unsigned i = 0, n = static_cast<unsigned>(
                           this_._internal_type_args_size());
       i < n; i++) {
    const auto& repfield = this_._internal_type_args().Get(i);
    target =
        ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
            2, repfield, repfield.GetCachedSize(),
            target, stream);
  }

  switch (this_.head_case()) {
    case kLive: {
      target = stream->EnsureSpace(target);
      target = ::_pbi::WireFormatLite::WriteUInt64ToArray(
          3, this_._internal_live(), target);
      break;
    }
    case kAnonymousLabel: {
      const ::std::string& _s = this_._internal_anonymous_label();
      ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
          _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.BamlTyClass.anonymous_label");
      target = stream->WriteStringMaybeAliased(4, _s, target);
      break;
    }
    default:
      break;
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    target = stream->WriteRaw(
        this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).data(),
        static_cast<int>(this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size()), target);
  }
  return target;
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::size_t BamlTyClass::ByteSizeLong(const MessageLite& base) {
  const BamlTyClass& this_ = static_cast<const BamlTyClass&>(base);
#else
::size_t BamlTyClass::ByteSizeLong() const {
  const BamlTyClass& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  ::_pbi::Prefetch5LinesFrom7Lines(&this_);
   {
    {
      total_size += 1UL * this_._internal_type_args_size();
      for (const auto& msg : this_._internal_type_args()) {
        total_size += ::google::protobuf::internal::WireFormatLite::MessageSize(msg);
      }
    }
  }
  switch (this_.head_case()) {
    case kName: {
      total_size += 1 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                      this_._internal_name());
      break;
    }
    case kLive: {
      total_size += ::_pbi::WireFormatLite::UInt64SizePlusOne(
          this_._internal_live());
      break;
    }
    case kAnonymousLabel: {
      total_size += 1 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                      this_._internal_anonymous_label());
      break;
    }
    case HEAD_NOT_SET: {
      break;
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void BamlTyClass::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlTyClass*>(&to_msg);
  auto& from = static_cast<const BamlTyClass&>(from_msg);
  ::google::protobuf::Arena* arena = _this->GetArena();
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _this->_internal_mutable_type_args()->MergeFrom(
      from._internal_type_args());
  if (const uint32_t oneof_from_case = from._impl_._oneof_case_[0]) {
    const uint32_t oneof_to_case = _this->_impl_._oneof_case_[0];
    const bool oneof_needs_init = oneof_to_case != oneof_from_case;
    if (oneof_needs_init) {
      if (oneof_to_case != 0) {
        _this->clear_head();
      }
      _this->_impl_._oneof_case_[0] = oneof_from_case;
    }

    switch (oneof_from_case) {
      case kName: {
        if (oneof_needs_init) {
          _this->_impl_.head_.name_.InitDefault();
        }
        _this->_impl_.head_.name_.Set(from._internal_name(), arena);
        break;
      }
      case kLive: {
        _this->_impl_.head_.live_ = from._impl_.head_.live_;
        break;
      }
      case kAnonymousLabel: {
        if (oneof_needs_init) {
          _this->_impl_.head_.anonymous_label_.InitDefault();
        }
        _this->_impl_.head_.anonymous_label_.Set(from._internal_anonymous_label(), arena);
        break;
      }
      case HEAD_NOT_SET:
        break;
    }
  }
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlTyClass::CopyFrom(const BamlTyClass& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlTyClass::InternalSwap(BamlTyClass* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  _impl_.type_args_.InternalSwap(&other->_impl_.type_args_);
  swap(_impl_.head_, other->_impl_.head_);
  swap(_impl_._oneof_case_[0], other->_impl_._oneof_case_[0]);
}

class BamlTyTypeAlias::_Internal {
 public:
  static constexpr ::int32_t kOneofCaseOffset =
      PROTOBUF_FIELD_OFFSET(::baml_bridge::cffi::v1::BamlTyTypeAlias, _impl_._oneof_case_);
};

BamlTyTypeAlias::BamlTyTypeAlias(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyTypeAlias_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE BamlTyTypeAlias::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::BamlTyTypeAlias& from_msg)
      : type_args_{visibility, arena, from.type_args_},
        head_{},
        _cached_size_{0},
        _oneof_case_{from._oneof_case_[0]} {}

BamlTyTypeAlias::BamlTyTypeAlias(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const BamlTyTypeAlias& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyTypeAlias_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  BamlTyTypeAlias* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);
  switch (head_case()) {
    case HEAD_NOT_SET:
      break;
      case kName:
        new (&_impl_.head_.name_) decltype(_impl_.head_.name_){arena, from._impl_.head_.name_};
        break;
      case kLive:
        _impl_.head_.live_ = from._impl_.head_.live_;
        break;
      case kAnonymousLabel:
        new (&_impl_.head_.anonymous_label_) decltype(_impl_.head_.anonymous_label_){arena, from._impl_.head_.anonymous_label_};
        break;
  }

}
PROTOBUF_NDEBUG_INLINE BamlTyTypeAlias::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : type_args_{visibility, arena},
        head_{},
        _cached_size_{0},
        _oneof_case_{} {}

inline void BamlTyTypeAlias::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
}
BamlTyTypeAlias::~BamlTyTypeAlias() {
  SharedDtor(*this);
}
inline void BamlTyTypeAlias::SharedDtor(MessageLite& self) {
  BamlTyTypeAlias& this_ = static_cast<BamlTyTypeAlias&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  if (this_.has_head()) {
    this_.clear_head();
  }
  this_._impl_.~Impl_();
}

void BamlTyTypeAlias::clear_head() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  switch (head_case()) {
    case kName: {
      _impl_.head_.name_.Destroy();
      break;
    }
    case kLive: {
      break;
    }
    case kAnonymousLabel: {
      _impl_.head_.anonymous_label_.Destroy();
      break;
    }
    case HEAD_NOT_SET: {
      break;
    }
  }
  _impl_._oneof_case_[0] = HEAD_NOT_SET;
}


inline void* PROTOBUF_NONNULL BamlTyTypeAlias::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlTyTypeAlias(arena);
}
constexpr auto BamlTyTypeAlias::InternalNewImpl_() {
  constexpr auto arena_bits = ::google::protobuf::internal::EncodePlacementArenaOffsets({
      PROTOBUF_FIELD_OFFSET(BamlTyTypeAlias, _impl_.type_args_) +
          decltype(BamlTyTypeAlias::_impl_.type_args_)::
              InternalGetArenaOffset(
                  ::google::protobuf::MessageLite::internal_visibility()),
  });
  if (arena_bits.has_value()) {
    return ::google::protobuf::internal::MessageCreator::ZeroInit(
        sizeof(BamlTyTypeAlias), alignof(BamlTyTypeAlias), *arena_bits);
  } else {
    return ::google::protobuf::internal::MessageCreator(&BamlTyTypeAlias::PlacementNew_,
                                 sizeof(BamlTyTypeAlias),
                                 alignof(BamlTyTypeAlias));
  }
}
constexpr auto BamlTyTypeAlias::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<36>{
      {
          &_BamlTyTypeAlias_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlTyTypeAlias::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlTyTypeAlias>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlTyTypeAlias::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlTyTypeAlias>(), &BamlTyTypeAlias::ByteSizeLong,
              &BamlTyTypeAlias::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlTyTypeAlias, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlTyTypeAlias",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<36> BamlTyTypeAlias_class_data_ =
    BamlTyTypeAlias::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlTyTypeAlias::GetClassData() const {
  return BamlTyTypeAlias_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<0, 4, 1, 63, 2>
BamlTyTypeAlias::_table_ = {
  {
    0,
    0,
    4, 0,
    offsetof(decltype(_table_), field_lookup_table),
    4294967280,
    offsetof(decltype(_table_), field_entries),
    4,
    1,
    offsetof(decltype(_table_), aux_entries),
    BamlTyTypeAlias_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyTypeAlias>(),
    #endif
  }, {{
    {::_pbi::TcParser::FastMtR1,
     {18, 63, 0, PROTOBUF_FIELD_OFFSET(BamlTyTypeAlias, _impl_.type_args_)}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(BamlTyTypeAlias, _impl_.head_.name_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kUtf8String | ::_fl::kRepAString)},
    {PROTOBUF_FIELD_OFFSET(BamlTyTypeAlias, _impl_.type_args_), 0, 0,
    (0 | ::_fl::kFcRepeated | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlTyTypeAlias, _impl_.head_.live_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kUInt64)},
    {PROTOBUF_FIELD_OFFSET(BamlTyTypeAlias, _impl_.head_.anonymous_label_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kUtf8String | ::_fl::kRepAString)},
  }},
  {{
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTy>()},
  }},
  {{
    "\43\4\0\0\17\0\0\0"
    "baml_bridge.cffi.v1.BamlTyTypeAlias"
    "name"
    "anonymous_label"
  }},
};
PROTOBUF_NOINLINE void BamlTyTypeAlias::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _impl_.type_args_.Clear();
  clear_head();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlTyTypeAlias::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlTyTypeAlias& this_ = static_cast<const BamlTyTypeAlias&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlTyTypeAlias::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlTyTypeAlias& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  if (this_.head_case() == kName) {
    const ::std::string& _s = this_._internal_name();
    ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
        _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.BamlTyTypeAlias.name");
    target = stream->WriteStringMaybeAliased(1, _s, target);
  }

  for (unsigned i = 0, n = static_cast<unsigned>(
                           this_._internal_type_args_size());
       i < n; i++) {
    const auto& repfield = this_._internal_type_args().Get(i);
    target =
        ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
            2, repfield, repfield.GetCachedSize(),
            target, stream);
  }

  switch (this_.head_case()) {
    case kLive: {
      target = stream->EnsureSpace(target);
      target = ::_pbi::WireFormatLite::WriteUInt64ToArray(
          3, this_._internal_live(), target);
      break;
    }
    case kAnonymousLabel: {
      const ::std::string& _s = this_._internal_anonymous_label();
      ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
          _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.BamlTyTypeAlias.anonymous_label");
      target = stream->WriteStringMaybeAliased(4, _s, target);
      break;
    }
    default:
      break;
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    target = stream->WriteRaw(
        this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).data(),
        static_cast<int>(this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size()), target);
  }
  return target;
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::size_t BamlTyTypeAlias::ByteSizeLong(const MessageLite& base) {
  const BamlTyTypeAlias& this_ = static_cast<const BamlTyTypeAlias&>(base);
#else
::size_t BamlTyTypeAlias::ByteSizeLong() const {
  const BamlTyTypeAlias& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  ::_pbi::Prefetch5LinesFrom7Lines(&this_);
   {
    {
      total_size += 1UL * this_._internal_type_args_size();
      for (const auto& msg : this_._internal_type_args()) {
        total_size += ::google::protobuf::internal::WireFormatLite::MessageSize(msg);
      }
    }
  }
  switch (this_.head_case()) {
    case kName: {
      total_size += 1 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                      this_._internal_name());
      break;
    }
    case kLive: {
      total_size += ::_pbi::WireFormatLite::UInt64SizePlusOne(
          this_._internal_live());
      break;
    }
    case kAnonymousLabel: {
      total_size += 1 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                      this_._internal_anonymous_label());
      break;
    }
    case HEAD_NOT_SET: {
      break;
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void BamlTyTypeAlias::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlTyTypeAlias*>(&to_msg);
  auto& from = static_cast<const BamlTyTypeAlias&>(from_msg);
  ::google::protobuf::Arena* arena = _this->GetArena();
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _this->_internal_mutable_type_args()->MergeFrom(
      from._internal_type_args());
  if (const uint32_t oneof_from_case = from._impl_._oneof_case_[0]) {
    const uint32_t oneof_to_case = _this->_impl_._oneof_case_[0];
    const bool oneof_needs_init = oneof_to_case != oneof_from_case;
    if (oneof_needs_init) {
      if (oneof_to_case != 0) {
        _this->clear_head();
      }
      _this->_impl_._oneof_case_[0] = oneof_from_case;
    }

    switch (oneof_from_case) {
      case kName: {
        if (oneof_needs_init) {
          _this->_impl_.head_.name_.InitDefault();
        }
        _this->_impl_.head_.name_.Set(from._internal_name(), arena);
        break;
      }
      case kLive: {
        _this->_impl_.head_.live_ = from._impl_.head_.live_;
        break;
      }
      case kAnonymousLabel: {
        if (oneof_needs_init) {
          _this->_impl_.head_.anonymous_label_.InitDefault();
        }
        _this->_impl_.head_.anonymous_label_.Set(from._internal_anonymous_label(), arena);
        break;
      }
      case HEAD_NOT_SET:
        break;
    }
  }
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlTyTypeAlias::CopyFrom(const BamlTyTypeAlias& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlTyTypeAlias::InternalSwap(BamlTyTypeAlias* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  _impl_.type_args_.InternalSwap(&other->_impl_.type_args_);
  swap(_impl_.head_, other->_impl_.head_);
  swap(_impl_._oneof_case_[0], other->_impl_._oneof_case_[0]);
}

class BamlTyEnum::_Internal {
 public:
  static constexpr ::int32_t kOneofCaseOffset =
      PROTOBUF_FIELD_OFFSET(::baml_bridge::cffi::v1::BamlTyEnum, _impl_._oneof_case_);
};

BamlTyEnum::BamlTyEnum(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyEnum_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE BamlTyEnum::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::BamlTyEnum& from_msg)
      : head_{},
        _cached_size_{0},
        _oneof_case_{from._oneof_case_[0]} {}

BamlTyEnum::BamlTyEnum(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const BamlTyEnum& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyEnum_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  BamlTyEnum* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);
  switch (head_case()) {
    case HEAD_NOT_SET:
      break;
      case kName:
        new (&_impl_.head_.name_) decltype(_impl_.head_.name_){arena, from._impl_.head_.name_};
        break;
      case kLive:
        _impl_.head_.live_ = from._impl_.head_.live_;
        break;
      case kAnonymousLabel:
        new (&_impl_.head_.anonymous_label_) decltype(_impl_.head_.anonymous_label_){arena, from._impl_.head_.anonymous_label_};
        break;
  }

}
PROTOBUF_NDEBUG_INLINE BamlTyEnum::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : head_{},
        _cached_size_{0},
        _oneof_case_{} {}

inline void BamlTyEnum::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
}
BamlTyEnum::~BamlTyEnum() {
  SharedDtor(*this);
}
inline void BamlTyEnum::SharedDtor(MessageLite& self) {
  BamlTyEnum& this_ = static_cast<BamlTyEnum&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  if (this_.has_head()) {
    this_.clear_head();
  }
  this_._impl_.~Impl_();
}

void BamlTyEnum::clear_head() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  switch (head_case()) {
    case kName: {
      _impl_.head_.name_.Destroy();
      break;
    }
    case kLive: {
      break;
    }
    case kAnonymousLabel: {
      _impl_.head_.anonymous_label_.Destroy();
      break;
    }
    case HEAD_NOT_SET: {
      break;
    }
  }
  _impl_._oneof_case_[0] = HEAD_NOT_SET;
}


inline void* PROTOBUF_NONNULL BamlTyEnum::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlTyEnum(arena);
}
constexpr auto BamlTyEnum::InternalNewImpl_() {
  return ::google::protobuf::internal::MessageCreator::ZeroInit(sizeof(BamlTyEnum),
                                            alignof(BamlTyEnum));
}
constexpr auto BamlTyEnum::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<31>{
      {
          &_BamlTyEnum_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlTyEnum::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlTyEnum>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlTyEnum::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlTyEnum>(), &BamlTyEnum::ByteSizeLong,
              &BamlTyEnum::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlTyEnum, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlTyEnum",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<31> BamlTyEnum_class_data_ =
    BamlTyEnum::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlTyEnum::GetClassData() const {
  return BamlTyEnum_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<0, 3, 0, 58, 2>
BamlTyEnum::_table_ = {
  {
    0,
    0,
    3, 0,
    offsetof(decltype(_table_), field_lookup_table),
    4294967288,
    offsetof(decltype(_table_), field_entries),
    3,
    0,
    offsetof(decltype(_table_), field_names),
    BamlTyEnum_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyEnum>(),
    #endif
  }, {{
    {::_pbi::TcParser::MiniParse, {}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(BamlTyEnum, _impl_.head_.name_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kUtf8String | ::_fl::kRepAString)},
    {PROTOBUF_FIELD_OFFSET(BamlTyEnum, _impl_.head_.live_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kUInt64)},
    {PROTOBUF_FIELD_OFFSET(BamlTyEnum, _impl_.head_.anonymous_label_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kUtf8String | ::_fl::kRepAString)},
  }},
  {{
    "\36\4\0\17\0\0\0\0"
    "baml_bridge.cffi.v1.BamlTyEnum"
    "name"
    "anonymous_label"
  }},
};
PROTOBUF_NOINLINE void BamlTyEnum::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  clear_head();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlTyEnum::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlTyEnum& this_ = static_cast<const BamlTyEnum&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlTyEnum::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlTyEnum& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  switch (this_.head_case()) {
    case kName: {
      const ::std::string& _s = this_._internal_name();
      ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
          _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.BamlTyEnum.name");
      target = stream->WriteStringMaybeAliased(1, _s, target);
      break;
    }
    case kLive: {
      target = stream->EnsureSpace(target);
      target = ::_pbi::WireFormatLite::WriteUInt64ToArray(
          2, this_._internal_live(), target);
      break;
    }
    case kAnonymousLabel: {
      const ::std::string& _s = this_._internal_anonymous_label();
      ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
          _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.BamlTyEnum.anonymous_label");
      target = stream->WriteStringMaybeAliased(3, _s, target);
      break;
    }
    default:
      break;
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    target = stream->WriteRaw(
        this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).data(),
        static_cast<int>(this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size()), target);
  }
  return target;
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::size_t BamlTyEnum::ByteSizeLong(const MessageLite& base) {
  const BamlTyEnum& this_ = static_cast<const BamlTyEnum&>(base);
#else
::size_t BamlTyEnum::ByteSizeLong() const {
  const BamlTyEnum& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  switch (this_.head_case()) {
    case kName: {
      total_size += 1 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                      this_._internal_name());
      break;
    }
    case kLive: {
      total_size += ::_pbi::WireFormatLite::UInt64SizePlusOne(
          this_._internal_live());
      break;
    }
    case kAnonymousLabel: {
      total_size += 1 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                      this_._internal_anonymous_label());
      break;
    }
    case HEAD_NOT_SET: {
      break;
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void BamlTyEnum::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlTyEnum*>(&to_msg);
  auto& from = static_cast<const BamlTyEnum&>(from_msg);
  ::google::protobuf::Arena* arena = _this->GetArena();
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  if (const uint32_t oneof_from_case = from._impl_._oneof_case_[0]) {
    const uint32_t oneof_to_case = _this->_impl_._oneof_case_[0];
    const bool oneof_needs_init = oneof_to_case != oneof_from_case;
    if (oneof_needs_init) {
      if (oneof_to_case != 0) {
        _this->clear_head();
      }
      _this->_impl_._oneof_case_[0] = oneof_from_case;
    }

    switch (oneof_from_case) {
      case kName: {
        if (oneof_needs_init) {
          _this->_impl_.head_.name_.InitDefault();
        }
        _this->_impl_.head_.name_.Set(from._internal_name(), arena);
        break;
      }
      case kLive: {
        _this->_impl_.head_.live_ = from._impl_.head_.live_;
        break;
      }
      case kAnonymousLabel: {
        if (oneof_needs_init) {
          _this->_impl_.head_.anonymous_label_.InitDefault();
        }
        _this->_impl_.head_.anonymous_label_.Set(from._internal_anonymous_label(), arena);
        break;
      }
      case HEAD_NOT_SET:
        break;
    }
  }
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlTyEnum::CopyFrom(const BamlTyEnum& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlTyEnum::InternalSwap(BamlTyEnum* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_.head_, other->_impl_.head_);
  swap(_impl_._oneof_case_[0], other->_impl_._oneof_case_[0]);
}

class BamlTyList::_Internal {
 public:
  using HasBits =
      decltype(::std::declval<BamlTyList>()._impl_._has_bits_);
  static constexpr ::int32_t kHasBitsOffset =
      8 * PROTOBUF_FIELD_OFFSET(BamlTyList, _impl_._has_bits_);
};

BamlTyList::BamlTyList(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyList_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE BamlTyList::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::BamlTyList& from_msg)
      : _has_bits_{from._has_bits_},
        _cached_size_{0} {}

BamlTyList::BamlTyList(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const BamlTyList& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyList_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  BamlTyList* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);
  ::uint32_t cached_has_bits = _impl_._has_bits_[0];
  _impl_.item_ = ((cached_has_bits & 0x00000001u) != 0)
                ? ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.item_)
                : nullptr;

}
PROTOBUF_NDEBUG_INLINE BamlTyList::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : _cached_size_{0} {}

inline void BamlTyList::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
  _impl_.item_ = {};
}
BamlTyList::~BamlTyList() {
  SharedDtor(*this);
}
inline void BamlTyList::SharedDtor(MessageLite& self) {
  BamlTyList& this_ = static_cast<BamlTyList&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  delete this_._impl_.item_;
  this_._impl_.~Impl_();
}

inline void* PROTOBUF_NONNULL BamlTyList::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlTyList(arena);
}
constexpr auto BamlTyList::InternalNewImpl_() {
  return ::google::protobuf::internal::MessageCreator::ZeroInit(sizeof(BamlTyList),
                                            alignof(BamlTyList));
}
constexpr auto BamlTyList::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<31>{
      {
          &_BamlTyList_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlTyList::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlTyList>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlTyList::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlTyList>(), &BamlTyList::ByteSizeLong,
              &BamlTyList::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlTyList, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlTyList",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<31> BamlTyList_class_data_ =
    BamlTyList::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlTyList::GetClassData() const {
  return BamlTyList_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<0, 1, 1, 0, 2>
BamlTyList::_table_ = {
  {
    PROTOBUF_FIELD_OFFSET(BamlTyList, _impl_._has_bits_),
    0,
    1, 0,
    offsetof(decltype(_table_), field_lookup_table),
    4294967294,
    offsetof(decltype(_table_), field_entries),
    1,
    1,
    offsetof(decltype(_table_), aux_entries),
    BamlTyList_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyList>(),
    #endif
  }, {{
    {::_pbi::TcParser::FastMtS1,
     {10, 0, 0, PROTOBUF_FIELD_OFFSET(BamlTyList, _impl_.item_)}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(BamlTyList, _impl_.item_), _Internal::kHasBitsOffset + 0, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kMessage | ::_fl::kTvTable)},
  }},
  {{
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTy>()},
  }},
  {{
  }},
};
PROTOBUF_NOINLINE void BamlTyList::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = _impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000001u) != 0) {
    ABSL_DCHECK(_impl_.item_ != nullptr);
    _impl_.item_->Clear();
  }
  _impl_._has_bits_.Clear();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlTyList::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlTyList& this_ = static_cast<const BamlTyList&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlTyList::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlTyList& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000001u) != 0) {
    target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
        1, *this_._impl_.item_, this_._impl_.item_->GetCachedSize(), target,
        stream);
  }

  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    target = stream->WriteRaw(
        this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).data(),
        static_cast<int>(this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size()), target);
  }
  return target;
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::size_t BamlTyList::ByteSizeLong(const MessageLite& base) {
  const BamlTyList& this_ = static_cast<const BamlTyList&>(base);
#else
::size_t BamlTyList::ByteSizeLong() const {
  const BamlTyList& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

   {
    cached_has_bits = this_._impl_._has_bits_[0];
    if ((cached_has_bits & 0x00000001u) != 0) {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.item_);
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void BamlTyList::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlTyList*>(&to_msg);
  auto& from = static_cast<const BamlTyList&>(from_msg);
  ::google::protobuf::Arena* arena = _this->GetArena();
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = from._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000001u) != 0) {
    ABSL_DCHECK(from._impl_.item_ != nullptr);
    if (_this->_impl_.item_ == nullptr) {
      _this->_impl_.item_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.item_);
    } else {
      _this->_impl_.item_->MergeFrom(*from._impl_.item_);
    }
  }
  _this->_impl_._has_bits_[0] |= cached_has_bits;
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlTyList::CopyFrom(const BamlTyList& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlTyList::InternalSwap(BamlTyList* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_._has_bits_[0], other->_impl_._has_bits_[0]);
  swap(_impl_.item_, other->_impl_.item_);
}

class BamlTyMap::_Internal {
 public:
  using HasBits =
      decltype(::std::declval<BamlTyMap>()._impl_._has_bits_);
  static constexpr ::int32_t kHasBitsOffset =
      8 * PROTOBUF_FIELD_OFFSET(BamlTyMap, _impl_._has_bits_);
};

BamlTyMap::BamlTyMap(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyMap_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE BamlTyMap::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::BamlTyMap& from_msg)
      : _has_bits_{from._has_bits_},
        _cached_size_{0} {}

BamlTyMap::BamlTyMap(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const BamlTyMap& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyMap_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  BamlTyMap* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);
  ::uint32_t cached_has_bits = _impl_._has_bits_[0];
  _impl_.key_ = ((cached_has_bits & 0x00000001u) != 0)
                ? ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.key_)
                : nullptr;
  _impl_.value_ = ((cached_has_bits & 0x00000002u) != 0)
                ? ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_)
                : nullptr;

}
PROTOBUF_NDEBUG_INLINE BamlTyMap::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : _cached_size_{0} {}

inline void BamlTyMap::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
  ::memset(reinterpret_cast<char *>(&_impl_) +
               offsetof(Impl_, key_),
           0,
           offsetof(Impl_, value_) -
               offsetof(Impl_, key_) +
               sizeof(Impl_::value_));
}
BamlTyMap::~BamlTyMap() {
  SharedDtor(*this);
}
inline void BamlTyMap::SharedDtor(MessageLite& self) {
  BamlTyMap& this_ = static_cast<BamlTyMap&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  delete this_._impl_.key_;
  delete this_._impl_.value_;
  this_._impl_.~Impl_();
}

inline void* PROTOBUF_NONNULL BamlTyMap::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlTyMap(arena);
}
constexpr auto BamlTyMap::InternalNewImpl_() {
  return ::google::protobuf::internal::MessageCreator::ZeroInit(sizeof(BamlTyMap),
                                            alignof(BamlTyMap));
}
constexpr auto BamlTyMap::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<30>{
      {
          &_BamlTyMap_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlTyMap::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlTyMap>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlTyMap::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlTyMap>(), &BamlTyMap::ByteSizeLong,
              &BamlTyMap::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlTyMap, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlTyMap",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<30> BamlTyMap_class_data_ =
    BamlTyMap::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlTyMap::GetClassData() const {
  return BamlTyMap_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<1, 2, 2, 0, 2>
BamlTyMap::_table_ = {
  {
    PROTOBUF_FIELD_OFFSET(BamlTyMap, _impl_._has_bits_),
    0,
    2, 8,
    offsetof(decltype(_table_), field_lookup_table),
    4294967292,
    offsetof(decltype(_table_), field_entries),
    2,
    2,
    offsetof(decltype(_table_), aux_entries),
    BamlTyMap_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyMap>(),
    #endif
  }, {{
    {::_pbi::TcParser::FastMtS1,
     {18, 1, 1, PROTOBUF_FIELD_OFFSET(BamlTyMap, _impl_.value_)}},
    {::_pbi::TcParser::FastMtS1,
     {10, 0, 0, PROTOBUF_FIELD_OFFSET(BamlTyMap, _impl_.key_)}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(BamlTyMap, _impl_.key_), _Internal::kHasBitsOffset + 0, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlTyMap, _impl_.value_), _Internal::kHasBitsOffset + 1, 1,
    (0 | ::_fl::kFcOptional | ::_fl::kMessage | ::_fl::kTvTable)},
  }},
  {{
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTy>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTy>()},
  }},
  {{
  }},
};
PROTOBUF_NOINLINE void BamlTyMap::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = _impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000003u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      ABSL_DCHECK(_impl_.key_ != nullptr);
      _impl_.key_->Clear();
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      ABSL_DCHECK(_impl_.value_ != nullptr);
      _impl_.value_->Clear();
    }
  }
  _impl_._has_bits_.Clear();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlTyMap::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlTyMap& this_ = static_cast<const BamlTyMap&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlTyMap::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlTyMap& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000001u) != 0) {
    target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
        1, *this_._impl_.key_, this_._impl_.key_->GetCachedSize(), target,
        stream);
  }

  if ((cached_has_bits & 0x00000002u) != 0) {
    target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
        2, *this_._impl_.value_, this_._impl_.value_->GetCachedSize(), target,
        stream);
  }

  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    target = stream->WriteRaw(
        this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).data(),
        static_cast<int>(this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size()), target);
  }
  return target;
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::size_t BamlTyMap::ByteSizeLong(const MessageLite& base) {
  const BamlTyMap& this_ = static_cast<const BamlTyMap&>(base);
#else
::size_t BamlTyMap::ByteSizeLong() const {
  const BamlTyMap& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  ::_pbi::Prefetch5LinesFrom7Lines(&this_);
  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000003u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.key_);
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.value_);
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void BamlTyMap::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlTyMap*>(&to_msg);
  auto& from = static_cast<const BamlTyMap&>(from_msg);
  ::google::protobuf::Arena* arena = _this->GetArena();
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = from._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000003u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      ABSL_DCHECK(from._impl_.key_ != nullptr);
      if (_this->_impl_.key_ == nullptr) {
        _this->_impl_.key_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.key_);
      } else {
        _this->_impl_.key_->MergeFrom(*from._impl_.key_);
      }
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      ABSL_DCHECK(from._impl_.value_ != nullptr);
      if (_this->_impl_.value_ == nullptr) {
        _this->_impl_.value_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_);
      } else {
        _this->_impl_.value_->MergeFrom(*from._impl_.value_);
      }
    }
  }
  _this->_impl_._has_bits_[0] |= cached_has_bits;
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlTyMap::CopyFrom(const BamlTyMap& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlTyMap::InternalSwap(BamlTyMap* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_._has_bits_[0], other->_impl_._has_bits_[0]);
  ::google::protobuf::internal::memswap<
      PROTOBUF_FIELD_OFFSET(BamlTyMap, _impl_.value_)
      + sizeof(BamlTyMap::_impl_.value_)
      - PROTOBUF_FIELD_OFFSET(BamlTyMap, _impl_.key_)>(
          reinterpret_cast<char*>(&_impl_.key_),
          reinterpret_cast<char*>(&other->_impl_.key_));
}

class BamlTyOptional::_Internal {
 public:
  using HasBits =
      decltype(::std::declval<BamlTyOptional>()._impl_._has_bits_);
  static constexpr ::int32_t kHasBitsOffset =
      8 * PROTOBUF_FIELD_OFFSET(BamlTyOptional, _impl_._has_bits_);
};

BamlTyOptional::BamlTyOptional(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyOptional_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE BamlTyOptional::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::BamlTyOptional& from_msg)
      : _has_bits_{from._has_bits_},
        _cached_size_{0} {}

BamlTyOptional::BamlTyOptional(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const BamlTyOptional& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyOptional_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  BamlTyOptional* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);
  ::uint32_t cached_has_bits = _impl_._has_bits_[0];
  _impl_.inner_ = ((cached_has_bits & 0x00000001u) != 0)
                ? ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.inner_)
                : nullptr;

}
PROTOBUF_NDEBUG_INLINE BamlTyOptional::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : _cached_size_{0} {}

inline void BamlTyOptional::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
  _impl_.inner_ = {};
}
BamlTyOptional::~BamlTyOptional() {
  SharedDtor(*this);
}
inline void BamlTyOptional::SharedDtor(MessageLite& self) {
  BamlTyOptional& this_ = static_cast<BamlTyOptional&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  delete this_._impl_.inner_;
  this_._impl_.~Impl_();
}

inline void* PROTOBUF_NONNULL BamlTyOptional::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlTyOptional(arena);
}
constexpr auto BamlTyOptional::InternalNewImpl_() {
  return ::google::protobuf::internal::MessageCreator::ZeroInit(sizeof(BamlTyOptional),
                                            alignof(BamlTyOptional));
}
constexpr auto BamlTyOptional::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<35>{
      {
          &_BamlTyOptional_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlTyOptional::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlTyOptional>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlTyOptional::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlTyOptional>(), &BamlTyOptional::ByteSizeLong,
              &BamlTyOptional::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlTyOptional, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlTyOptional",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<35> BamlTyOptional_class_data_ =
    BamlTyOptional::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlTyOptional::GetClassData() const {
  return BamlTyOptional_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<0, 1, 1, 0, 2>
BamlTyOptional::_table_ = {
  {
    PROTOBUF_FIELD_OFFSET(BamlTyOptional, _impl_._has_bits_),
    0,
    1, 0,
    offsetof(decltype(_table_), field_lookup_table),
    4294967294,
    offsetof(decltype(_table_), field_entries),
    1,
    1,
    offsetof(decltype(_table_), aux_entries),
    BamlTyOptional_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyOptional>(),
    #endif
  }, {{
    {::_pbi::TcParser::FastMtS1,
     {10, 0, 0, PROTOBUF_FIELD_OFFSET(BamlTyOptional, _impl_.inner_)}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(BamlTyOptional, _impl_.inner_), _Internal::kHasBitsOffset + 0, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kMessage | ::_fl::kTvTable)},
  }},
  {{
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTy>()},
  }},
  {{
  }},
};
PROTOBUF_NOINLINE void BamlTyOptional::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = _impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000001u) != 0) {
    ABSL_DCHECK(_impl_.inner_ != nullptr);
    _impl_.inner_->Clear();
  }
  _impl_._has_bits_.Clear();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlTyOptional::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlTyOptional& this_ = static_cast<const BamlTyOptional&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlTyOptional::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlTyOptional& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000001u) != 0) {
    target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
        1, *this_._impl_.inner_, this_._impl_.inner_->GetCachedSize(), target,
        stream);
  }

  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    target = stream->WriteRaw(
        this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).data(),
        static_cast<int>(this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size()), target);
  }
  return target;
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::size_t BamlTyOptional::ByteSizeLong(const MessageLite& base) {
  const BamlTyOptional& this_ = static_cast<const BamlTyOptional&>(base);
#else
::size_t BamlTyOptional::ByteSizeLong() const {
  const BamlTyOptional& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

   {
    cached_has_bits = this_._impl_._has_bits_[0];
    if ((cached_has_bits & 0x00000001u) != 0) {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.inner_);
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void BamlTyOptional::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlTyOptional*>(&to_msg);
  auto& from = static_cast<const BamlTyOptional&>(from_msg);
  ::google::protobuf::Arena* arena = _this->GetArena();
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = from._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000001u) != 0) {
    ABSL_DCHECK(from._impl_.inner_ != nullptr);
    if (_this->_impl_.inner_ == nullptr) {
      _this->_impl_.inner_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.inner_);
    } else {
      _this->_impl_.inner_->MergeFrom(*from._impl_.inner_);
    }
  }
  _this->_impl_._has_bits_[0] |= cached_has_bits;
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlTyOptional::CopyFrom(const BamlTyOptional& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlTyOptional::InternalSwap(BamlTyOptional* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_._has_bits_[0], other->_impl_._has_bits_[0]);
  swap(_impl_.inner_, other->_impl_.inner_);
}

class BamlTyUnion::_Internal {
 public:
};

BamlTyUnion::BamlTyUnion(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyUnion_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE BamlTyUnion::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::BamlTyUnion& from_msg)
      : options_{visibility, arena, from.options_},
        _cached_size_{0} {}

BamlTyUnion::BamlTyUnion(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const BamlTyUnion& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyUnion_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  BamlTyUnion* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);

}
PROTOBUF_NDEBUG_INLINE BamlTyUnion::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : options_{visibility, arena},
        _cached_size_{0} {}

inline void BamlTyUnion::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
}
BamlTyUnion::~BamlTyUnion() {
  SharedDtor(*this);
}
inline void BamlTyUnion::SharedDtor(MessageLite& self) {
  BamlTyUnion& this_ = static_cast<BamlTyUnion&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  this_._impl_.~Impl_();
}

inline void* PROTOBUF_NONNULL BamlTyUnion::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlTyUnion(arena);
}
constexpr auto BamlTyUnion::InternalNewImpl_() {
  constexpr auto arena_bits = ::google::protobuf::internal::EncodePlacementArenaOffsets({
      PROTOBUF_FIELD_OFFSET(BamlTyUnion, _impl_.options_) +
          decltype(BamlTyUnion::_impl_.options_)::
              InternalGetArenaOffset(
                  ::google::protobuf::MessageLite::internal_visibility()),
  });
  if (arena_bits.has_value()) {
    return ::google::protobuf::internal::MessageCreator::ZeroInit(
        sizeof(BamlTyUnion), alignof(BamlTyUnion), *arena_bits);
  } else {
    return ::google::protobuf::internal::MessageCreator(&BamlTyUnion::PlacementNew_,
                                 sizeof(BamlTyUnion),
                                 alignof(BamlTyUnion));
  }
}
constexpr auto BamlTyUnion::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<32>{
      {
          &_BamlTyUnion_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlTyUnion::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlTyUnion>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlTyUnion::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlTyUnion>(), &BamlTyUnion::ByteSizeLong,
              &BamlTyUnion::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlTyUnion, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlTyUnion",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<32> BamlTyUnion_class_data_ =
    BamlTyUnion::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlTyUnion::GetClassData() const {
  return BamlTyUnion_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<0, 1, 1, 0, 2>
BamlTyUnion::_table_ = {
  {
    0,
    0,
    1, 0,
    offsetof(decltype(_table_), field_lookup_table),
    4294967294,
    offsetof(decltype(_table_), field_entries),
    1,
    1,
    offsetof(decltype(_table_), aux_entries),
    BamlTyUnion_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyUnion>(),
    #endif
  }, {{
    {::_pbi::TcParser::FastMtR1,
     {10, 63, 0, PROTOBUF_FIELD_OFFSET(BamlTyUnion, _impl_.options_)}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(BamlTyUnion, _impl_.options_), 0, 0,
    (0 | ::_fl::kFcRepeated | ::_fl::kMessage | ::_fl::kTvTable)},
  }},
  {{
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTy>()},
  }},
  {{
  }},
};
PROTOBUF_NOINLINE void BamlTyUnion::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _impl_.options_.Clear();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlTyUnion::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlTyUnion& this_ = static_cast<const BamlTyUnion&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlTyUnion::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlTyUnion& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  for (unsigned i = 0, n = static_cast<unsigned>(
                           this_._internal_options_size());
       i < n; i++) {
    const auto& repfield = this_._internal_options().Get(i);
    target =
        ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
            1, repfield, repfield.GetCachedSize(),
            target, stream);
  }

  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    target = stream->WriteRaw(
        this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).data(),
        static_cast<int>(this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size()), target);
  }
  return target;
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::size_t BamlTyUnion::ByteSizeLong(const MessageLite& base) {
  const BamlTyUnion& this_ = static_cast<const BamlTyUnion&>(base);
#else
::size_t BamlTyUnion::ByteSizeLong() const {
  const BamlTyUnion& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  ::_pbi::Prefetch5LinesFrom7Lines(&this_);
   {
    {
      total_size += 1UL * this_._internal_options_size();
      for (const auto& msg : this_._internal_options()) {
        total_size += ::google::protobuf::internal::WireFormatLite::MessageSize(msg);
      }
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void BamlTyUnion::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlTyUnion*>(&to_msg);
  auto& from = static_cast<const BamlTyUnion&>(from_msg);
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _this->_internal_mutable_options()->MergeFrom(
      from._internal_options());
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlTyUnion::CopyFrom(const BamlTyUnion& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlTyUnion::InternalSwap(BamlTyUnion* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  _impl_.options_.InternalSwap(&other->_impl_.options_);
}

class BamlTyTuple::_Internal {
 public:
};

BamlTyTuple::BamlTyTuple(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyTuple_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE BamlTyTuple::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::BamlTyTuple& from_msg)
      : items_{visibility, arena, from.items_},
        _cached_size_{0} {}

BamlTyTuple::BamlTyTuple(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const BamlTyTuple& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyTuple_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  BamlTyTuple* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);

}
PROTOBUF_NDEBUG_INLINE BamlTyTuple::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : items_{visibility, arena},
        _cached_size_{0} {}

inline void BamlTyTuple::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
}
BamlTyTuple::~BamlTyTuple() {
  SharedDtor(*this);
}
inline void BamlTyTuple::SharedDtor(MessageLite& self) {
  BamlTyTuple& this_ = static_cast<BamlTyTuple&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  this_._impl_.~Impl_();
}

inline void* PROTOBUF_NONNULL BamlTyTuple::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlTyTuple(arena);
}
constexpr auto BamlTyTuple::InternalNewImpl_() {
  constexpr auto arena_bits = ::google::protobuf::internal::EncodePlacementArenaOffsets({
      PROTOBUF_FIELD_OFFSET(BamlTyTuple, _impl_.items_) +
          decltype(BamlTyTuple::_impl_.items_)::
              InternalGetArenaOffset(
                  ::google::protobuf::MessageLite::internal_visibility()),
  });
  if (arena_bits.has_value()) {
    return ::google::protobuf::internal::MessageCreator::ZeroInit(
        sizeof(BamlTyTuple), alignof(BamlTyTuple), *arena_bits);
  } else {
    return ::google::protobuf::internal::MessageCreator(&BamlTyTuple::PlacementNew_,
                                 sizeof(BamlTyTuple),
                                 alignof(BamlTyTuple));
  }
}
constexpr auto BamlTyTuple::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<32>{
      {
          &_BamlTyTuple_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlTyTuple::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlTyTuple>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlTyTuple::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlTyTuple>(), &BamlTyTuple::ByteSizeLong,
              &BamlTyTuple::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlTyTuple, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlTyTuple",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<32> BamlTyTuple_class_data_ =
    BamlTyTuple::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlTyTuple::GetClassData() const {
  return BamlTyTuple_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<0, 1, 1, 0, 2>
BamlTyTuple::_table_ = {
  {
    0,
    0,
    1, 0,
    offsetof(decltype(_table_), field_lookup_table),
    4294967294,
    offsetof(decltype(_table_), field_entries),
    1,
    1,
    offsetof(decltype(_table_), aux_entries),
    BamlTyTuple_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyTuple>(),
    #endif
  }, {{
    {::_pbi::TcParser::FastMtR1,
     {10, 63, 0, PROTOBUF_FIELD_OFFSET(BamlTyTuple, _impl_.items_)}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(BamlTyTuple, _impl_.items_), 0, 0,
    (0 | ::_fl::kFcRepeated | ::_fl::kMessage | ::_fl::kTvTable)},
  }},
  {{
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTy>()},
  }},
  {{
  }},
};
PROTOBUF_NOINLINE void BamlTyTuple::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _impl_.items_.Clear();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlTyTuple::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlTyTuple& this_ = static_cast<const BamlTyTuple&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlTyTuple::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlTyTuple& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  for (unsigned i = 0, n = static_cast<unsigned>(
                           this_._internal_items_size());
       i < n; i++) {
    const auto& repfield = this_._internal_items().Get(i);
    target =
        ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
            1, repfield, repfield.GetCachedSize(),
            target, stream);
  }

  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    target = stream->WriteRaw(
        this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).data(),
        static_cast<int>(this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size()), target);
  }
  return target;
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::size_t BamlTyTuple::ByteSizeLong(const MessageLite& base) {
  const BamlTyTuple& this_ = static_cast<const BamlTyTuple&>(base);
#else
::size_t BamlTyTuple::ByteSizeLong() const {
  const BamlTyTuple& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  ::_pbi::Prefetch5LinesFrom7Lines(&this_);
   {
    {
      total_size += 1UL * this_._internal_items_size();
      for (const auto& msg : this_._internal_items()) {
        total_size += ::google::protobuf::internal::WireFormatLite::MessageSize(msg);
      }
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void BamlTyTuple::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlTyTuple*>(&to_msg);
  auto& from = static_cast<const BamlTyTuple&>(from_msg);
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _this->_internal_mutable_items()->MergeFrom(
      from._internal_items());
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlTyTuple::CopyFrom(const BamlTyTuple& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlTyTuple::InternalSwap(BamlTyTuple* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  _impl_.items_.InternalSwap(&other->_impl_.items_);
}

class BamlTyUnknown::_Internal {
 public:
};

BamlTyUnknown::BamlTyUnknown(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyUnknown_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
BamlTyUnknown::BamlTyUnknown(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlTyUnknown& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyUnknown_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(arena),
#endif
      _impl_(from._impl_) {
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
}
PROTOBUF_NDEBUG_INLINE BamlTyUnknown::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : _cached_size_{0} {}

inline void BamlTyUnknown::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
}
BamlTyUnknown::~BamlTyUnknown() {
  SharedDtor(*this);
}
inline void BamlTyUnknown::SharedDtor(MessageLite& self) {
  BamlTyUnknown& this_ = static_cast<BamlTyUnknown&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  this_._impl_.~Impl_();
}

inline void* PROTOBUF_NONNULL BamlTyUnknown::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlTyUnknown(arena);
}
constexpr auto BamlTyUnknown::InternalNewImpl_() {
  return ::google::protobuf::internal::MessageCreator::ZeroInit(sizeof(BamlTyUnknown),
                                            alignof(BamlTyUnknown));
}
constexpr auto BamlTyUnknown::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<34>{
      {
          &_BamlTyUnknown_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlTyUnknown::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlTyUnknown>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlTyUnknown::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlTyUnknown>(), &BamlTyUnknown::ByteSizeLong,
              &BamlTyUnknown::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlTyUnknown, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlTyUnknown",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<34> BamlTyUnknown_class_data_ =
    BamlTyUnknown::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlTyUnknown::GetClassData() const {
  return BamlTyUnknown_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<0, 0, 0, 0, 2>
BamlTyUnknown::_table_ = {
  {
    0,
    0,
    0, 0,
    offsetof(decltype(_table_), field_lookup_table),
    4294967295,
    offsetof(decltype(_table_), field_names),
    0,
    0,
    offsetof(decltype(_table_), field_names),
    BamlTyUnknown_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyUnknown>(),
    #endif
  }, {{
    {::_pbi::TcParser::MiniParse, {}},
  }}, {{
    65535, 65535
  }},
  {{
  }},
};
PROTOBUF_NOINLINE void BamlTyUnknown::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlTyUnknown::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlTyUnknown& this_ = static_cast<const BamlTyUnknown&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlTyUnknown::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlTyUnknown& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    target = stream->WriteRaw(
        this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).data(),
        static_cast<int>(this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size()), target);
  }
  return target;
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::size_t BamlTyUnknown::ByteSizeLong(const MessageLite& base) {
  const BamlTyUnknown& this_ = static_cast<const BamlTyUnknown&>(base);
#else
::size_t BamlTyUnknown::ByteSizeLong() const {
  const BamlTyUnknown& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void BamlTyUnknown::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlTyUnknown*>(&to_msg);
  auto& from = static_cast<const BamlTyUnknown&>(from_msg);
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlTyUnknown::CopyFrom(const BamlTyUnknown& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlTyUnknown::InternalSwap(BamlTyUnknown* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
}

class BamlTyLiteral::_Internal {
 public:
  static constexpr ::int32_t kOneofCaseOffset =
      PROTOBUF_FIELD_OFFSET(::baml_bridge::cffi::v1::BamlTyLiteral, _impl_._oneof_case_);
};

BamlTyLiteral::BamlTyLiteral(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyLiteral_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE BamlTyLiteral::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::BamlTyLiteral& from_msg)
      : literal_{},
        _cached_size_{0},
        _oneof_case_{from._oneof_case_[0]} {}

BamlTyLiteral::BamlTyLiteral(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const BamlTyLiteral& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyLiteral_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  BamlTyLiteral* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);
  switch (literal_case()) {
    case LITERAL_NOT_SET:
      break;
      case kStringValue:
        new (&_impl_.literal_.string_value_) decltype(_impl_.literal_.string_value_){arena, from._impl_.literal_.string_value_};
        break;
      case kIntValue:
        _impl_.literal_.int_value_ = from._impl_.literal_.int_value_;
        break;
      case kBoolValue:
        _impl_.literal_.bool_value_ = from._impl_.literal_.bool_value_;
        break;
      case kBigintValue:
        new (&_impl_.literal_.bigint_value_) decltype(_impl_.literal_.bigint_value_){arena, from._impl_.literal_.bigint_value_};
        break;
      case kFloatValue:
        new (&_impl_.literal_.float_value_) decltype(_impl_.literal_.float_value_){arena, from._impl_.literal_.float_value_};
        break;
  }

}
PROTOBUF_NDEBUG_INLINE BamlTyLiteral::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : literal_{},
        _cached_size_{0},
        _oneof_case_{} {}

inline void BamlTyLiteral::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
}
BamlTyLiteral::~BamlTyLiteral() {
  SharedDtor(*this);
}
inline void BamlTyLiteral::SharedDtor(MessageLite& self) {
  BamlTyLiteral& this_ = static_cast<BamlTyLiteral&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  if (this_.has_literal()) {
    this_.clear_literal();
  }
  this_._impl_.~Impl_();
}

void BamlTyLiteral::clear_literal() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  switch (literal_case()) {
    case kStringValue: {
      _impl_.literal_.string_value_.Destroy();
      break;
    }
    case kIntValue: {
      break;
    }
    case kBoolValue: {
      break;
    }
    case kBigintValue: {
      _impl_.literal_.bigint_value_.Destroy();
      break;
    }
    case kFloatValue: {
      _impl_.literal_.float_value_.Destroy();
      break;
    }
    case LITERAL_NOT_SET: {
      break;
    }
  }
  _impl_._oneof_case_[0] = LITERAL_NOT_SET;
}


inline void* PROTOBUF_NONNULL BamlTyLiteral::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlTyLiteral(arena);
}
constexpr auto BamlTyLiteral::InternalNewImpl_() {
  return ::google::protobuf::internal::MessageCreator::ZeroInit(sizeof(BamlTyLiteral),
                                            alignof(BamlTyLiteral));
}
constexpr auto BamlTyLiteral::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<34>{
      {
          &_BamlTyLiteral_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlTyLiteral::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlTyLiteral>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlTyLiteral::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlTyLiteral>(), &BamlTyLiteral::ByteSizeLong,
              &BamlTyLiteral::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlTyLiteral, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlTyLiteral",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<34> BamlTyLiteral_class_data_ =
    BamlTyLiteral::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlTyLiteral::GetClassData() const {
  return BamlTyLiteral_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<0, 5, 0, 77, 2>
BamlTyLiteral::_table_ = {
  {
    0,
    0,
    5, 0,
    offsetof(decltype(_table_), field_lookup_table),
    4294967264,
    offsetof(decltype(_table_), field_entries),
    5,
    0,
    offsetof(decltype(_table_), field_names),
    BamlTyLiteral_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyLiteral>(),
    #endif
  }, {{
    {::_pbi::TcParser::MiniParse, {}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(BamlTyLiteral, _impl_.literal_.string_value_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kUtf8String | ::_fl::kRepAString)},
    {PROTOBUF_FIELD_OFFSET(BamlTyLiteral, _impl_.literal_.int_value_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kInt64)},
    {PROTOBUF_FIELD_OFFSET(BamlTyLiteral, _impl_.literal_.bool_value_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kBool)},
    {PROTOBUF_FIELD_OFFSET(BamlTyLiteral, _impl_.literal_.bigint_value_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kUtf8String | ::_fl::kRepAString)},
    {PROTOBUF_FIELD_OFFSET(BamlTyLiteral, _impl_.literal_.float_value_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kUtf8String | ::_fl::kRepAString)},
  }},
  {{
    "\41\14\0\0\14\13\0\0"
    "baml_bridge.cffi.v1.BamlTyLiteral"
    "string_value"
    "bigint_value"
    "float_value"
  }},
};
PROTOBUF_NOINLINE void BamlTyLiteral::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  clear_literal();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlTyLiteral::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlTyLiteral& this_ = static_cast<const BamlTyLiteral&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlTyLiteral::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlTyLiteral& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  switch (this_.literal_case()) {
    case kStringValue: {
      const ::std::string& _s = this_._internal_string_value();
      ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
          _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.BamlTyLiteral.string_value");
      target = stream->WriteStringMaybeAliased(1, _s, target);
      break;
    }
    case kIntValue: {
      target =
          ::google::protobuf::internal::WireFormatLite::WriteInt64ToArrayWithField<2>(
              stream, this_._internal_int_value(), target);
      break;
    }
    case kBoolValue: {
      target = stream->EnsureSpace(target);
      target = ::_pbi::WireFormatLite::WriteBoolToArray(
          3, this_._internal_bool_value(), target);
      break;
    }
    case kBigintValue: {
      const ::std::string& _s = this_._internal_bigint_value();
      ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
          _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.BamlTyLiteral.bigint_value");
      target = stream->WriteStringMaybeAliased(4, _s, target);
      break;
    }
    case kFloatValue: {
      const ::std::string& _s = this_._internal_float_value();
      ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
          _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.BamlTyLiteral.float_value");
      target = stream->WriteStringMaybeAliased(5, _s, target);
      break;
    }
    default:
      break;
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    target = stream->WriteRaw(
        this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).data(),
        static_cast<int>(this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size()), target);
  }
  return target;
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::size_t BamlTyLiteral::ByteSizeLong(const MessageLite& base) {
  const BamlTyLiteral& this_ = static_cast<const BamlTyLiteral&>(base);
#else
::size_t BamlTyLiteral::ByteSizeLong() const {
  const BamlTyLiteral& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  switch (this_.literal_case()) {
    case kStringValue: {
      total_size += 1 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                      this_._internal_string_value());
      break;
    }
    case kIntValue: {
      total_size += ::_pbi::WireFormatLite::Int64SizePlusOne(
          this_._internal_int_value());
      break;
    }
    case kBoolValue: {
      total_size += 2;
      break;
    }
    case kBigintValue: {
      total_size += 1 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                      this_._internal_bigint_value());
      break;
    }
    case kFloatValue: {
      total_size += 1 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                      this_._internal_float_value());
      break;
    }
    case LITERAL_NOT_SET: {
      break;
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void BamlTyLiteral::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlTyLiteral*>(&to_msg);
  auto& from = static_cast<const BamlTyLiteral&>(from_msg);
  ::google::protobuf::Arena* arena = _this->GetArena();
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  if (const uint32_t oneof_from_case = from._impl_._oneof_case_[0]) {
    const uint32_t oneof_to_case = _this->_impl_._oneof_case_[0];
    const bool oneof_needs_init = oneof_to_case != oneof_from_case;
    if (oneof_needs_init) {
      if (oneof_to_case != 0) {
        _this->clear_literal();
      }
      _this->_impl_._oneof_case_[0] = oneof_from_case;
    }

    switch (oneof_from_case) {
      case kStringValue: {
        if (oneof_needs_init) {
          _this->_impl_.literal_.string_value_.InitDefault();
        }
        _this->_impl_.literal_.string_value_.Set(from._internal_string_value(), arena);
        break;
      }
      case kIntValue: {
        _this->_impl_.literal_.int_value_ = from._impl_.literal_.int_value_;
        break;
      }
      case kBoolValue: {
        _this->_impl_.literal_.bool_value_ = from._impl_.literal_.bool_value_;
        break;
      }
      case kBigintValue: {
        if (oneof_needs_init) {
          _this->_impl_.literal_.bigint_value_.InitDefault();
        }
        _this->_impl_.literal_.bigint_value_.Set(from._internal_bigint_value(), arena);
        break;
      }
      case kFloatValue: {
        if (oneof_needs_init) {
          _this->_impl_.literal_.float_value_.InitDefault();
        }
        _this->_impl_.literal_.float_value_.Set(from._internal_float_value(), arena);
        break;
      }
      case LITERAL_NOT_SET:
        break;
    }
  }
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlTyLiteral::CopyFrom(const BamlTyLiteral& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlTyLiteral::InternalSwap(BamlTyLiteral* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_.literal_, other->_impl_.literal_);
  swap(_impl_._oneof_case_[0], other->_impl_._oneof_case_[0]);
}

class BamlTyMedia::_Internal {
 public:
  using HasBits =
      decltype(::std::declval<BamlTyMedia>()._impl_._has_bits_);
  static constexpr ::int32_t kHasBitsOffset =
      8 * PROTOBUF_FIELD_OFFSET(BamlTyMedia, _impl_._has_bits_);
};

BamlTyMedia::BamlTyMedia(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyMedia_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
BamlTyMedia::BamlTyMedia(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlTyMedia& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyMedia_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(arena),
#endif
      _impl_(from._impl_) {
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
}
PROTOBUF_NDEBUG_INLINE BamlTyMedia::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : _cached_size_{0} {}

inline void BamlTyMedia::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
  _impl_.kind_ = {};
}
BamlTyMedia::~BamlTyMedia() {
  SharedDtor(*this);
}
inline void BamlTyMedia::SharedDtor(MessageLite& self) {
  BamlTyMedia& this_ = static_cast<BamlTyMedia&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  this_._impl_.~Impl_();
}

inline void* PROTOBUF_NONNULL BamlTyMedia::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlTyMedia(arena);
}
constexpr auto BamlTyMedia::InternalNewImpl_() {
  return ::google::protobuf::internal::MessageCreator::ZeroInit(sizeof(BamlTyMedia),
                                            alignof(BamlTyMedia));
}
constexpr auto BamlTyMedia::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<32>{
      {
          &_BamlTyMedia_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlTyMedia::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlTyMedia>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlTyMedia::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlTyMedia>(), &BamlTyMedia::ByteSizeLong,
              &BamlTyMedia::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlTyMedia, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlTyMedia",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<32> BamlTyMedia_class_data_ =
    BamlTyMedia::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlTyMedia::GetClassData() const {
  return BamlTyMedia_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<0, 1, 0, 0, 2>
BamlTyMedia::_table_ = {
  {
    PROTOBUF_FIELD_OFFSET(BamlTyMedia, _impl_._has_bits_),
    0,
    1, 0,
    offsetof(decltype(_table_), field_lookup_table),
    4294967294,
    offsetof(decltype(_table_), field_entries),
    1,
    0,
    offsetof(decltype(_table_), field_names),
    BamlTyMedia_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyMedia>(),
    #endif
  }, {{
    {::_pbi::TcParser::FastV32S1,
     {8, 0, 0, PROTOBUF_FIELD_OFFSET(BamlTyMedia, _impl_.kind_)}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(BamlTyMedia, _impl_.kind_), _Internal::kHasBitsOffset + 0, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kOpenEnum)},
  }},
  {{
  }},
};
PROTOBUF_NOINLINE void BamlTyMedia::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _impl_.kind_ = 0;
  _impl_._has_bits_.Clear();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlTyMedia::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlTyMedia& this_ = static_cast<const BamlTyMedia&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlTyMedia::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlTyMedia& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  if ((this_._impl_._has_bits_[0] & 0x00000001u) != 0) {
    if (this_._internal_kind() != 0) {
      target = stream->EnsureSpace(target);
      target = ::_pbi::WireFormatLite::WriteEnumToArray(
          1, this_._internal_kind(), target);
    }
  }

  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    target = stream->WriteRaw(
        this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).data(),
        static_cast<int>(this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size()), target);
  }
  return target;
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::size_t BamlTyMedia::ByteSizeLong(const MessageLite& base) {
  const BamlTyMedia& this_ = static_cast<const BamlTyMedia&>(base);
#else
::size_t BamlTyMedia::ByteSizeLong() const {
  const BamlTyMedia& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

   {
    cached_has_bits = this_._impl_._has_bits_[0];
    if ((cached_has_bits & 0x00000001u) != 0) {
      if (this_._internal_kind() != 0) {
        total_size += 1 +
                      ::_pbi::WireFormatLite::EnumSize(this_._internal_kind());
      }
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void BamlTyMedia::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlTyMedia*>(&to_msg);
  auto& from = static_cast<const BamlTyMedia&>(from_msg);
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = from._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000001u) != 0) {
    if (from._internal_kind() != 0) {
      _this->_impl_.kind_ = from._impl_.kind_;
    }
  }
  _this->_impl_._has_bits_[0] |= cached_has_bits;
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlTyMedia::CopyFrom(const BamlTyMedia& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlTyMedia::InternalSwap(BamlTyMedia* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_._has_bits_[0], other->_impl_._has_bits_[0]);
  swap(_impl_.kind_, other->_impl_.kind_);
}

class BamlTyInterface::_Internal {
 public:
  static constexpr ::int32_t kOneofCaseOffset =
      PROTOBUF_FIELD_OFFSET(::baml_bridge::cffi::v1::BamlTyInterface, _impl_._oneof_case_);
};

BamlTyInterface::BamlTyInterface(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyInterface_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE BamlTyInterface::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::BamlTyInterface& from_msg)
      : type_args_{visibility, arena, from.type_args_},
        bindings_{visibility, arena, from.bindings_},
        head_{},
        _cached_size_{0},
        _oneof_case_{from._oneof_case_[0]} {}

BamlTyInterface::BamlTyInterface(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const BamlTyInterface& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyInterface_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  BamlTyInterface* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);
  switch (head_case()) {
    case HEAD_NOT_SET:
      break;
      case kName:
        new (&_impl_.head_.name_) decltype(_impl_.head_.name_){arena, from._impl_.head_.name_};
        break;
      case kLive:
        _impl_.head_.live_ = from._impl_.head_.live_;
        break;
      case kAnonymousLabel:
        new (&_impl_.head_.anonymous_label_) decltype(_impl_.head_.anonymous_label_){arena, from._impl_.head_.anonymous_label_};
        break;
  }

}
PROTOBUF_NDEBUG_INLINE BamlTyInterface::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : type_args_{visibility, arena},
        bindings_{visibility, arena},
        head_{},
        _cached_size_{0},
        _oneof_case_{} {}

inline void BamlTyInterface::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
}
BamlTyInterface::~BamlTyInterface() {
  SharedDtor(*this);
}
inline void BamlTyInterface::SharedDtor(MessageLite& self) {
  BamlTyInterface& this_ = static_cast<BamlTyInterface&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  if (this_.has_head()) {
    this_.clear_head();
  }
  this_._impl_.~Impl_();
}

void BamlTyInterface::clear_head() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  switch (head_case()) {
    case kName: {
      _impl_.head_.name_.Destroy();
      break;
    }
    case kLive: {
      break;
    }
    case kAnonymousLabel: {
      _impl_.head_.anonymous_label_.Destroy();
      break;
    }
    case HEAD_NOT_SET: {
      break;
    }
  }
  _impl_._oneof_case_[0] = HEAD_NOT_SET;
}


inline void* PROTOBUF_NONNULL BamlTyInterface::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlTyInterface(arena);
}
constexpr auto BamlTyInterface::InternalNewImpl_() {
  constexpr auto arena_bits = ::google::protobuf::internal::EncodePlacementArenaOffsets({
      PROTOBUF_FIELD_OFFSET(BamlTyInterface, _impl_.type_args_) +
          decltype(BamlTyInterface::_impl_.type_args_)::
              InternalGetArenaOffset(
                  ::google::protobuf::MessageLite::internal_visibility()),
      PROTOBUF_FIELD_OFFSET(BamlTyInterface, _impl_.bindings_) +
          decltype(BamlTyInterface::_impl_.bindings_)::
              InternalGetArenaOffset(
                  ::google::protobuf::MessageLite::internal_visibility()),
  });
  if (arena_bits.has_value()) {
    return ::google::protobuf::internal::MessageCreator::ZeroInit(
        sizeof(BamlTyInterface), alignof(BamlTyInterface), *arena_bits);
  } else {
    return ::google::protobuf::internal::MessageCreator(&BamlTyInterface::PlacementNew_,
                                 sizeof(BamlTyInterface),
                                 alignof(BamlTyInterface));
  }
}
constexpr auto BamlTyInterface::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<36>{
      {
          &_BamlTyInterface_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlTyInterface::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlTyInterface>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlTyInterface::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlTyInterface>(), &BamlTyInterface::ByteSizeLong,
              &BamlTyInterface::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlTyInterface, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlTyInterface",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<36> BamlTyInterface_class_data_ =
    BamlTyInterface::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlTyInterface::GetClassData() const {
  return BamlTyInterface_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<1, 5, 2, 63, 2>
BamlTyInterface::_table_ = {
  {
    0,
    0,
    5, 8,
    offsetof(decltype(_table_), field_lookup_table),
    4294967264,
    offsetof(decltype(_table_), field_entries),
    5,
    2,
    offsetof(decltype(_table_), aux_entries),
    BamlTyInterface_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyInterface>(),
    #endif
  }, {{
    {::_pbi::TcParser::FastMtR1,
     {18, 63, 0, PROTOBUF_FIELD_OFFSET(BamlTyInterface, _impl_.type_args_)}},
    {::_pbi::TcParser::FastMtR1,
     {26, 63, 1, PROTOBUF_FIELD_OFFSET(BamlTyInterface, _impl_.bindings_)}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(BamlTyInterface, _impl_.head_.name_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kUtf8String | ::_fl::kRepAString)},
    {PROTOBUF_FIELD_OFFSET(BamlTyInterface, _impl_.type_args_), 0, 0,
    (0 | ::_fl::kFcRepeated | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlTyInterface, _impl_.bindings_), 0, 1,
    (0 | ::_fl::kFcRepeated | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlTyInterface, _impl_.head_.live_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kUInt64)},
    {PROTOBUF_FIELD_OFFSET(BamlTyInterface, _impl_.head_.anonymous_label_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kUtf8String | ::_fl::kRepAString)},
  }},
  {{
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTy>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyAssociatedBinding>()},
  }},
  {{
    "\43\4\0\0\0\17\0\0"
    "baml_bridge.cffi.v1.BamlTyInterface"
    "name"
    "anonymous_label"
  }},
};
PROTOBUF_NOINLINE void BamlTyInterface::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _impl_.type_args_.Clear();
  _impl_.bindings_.Clear();
  clear_head();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlTyInterface::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlTyInterface& this_ = static_cast<const BamlTyInterface&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlTyInterface::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlTyInterface& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  if (this_.head_case() == kName) {
    const ::std::string& _s = this_._internal_name();
    ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
        _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.BamlTyInterface.name");
    target = stream->WriteStringMaybeAliased(1, _s, target);
  }

  for (unsigned i = 0, n = static_cast<unsigned>(
                           this_._internal_type_args_size());
       i < n; i++) {
    const auto& repfield = this_._internal_type_args().Get(i);
    target =
        ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
            2, repfield, repfield.GetCachedSize(),
            target, stream);
  }

  for (unsigned i = 0, n = static_cast<unsigned>(
                           this_._internal_bindings_size());
       i < n; i++) {
    const auto& repfield = this_._internal_bindings().Get(i);
    target =
        ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
            3, repfield, repfield.GetCachedSize(),
            target, stream);
  }

  switch (this_.head_case()) {
    case kLive: {
      target = stream->EnsureSpace(target);
      target = ::_pbi::WireFormatLite::WriteUInt64ToArray(
          4, this_._internal_live(), target);
      break;
    }
    case kAnonymousLabel: {
      const ::std::string& _s = this_._internal_anonymous_label();
      ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
          _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.BamlTyInterface.anonymous_label");
      target = stream->WriteStringMaybeAliased(5, _s, target);
      break;
    }
    default:
      break;
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    target = stream->WriteRaw(
        this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).data(),
        static_cast<int>(this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size()), target);
  }
  return target;
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::size_t BamlTyInterface::ByteSizeLong(const MessageLite& base) {
  const BamlTyInterface& this_ = static_cast<const BamlTyInterface&>(base);
#else
::size_t BamlTyInterface::ByteSizeLong() const {
  const BamlTyInterface& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  ::_pbi::Prefetch5LinesFrom7Lines(&this_);
   {
    {
      total_size += 1UL * this_._internal_type_args_size();
      for (const auto& msg : this_._internal_type_args()) {
        total_size += ::google::protobuf::internal::WireFormatLite::MessageSize(msg);
      }
    }
    {
      total_size += 1UL * this_._internal_bindings_size();
      for (const auto& msg : this_._internal_bindings()) {
        total_size += ::google::protobuf::internal::WireFormatLite::MessageSize(msg);
      }
    }
  }
  switch (this_.head_case()) {
    case kName: {
      total_size += 1 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                      this_._internal_name());
      break;
    }
    case kLive: {
      total_size += ::_pbi::WireFormatLite::UInt64SizePlusOne(
          this_._internal_live());
      break;
    }
    case kAnonymousLabel: {
      total_size += 1 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                      this_._internal_anonymous_label());
      break;
    }
    case HEAD_NOT_SET: {
      break;
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void BamlTyInterface::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlTyInterface*>(&to_msg);
  auto& from = static_cast<const BamlTyInterface&>(from_msg);
  ::google::protobuf::Arena* arena = _this->GetArena();
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _this->_internal_mutable_type_args()->MergeFrom(
      from._internal_type_args());
  _this->_internal_mutable_bindings()->MergeFrom(
      from._internal_bindings());
  if (const uint32_t oneof_from_case = from._impl_._oneof_case_[0]) {
    const uint32_t oneof_to_case = _this->_impl_._oneof_case_[0];
    const bool oneof_needs_init = oneof_to_case != oneof_from_case;
    if (oneof_needs_init) {
      if (oneof_to_case != 0) {
        _this->clear_head();
      }
      _this->_impl_._oneof_case_[0] = oneof_from_case;
    }

    switch (oneof_from_case) {
      case kName: {
        if (oneof_needs_init) {
          _this->_impl_.head_.name_.InitDefault();
        }
        _this->_impl_.head_.name_.Set(from._internal_name(), arena);
        break;
      }
      case kLive: {
        _this->_impl_.head_.live_ = from._impl_.head_.live_;
        break;
      }
      case kAnonymousLabel: {
        if (oneof_needs_init) {
          _this->_impl_.head_.anonymous_label_.InitDefault();
        }
        _this->_impl_.head_.anonymous_label_.Set(from._internal_anonymous_label(), arena);
        break;
      }
      case HEAD_NOT_SET:
        break;
    }
  }
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlTyInterface::CopyFrom(const BamlTyInterface& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlTyInterface::InternalSwap(BamlTyInterface* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  _impl_.type_args_.InternalSwap(&other->_impl_.type_args_);
  _impl_.bindings_.InternalSwap(&other->_impl_.bindings_);
  swap(_impl_.head_, other->_impl_.head_);
  swap(_impl_._oneof_case_[0], other->_impl_._oneof_case_[0]);
}

class BamlTyAssociatedBinding::_Internal {
 public:
  using HasBits =
      decltype(::std::declval<BamlTyAssociatedBinding>()._impl_._has_bits_);
  static constexpr ::int32_t kHasBitsOffset =
      8 * PROTOBUF_FIELD_OFFSET(BamlTyAssociatedBinding, _impl_._has_bits_);
};

BamlTyAssociatedBinding::BamlTyAssociatedBinding(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyAssociatedBinding_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE BamlTyAssociatedBinding::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::BamlTyAssociatedBinding& from_msg)
      : _has_bits_{from._has_bits_},
        _cached_size_{0},
        name_(arena, from.name_) {}

BamlTyAssociatedBinding::BamlTyAssociatedBinding(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const BamlTyAssociatedBinding& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyAssociatedBinding_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  BamlTyAssociatedBinding* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);
  ::uint32_t cached_has_bits = _impl_._has_bits_[0];
  _impl_.ty_ = ((cached_has_bits & 0x00000002u) != 0)
                ? ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_)
                : nullptr;

}
PROTOBUF_NDEBUG_INLINE BamlTyAssociatedBinding::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : _cached_size_{0},
        name_(arena) {}

inline void BamlTyAssociatedBinding::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
  _impl_.ty_ = {};
}
BamlTyAssociatedBinding::~BamlTyAssociatedBinding() {
  SharedDtor(*this);
}
inline void BamlTyAssociatedBinding::SharedDtor(MessageLite& self) {
  BamlTyAssociatedBinding& this_ = static_cast<BamlTyAssociatedBinding&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  this_._impl_.name_.Destroy();
  delete this_._impl_.ty_;
  this_._impl_.~Impl_();
}

inline void* PROTOBUF_NONNULL BamlTyAssociatedBinding::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlTyAssociatedBinding(arena);
}
constexpr auto BamlTyAssociatedBinding::InternalNewImpl_() {
  return ::google::protobuf::internal::MessageCreator::CopyInit(sizeof(BamlTyAssociatedBinding),
                                            alignof(BamlTyAssociatedBinding));
}
constexpr auto BamlTyAssociatedBinding::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<44>{
      {
          &_BamlTyAssociatedBinding_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlTyAssociatedBinding::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlTyAssociatedBinding>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlTyAssociatedBinding::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlTyAssociatedBinding>(), &BamlTyAssociatedBinding::ByteSizeLong,
              &BamlTyAssociatedBinding::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlTyAssociatedBinding, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlTyAssociatedBinding",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<44> BamlTyAssociatedBinding_class_data_ =
    BamlTyAssociatedBinding::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlTyAssociatedBinding::GetClassData() const {
  return BamlTyAssociatedBinding_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<1, 2, 1, 56, 2>
BamlTyAssociatedBinding::_table_ = {
  {
    PROTOBUF_FIELD_OFFSET(BamlTyAssociatedBinding, _impl_._has_bits_),
    0,
    2, 8,
    offsetof(decltype(_table_), field_lookup_table),
    4294967292,
    offsetof(decltype(_table_), field_entries),
    2,
    1,
    offsetof(decltype(_table_), aux_entries),
    BamlTyAssociatedBinding_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyAssociatedBinding>(),
    #endif
  }, {{
    {::_pbi::TcParser::FastMtS1,
     {18, 1, 0, PROTOBUF_FIELD_OFFSET(BamlTyAssociatedBinding, _impl_.ty_)}},
    {::_pbi::TcParser::FastUS1,
     {10, 0, 0, PROTOBUF_FIELD_OFFSET(BamlTyAssociatedBinding, _impl_.name_)}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(BamlTyAssociatedBinding, _impl_.name_), _Internal::kHasBitsOffset + 0, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kUtf8String | ::_fl::kRepAString)},
    {PROTOBUF_FIELD_OFFSET(BamlTyAssociatedBinding, _impl_.ty_), _Internal::kHasBitsOffset + 1, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kMessage | ::_fl::kTvTable)},
  }},
  {{
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTy>()},
  }},
  {{
    "\53\4\0\0\0\0\0\0"
    "baml_bridge.cffi.v1.BamlTyAssociatedBinding"
    "name"
  }},
};
PROTOBUF_NOINLINE void BamlTyAssociatedBinding::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = _impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000003u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      _impl_.name_.ClearNonDefaultToEmpty();
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      ABSL_DCHECK(_impl_.ty_ != nullptr);
      _impl_.ty_->Clear();
    }
  }
  _impl_._has_bits_.Clear();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlTyAssociatedBinding::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlTyAssociatedBinding& this_ = static_cast<const BamlTyAssociatedBinding&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlTyAssociatedBinding::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlTyAssociatedBinding& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  if ((this_._impl_._has_bits_[0] & 0x00000001u) != 0) {
    if (!this_._internal_name().empty()) {
      const ::std::string& _s = this_._internal_name();
      ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
          _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.BamlTyAssociatedBinding.name");
      target = stream->WriteStringMaybeAliased(1, _s, target);
    }
  }

  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000002u) != 0) {
    target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
        2, *this_._impl_.ty_, this_._impl_.ty_->GetCachedSize(), target,
        stream);
  }

  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    target = stream->WriteRaw(
        this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).data(),
        static_cast<int>(this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size()), target);
  }
  return target;
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::size_t BamlTyAssociatedBinding::ByteSizeLong(const MessageLite& base) {
  const BamlTyAssociatedBinding& this_ = static_cast<const BamlTyAssociatedBinding&>(base);
#else
::size_t BamlTyAssociatedBinding::ByteSizeLong() const {
  const BamlTyAssociatedBinding& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  ::_pbi::Prefetch5LinesFrom7Lines(&this_);
  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000003u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      if (!this_._internal_name().empty()) {
        total_size += 1 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                        this_._internal_name());
      }
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.ty_);
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void BamlTyAssociatedBinding::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlTyAssociatedBinding*>(&to_msg);
  auto& from = static_cast<const BamlTyAssociatedBinding&>(from_msg);
  ::google::protobuf::Arena* arena = _this->GetArena();
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = from._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000003u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      if (!from._internal_name().empty()) {
        _this->_internal_set_name(from._internal_name());
      } else {
        if (_this->_impl_.name_.IsDefault()) {
          _this->_internal_set_name("");
        }
      }
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      ABSL_DCHECK(from._impl_.ty_ != nullptr);
      if (_this->_impl_.ty_ == nullptr) {
        _this->_impl_.ty_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_);
      } else {
        _this->_impl_.ty_->MergeFrom(*from._impl_.ty_);
      }
    }
  }
  _this->_impl_._has_bits_[0] |= cached_has_bits;
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlTyAssociatedBinding::CopyFrom(const BamlTyAssociatedBinding& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlTyAssociatedBinding::InternalSwap(BamlTyAssociatedBinding* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  auto* arena = GetArena();
  ABSL_DCHECK_EQ(arena, other->GetArena());
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_._has_bits_[0], other->_impl_._has_bits_[0]);
  ::_pbi::ArenaStringPtr::InternalSwap(&_impl_.name_, &other->_impl_.name_, arena);
  swap(_impl_.ty_, other->_impl_.ty_);
}

class BamlTyEnumVariant::_Internal {
 public:
  using HasBits =
      decltype(::std::declval<BamlTyEnumVariant>()._impl_._has_bits_);
  static constexpr ::int32_t kHasBitsOffset =
      8 * PROTOBUF_FIELD_OFFSET(BamlTyEnumVariant, _impl_._has_bits_);
  static constexpr ::int32_t kOneofCaseOffset =
      PROTOBUF_FIELD_OFFSET(::baml_bridge::cffi::v1::BamlTyEnumVariant, _impl_._oneof_case_);
};

BamlTyEnumVariant::BamlTyEnumVariant(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyEnumVariant_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE BamlTyEnumVariant::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::BamlTyEnumVariant& from_msg)
      : _has_bits_{from._has_bits_},
        _cached_size_{0},
        variant_(arena, from.variant_),
        head_{},
        _oneof_case_{from._oneof_case_[0]} {}

BamlTyEnumVariant::BamlTyEnumVariant(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const BamlTyEnumVariant& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyEnumVariant_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  BamlTyEnumVariant* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);
  switch (head_case()) {
    case HEAD_NOT_SET:
      break;
      case kName:
        new (&_impl_.head_.name_) decltype(_impl_.head_.name_){arena, from._impl_.head_.name_};
        break;
      case kLive:
        _impl_.head_.live_ = from._impl_.head_.live_;
        break;
      case kAnonymousLabel:
        new (&_impl_.head_.anonymous_label_) decltype(_impl_.head_.anonymous_label_){arena, from._impl_.head_.anonymous_label_};
        break;
  }

}
PROTOBUF_NDEBUG_INLINE BamlTyEnumVariant::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : _cached_size_{0},
        variant_(arena),
        head_{},
        _oneof_case_{} {}

inline void BamlTyEnumVariant::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
}
BamlTyEnumVariant::~BamlTyEnumVariant() {
  SharedDtor(*this);
}
inline void BamlTyEnumVariant::SharedDtor(MessageLite& self) {
  BamlTyEnumVariant& this_ = static_cast<BamlTyEnumVariant&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  this_._impl_.variant_.Destroy();
  if (this_.has_head()) {
    this_.clear_head();
  }
  this_._impl_.~Impl_();
}

void BamlTyEnumVariant::clear_head() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  switch (head_case()) {
    case kName: {
      _impl_.head_.name_.Destroy();
      break;
    }
    case kLive: {
      break;
    }
    case kAnonymousLabel: {
      _impl_.head_.anonymous_label_.Destroy();
      break;
    }
    case HEAD_NOT_SET: {
      break;
    }
  }
  _impl_._oneof_case_[0] = HEAD_NOT_SET;
}


inline void* PROTOBUF_NONNULL BamlTyEnumVariant::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlTyEnumVariant(arena);
}
constexpr auto BamlTyEnumVariant::InternalNewImpl_() {
  return ::google::protobuf::internal::MessageCreator::CopyInit(sizeof(BamlTyEnumVariant),
                                            alignof(BamlTyEnumVariant));
}
constexpr auto BamlTyEnumVariant::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<38>{
      {
          &_BamlTyEnumVariant_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlTyEnumVariant::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlTyEnumVariant>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlTyEnumVariant::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlTyEnumVariant>(), &BamlTyEnumVariant::ByteSizeLong,
              &BamlTyEnumVariant::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlTyEnumVariant, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlTyEnumVariant",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<38> BamlTyEnumVariant_class_data_ =
    BamlTyEnumVariant::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlTyEnumVariant::GetClassData() const {
  return BamlTyEnumVariant_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<0, 4, 0, 72, 2>
BamlTyEnumVariant::_table_ = {
  {
    PROTOBUF_FIELD_OFFSET(BamlTyEnumVariant, _impl_._has_bits_),
    0,
    4, 0,
    offsetof(decltype(_table_), field_lookup_table),
    4294967280,
    offsetof(decltype(_table_), field_entries),
    4,
    0,
    offsetof(decltype(_table_), field_names),
    BamlTyEnumVariant_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyEnumVariant>(),
    #endif
  }, {{
    {::_pbi::TcParser::FastUS1,
     {18, 0, 0, PROTOBUF_FIELD_OFFSET(BamlTyEnumVariant, _impl_.variant_)}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(BamlTyEnumVariant, _impl_.head_.name_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kUtf8String | ::_fl::kRepAString)},
    {PROTOBUF_FIELD_OFFSET(BamlTyEnumVariant, _impl_.variant_), _Internal::kHasBitsOffset + 0, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kUtf8String | ::_fl::kRepAString)},
    {PROTOBUF_FIELD_OFFSET(BamlTyEnumVariant, _impl_.head_.live_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kUInt64)},
    {PROTOBUF_FIELD_OFFSET(BamlTyEnumVariant, _impl_.head_.anonymous_label_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kUtf8String | ::_fl::kRepAString)},
  }},
  {{
    "\45\4\7\0\17\0\0\0"
    "baml_bridge.cffi.v1.BamlTyEnumVariant"
    "name"
    "variant"
    "anonymous_label"
  }},
};
PROTOBUF_NOINLINE void BamlTyEnumVariant::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = _impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000001u) != 0) {
    _impl_.variant_.ClearNonDefaultToEmpty();
  }
  clear_head();
  _impl_._has_bits_.Clear();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlTyEnumVariant::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlTyEnumVariant& this_ = static_cast<const BamlTyEnumVariant&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlTyEnumVariant::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlTyEnumVariant& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  if (this_.head_case() == kName) {
    const ::std::string& _s = this_._internal_name();
    ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
        _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.BamlTyEnumVariant.name");
    target = stream->WriteStringMaybeAliased(1, _s, target);
  }

  if ((this_._impl_._has_bits_[0] & 0x00000001u) != 0) {
    if (!this_._internal_variant().empty()) {
      const ::std::string& _s = this_._internal_variant();
      ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
          _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.BamlTyEnumVariant.variant");
      target = stream->WriteStringMaybeAliased(2, _s, target);
    }
  }

  switch (this_.head_case()) {
    case kLive: {
      target = stream->EnsureSpace(target);
      target = ::_pbi::WireFormatLite::WriteUInt64ToArray(
          3, this_._internal_live(), target);
      break;
    }
    case kAnonymousLabel: {
      const ::std::string& _s = this_._internal_anonymous_label();
      ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
          _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.BamlTyEnumVariant.anonymous_label");
      target = stream->WriteStringMaybeAliased(4, _s, target);
      break;
    }
    default:
      break;
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    target = stream->WriteRaw(
        this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).data(),
        static_cast<int>(this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size()), target);
  }
  return target;
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::size_t BamlTyEnumVariant::ByteSizeLong(const MessageLite& base) {
  const BamlTyEnumVariant& this_ = static_cast<const BamlTyEnumVariant&>(base);
#else
::size_t BamlTyEnumVariant::ByteSizeLong() const {
  const BamlTyEnumVariant& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

   {
    cached_has_bits = this_._impl_._has_bits_[0];
    if ((cached_has_bits & 0x00000001u) != 0) {
      if (!this_._internal_variant().empty()) {
        total_size += 1 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                        this_._internal_variant());
      }
    }
  }
  switch (this_.head_case()) {
    case kName: {
      total_size += 1 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                      this_._internal_name());
      break;
    }
    case kLive: {
      total_size += ::_pbi::WireFormatLite::UInt64SizePlusOne(
          this_._internal_live());
      break;
    }
    case kAnonymousLabel: {
      total_size += 1 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                      this_._internal_anonymous_label());
      break;
    }
    case HEAD_NOT_SET: {
      break;
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void BamlTyEnumVariant::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlTyEnumVariant*>(&to_msg);
  auto& from = static_cast<const BamlTyEnumVariant&>(from_msg);
  ::google::protobuf::Arena* arena = _this->GetArena();
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = from._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000001u) != 0) {
    if (!from._internal_variant().empty()) {
      _this->_internal_set_variant(from._internal_variant());
    } else {
      if (_this->_impl_.variant_.IsDefault()) {
        _this->_internal_set_variant("");
      }
    }
  }
  _this->_impl_._has_bits_[0] |= cached_has_bits;
  if (const uint32_t oneof_from_case = from._impl_._oneof_case_[0]) {
    const uint32_t oneof_to_case = _this->_impl_._oneof_case_[0];
    const bool oneof_needs_init = oneof_to_case != oneof_from_case;
    if (oneof_needs_init) {
      if (oneof_to_case != 0) {
        _this->clear_head();
      }
      _this->_impl_._oneof_case_[0] = oneof_from_case;
    }

    switch (oneof_from_case) {
      case kName: {
        if (oneof_needs_init) {
          _this->_impl_.head_.name_.InitDefault();
        }
        _this->_impl_.head_.name_.Set(from._internal_name(), arena);
        break;
      }
      case kLive: {
        _this->_impl_.head_.live_ = from._impl_.head_.live_;
        break;
      }
      case kAnonymousLabel: {
        if (oneof_needs_init) {
          _this->_impl_.head_.anonymous_label_.InitDefault();
        }
        _this->_impl_.head_.anonymous_label_.Set(from._internal_anonymous_label(), arena);
        break;
      }
      case HEAD_NOT_SET:
        break;
    }
  }
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlTyEnumVariant::CopyFrom(const BamlTyEnumVariant& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlTyEnumVariant::InternalSwap(BamlTyEnumVariant* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  auto* arena = GetArena();
  ABSL_DCHECK_EQ(arena, other->GetArena());
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_._has_bits_[0], other->_impl_._has_bits_[0]);
  ::_pbi::ArenaStringPtr::InternalSwap(&_impl_.variant_, &other->_impl_.variant_, arena);
  swap(_impl_.head_, other->_impl_.head_);
  swap(_impl_._oneof_case_[0], other->_impl_._oneof_case_[0]);
}

class BamlTyFunctionParam::_Internal {
 public:
  using HasBits =
      decltype(::std::declval<BamlTyFunctionParam>()._impl_._has_bits_);
  static constexpr ::int32_t kHasBitsOffset =
      8 * PROTOBUF_FIELD_OFFSET(BamlTyFunctionParam, _impl_._has_bits_);
};

BamlTyFunctionParam::BamlTyFunctionParam(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyFunctionParam_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE BamlTyFunctionParam::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::BamlTyFunctionParam& from_msg)
      : _has_bits_{from._has_bits_},
        _cached_size_{0},
        name_(arena, from.name_) {}

BamlTyFunctionParam::BamlTyFunctionParam(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const BamlTyFunctionParam& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyFunctionParam_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  BamlTyFunctionParam* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);
  ::uint32_t cached_has_bits = _impl_._has_bits_[0];
  _impl_.ty_ = ((cached_has_bits & 0x00000002u) != 0)
                ? ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_)
                : nullptr;
  _impl_.mode_ = from._impl_.mode_;

}
PROTOBUF_NDEBUG_INLINE BamlTyFunctionParam::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : _cached_size_{0},
        name_(arena) {}

inline void BamlTyFunctionParam::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
  ::memset(reinterpret_cast<char *>(&_impl_) +
               offsetof(Impl_, ty_),
           0,
           offsetof(Impl_, mode_) -
               offsetof(Impl_, ty_) +
               sizeof(Impl_::mode_));
}
BamlTyFunctionParam::~BamlTyFunctionParam() {
  SharedDtor(*this);
}
inline void BamlTyFunctionParam::SharedDtor(MessageLite& self) {
  BamlTyFunctionParam& this_ = static_cast<BamlTyFunctionParam&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  this_._impl_.name_.Destroy();
  delete this_._impl_.ty_;
  this_._impl_.~Impl_();
}

inline void* PROTOBUF_NONNULL BamlTyFunctionParam::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlTyFunctionParam(arena);
}
constexpr auto BamlTyFunctionParam::InternalNewImpl_() {
  return ::google::protobuf::internal::MessageCreator::CopyInit(sizeof(BamlTyFunctionParam),
                                            alignof(BamlTyFunctionParam));
}
constexpr auto BamlTyFunctionParam::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<40>{
      {
          &_BamlTyFunctionParam_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlTyFunctionParam::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlTyFunctionParam>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlTyFunctionParam::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlTyFunctionParam>(), &BamlTyFunctionParam::ByteSizeLong,
              &BamlTyFunctionParam::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlTyFunctionParam, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlTyFunctionParam",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<40> BamlTyFunctionParam_class_data_ =
    BamlTyFunctionParam::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlTyFunctionParam::GetClassData() const {
  return BamlTyFunctionParam_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<2, 3, 1, 52, 2>
BamlTyFunctionParam::_table_ = {
  {
    PROTOBUF_FIELD_OFFSET(BamlTyFunctionParam, _impl_._has_bits_),
    0,
    3, 24,
    offsetof(decltype(_table_), field_lookup_table),
    4294967288,
    offsetof(decltype(_table_), field_entries),
    3,
    1,
    offsetof(decltype(_table_), aux_entries),
    BamlTyFunctionParam_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyFunctionParam>(),
    #endif
  }, {{
    {::_pbi::TcParser::MiniParse, {}},
    {::_pbi::TcParser::FastUS1,
     {10, 0, 0, PROTOBUF_FIELD_OFFSET(BamlTyFunctionParam, _impl_.name_)}},
    {::_pbi::TcParser::FastMtS1,
     {18, 1, 0, PROTOBUF_FIELD_OFFSET(BamlTyFunctionParam, _impl_.ty_)}},
    {::_pbi::TcParser::FastV32S1,
     {24, 2, 0, PROTOBUF_FIELD_OFFSET(BamlTyFunctionParam, _impl_.mode_)}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(BamlTyFunctionParam, _impl_.name_), _Internal::kHasBitsOffset + 0, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kUtf8String | ::_fl::kRepAString)},
    {PROTOBUF_FIELD_OFFSET(BamlTyFunctionParam, _impl_.ty_), _Internal::kHasBitsOffset + 1, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlTyFunctionParam, _impl_.mode_), _Internal::kHasBitsOffset + 2, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kOpenEnum)},
  }},
  {{
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTy>()},
  }},
  {{
    "\47\4\0\0\0\0\0\0"
    "baml_bridge.cffi.v1.BamlTyFunctionParam"
    "name"
  }},
};
PROTOBUF_NOINLINE void BamlTyFunctionParam::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = _impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000003u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      _impl_.name_.ClearNonDefaultToEmpty();
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      ABSL_DCHECK(_impl_.ty_ != nullptr);
      _impl_.ty_->Clear();
    }
  }
  _impl_.mode_ = 0;
  _impl_._has_bits_.Clear();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlTyFunctionParam::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlTyFunctionParam& this_ = static_cast<const BamlTyFunctionParam&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlTyFunctionParam::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlTyFunctionParam& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000001u) != 0) {
    const ::std::string& _s = this_._internal_name();
    ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
        _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.BamlTyFunctionParam.name");
    target = stream->WriteStringMaybeAliased(1, _s, target);
  }

  if ((cached_has_bits & 0x00000002u) != 0) {
    target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
        2, *this_._impl_.ty_, this_._impl_.ty_->GetCachedSize(), target,
        stream);
  }

  if ((cached_has_bits & 0x00000004u) != 0) {
    if (this_._internal_mode() != 0) {
      target = stream->EnsureSpace(target);
      target = ::_pbi::WireFormatLite::WriteEnumToArray(
          3, this_._internal_mode(), target);
    }
  }

  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    target = stream->WriteRaw(
        this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).data(),
        static_cast<int>(this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size()), target);
  }
  return target;
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::size_t BamlTyFunctionParam::ByteSizeLong(const MessageLite& base) {
  const BamlTyFunctionParam& this_ = static_cast<const BamlTyFunctionParam&>(base);
#else
::size_t BamlTyFunctionParam::ByteSizeLong() const {
  const BamlTyFunctionParam& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  ::_pbi::Prefetch5LinesFrom7Lines(&this_);
  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000007u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      total_size += 1 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                      this_._internal_name());
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.ty_);
    }
    if ((cached_has_bits & 0x00000004u) != 0) {
      if (this_._internal_mode() != 0) {
        total_size += 1 +
                      ::_pbi::WireFormatLite::EnumSize(this_._internal_mode());
      }
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void BamlTyFunctionParam::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlTyFunctionParam*>(&to_msg);
  auto& from = static_cast<const BamlTyFunctionParam&>(from_msg);
  ::google::protobuf::Arena* arena = _this->GetArena();
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = from._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000007u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      _this->_internal_set_name(from._internal_name());
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      ABSL_DCHECK(from._impl_.ty_ != nullptr);
      if (_this->_impl_.ty_ == nullptr) {
        _this->_impl_.ty_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_);
      } else {
        _this->_impl_.ty_->MergeFrom(*from._impl_.ty_);
      }
    }
    if ((cached_has_bits & 0x00000004u) != 0) {
      if (from._internal_mode() != 0) {
        _this->_impl_.mode_ = from._impl_.mode_;
      }
    }
  }
  _this->_impl_._has_bits_[0] |= cached_has_bits;
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlTyFunctionParam::CopyFrom(const BamlTyFunctionParam& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlTyFunctionParam::InternalSwap(BamlTyFunctionParam* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  auto* arena = GetArena();
  ABSL_DCHECK_EQ(arena, other->GetArena());
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_._has_bits_[0], other->_impl_._has_bits_[0]);
  ::_pbi::ArenaStringPtr::InternalSwap(&_impl_.name_, &other->_impl_.name_, arena);
  ::google::protobuf::internal::memswap<
      PROTOBUF_FIELD_OFFSET(BamlTyFunctionParam, _impl_.mode_)
      + sizeof(BamlTyFunctionParam::_impl_.mode_)
      - PROTOBUF_FIELD_OFFSET(BamlTyFunctionParam, _impl_.ty_)>(
          reinterpret_cast<char*>(&_impl_.ty_),
          reinterpret_cast<char*>(&other->_impl_.ty_));
}

class BamlTyFunction::_Internal {
 public:
  using HasBits =
      decltype(::std::declval<BamlTyFunction>()._impl_._has_bits_);
  static constexpr ::int32_t kHasBitsOffset =
      8 * PROTOBUF_FIELD_OFFSET(BamlTyFunction, _impl_._has_bits_);
};

BamlTyFunction::BamlTyFunction(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyFunction_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE BamlTyFunction::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::BamlTyFunction& from_msg)
      : _has_bits_{from._has_bits_},
        _cached_size_{0},
        generic_params_{visibility, arena, from.generic_params_},
        params_{visibility, arena, from.params_} {}

BamlTyFunction::BamlTyFunction(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const BamlTyFunction& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyFunction_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  BamlTyFunction* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);
  ::uint32_t cached_has_bits = _impl_._has_bits_[0];
  _impl_.ret_ = ((cached_has_bits & 0x00000001u) != 0)
                ? ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ret_)
                : nullptr;
  _impl_.throws_ = ((cached_has_bits & 0x00000002u) != 0)
                ? ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.throws_)
                : nullptr;

}
PROTOBUF_NDEBUG_INLINE BamlTyFunction::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : _cached_size_{0},
        generic_params_{visibility, arena},
        params_{visibility, arena} {}

inline void BamlTyFunction::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
  ::memset(reinterpret_cast<char *>(&_impl_) +
               offsetof(Impl_, ret_),
           0,
           offsetof(Impl_, throws_) -
               offsetof(Impl_, ret_) +
               sizeof(Impl_::throws_));
}
BamlTyFunction::~BamlTyFunction() {
  SharedDtor(*this);
}
inline void BamlTyFunction::SharedDtor(MessageLite& self) {
  BamlTyFunction& this_ = static_cast<BamlTyFunction&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  delete this_._impl_.ret_;
  delete this_._impl_.throws_;
  this_._impl_.~Impl_();
}

inline void* PROTOBUF_NONNULL BamlTyFunction::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlTyFunction(arena);
}
constexpr auto BamlTyFunction::InternalNewImpl_() {
  constexpr auto arena_bits = ::google::protobuf::internal::EncodePlacementArenaOffsets({
      PROTOBUF_FIELD_OFFSET(BamlTyFunction, _impl_.generic_params_) +
          decltype(BamlTyFunction::_impl_.generic_params_)::
              InternalGetArenaOffset(
                  ::google::protobuf::MessageLite::internal_visibility()),
      PROTOBUF_FIELD_OFFSET(BamlTyFunction, _impl_.params_) +
          decltype(BamlTyFunction::_impl_.params_)::
              InternalGetArenaOffset(
                  ::google::protobuf::MessageLite::internal_visibility()),
  });
  if (arena_bits.has_value()) {
    return ::google::protobuf::internal::MessageCreator::ZeroInit(
        sizeof(BamlTyFunction), alignof(BamlTyFunction), *arena_bits);
  } else {
    return ::google::protobuf::internal::MessageCreator(&BamlTyFunction::PlacementNew_,
                                 sizeof(BamlTyFunction),
                                 alignof(BamlTyFunction));
  }
}
constexpr auto BamlTyFunction::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<35>{
      {
          &_BamlTyFunction_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlTyFunction::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlTyFunction>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlTyFunction::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlTyFunction>(), &BamlTyFunction::ByteSizeLong,
              &BamlTyFunction::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlTyFunction, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlTyFunction",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<35> BamlTyFunction_class_data_ =
    BamlTyFunction::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlTyFunction::GetClassData() const {
  return BamlTyFunction_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<3, 4, 3, 57, 2>
BamlTyFunction::_table_ = {
  {
    PROTOBUF_FIELD_OFFSET(BamlTyFunction, _impl_._has_bits_),
    0,
    5, 56,
    offsetof(decltype(_table_), field_lookup_table),
    4294967266,
    offsetof(decltype(_table_), field_entries),
    4,
    3,
    offsetof(decltype(_table_), aux_entries),
    BamlTyFunction_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyFunction>(),
    #endif
  }, {{
    {::_pbi::TcParser::MiniParse, {}},
    {::_pbi::TcParser::FastUR1,
     {10, 63, 0, PROTOBUF_FIELD_OFFSET(BamlTyFunction, _impl_.generic_params_)}},
    {::_pbi::TcParser::MiniParse, {}},
    {::_pbi::TcParser::FastMtR1,
     {26, 63, 0, PROTOBUF_FIELD_OFFSET(BamlTyFunction, _impl_.params_)}},
    {::_pbi::TcParser::FastMtS1,
     {34, 0, 1, PROTOBUF_FIELD_OFFSET(BamlTyFunction, _impl_.ret_)}},
    {::_pbi::TcParser::FastMtS1,
     {42, 1, 2, PROTOBUF_FIELD_OFFSET(BamlTyFunction, _impl_.throws_)}},
    {::_pbi::TcParser::MiniParse, {}},
    {::_pbi::TcParser::MiniParse, {}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(BamlTyFunction, _impl_.generic_params_), -1, 0,
    (0 | ::_fl::kFcRepeated | ::_fl::kUtf8String | ::_fl::kRepSString)},
    {PROTOBUF_FIELD_OFFSET(BamlTyFunction, _impl_.params_), -1, 0,
    (0 | ::_fl::kFcRepeated | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlTyFunction, _impl_.ret_), _Internal::kHasBitsOffset + 0, 1,
    (0 | ::_fl::kFcOptional | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlTyFunction, _impl_.throws_), _Internal::kHasBitsOffset + 1, 2,
    (0 | ::_fl::kFcOptional | ::_fl::kMessage | ::_fl::kTvTable)},
  }},
  {{
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyFunctionParam>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTy>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTy>()},
  }},
  {{
    "\42\16\0\0\0\0\0\0"
    "baml_bridge.cffi.v1.BamlTyFunction"
    "generic_params"
  }},
};
PROTOBUF_NOINLINE void BamlTyFunction::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _impl_.generic_params_.Clear();
  _impl_.params_.Clear();
  cached_has_bits = _impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000003u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      ABSL_DCHECK(_impl_.ret_ != nullptr);
      _impl_.ret_->Clear();
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      ABSL_DCHECK(_impl_.throws_ != nullptr);
      _impl_.throws_->Clear();
    }
  }
  _impl_._has_bits_.Clear();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlTyFunction::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlTyFunction& this_ = static_cast<const BamlTyFunction&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlTyFunction::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlTyFunction& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  for (int i = 0, n = this_._internal_generic_params_size(); i < n; ++i) {
    const auto& s = this_._internal_generic_params().Get(i);
    ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
        s.data(), static_cast<int>(s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.BamlTyFunction.generic_params");
    target = stream->WriteString(1, s, target);
  }

  for (unsigned i = 0, n = static_cast<unsigned>(
                           this_._internal_params_size());
       i < n; i++) {
    const auto& repfield = this_._internal_params().Get(i);
    target =
        ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
            3, repfield, repfield.GetCachedSize(),
            target, stream);
  }

  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000001u) != 0) {
    target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
        4, *this_._impl_.ret_, this_._impl_.ret_->GetCachedSize(), target,
        stream);
  }

  if ((cached_has_bits & 0x00000002u) != 0) {
    target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
        5, *this_._impl_.throws_, this_._impl_.throws_->GetCachedSize(), target,
        stream);
  }

  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    target = stream->WriteRaw(
        this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).data(),
        static_cast<int>(this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size()), target);
  }
  return target;
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::size_t BamlTyFunction::ByteSizeLong(const MessageLite& base) {
  const BamlTyFunction& this_ = static_cast<const BamlTyFunction&>(base);
#else
::size_t BamlTyFunction::ByteSizeLong() const {
  const BamlTyFunction& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  ::_pbi::Prefetch5LinesFrom7Lines(&this_);
   {
    {
      total_size +=
          1 * ::google::protobuf::internal::FromIntSize(this_._internal_generic_params().size());
      for (int i = 0, n = this_._internal_generic_params().size(); i < n; ++i) {
        total_size += ::google::protobuf::internal::WireFormatLite::StringSize(
            this_._internal_generic_params().Get(i));
      }
    }
    {
      total_size += 1UL * this_._internal_params_size();
      for (const auto& msg : this_._internal_params()) {
        total_size += ::google::protobuf::internal::WireFormatLite::MessageSize(msg);
      }
    }
  }
  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000003u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.ret_);
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.throws_);
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void BamlTyFunction::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlTyFunction*>(&to_msg);
  auto& from = static_cast<const BamlTyFunction&>(from_msg);
  ::google::protobuf::Arena* arena = _this->GetArena();
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _this->_internal_mutable_generic_params()->MergeFrom(from._internal_generic_params());
  _this->_internal_mutable_params()->MergeFrom(
      from._internal_params());
  cached_has_bits = from._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000003u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      ABSL_DCHECK(from._impl_.ret_ != nullptr);
      if (_this->_impl_.ret_ == nullptr) {
        _this->_impl_.ret_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ret_);
      } else {
        _this->_impl_.ret_->MergeFrom(*from._impl_.ret_);
      }
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      ABSL_DCHECK(from._impl_.throws_ != nullptr);
      if (_this->_impl_.throws_ == nullptr) {
        _this->_impl_.throws_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.throws_);
      } else {
        _this->_impl_.throws_->MergeFrom(*from._impl_.throws_);
      }
    }
  }
  _this->_impl_._has_bits_[0] |= cached_has_bits;
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlTyFunction::CopyFrom(const BamlTyFunction& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlTyFunction::InternalSwap(BamlTyFunction* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_._has_bits_[0], other->_impl_._has_bits_[0]);
  _impl_.generic_params_.InternalSwap(&other->_impl_.generic_params_);
  _impl_.params_.InternalSwap(&other->_impl_.params_);
  ::google::protobuf::internal::memswap<
      PROTOBUF_FIELD_OFFSET(BamlTyFunction, _impl_.throws_)
      + sizeof(BamlTyFunction::_impl_.throws_)
      - PROTOBUF_FIELD_OFFSET(BamlTyFunction, _impl_.ret_)>(
          reinterpret_cast<char*>(&_impl_.ret_),
          reinterpret_cast<char*>(&other->_impl_.ret_));
}

class BamlTyFuture::_Internal {
 public:
  using HasBits =
      decltype(::std::declval<BamlTyFuture>()._impl_._has_bits_);
  static constexpr ::int32_t kHasBitsOffset =
      8 * PROTOBUF_FIELD_OFFSET(BamlTyFuture, _impl_._has_bits_);
};

BamlTyFuture::BamlTyFuture(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyFuture_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE BamlTyFuture::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::BamlTyFuture& from_msg)
      : _has_bits_{from._has_bits_},
        _cached_size_{0} {}

BamlTyFuture::BamlTyFuture(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const BamlTyFuture& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyFuture_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  BamlTyFuture* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);
  ::uint32_t cached_has_bits = _impl_._has_bits_[0];
  _impl_.value_ = ((cached_has_bits & 0x00000001u) != 0)
                ? ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_)
                : nullptr;
  _impl_.error_ = ((cached_has_bits & 0x00000002u) != 0)
                ? ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.error_)
                : nullptr;

}
PROTOBUF_NDEBUG_INLINE BamlTyFuture::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : _cached_size_{0} {}

inline void BamlTyFuture::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
  ::memset(reinterpret_cast<char *>(&_impl_) +
               offsetof(Impl_, value_),
           0,
           offsetof(Impl_, error_) -
               offsetof(Impl_, value_) +
               sizeof(Impl_::error_));
}
BamlTyFuture::~BamlTyFuture() {
  SharedDtor(*this);
}
inline void BamlTyFuture::SharedDtor(MessageLite& self) {
  BamlTyFuture& this_ = static_cast<BamlTyFuture&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  delete this_._impl_.value_;
  delete this_._impl_.error_;
  this_._impl_.~Impl_();
}

inline void* PROTOBUF_NONNULL BamlTyFuture::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlTyFuture(arena);
}
constexpr auto BamlTyFuture::InternalNewImpl_() {
  return ::google::protobuf::internal::MessageCreator::ZeroInit(sizeof(BamlTyFuture),
                                            alignof(BamlTyFuture));
}
constexpr auto BamlTyFuture::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<33>{
      {
          &_BamlTyFuture_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlTyFuture::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlTyFuture>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlTyFuture::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlTyFuture>(), &BamlTyFuture::ByteSizeLong,
              &BamlTyFuture::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlTyFuture, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlTyFuture",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<33> BamlTyFuture_class_data_ =
    BamlTyFuture::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlTyFuture::GetClassData() const {
  return BamlTyFuture_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<1, 2, 2, 0, 2>
BamlTyFuture::_table_ = {
  {
    PROTOBUF_FIELD_OFFSET(BamlTyFuture, _impl_._has_bits_),
    0,
    2, 8,
    offsetof(decltype(_table_), field_lookup_table),
    4294967292,
    offsetof(decltype(_table_), field_entries),
    2,
    2,
    offsetof(decltype(_table_), aux_entries),
    BamlTyFuture_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyFuture>(),
    #endif
  }, {{
    {::_pbi::TcParser::FastMtS1,
     {18, 1, 1, PROTOBUF_FIELD_OFFSET(BamlTyFuture, _impl_.error_)}},
    {::_pbi::TcParser::FastMtS1,
     {10, 0, 0, PROTOBUF_FIELD_OFFSET(BamlTyFuture, _impl_.value_)}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(BamlTyFuture, _impl_.value_), _Internal::kHasBitsOffset + 0, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlTyFuture, _impl_.error_), _Internal::kHasBitsOffset + 1, 1,
    (0 | ::_fl::kFcOptional | ::_fl::kMessage | ::_fl::kTvTable)},
  }},
  {{
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTy>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTy>()},
  }},
  {{
  }},
};
PROTOBUF_NOINLINE void BamlTyFuture::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = _impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000003u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      ABSL_DCHECK(_impl_.value_ != nullptr);
      _impl_.value_->Clear();
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      ABSL_DCHECK(_impl_.error_ != nullptr);
      _impl_.error_->Clear();
    }
  }
  _impl_._has_bits_.Clear();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlTyFuture::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlTyFuture& this_ = static_cast<const BamlTyFuture&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlTyFuture::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlTyFuture& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000001u) != 0) {
    target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
        1, *this_._impl_.value_, this_._impl_.value_->GetCachedSize(), target,
        stream);
  }

  if ((cached_has_bits & 0x00000002u) != 0) {
    target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
        2, *this_._impl_.error_, this_._impl_.error_->GetCachedSize(), target,
        stream);
  }

  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    target = stream->WriteRaw(
        this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).data(),
        static_cast<int>(this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size()), target);
  }
  return target;
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::size_t BamlTyFuture::ByteSizeLong(const MessageLite& base) {
  const BamlTyFuture& this_ = static_cast<const BamlTyFuture&>(base);
#else
::size_t BamlTyFuture::ByteSizeLong() const {
  const BamlTyFuture& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  ::_pbi::Prefetch5LinesFrom7Lines(&this_);
  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000003u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.value_);
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.error_);
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void BamlTyFuture::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlTyFuture*>(&to_msg);
  auto& from = static_cast<const BamlTyFuture&>(from_msg);
  ::google::protobuf::Arena* arena = _this->GetArena();
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = from._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000003u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      ABSL_DCHECK(from._impl_.value_ != nullptr);
      if (_this->_impl_.value_ == nullptr) {
        _this->_impl_.value_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_);
      } else {
        _this->_impl_.value_->MergeFrom(*from._impl_.value_);
      }
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      ABSL_DCHECK(from._impl_.error_ != nullptr);
      if (_this->_impl_.error_ == nullptr) {
        _this->_impl_.error_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.error_);
      } else {
        _this->_impl_.error_->MergeFrom(*from._impl_.error_);
      }
    }
  }
  _this->_impl_._has_bits_[0] |= cached_has_bits;
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlTyFuture::CopyFrom(const BamlTyFuture& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlTyFuture::InternalSwap(BamlTyFuture* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_._has_bits_[0], other->_impl_._has_bits_[0]);
  ::google::protobuf::internal::memswap<
      PROTOBUF_FIELD_OFFSET(BamlTyFuture, _impl_.error_)
      + sizeof(BamlTyFuture::_impl_.error_)
      - PROTOBUF_FIELD_OFFSET(BamlTyFuture, _impl_.value_)>(
          reinterpret_cast<char*>(&_impl_.value_),
          reinterpret_cast<char*>(&other->_impl_.value_));
}

class BamlTyMetaType::_Internal {
 public:
};

BamlTyMetaType::BamlTyMetaType(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyMetaType_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
BamlTyMetaType::BamlTyMetaType(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlTyMetaType& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyMetaType_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(arena),
#endif
      _impl_(from._impl_) {
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
}
PROTOBUF_NDEBUG_INLINE BamlTyMetaType::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : _cached_size_{0} {}

inline void BamlTyMetaType::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
}
BamlTyMetaType::~BamlTyMetaType() {
  SharedDtor(*this);
}
inline void BamlTyMetaType::SharedDtor(MessageLite& self) {
  BamlTyMetaType& this_ = static_cast<BamlTyMetaType&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  this_._impl_.~Impl_();
}

inline void* PROTOBUF_NONNULL BamlTyMetaType::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlTyMetaType(arena);
}
constexpr auto BamlTyMetaType::InternalNewImpl_() {
  return ::google::protobuf::internal::MessageCreator::ZeroInit(sizeof(BamlTyMetaType),
                                            alignof(BamlTyMetaType));
}
constexpr auto BamlTyMetaType::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<35>{
      {
          &_BamlTyMetaType_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlTyMetaType::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlTyMetaType>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlTyMetaType::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlTyMetaType>(), &BamlTyMetaType::ByteSizeLong,
              &BamlTyMetaType::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlTyMetaType, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlTyMetaType",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<35> BamlTyMetaType_class_data_ =
    BamlTyMetaType::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlTyMetaType::GetClassData() const {
  return BamlTyMetaType_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<0, 0, 0, 0, 2>
BamlTyMetaType::_table_ = {
  {
    0,
    0,
    0, 0,
    offsetof(decltype(_table_), field_lookup_table),
    4294967295,
    offsetof(decltype(_table_), field_names),
    0,
    0,
    offsetof(decltype(_table_), field_names),
    BamlTyMetaType_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyMetaType>(),
    #endif
  }, {{
    {::_pbi::TcParser::MiniParse, {}},
  }}, {{
    65535, 65535
  }},
  {{
  }},
};
PROTOBUF_NOINLINE void BamlTyMetaType::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlTyMetaType::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlTyMetaType& this_ = static_cast<const BamlTyMetaType&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlTyMetaType::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlTyMetaType& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    target = stream->WriteRaw(
        this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).data(),
        static_cast<int>(this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size()), target);
  }
  return target;
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::size_t BamlTyMetaType::ByteSizeLong(const MessageLite& base) {
  const BamlTyMetaType& this_ = static_cast<const BamlTyMetaType&>(base);
#else
::size_t BamlTyMetaType::ByteSizeLong() const {
  const BamlTyMetaType& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void BamlTyMetaType::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlTyMetaType*>(&to_msg);
  auto& from = static_cast<const BamlTyMetaType&>(from_msg);
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlTyMetaType::CopyFrom(const BamlTyMetaType& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlTyMetaType::InternalSwap(BamlTyMetaType* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
}

class BamlTyResource::_Internal {
 public:
};

BamlTyResource::BamlTyResource(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyResource_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
BamlTyResource::BamlTyResource(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlTyResource& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyResource_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(arena),
#endif
      _impl_(from._impl_) {
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
}
PROTOBUF_NDEBUG_INLINE BamlTyResource::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : _cached_size_{0} {}

inline void BamlTyResource::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
}
BamlTyResource::~BamlTyResource() {
  SharedDtor(*this);
}
inline void BamlTyResource::SharedDtor(MessageLite& self) {
  BamlTyResource& this_ = static_cast<BamlTyResource&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  this_._impl_.~Impl_();
}

inline void* PROTOBUF_NONNULL BamlTyResource::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlTyResource(arena);
}
constexpr auto BamlTyResource::InternalNewImpl_() {
  return ::google::protobuf::internal::MessageCreator::ZeroInit(sizeof(BamlTyResource),
                                            alignof(BamlTyResource));
}
constexpr auto BamlTyResource::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<35>{
      {
          &_BamlTyResource_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlTyResource::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlTyResource>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlTyResource::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlTyResource>(), &BamlTyResource::ByteSizeLong,
              &BamlTyResource::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlTyResource, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlTyResource",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<35> BamlTyResource_class_data_ =
    BamlTyResource::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlTyResource::GetClassData() const {
  return BamlTyResource_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<0, 0, 0, 0, 2>
BamlTyResource::_table_ = {
  {
    0,
    0,
    0, 0,
    offsetof(decltype(_table_), field_lookup_table),
    4294967295,
    offsetof(decltype(_table_), field_names),
    0,
    0,
    offsetof(decltype(_table_), field_names),
    BamlTyResource_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyResource>(),
    #endif
  }, {{
    {::_pbi::TcParser::MiniParse, {}},
  }}, {{
    65535, 65535
  }},
  {{
  }},
};
PROTOBUF_NOINLINE void BamlTyResource::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlTyResource::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlTyResource& this_ = static_cast<const BamlTyResource&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlTyResource::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlTyResource& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    target = stream->WriteRaw(
        this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).data(),
        static_cast<int>(this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size()), target);
  }
  return target;
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::size_t BamlTyResource::ByteSizeLong(const MessageLite& base) {
  const BamlTyResource& this_ = static_cast<const BamlTyResource&>(base);
#else
::size_t BamlTyResource::ByteSizeLong() const {
  const BamlTyResource& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void BamlTyResource::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlTyResource*>(&to_msg);
  auto& from = static_cast<const BamlTyResource&>(from_msg);
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlTyResource::CopyFrom(const BamlTyResource& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlTyResource::InternalSwap(BamlTyResource* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
}

class BamlTyPromptAst::_Internal {
 public:
};

BamlTyPromptAst::BamlTyPromptAst(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyPromptAst_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
BamlTyPromptAst::BamlTyPromptAst(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlTyPromptAst& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyPromptAst_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(arena),
#endif
      _impl_(from._impl_) {
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
}
PROTOBUF_NDEBUG_INLINE BamlTyPromptAst::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : _cached_size_{0} {}

inline void BamlTyPromptAst::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
}
BamlTyPromptAst::~BamlTyPromptAst() {
  SharedDtor(*this);
}
inline void BamlTyPromptAst::SharedDtor(MessageLite& self) {
  BamlTyPromptAst& this_ = static_cast<BamlTyPromptAst&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  this_._impl_.~Impl_();
}

inline void* PROTOBUF_NONNULL BamlTyPromptAst::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlTyPromptAst(arena);
}
constexpr auto BamlTyPromptAst::InternalNewImpl_() {
  return ::google::protobuf::internal::MessageCreator::ZeroInit(sizeof(BamlTyPromptAst),
                                            alignof(BamlTyPromptAst));
}
constexpr auto BamlTyPromptAst::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<36>{
      {
          &_BamlTyPromptAst_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlTyPromptAst::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlTyPromptAst>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlTyPromptAst::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlTyPromptAst>(), &BamlTyPromptAst::ByteSizeLong,
              &BamlTyPromptAst::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlTyPromptAst, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlTyPromptAst",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<36> BamlTyPromptAst_class_data_ =
    BamlTyPromptAst::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlTyPromptAst::GetClassData() const {
  return BamlTyPromptAst_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<0, 0, 0, 0, 2>
BamlTyPromptAst::_table_ = {
  {
    0,
    0,
    0, 0,
    offsetof(decltype(_table_), field_lookup_table),
    4294967295,
    offsetof(decltype(_table_), field_names),
    0,
    0,
    offsetof(decltype(_table_), field_names),
    BamlTyPromptAst_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyPromptAst>(),
    #endif
  }, {{
    {::_pbi::TcParser::MiniParse, {}},
  }}, {{
    65535, 65535
  }},
  {{
  }},
};
PROTOBUF_NOINLINE void BamlTyPromptAst::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlTyPromptAst::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlTyPromptAst& this_ = static_cast<const BamlTyPromptAst&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlTyPromptAst::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlTyPromptAst& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    target = stream->WriteRaw(
        this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).data(),
        static_cast<int>(this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size()), target);
  }
  return target;
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::size_t BamlTyPromptAst::ByteSizeLong(const MessageLite& base) {
  const BamlTyPromptAst& this_ = static_cast<const BamlTyPromptAst&>(base);
#else
::size_t BamlTyPromptAst::ByteSizeLong() const {
  const BamlTyPromptAst& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void BamlTyPromptAst::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlTyPromptAst*>(&to_msg);
  auto& from = static_cast<const BamlTyPromptAst&>(from_msg);
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlTyPromptAst::CopyFrom(const BamlTyPromptAst& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlTyPromptAst::InternalSwap(BamlTyPromptAst* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
}

class BamlTyTypeVar::_Internal {
 public:
  using HasBits =
      decltype(::std::declval<BamlTyTypeVar>()._impl_._has_bits_);
  static constexpr ::int32_t kHasBitsOffset =
      8 * PROTOBUF_FIELD_OFFSET(BamlTyTypeVar, _impl_._has_bits_);
};

BamlTyTypeVar::BamlTyTypeVar(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyTypeVar_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE BamlTyTypeVar::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::BamlTyTypeVar& from_msg)
      : _has_bits_{from._has_bits_},
        _cached_size_{0},
        name_(arena, from.name_) {}

BamlTyTypeVar::BamlTyTypeVar(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const BamlTyTypeVar& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyTypeVar_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  BamlTyTypeVar* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);
  _impl_.index_ = from._impl_.index_;

}
PROTOBUF_NDEBUG_INLINE BamlTyTypeVar::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : _cached_size_{0},
        name_(arena) {}

inline void BamlTyTypeVar::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
  _impl_.index_ = {};
}
BamlTyTypeVar::~BamlTyTypeVar() {
  SharedDtor(*this);
}
inline void BamlTyTypeVar::SharedDtor(MessageLite& self) {
  BamlTyTypeVar& this_ = static_cast<BamlTyTypeVar&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  this_._impl_.name_.Destroy();
  this_._impl_.~Impl_();
}

inline void* PROTOBUF_NONNULL BamlTyTypeVar::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlTyTypeVar(arena);
}
constexpr auto BamlTyTypeVar::InternalNewImpl_() {
  return ::google::protobuf::internal::MessageCreator::CopyInit(sizeof(BamlTyTypeVar),
                                            alignof(BamlTyTypeVar));
}
constexpr auto BamlTyTypeVar::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<34>{
      {
          &_BamlTyTypeVar_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlTyTypeVar::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlTyTypeVar>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlTyTypeVar::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlTyTypeVar>(), &BamlTyTypeVar::ByteSizeLong,
              &BamlTyTypeVar::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlTyTypeVar, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlTyTypeVar",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<34> BamlTyTypeVar_class_data_ =
    BamlTyTypeVar::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlTyTypeVar::GetClassData() const {
  return BamlTyTypeVar_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<1, 2, 0, 46, 2>
BamlTyTypeVar::_table_ = {
  {
    PROTOBUF_FIELD_OFFSET(BamlTyTypeVar, _impl_._has_bits_),
    0,
    2, 8,
    offsetof(decltype(_table_), field_lookup_table),
    4294967292,
    offsetof(decltype(_table_), field_entries),
    2,
    0,
    offsetof(decltype(_table_), field_names),
    BamlTyTypeVar_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyTypeVar>(),
    #endif
  }, {{
    {::_pbi::TcParser::FastV32S1,
     {16, 1, 0, PROTOBUF_FIELD_OFFSET(BamlTyTypeVar, _impl_.index_)}},
    {::_pbi::TcParser::FastUS1,
     {10, 0, 0, PROTOBUF_FIELD_OFFSET(BamlTyTypeVar, _impl_.name_)}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(BamlTyTypeVar, _impl_.name_), _Internal::kHasBitsOffset + 0, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kUtf8String | ::_fl::kRepAString)},
    {PROTOBUF_FIELD_OFFSET(BamlTyTypeVar, _impl_.index_), _Internal::kHasBitsOffset + 1, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kUInt32)},
  }},
  {{
    "\41\4\0\0\0\0\0\0"
    "baml_bridge.cffi.v1.BamlTyTypeVar"
    "name"
  }},
};
PROTOBUF_NOINLINE void BamlTyTypeVar::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = _impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000001u) != 0) {
    _impl_.name_.ClearNonDefaultToEmpty();
  }
  _impl_.index_ = 0u;
  _impl_._has_bits_.Clear();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlTyTypeVar::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlTyTypeVar& this_ = static_cast<const BamlTyTypeVar&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlTyTypeVar::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlTyTypeVar& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  if ((this_._impl_._has_bits_[0] & 0x00000001u) != 0) {
    if (!this_._internal_name().empty()) {
      const ::std::string& _s = this_._internal_name();
      ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
          _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.BamlTyTypeVar.name");
      target = stream->WriteStringMaybeAliased(1, _s, target);
    }
  }

  if ((this_._impl_._has_bits_[0] & 0x00000002u) != 0) {
    if (this_._internal_index() != 0) {
      target = stream->EnsureSpace(target);
      target = ::_pbi::WireFormatLite::WriteUInt32ToArray(
          2, this_._internal_index(), target);
    }
  }

  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    target = stream->WriteRaw(
        this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).data(),
        static_cast<int>(this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size()), target);
  }
  return target;
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::size_t BamlTyTypeVar::ByteSizeLong(const MessageLite& base) {
  const BamlTyTypeVar& this_ = static_cast<const BamlTyTypeVar&>(base);
#else
::size_t BamlTyTypeVar::ByteSizeLong() const {
  const BamlTyTypeVar& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  ::_pbi::Prefetch5LinesFrom7Lines(&this_);
  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000003u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      if (!this_._internal_name().empty()) {
        total_size += 1 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                        this_._internal_name());
      }
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      if (this_._internal_index() != 0) {
        total_size += ::_pbi::WireFormatLite::UInt32SizePlusOne(
            this_._internal_index());
      }
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void BamlTyTypeVar::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlTyTypeVar*>(&to_msg);
  auto& from = static_cast<const BamlTyTypeVar&>(from_msg);
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = from._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000003u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      if (!from._internal_name().empty()) {
        _this->_internal_set_name(from._internal_name());
      } else {
        if (_this->_impl_.name_.IsDefault()) {
          _this->_internal_set_name("");
        }
      }
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      if (from._internal_index() != 0) {
        _this->_impl_.index_ = from._impl_.index_;
      }
    }
  }
  _this->_impl_._has_bits_[0] |= cached_has_bits;
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlTyTypeVar::CopyFrom(const BamlTyTypeVar& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlTyTypeVar::InternalSwap(BamlTyTypeVar* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  auto* arena = GetArena();
  ABSL_DCHECK_EQ(arena, other->GetArena());
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_._has_bits_[0], other->_impl_._has_bits_[0]);
  ::_pbi::ArenaStringPtr::InternalSwap(&_impl_.name_, &other->_impl_.name_, arena);
  swap(_impl_.index_, other->_impl_.index_);
}

class BamlTyAssociatedTypeProjection::_Internal {
 public:
  using HasBits =
      decltype(::std::declval<BamlTyAssociatedTypeProjection>()._impl_._has_bits_);
  static constexpr ::int32_t kHasBitsOffset =
      8 * PROTOBUF_FIELD_OFFSET(BamlTyAssociatedTypeProjection, _impl_._has_bits_);
};

BamlTyAssociatedTypeProjection::BamlTyAssociatedTypeProjection(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyAssociatedTypeProjection_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE BamlTyAssociatedTypeProjection::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::BamlTyAssociatedTypeProjection& from_msg)
      : _has_bits_{from._has_bits_},
        _cached_size_{0},
        member_(arena, from.member_) {}

BamlTyAssociatedTypeProjection::BamlTyAssociatedTypeProjection(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const BamlTyAssociatedTypeProjection& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyAssociatedTypeProjection_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  BamlTyAssociatedTypeProjection* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);
  ::uint32_t cached_has_bits = _impl_._has_bits_[0];
  _impl_.base_ = ((cached_has_bits & 0x00000002u) != 0)
                ? ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.base_)
                : nullptr;
  _impl_.interface_ = ((cached_has_bits & 0x00000004u) != 0)
                ? ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.interface_)
                : nullptr;

}
PROTOBUF_NDEBUG_INLINE BamlTyAssociatedTypeProjection::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : _cached_size_{0},
        member_(arena) {}

inline void BamlTyAssociatedTypeProjection::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
  ::memset(reinterpret_cast<char *>(&_impl_) +
               offsetof(Impl_, base_),
           0,
           offsetof(Impl_, interface_) -
               offsetof(Impl_, base_) +
               sizeof(Impl_::interface_));
}
BamlTyAssociatedTypeProjection::~BamlTyAssociatedTypeProjection() {
  SharedDtor(*this);
}
inline void BamlTyAssociatedTypeProjection::SharedDtor(MessageLite& self) {
  BamlTyAssociatedTypeProjection& this_ = static_cast<BamlTyAssociatedTypeProjection&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  this_._impl_.member_.Destroy();
  delete this_._impl_.base_;
  delete this_._impl_.interface_;
  this_._impl_.~Impl_();
}

inline void* PROTOBUF_NONNULL BamlTyAssociatedTypeProjection::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlTyAssociatedTypeProjection(arena);
}
constexpr auto BamlTyAssociatedTypeProjection::InternalNewImpl_() {
  return ::google::protobuf::internal::MessageCreator::CopyInit(sizeof(BamlTyAssociatedTypeProjection),
                                            alignof(BamlTyAssociatedTypeProjection));
}
constexpr auto BamlTyAssociatedTypeProjection::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<51>{
      {
          &_BamlTyAssociatedTypeProjection_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlTyAssociatedTypeProjection::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlTyAssociatedTypeProjection>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlTyAssociatedTypeProjection::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlTyAssociatedTypeProjection>(), &BamlTyAssociatedTypeProjection::ByteSizeLong,
              &BamlTyAssociatedTypeProjection::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlTyAssociatedTypeProjection, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlTyAssociatedTypeProjection",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<51> BamlTyAssociatedTypeProjection_class_data_ =
    BamlTyAssociatedTypeProjection::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlTyAssociatedTypeProjection::GetClassData() const {
  return BamlTyAssociatedTypeProjection_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<2, 3, 2, 65, 2>
BamlTyAssociatedTypeProjection::_table_ = {
  {
    PROTOBUF_FIELD_OFFSET(BamlTyAssociatedTypeProjection, _impl_._has_bits_),
    0,
    3, 24,
    offsetof(decltype(_table_), field_lookup_table),
    4294967288,
    offsetof(decltype(_table_), field_entries),
    3,
    2,
    offsetof(decltype(_table_), aux_entries),
    BamlTyAssociatedTypeProjection_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyAssociatedTypeProjection>(),
    #endif
  }, {{
    {::_pbi::TcParser::MiniParse, {}},
    {::_pbi::TcParser::FastMtS1,
     {10, 1, 0, PROTOBUF_FIELD_OFFSET(BamlTyAssociatedTypeProjection, _impl_.base_)}},
    {::_pbi::TcParser::FastMtS1,
     {18, 2, 1, PROTOBUF_FIELD_OFFSET(BamlTyAssociatedTypeProjection, _impl_.interface_)}},
    {::_pbi::TcParser::FastUS1,
     {26, 0, 0, PROTOBUF_FIELD_OFFSET(BamlTyAssociatedTypeProjection, _impl_.member_)}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(BamlTyAssociatedTypeProjection, _impl_.base_), _Internal::kHasBitsOffset + 1, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlTyAssociatedTypeProjection, _impl_.interface_), _Internal::kHasBitsOffset + 2, 1,
    (0 | ::_fl::kFcOptional | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlTyAssociatedTypeProjection, _impl_.member_), _Internal::kHasBitsOffset + 0, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kUtf8String | ::_fl::kRepAString)},
  }},
  {{
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTy>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTy>()},
  }},
  {{
    "\62\0\0\6\0\0\0\0"
    "baml_bridge.cffi.v1.BamlTyAssociatedTypeProjection"
    "member"
  }},
};
PROTOBUF_NOINLINE void BamlTyAssociatedTypeProjection::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = _impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000007u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      _impl_.member_.ClearNonDefaultToEmpty();
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      ABSL_DCHECK(_impl_.base_ != nullptr);
      _impl_.base_->Clear();
    }
    if ((cached_has_bits & 0x00000004u) != 0) {
      ABSL_DCHECK(_impl_.interface_ != nullptr);
      _impl_.interface_->Clear();
    }
  }
  _impl_._has_bits_.Clear();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlTyAssociatedTypeProjection::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlTyAssociatedTypeProjection& this_ = static_cast<const BamlTyAssociatedTypeProjection&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlTyAssociatedTypeProjection::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlTyAssociatedTypeProjection& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000002u) != 0) {
    target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
        1, *this_._impl_.base_, this_._impl_.base_->GetCachedSize(), target,
        stream);
  }

  if ((cached_has_bits & 0x00000004u) != 0) {
    target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
        2, *this_._impl_.interface_, this_._impl_.interface_->GetCachedSize(), target,
        stream);
  }

  if ((cached_has_bits & 0x00000001u) != 0) {
    if (!this_._internal_member().empty()) {
      const ::std::string& _s = this_._internal_member();
      ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
          _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.BamlTyAssociatedTypeProjection.member");
      target = stream->WriteStringMaybeAliased(3, _s, target);
    }
  }

  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    target = stream->WriteRaw(
        this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).data(),
        static_cast<int>(this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size()), target);
  }
  return target;
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::size_t BamlTyAssociatedTypeProjection::ByteSizeLong(const MessageLite& base) {
  const BamlTyAssociatedTypeProjection& this_ = static_cast<const BamlTyAssociatedTypeProjection&>(base);
#else
::size_t BamlTyAssociatedTypeProjection::ByteSizeLong() const {
  const BamlTyAssociatedTypeProjection& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  ::_pbi::Prefetch5LinesFrom7Lines(&this_);
  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000007u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      if (!this_._internal_member().empty()) {
        total_size += 1 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                        this_._internal_member());
      }
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.base_);
    }
    if ((cached_has_bits & 0x00000004u) != 0) {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.interface_);
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void BamlTyAssociatedTypeProjection::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlTyAssociatedTypeProjection*>(&to_msg);
  auto& from = static_cast<const BamlTyAssociatedTypeProjection&>(from_msg);
  ::google::protobuf::Arena* arena = _this->GetArena();
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = from._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000007u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      if (!from._internal_member().empty()) {
        _this->_internal_set_member(from._internal_member());
      } else {
        if (_this->_impl_.member_.IsDefault()) {
          _this->_internal_set_member("");
        }
      }
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      ABSL_DCHECK(from._impl_.base_ != nullptr);
      if (_this->_impl_.base_ == nullptr) {
        _this->_impl_.base_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.base_);
      } else {
        _this->_impl_.base_->MergeFrom(*from._impl_.base_);
      }
    }
    if ((cached_has_bits & 0x00000004u) != 0) {
      ABSL_DCHECK(from._impl_.interface_ != nullptr);
      if (_this->_impl_.interface_ == nullptr) {
        _this->_impl_.interface_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.interface_);
      } else {
        _this->_impl_.interface_->MergeFrom(*from._impl_.interface_);
      }
    }
  }
  _this->_impl_._has_bits_[0] |= cached_has_bits;
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlTyAssociatedTypeProjection::CopyFrom(const BamlTyAssociatedTypeProjection& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlTyAssociatedTypeProjection::InternalSwap(BamlTyAssociatedTypeProjection* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  auto* arena = GetArena();
  ABSL_DCHECK_EQ(arena, other->GetArena());
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_._has_bits_[0], other->_impl_._has_bits_[0]);
  ::_pbi::ArenaStringPtr::InternalSwap(&_impl_.member_, &other->_impl_.member_, arena);
  ::google::protobuf::internal::memswap<
      PROTOBUF_FIELD_OFFSET(BamlTyAssociatedTypeProjection, _impl_.interface_)
      + sizeof(BamlTyAssociatedTypeProjection::_impl_.interface_)
      - PROTOBUF_FIELD_OFFSET(BamlTyAssociatedTypeProjection, _impl_.base_)>(
          reinterpret_cast<char*>(&_impl_.base_),
          reinterpret_cast<char*>(&other->_impl_.base_));
}

class BamlTyNever::_Internal {
 public:
};

BamlTyNever::BamlTyNever(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyNever_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
BamlTyNever::BamlTyNever(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlTyNever& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyNever_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(arena),
#endif
      _impl_(from._impl_) {
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
}
PROTOBUF_NDEBUG_INLINE BamlTyNever::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : _cached_size_{0} {}

inline void BamlTyNever::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
}
BamlTyNever::~BamlTyNever() {
  SharedDtor(*this);
}
inline void BamlTyNever::SharedDtor(MessageLite& self) {
  BamlTyNever& this_ = static_cast<BamlTyNever&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  this_._impl_.~Impl_();
}

inline void* PROTOBUF_NONNULL BamlTyNever::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlTyNever(arena);
}
constexpr auto BamlTyNever::InternalNewImpl_() {
  return ::google::protobuf::internal::MessageCreator::ZeroInit(sizeof(BamlTyNever),
                                            alignof(BamlTyNever));
}
constexpr auto BamlTyNever::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<32>{
      {
          &_BamlTyNever_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlTyNever::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlTyNever>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlTyNever::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlTyNever>(), &BamlTyNever::ByteSizeLong,
              &BamlTyNever::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlTyNever, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlTyNever",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<32> BamlTyNever_class_data_ =
    BamlTyNever::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlTyNever::GetClassData() const {
  return BamlTyNever_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<0, 0, 0, 0, 2>
BamlTyNever::_table_ = {
  {
    0,
    0,
    0, 0,
    offsetof(decltype(_table_), field_lookup_table),
    4294967295,
    offsetof(decltype(_table_), field_names),
    0,
    0,
    offsetof(decltype(_table_), field_names),
    BamlTyNever_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyNever>(),
    #endif
  }, {{
    {::_pbi::TcParser::MiniParse, {}},
  }}, {{
    65535, 65535
  }},
  {{
  }},
};
PROTOBUF_NOINLINE void BamlTyNever::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlTyNever::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlTyNever& this_ = static_cast<const BamlTyNever&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlTyNever::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlTyNever& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    target = stream->WriteRaw(
        this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).data(),
        static_cast<int>(this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size()), target);
  }
  return target;
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::size_t BamlTyNever::ByteSizeLong(const MessageLite& base) {
  const BamlTyNever& this_ = static_cast<const BamlTyNever&>(base);
#else
::size_t BamlTyNever::ByteSizeLong() const {
  const BamlTyNever& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void BamlTyNever::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlTyNever*>(&to_msg);
  auto& from = static_cast<const BamlTyNever&>(from_msg);
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlTyNever::CopyFrom(const BamlTyNever& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlTyNever::InternalSwap(BamlTyNever* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
}

}
}
}
namespace google {
namespace protobuf {
}
}
#include "google/protobuf/port_undef.inc"
