#include "baml_bridge/cffi/v1/baml_outbound.pb.h"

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

inline constexpr BamlValueNull::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : _cached_size_{0} {}

template <typename>
PROTOBUF_CONSTEXPR BamlValueNull::BamlValueNull(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlValueNull_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlValueNullDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlValueNullDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlValueNullDefaultTypeInternal() {}
  union {
    BamlValueNull _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlValueNullDefaultTypeInternal _BamlValueNull_default_instance_;

inline constexpr BamlValueMediaFileContent::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : _cached_size_{0},
        name_(
            &::google::protobuf::internal::fixed_address_empty_string,
            ::_pbi::ConstantInitialized()),
        base64_(
            &::google::protobuf::internal::fixed_address_empty_string,
            ::_pbi::ConstantInitialized()) {}

template <typename>
PROTOBUF_CONSTEXPR BamlValueMediaFileContent::BamlValueMediaFileContent(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlValueMediaFileContent_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlValueMediaFileContentDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlValueMediaFileContentDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlValueMediaFileContentDefaultTypeInternal() {}
  union {
    BamlValueMediaFileContent _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlValueMediaFileContentDefaultTypeInternal _BamlValueMediaFileContent_default_instance_;

inline constexpr BamlValueEnum::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : _cached_size_{0},
        name_(
            &::google::protobuf::internal::fixed_address_empty_string,
            ::_pbi::ConstantInitialized()),
        value_(
            &::google::protobuf::internal::fixed_address_empty_string,
            ::_pbi::ConstantInitialized()),
        is_dynamic_{false} {}

template <typename>
PROTOBUF_CONSTEXPR BamlValueEnum::BamlValueEnum(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlValueEnum_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlValueEnumDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlValueEnumDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlValueEnumDefaultTypeInternal() {}
  union {
    BamlValueEnum _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlValueEnumDefaultTypeInternal _BamlValueEnum_default_instance_;

inline constexpr BamlLiteralValue::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : literal_{},
        _cached_size_{0},
        _oneof_case_{} {}

template <typename>
PROTOBUF_CONSTEXPR BamlLiteralValue::BamlLiteralValue(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlLiteralValue_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlLiteralValueDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlLiteralValueDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlLiteralValueDefaultTypeInternal() {}
  union {
    BamlLiteralValue _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlLiteralValueDefaultTypeInternal _BamlLiteralValue_default_instance_;

inline constexpr BamlValueMedia::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : _cached_size_{0},
        mime_type_(
            &::google::protobuf::internal::fixed_address_empty_string,
            ::_pbi::ConstantInitialized()),
        media_{static_cast< ::baml_bridge::cffi::v1::MediaTypeEnum >(0)},
        value_{},
        _oneof_case_{} {}

template <typename>
PROTOBUF_CONSTEXPR BamlValueMedia::BamlValueMedia(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlValueMedia_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlValueMediaDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlValueMediaDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlValueMediaDefaultTypeInternal() {}
  union {
    BamlValueMedia _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlValueMediaDefaultTypeInternal _BamlValueMedia_default_instance_;

inline constexpr BamlValuePromptAstSimple::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : value_{},
        _cached_size_{0},
        _oneof_case_{} {}

template <typename>
PROTOBUF_CONSTEXPR BamlValuePromptAstSimple::BamlValuePromptAstSimple(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlValuePromptAstSimple_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlValuePromptAstSimpleDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlValuePromptAstSimpleDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlValuePromptAstSimpleDefaultTypeInternal() {}
  union {
    BamlValuePromptAstSimple _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlValuePromptAstSimpleDefaultTypeInternal _BamlValuePromptAstSimple_default_instance_;

inline constexpr BamlValuePromptAstSimpleMultiple::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : items_{},
        _cached_size_{0} {}

template <typename>
PROTOBUF_CONSTEXPR BamlValuePromptAstSimpleMultiple::BamlValuePromptAstSimpleMultiple(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlValuePromptAstSimpleMultiple_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlValuePromptAstSimpleMultipleDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlValuePromptAstSimpleMultipleDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlValuePromptAstSimpleMultipleDefaultTypeInternal() {}
  union {
    BamlValuePromptAstSimpleMultiple _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlValuePromptAstSimpleMultipleDefaultTypeInternal _BamlValuePromptAstSimpleMultiple_default_instance_;

inline constexpr BamlOutboundHandle::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : _cached_size_{0},
        ty_{nullptr},
        key_{::uint64_t{0u}},
        pin_{::uint64_t{0u}},
        handle_type_{static_cast< ::baml_bridge::cffi::v1::BamlHandleType >(0)} {}

template <typename>
PROTOBUF_CONSTEXPR BamlOutboundHandle::BamlOutboundHandle(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlOutboundHandle_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlOutboundHandleDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlOutboundHandleDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlOutboundHandleDefaultTypeInternal() {}
  union {
    BamlOutboundHandle _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlOutboundHandleDefaultTypeInternal _BamlOutboundHandle_default_instance_;

inline constexpr BamlValuePromptAstMessage::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : _cached_size_{0},
        role_(
            &::google::protobuf::internal::fixed_address_empty_string,
            ::_pbi::ConstantInitialized()),
        metadata_as_json_(
            &::google::protobuf::internal::fixed_address_empty_string,
            ::_pbi::ConstantInitialized()),
        content_{nullptr} {}

template <typename>
PROTOBUF_CONSTEXPR BamlValuePromptAstMessage::BamlValuePromptAstMessage(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlValuePromptAstMessage_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlValuePromptAstMessageDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlValuePromptAstMessageDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlValuePromptAstMessageDefaultTypeInternal() {}
  union {
    BamlValuePromptAstMessage _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlValuePromptAstMessageDefaultTypeInternal _BamlValuePromptAstMessage_default_instance_;

inline constexpr BamlValuePromptAst::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : value_{},
        _cached_size_{0},
        _oneof_case_{} {}

template <typename>
PROTOBUF_CONSTEXPR BamlValuePromptAst::BamlValuePromptAst(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlValuePromptAst_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlValuePromptAstDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlValuePromptAstDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlValuePromptAstDefaultTypeInternal() {}
  union {
    BamlValuePromptAst _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlValuePromptAstDefaultTypeInternal _BamlValuePromptAst_default_instance_;

inline constexpr BamlValuePromptAstMultiple::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : items_{},
        _cached_size_{0} {}

template <typename>
PROTOBUF_CONSTEXPR BamlValuePromptAstMultiple::BamlValuePromptAstMultiple(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlValuePromptAstMultiple_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlValuePromptAstMultipleDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlValuePromptAstMultipleDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlValuePromptAstMultipleDefaultTypeInternal() {}
  union {
    BamlValuePromptAstMultiple _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlValuePromptAstMultipleDefaultTypeInternal _BamlValuePromptAstMultiple_default_instance_;

inline constexpr BamlOutboundMapEntry::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : _cached_size_{0},
        key_(
            &::google::protobuf::internal::fixed_address_empty_string,
            ::_pbi::ConstantInitialized()),
        value_{nullptr} {}

template <typename>
PROTOBUF_CONSTEXPR BamlOutboundMapEntry::BamlOutboundMapEntry(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlOutboundMapEntry_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlOutboundMapEntryDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlOutboundMapEntryDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlOutboundMapEntryDefaultTypeInternal() {}
  union {
    BamlOutboundMapEntry _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlOutboundMapEntryDefaultTypeInternal _BamlOutboundMapEntry_default_instance_;

inline constexpr BamlOutboundValue::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : value_{},
        _cached_size_{0},
        _oneof_case_{} {}

template <typename>
PROTOBUF_CONSTEXPR BamlOutboundValue::BamlOutboundValue(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlOutboundValue_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlOutboundValueDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlOutboundValueDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlOutboundValueDefaultTypeInternal() {}
  union {
    BamlOutboundValue _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlOutboundValueDefaultTypeInternal _BamlOutboundValue_default_instance_;

inline constexpr BamlValueClass::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : _cached_size_{0},
        fields_{},
        type_args_{},
        name_(
            &::google::protobuf::internal::fixed_address_empty_string,
            ::_pbi::ConstantInitialized()) {}

template <typename>
PROTOBUF_CONSTEXPR BamlValueClass::BamlValueClass(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlValueClass_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlValueClassDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlValueClassDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlValueClassDefaultTypeInternal() {}
  union {
    BamlValueClass _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlValueClassDefaultTypeInternal _BamlValueClass_default_instance_;

inline constexpr BamlValueList::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : _cached_size_{0},
        items_{},
        item_type_{nullptr} {}

template <typename>
PROTOBUF_CONSTEXPR BamlValueList::BamlValueList(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlValueList_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlValueListDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlValueListDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlValueListDefaultTypeInternal() {}
  union {
    BamlValueList _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlValueListDefaultTypeInternal _BamlValueList_default_instance_;

inline constexpr BamlValueMap::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : _cached_size_{0},
        entries_{},
        key_type_{nullptr},
        value_type_{nullptr} {}

template <typename>
PROTOBUF_CONSTEXPR BamlValueMap::BamlValueMap(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlValueMap_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlValueMapDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlValueMapDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlValueMapDefaultTypeInternal() {}
  union {
    BamlValueMap _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlValueMapDefaultTypeInternal _BamlValueMap_default_instance_;

inline constexpr BamlValueTuple::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : _cached_size_{0},
        items_{},
        tuple_type_{nullptr} {}

template <typename>
PROTOBUF_CONSTEXPR BamlValueTuple::BamlValueTuple(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlValueTuple_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlValueTupleDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlValueTupleDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlValueTupleDefaultTypeInternal() {}
  union {
    BamlValueTuple _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlValueTupleDefaultTypeInternal _BamlValueTuple_default_instance_;

inline constexpr BamlValueUnionVariant::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : _cached_size_{0},
        name_(
            &::google::protobuf::internal::fixed_address_empty_string,
            ::_pbi::ConstantInitialized()),
        value_option_name_(
            &::google::protobuf::internal::fixed_address_empty_string,
            ::_pbi::ConstantInitialized()),
        self_type_{nullptr},
        value_{nullptr},
        is_optional_{false},
        is_single_pattern_{false},
        selected_option_index_{0u} {}

template <typename>
PROTOBUF_CONSTEXPR BamlValueUnionVariant::BamlValueUnionVariant(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlValueUnionVariant_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlValueUnionVariantDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlValueUnionVariantDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlValueUnionVariantDefaultTypeInternal() {}
  union {
    BamlValueUnionVariant _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlValueUnionVariantDefaultTypeInternal _BamlValueUnionVariant_default_instance_;

inline constexpr HostInvocation::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : _cached_size_{0},
        application_args_(
            &::google::protobuf::internal::fixed_address_empty_string,
            ::_pbi::ConstantInitialized()),
        cancel_{nullptr},
        host_value_key_{::uint64_t{0u}},
        effective_state_{::uint64_t{0u}},
        host_environment_{::uint64_t{0u}},
        deadline_ns_{::uint64_t{0u}},
        callback_id_{0u} {}

template <typename>
PROTOBUF_CONSTEXPR HostInvocation::HostInvocation(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(HostInvocation_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct HostInvocationDefaultTypeInternal {
  PROTOBUF_CONSTEXPR HostInvocationDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~HostInvocationDefaultTypeInternal() {}
  union {
    HostInvocation _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 HostInvocationDefaultTypeInternal _HostInvocation_default_instance_;

inline constexpr BamlToHostArg::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : _cached_size_{0},
        arg_name_(
            &::google::protobuf::internal::fixed_address_empty_string,
            ::_pbi::ConstantInitialized()),
        value_{nullptr},
        is_optional_arg_{false} {}

template <typename>
PROTOBUF_CONSTEXPR BamlToHostArg::BamlToHostArg(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlToHostArg_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlToHostArgDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlToHostArgDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlToHostArgDefaultTypeInternal() {}
  union {
    BamlToHostArg _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlToHostArgDefaultTypeInternal _BamlToHostArg_default_instance_;

inline constexpr BamlOutboundPanic::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : _cached_size_{0},
        trace_{},
        value_{nullptr},
        exit_code_{::int64_t{0}},
        is_exit_panic_{false} {}

template <typename>
PROTOBUF_CONSTEXPR BamlOutboundPanic::BamlOutboundPanic(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlOutboundPanic_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlOutboundPanicDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlOutboundPanicDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlOutboundPanicDefaultTypeInternal() {}
  union {
    BamlOutboundPanic _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlOutboundPanicDefaultTypeInternal _BamlOutboundPanic_default_instance_;

inline constexpr BamlOutboundError::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : _cached_size_{0},
        trace_{},
        value_{nullptr} {}

template <typename>
PROTOBUF_CONSTEXPR BamlOutboundError::BamlOutboundError(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlOutboundError_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlOutboundErrorDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlOutboundErrorDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlOutboundErrorDefaultTypeInternal() {}
  union {
    BamlOutboundError _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlOutboundErrorDefaultTypeInternal _BamlOutboundError_default_instance_;

inline constexpr BamlToHostCall::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : args_{},
        _cached_size_{0} {}

template <typename>
PROTOBUF_CONSTEXPR BamlToHostCall::BamlToHostCall(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlToHostCall_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlToHostCallDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlToHostCallDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlToHostCallDefaultTypeInternal() {}
  union {
    BamlToHostCall _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlToHostCallDefaultTypeInternal _BamlToHostCall_default_instance_;

inline constexpr BamlOutboundResult::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : result_{},
        _cached_size_{0},
        _oneof_case_{} {}

template <typename>
PROTOBUF_CONSTEXPR BamlOutboundResult::BamlOutboundResult(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlOutboundResult_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlOutboundResultDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlOutboundResultDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlOutboundResultDefaultTypeInternal() {}
  union {
    BamlOutboundResult _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlOutboundResultDefaultTypeInternal _BamlOutboundResult_default_instance_;
}
}
}
namespace baml_bridge {
namespace cffi {
namespace v1 {
PROTOBUF_CONSTINIT const uint32_t MediaTypeEnum_internal_data_[] = {
    327680u, 0u, };
static ::google::protobuf::internal::ExplicitlyConstructed<::std::string>
    MediaTypeEnum_strings[5] = {};

static const char MediaTypeEnum_names[] = {
    "AUDIO"
    "IMAGE"
    "MEDIA_TYPE_UNSPECIFIED"
    "PDF"
    "VIDEO"
};

static const ::google::protobuf::internal::EnumEntry MediaTypeEnum_entries[] = {
    {{&MediaTypeEnum_names[0], 5}, 2},
    {{&MediaTypeEnum_names[5], 5}, 1},
    {{&MediaTypeEnum_names[10], 22}, 0},
    {{&MediaTypeEnum_names[32], 3}, 3},
    {{&MediaTypeEnum_names[35], 5}, 4},
};

static const int MediaTypeEnum_entries_by_number[] = {
    2,
    1,
    0,
    3,
    4,
};

const ::std::string& MediaTypeEnum_Name(MediaTypeEnum value) {
  static const bool kDummy = ::google::protobuf::internal::InitializeEnumStrings(
      MediaTypeEnum_entries, MediaTypeEnum_entries_by_number, 5,
      MediaTypeEnum_strings);
  (void)kDummy;

  int idx = ::google::protobuf::internal::LookUpEnumName(MediaTypeEnum_entries,
                                  MediaTypeEnum_entries_by_number,
                                  5, value);
  return idx == -1 ? ::google::protobuf::internal::GetEmptyString() : MediaTypeEnum_strings[idx].get();
}

bool MediaTypeEnum_Parse(::absl::string_view name, MediaTypeEnum* PROTOBUF_NONNULL value) {
  int int_value;
  bool success = ::google::protobuf::internal::LookUpEnumValue(
      MediaTypeEnum_entries, 5, name, &int_value);
  if (success) {
    *value = static_cast<MediaTypeEnum>(int_value);
  }
  return success;
}

class BamlOutboundResult::_Internal {
 public:
  static constexpr ::int32_t kOneofCaseOffset =
      PROTOBUF_FIELD_OFFSET(::baml_bridge::cffi::v1::BamlOutboundResult, _impl_._oneof_case_);
};

void BamlOutboundResult::set_allocated_ok(::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE ok) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_result();
  if (ok) {
    ::google::protobuf::Arena* submessage_arena = ok->GetArena();
    if (message_arena != submessage_arena) {
      ok = ::google::protobuf::internal::GetOwnedMessage(message_arena, ok, submessage_arena);
    }
    set_has_ok();
    _impl_.result_.ok_ = ok;
  }
}
void BamlOutboundResult::set_allocated_error(::baml_bridge::cffi::v1::BamlOutboundError* PROTOBUF_NULLABLE error) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_result();
  if (error) {
    ::google::protobuf::Arena* submessage_arena = error->GetArena();
    if (message_arena != submessage_arena) {
      error = ::google::protobuf::internal::GetOwnedMessage(message_arena, error, submessage_arena);
    }
    set_has_error();
    _impl_.result_.error_ = error;
  }
}
void BamlOutboundResult::set_allocated_panic(::baml_bridge::cffi::v1::BamlOutboundPanic* PROTOBUF_NULLABLE panic) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_result();
  if (panic) {
    ::google::protobuf::Arena* submessage_arena = panic->GetArena();
    if (message_arena != submessage_arena) {
      panic = ::google::protobuf::internal::GetOwnedMessage(message_arena, panic, submessage_arena);
    }
    set_has_panic();
    _impl_.result_.panic_ = panic;
  }
}
BamlOutboundResult::BamlOutboundResult(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlOutboundResult_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE BamlOutboundResult::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::BamlOutboundResult& from_msg)
      : result_{},
        _cached_size_{0},
        _oneof_case_{from._oneof_case_[0]} {}

BamlOutboundResult::BamlOutboundResult(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const BamlOutboundResult& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlOutboundResult_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  BamlOutboundResult* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);
  switch (result_case()) {
    case RESULT_NOT_SET:
      break;
      case kOk:
        _impl_.result_.ok_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.result_.ok_);
        break;
      case kError:
        _impl_.result_.error_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.result_.error_);
        break;
      case kPanic:
        _impl_.result_.panic_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.result_.panic_);
        break;
  }

}
PROTOBUF_NDEBUG_INLINE BamlOutboundResult::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : result_{},
        _cached_size_{0},
        _oneof_case_{} {}

inline void BamlOutboundResult::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
}
BamlOutboundResult::~BamlOutboundResult() {
  SharedDtor(*this);
}
inline void BamlOutboundResult::SharedDtor(MessageLite& self) {
  BamlOutboundResult& this_ = static_cast<BamlOutboundResult&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  if (this_.has_result()) {
    this_.clear_result();
  }
  this_._impl_.~Impl_();
}

void BamlOutboundResult::clear_result() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  switch (result_case()) {
    case kOk: {
      if (GetArena() == nullptr) {
        delete _impl_.result_.ok_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.result_.ok_ != nullptr) {
          _impl_.result_.ok_->Clear();
        }
      }
      break;
    }
    case kError: {
      if (GetArena() == nullptr) {
        delete _impl_.result_.error_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.result_.error_ != nullptr) {
          _impl_.result_.error_->Clear();
        }
      }
      break;
    }
    case kPanic: {
      if (GetArena() == nullptr) {
        delete _impl_.result_.panic_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.result_.panic_ != nullptr) {
          _impl_.result_.panic_->Clear();
        }
      }
      break;
    }
    case RESULT_NOT_SET: {
      break;
    }
  }
  _impl_._oneof_case_[0] = RESULT_NOT_SET;
}


inline void* PROTOBUF_NONNULL BamlOutboundResult::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlOutboundResult(arena);
}
constexpr auto BamlOutboundResult::InternalNewImpl_() {
  return ::google::protobuf::internal::MessageCreator::ZeroInit(sizeof(BamlOutboundResult),
                                            alignof(BamlOutboundResult));
}
constexpr auto BamlOutboundResult::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<39>{
      {
          &_BamlOutboundResult_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlOutboundResult::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlOutboundResult>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlOutboundResult::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlOutboundResult>(), &BamlOutboundResult::ByteSizeLong,
              &BamlOutboundResult::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlOutboundResult, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlOutboundResult",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<39> BamlOutboundResult_class_data_ =
    BamlOutboundResult::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlOutboundResult::GetClassData() const {
  return BamlOutboundResult_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<0, 3, 3, 0, 2>
BamlOutboundResult::_table_ = {
  {
    0,
    0,
    3, 0,
    offsetof(decltype(_table_), field_lookup_table),
    4294967288,
    offsetof(decltype(_table_), field_entries),
    3,
    3,
    offsetof(decltype(_table_), aux_entries),
    BamlOutboundResult_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlOutboundResult>(),
    #endif
  }, {{
    {::_pbi::TcParser::MiniParse, {}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(BamlOutboundResult, _impl_.result_.ok_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlOutboundResult, _impl_.result_.error_), _Internal::kOneofCaseOffset + 0, 1,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlOutboundResult, _impl_.result_.panic_), _Internal::kOneofCaseOffset + 0, 2,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
  }},
  {{
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlOutboundValue>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlOutboundError>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlOutboundPanic>()},
  }},
  {{
  }},
};
PROTOBUF_NOINLINE void BamlOutboundResult::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  clear_result();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlOutboundResult::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlOutboundResult& this_ = static_cast<const BamlOutboundResult&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlOutboundResult::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlOutboundResult& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  switch (this_.result_case()) {
    case kOk: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          1, *this_._impl_.result_.ok_, this_._impl_.result_.ok_->GetCachedSize(), target,
          stream);
      break;
    }
    case kError: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          2, *this_._impl_.result_.error_, this_._impl_.result_.error_->GetCachedSize(), target,
          stream);
      break;
    }
    case kPanic: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          3, *this_._impl_.result_.panic_, this_._impl_.result_.panic_->GetCachedSize(), target,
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
::size_t BamlOutboundResult::ByteSizeLong(const MessageLite& base) {
  const BamlOutboundResult& this_ = static_cast<const BamlOutboundResult&>(base);
#else
::size_t BamlOutboundResult::ByteSizeLong() const {
  const BamlOutboundResult& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  switch (this_.result_case()) {
    case kOk: {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.result_.ok_);
      break;
    }
    case kError: {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.result_.error_);
      break;
    }
    case kPanic: {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.result_.panic_);
      break;
    }
    case RESULT_NOT_SET: {
      break;
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void BamlOutboundResult::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlOutboundResult*>(&to_msg);
  auto& from = static_cast<const BamlOutboundResult&>(from_msg);
  ::google::protobuf::Arena* arena = _this->GetArena();
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  if (const uint32_t oneof_from_case = from._impl_._oneof_case_[0]) {
    const uint32_t oneof_to_case = _this->_impl_._oneof_case_[0];
    const bool oneof_needs_init = oneof_to_case != oneof_from_case;
    if (oneof_needs_init) {
      if (oneof_to_case != 0) {
        _this->clear_result();
      }
      _this->_impl_._oneof_case_[0] = oneof_from_case;
    }

    switch (oneof_from_case) {
      case kOk: {
        if (oneof_needs_init) {
          _this->_impl_.result_.ok_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.result_.ok_);
        } else {
          _this->_impl_.result_.ok_->CheckTypeAndMergeFrom(*from._impl_.result_.ok_);
        }
        break;
      }
      case kError: {
        if (oneof_needs_init) {
          _this->_impl_.result_.error_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.result_.error_);
        } else {
          _this->_impl_.result_.error_->CheckTypeAndMergeFrom(*from._impl_.result_.error_);
        }
        break;
      }
      case kPanic: {
        if (oneof_needs_init) {
          _this->_impl_.result_.panic_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.result_.panic_);
        } else {
          _this->_impl_.result_.panic_->CheckTypeAndMergeFrom(*from._impl_.result_.panic_);
        }
        break;
      }
      case RESULT_NOT_SET:
        break;
    }
  }
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlOutboundResult::CopyFrom(const BamlOutboundResult& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlOutboundResult::InternalSwap(BamlOutboundResult* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_.result_, other->_impl_.result_);
  swap(_impl_._oneof_case_[0], other->_impl_._oneof_case_[0]);
}

class BamlOutboundError::_Internal {
 public:
  using HasBits =
      decltype(::std::declval<BamlOutboundError>()._impl_._has_bits_);
  static constexpr ::int32_t kHasBitsOffset =
      8 * PROTOBUF_FIELD_OFFSET(BamlOutboundError, _impl_._has_bits_);
};

BamlOutboundError::BamlOutboundError(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlOutboundError_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE BamlOutboundError::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::BamlOutboundError& from_msg)
      : _has_bits_{from._has_bits_},
        _cached_size_{0},
        trace_{visibility, arena, from.trace_} {}

BamlOutboundError::BamlOutboundError(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const BamlOutboundError& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlOutboundError_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  BamlOutboundError* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);
  ::uint32_t cached_has_bits = _impl_._has_bits_[0];
  _impl_.value_ = ((cached_has_bits & 0x00000001u) != 0)
                ? ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_)
                : nullptr;

}
PROTOBUF_NDEBUG_INLINE BamlOutboundError::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : _cached_size_{0},
        trace_{visibility, arena} {}

inline void BamlOutboundError::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
  _impl_.value_ = {};
}
BamlOutboundError::~BamlOutboundError() {
  SharedDtor(*this);
}
inline void BamlOutboundError::SharedDtor(MessageLite& self) {
  BamlOutboundError& this_ = static_cast<BamlOutboundError&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  delete this_._impl_.value_;
  this_._impl_.~Impl_();
}

inline void* PROTOBUF_NONNULL BamlOutboundError::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlOutboundError(arena);
}
constexpr auto BamlOutboundError::InternalNewImpl_() {
  constexpr auto arena_bits = ::google::protobuf::internal::EncodePlacementArenaOffsets({
      PROTOBUF_FIELD_OFFSET(BamlOutboundError, _impl_.trace_) +
          decltype(BamlOutboundError::_impl_.trace_)::
              InternalGetArenaOffset(
                  ::google::protobuf::MessageLite::internal_visibility()),
  });
  if (arena_bits.has_value()) {
    return ::google::protobuf::internal::MessageCreator::ZeroInit(
        sizeof(BamlOutboundError), alignof(BamlOutboundError), *arena_bits);
  } else {
    return ::google::protobuf::internal::MessageCreator(&BamlOutboundError::PlacementNew_,
                                 sizeof(BamlOutboundError),
                                 alignof(BamlOutboundError));
  }
}
constexpr auto BamlOutboundError::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<38>{
      {
          &_BamlOutboundError_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlOutboundError::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlOutboundError>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlOutboundError::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlOutboundError>(), &BamlOutboundError::ByteSizeLong,
              &BamlOutboundError::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlOutboundError, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlOutboundError",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<38> BamlOutboundError_class_data_ =
    BamlOutboundError::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlOutboundError::GetClassData() const {
  return BamlOutboundError_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<1, 2, 1, 51, 2>
BamlOutboundError::_table_ = {
  {
    PROTOBUF_FIELD_OFFSET(BamlOutboundError, _impl_._has_bits_),
    0,
    2, 8,
    offsetof(decltype(_table_), field_lookup_table),
    4294967292,
    offsetof(decltype(_table_), field_entries),
    2,
    1,
    offsetof(decltype(_table_), aux_entries),
    BamlOutboundError_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlOutboundError>(),
    #endif
  }, {{
    {::_pbi::TcParser::FastUR1,
     {18, 63, 0, PROTOBUF_FIELD_OFFSET(BamlOutboundError, _impl_.trace_)}},
    {::_pbi::TcParser::FastMtS1,
     {10, 0, 0, PROTOBUF_FIELD_OFFSET(BamlOutboundError, _impl_.value_)}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(BamlOutboundError, _impl_.value_), _Internal::kHasBitsOffset + 0, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlOutboundError, _impl_.trace_), -1, 0,
    (0 | ::_fl::kFcRepeated | ::_fl::kUtf8String | ::_fl::kRepSString)},
  }},
  {{
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlOutboundValue>()},
  }},
  {{
    "\45\0\5\0\0\0\0\0"
    "baml_bridge.cffi.v1.BamlOutboundError"
    "trace"
  }},
};
PROTOBUF_NOINLINE void BamlOutboundError::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _impl_.trace_.Clear();
  cached_has_bits = _impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000001u) != 0) {
    ABSL_DCHECK(_impl_.value_ != nullptr);
    _impl_.value_->Clear();
  }
  _impl_._has_bits_.Clear();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlOutboundError::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlOutboundError& this_ = static_cast<const BamlOutboundError&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlOutboundError::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlOutboundError& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000001u) != 0) {
    target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
        1, *this_._impl_.value_, this_._impl_.value_->GetCachedSize(), target,
        stream);
  }

  for (int i = 0, n = this_._internal_trace_size(); i < n; ++i) {
    const auto& s = this_._internal_trace().Get(i);
    ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
        s.data(), static_cast<int>(s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.BamlOutboundError.trace");
    target = stream->WriteString(2, s, target);
  }

  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    target = stream->WriteRaw(
        this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).data(),
        static_cast<int>(this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size()), target);
  }
  return target;
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::size_t BamlOutboundError::ByteSizeLong(const MessageLite& base) {
  const BamlOutboundError& this_ = static_cast<const BamlOutboundError&>(base);
#else
::size_t BamlOutboundError::ByteSizeLong() const {
  const BamlOutboundError& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  ::_pbi::Prefetch5LinesFrom7Lines(&this_);
   {
    {
      total_size +=
          1 * ::google::protobuf::internal::FromIntSize(this_._internal_trace().size());
      for (int i = 0, n = this_._internal_trace().size(); i < n; ++i) {
        total_size += ::google::protobuf::internal::WireFormatLite::StringSize(
            this_._internal_trace().Get(i));
      }
    }
  }
   {
    cached_has_bits = this_._impl_._has_bits_[0];
    if ((cached_has_bits & 0x00000001u) != 0) {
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

void BamlOutboundError::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlOutboundError*>(&to_msg);
  auto& from = static_cast<const BamlOutboundError&>(from_msg);
  ::google::protobuf::Arena* arena = _this->GetArena();
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _this->_internal_mutable_trace()->MergeFrom(from._internal_trace());
  cached_has_bits = from._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000001u) != 0) {
    ABSL_DCHECK(from._impl_.value_ != nullptr);
    if (_this->_impl_.value_ == nullptr) {
      _this->_impl_.value_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_);
    } else {
      _this->_impl_.value_->MergeFrom(*from._impl_.value_);
    }
  }
  _this->_impl_._has_bits_[0] |= cached_has_bits;
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlOutboundError::CopyFrom(const BamlOutboundError& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlOutboundError::InternalSwap(BamlOutboundError* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_._has_bits_[0], other->_impl_._has_bits_[0]);
  _impl_.trace_.InternalSwap(&other->_impl_.trace_);
  swap(_impl_.value_, other->_impl_.value_);
}

class BamlOutboundPanic::_Internal {
 public:
  using HasBits =
      decltype(::std::declval<BamlOutboundPanic>()._impl_._has_bits_);
  static constexpr ::int32_t kHasBitsOffset =
      8 * PROTOBUF_FIELD_OFFSET(BamlOutboundPanic, _impl_._has_bits_);
};

BamlOutboundPanic::BamlOutboundPanic(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlOutboundPanic_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE BamlOutboundPanic::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::BamlOutboundPanic& from_msg)
      : _has_bits_{from._has_bits_},
        _cached_size_{0},
        trace_{visibility, arena, from.trace_} {}

BamlOutboundPanic::BamlOutboundPanic(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const BamlOutboundPanic& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlOutboundPanic_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  BamlOutboundPanic* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);
  ::uint32_t cached_has_bits = _impl_._has_bits_[0];
  _impl_.value_ = ((cached_has_bits & 0x00000001u) != 0)
                ? ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_)
                : nullptr;
  ::memcpy(reinterpret_cast<char *>(&_impl_) +
               offsetof(Impl_, exit_code_),
           reinterpret_cast<const char *>(&from._impl_) +
               offsetof(Impl_, exit_code_),
           offsetof(Impl_, is_exit_panic_) -
               offsetof(Impl_, exit_code_) +
               sizeof(Impl_::is_exit_panic_));

}
PROTOBUF_NDEBUG_INLINE BamlOutboundPanic::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : _cached_size_{0},
        trace_{visibility, arena} {}

inline void BamlOutboundPanic::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
  ::memset(reinterpret_cast<char *>(&_impl_) +
               offsetof(Impl_, value_),
           0,
           offsetof(Impl_, is_exit_panic_) -
               offsetof(Impl_, value_) +
               sizeof(Impl_::is_exit_panic_));
}
BamlOutboundPanic::~BamlOutboundPanic() {
  SharedDtor(*this);
}
inline void BamlOutboundPanic::SharedDtor(MessageLite& self) {
  BamlOutboundPanic& this_ = static_cast<BamlOutboundPanic&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  delete this_._impl_.value_;
  this_._impl_.~Impl_();
}

inline void* PROTOBUF_NONNULL BamlOutboundPanic::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlOutboundPanic(arena);
}
constexpr auto BamlOutboundPanic::InternalNewImpl_() {
  constexpr auto arena_bits = ::google::protobuf::internal::EncodePlacementArenaOffsets({
      PROTOBUF_FIELD_OFFSET(BamlOutboundPanic, _impl_.trace_) +
          decltype(BamlOutboundPanic::_impl_.trace_)::
              InternalGetArenaOffset(
                  ::google::protobuf::MessageLite::internal_visibility()),
  });
  if (arena_bits.has_value()) {
    return ::google::protobuf::internal::MessageCreator::ZeroInit(
        sizeof(BamlOutboundPanic), alignof(BamlOutboundPanic), *arena_bits);
  } else {
    return ::google::protobuf::internal::MessageCreator(&BamlOutboundPanic::PlacementNew_,
                                 sizeof(BamlOutboundPanic),
                                 alignof(BamlOutboundPanic));
  }
}
constexpr auto BamlOutboundPanic::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<38>{
      {
          &_BamlOutboundPanic_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlOutboundPanic::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlOutboundPanic>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlOutboundPanic::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlOutboundPanic>(), &BamlOutboundPanic::ByteSizeLong,
              &BamlOutboundPanic::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlOutboundPanic, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlOutboundPanic",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<38> BamlOutboundPanic_class_data_ =
    BamlOutboundPanic::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlOutboundPanic::GetClassData() const {
  return BamlOutboundPanic_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<2, 4, 1, 51, 2>
BamlOutboundPanic::_table_ = {
  {
    PROTOBUF_FIELD_OFFSET(BamlOutboundPanic, _impl_._has_bits_),
    0,
    4, 24,
    offsetof(decltype(_table_), field_lookup_table),
    4294967280,
    offsetof(decltype(_table_), field_entries),
    4,
    1,
    offsetof(decltype(_table_), aux_entries),
    BamlOutboundPanic_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlOutboundPanic>(),
    #endif
  }, {{
    {::_pbi::TcParser::FastV64S1,
     {32, 1, 0, PROTOBUF_FIELD_OFFSET(BamlOutboundPanic, _impl_.exit_code_)}},
    {::_pbi::TcParser::FastMtS1,
     {10, 0, 0, PROTOBUF_FIELD_OFFSET(BamlOutboundPanic, _impl_.value_)}},
    {::_pbi::TcParser::FastUR1,
     {18, 63, 0, PROTOBUF_FIELD_OFFSET(BamlOutboundPanic, _impl_.trace_)}},
    {::_pbi::TcParser::FastV8S1,
     {24, 2, 0, PROTOBUF_FIELD_OFFSET(BamlOutboundPanic, _impl_.is_exit_panic_)}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(BamlOutboundPanic, _impl_.value_), _Internal::kHasBitsOffset + 0, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlOutboundPanic, _impl_.trace_), -1, 0,
    (0 | ::_fl::kFcRepeated | ::_fl::kUtf8String | ::_fl::kRepSString)},
    {PROTOBUF_FIELD_OFFSET(BamlOutboundPanic, _impl_.is_exit_panic_), _Internal::kHasBitsOffset + 2, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kBool)},
    {PROTOBUF_FIELD_OFFSET(BamlOutboundPanic, _impl_.exit_code_), _Internal::kHasBitsOffset + 1, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kInt64)},
  }},
  {{
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlOutboundValue>()},
  }},
  {{
    "\45\0\5\0\0\0\0\0"
    "baml_bridge.cffi.v1.BamlOutboundPanic"
    "trace"
  }},
};
PROTOBUF_NOINLINE void BamlOutboundPanic::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _impl_.trace_.Clear();
  cached_has_bits = _impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000001u) != 0) {
    ABSL_DCHECK(_impl_.value_ != nullptr);
    _impl_.value_->Clear();
  }
  if ((cached_has_bits & 0x00000006u) != 0) {
    ::memset(&_impl_.exit_code_, 0, static_cast<::size_t>(
        reinterpret_cast<char*>(&_impl_.is_exit_panic_) -
        reinterpret_cast<char*>(&_impl_.exit_code_)) + sizeof(_impl_.is_exit_panic_));
  }
  _impl_._has_bits_.Clear();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlOutboundPanic::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlOutboundPanic& this_ = static_cast<const BamlOutboundPanic&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlOutboundPanic::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlOutboundPanic& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000001u) != 0) {
    target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
        1, *this_._impl_.value_, this_._impl_.value_->GetCachedSize(), target,
        stream);
  }

  for (int i = 0, n = this_._internal_trace_size(); i < n; ++i) {
    const auto& s = this_._internal_trace().Get(i);
    ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
        s.data(), static_cast<int>(s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.BamlOutboundPanic.trace");
    target = stream->WriteString(2, s, target);
  }

  if ((cached_has_bits & 0x00000004u) != 0) {
    if (this_._internal_is_exit_panic() != 0) {
      target = stream->EnsureSpace(target);
      target = ::_pbi::WireFormatLite::WriteBoolToArray(
          3, this_._internal_is_exit_panic(), target);
    }
  }

  if ((cached_has_bits & 0x00000002u) != 0) {
    if (this_._internal_exit_code() != 0) {
      target =
          ::google::protobuf::internal::WireFormatLite::WriteInt64ToArrayWithField<4>(
              stream, this_._internal_exit_code(), target);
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
::size_t BamlOutboundPanic::ByteSizeLong(const MessageLite& base) {
  const BamlOutboundPanic& this_ = static_cast<const BamlOutboundPanic&>(base);
#else
::size_t BamlOutboundPanic::ByteSizeLong() const {
  const BamlOutboundPanic& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  ::_pbi::Prefetch5LinesFrom7Lines(&this_);
   {
    {
      total_size +=
          1 * ::google::protobuf::internal::FromIntSize(this_._internal_trace().size());
      for (int i = 0, n = this_._internal_trace().size(); i < n; ++i) {
        total_size += ::google::protobuf::internal::WireFormatLite::StringSize(
            this_._internal_trace().Get(i));
      }
    }
  }
  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000007u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.value_);
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      if (this_._internal_exit_code() != 0) {
        total_size += ::_pbi::WireFormatLite::Int64SizePlusOne(
            this_._internal_exit_code());
      }
    }
    if ((cached_has_bits & 0x00000004u) != 0) {
      if (this_._internal_is_exit_panic() != 0) {
        total_size += 2;
      }
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void BamlOutboundPanic::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlOutboundPanic*>(&to_msg);
  auto& from = static_cast<const BamlOutboundPanic&>(from_msg);
  ::google::protobuf::Arena* arena = _this->GetArena();
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _this->_internal_mutable_trace()->MergeFrom(from._internal_trace());
  cached_has_bits = from._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000007u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      ABSL_DCHECK(from._impl_.value_ != nullptr);
      if (_this->_impl_.value_ == nullptr) {
        _this->_impl_.value_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_);
      } else {
        _this->_impl_.value_->MergeFrom(*from._impl_.value_);
      }
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      if (from._internal_exit_code() != 0) {
        _this->_impl_.exit_code_ = from._impl_.exit_code_;
      }
    }
    if ((cached_has_bits & 0x00000004u) != 0) {
      if (from._internal_is_exit_panic() != 0) {
        _this->_impl_.is_exit_panic_ = from._impl_.is_exit_panic_;
      }
    }
  }
  _this->_impl_._has_bits_[0] |= cached_has_bits;
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlOutboundPanic::CopyFrom(const BamlOutboundPanic& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlOutboundPanic::InternalSwap(BamlOutboundPanic* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_._has_bits_[0], other->_impl_._has_bits_[0]);
  _impl_.trace_.InternalSwap(&other->_impl_.trace_);
  ::google::protobuf::internal::memswap<
      PROTOBUF_FIELD_OFFSET(BamlOutboundPanic, _impl_.is_exit_panic_)
      + sizeof(BamlOutboundPanic::_impl_.is_exit_panic_)
      - PROTOBUF_FIELD_OFFSET(BamlOutboundPanic, _impl_.value_)>(
          reinterpret_cast<char*>(&_impl_.value_),
          reinterpret_cast<char*>(&other->_impl_.value_));
}

class BamlOutboundValue::_Internal {
 public:
  static constexpr ::int32_t kOneofCaseOffset =
      PROTOBUF_FIELD_OFFSET(::baml_bridge::cffi::v1::BamlOutboundValue, _impl_._oneof_case_);
};

void BamlOutboundValue::set_allocated_null_value(::baml_bridge::cffi::v1::BamlValueNull* PROTOBUF_NULLABLE null_value) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_value();
  if (null_value) {
    ::google::protobuf::Arena* submessage_arena = null_value->GetArena();
    if (message_arena != submessage_arena) {
      null_value = ::google::protobuf::internal::GetOwnedMessage(message_arena, null_value, submessage_arena);
    }
    set_has_null_value();
    _impl_.value_.null_value_ = null_value;
  }
}
void BamlOutboundValue::set_allocated_class_value(::baml_bridge::cffi::v1::BamlValueClass* PROTOBUF_NULLABLE class_value) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_value();
  if (class_value) {
    ::google::protobuf::Arena* submessage_arena = class_value->GetArena();
    if (message_arena != submessage_arena) {
      class_value = ::google::protobuf::internal::GetOwnedMessage(message_arena, class_value, submessage_arena);
    }
    set_has_class_value();
    _impl_.value_.class_value_ = class_value;
  }
}
void BamlOutboundValue::set_allocated_enum_value(::baml_bridge::cffi::v1::BamlValueEnum* PROTOBUF_NULLABLE enum_value) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_value();
  if (enum_value) {
    ::google::protobuf::Arena* submessage_arena = enum_value->GetArena();
    if (message_arena != submessage_arena) {
      enum_value = ::google::protobuf::internal::GetOwnedMessage(message_arena, enum_value, submessage_arena);
    }
    set_has_enum_value();
    _impl_.value_.enum_value_ = enum_value;
  }
}
void BamlOutboundValue::set_allocated_literal_value(::baml_bridge::cffi::v1::BamlLiteralValue* PROTOBUF_NULLABLE literal_value) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_value();
  if (literal_value) {
    ::google::protobuf::Arena* submessage_arena = literal_value->GetArena();
    if (message_arena != submessage_arena) {
      literal_value = ::google::protobuf::internal::GetOwnedMessage(message_arena, literal_value, submessage_arena);
    }
    set_has_literal_value();
    _impl_.value_.literal_value_ = literal_value;
  }
}
void BamlOutboundValue::set_allocated_list_value(::baml_bridge::cffi::v1::BamlValueList* PROTOBUF_NULLABLE list_value) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_value();
  if (list_value) {
    ::google::protobuf::Arena* submessage_arena = list_value->GetArena();
    if (message_arena != submessage_arena) {
      list_value = ::google::protobuf::internal::GetOwnedMessage(message_arena, list_value, submessage_arena);
    }
    set_has_list_value();
    _impl_.value_.list_value_ = list_value;
  }
}
void BamlOutboundValue::set_allocated_map_value(::baml_bridge::cffi::v1::BamlValueMap* PROTOBUF_NULLABLE map_value) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_value();
  if (map_value) {
    ::google::protobuf::Arena* submessage_arena = map_value->GetArena();
    if (message_arena != submessage_arena) {
      map_value = ::google::protobuf::internal::GetOwnedMessage(message_arena, map_value, submessage_arena);
    }
    set_has_map_value();
    _impl_.value_.map_value_ = map_value;
  }
}
void BamlOutboundValue::set_allocated_union_variant_value(::baml_bridge::cffi::v1::BamlValueUnionVariant* PROTOBUF_NULLABLE union_variant_value) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_value();
  if (union_variant_value) {
    ::google::protobuf::Arena* submessage_arena = union_variant_value->GetArena();
    if (message_arena != submessage_arena) {
      union_variant_value = ::google::protobuf::internal::GetOwnedMessage(message_arena, union_variant_value, submessage_arena);
    }
    set_has_union_variant_value();
    _impl_.value_.union_variant_value_ = union_variant_value;
  }
}
void BamlOutboundValue::set_allocated_handle_value(::baml_bridge::cffi::v1::BamlOutboundHandle* PROTOBUF_NULLABLE handle_value) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_value();
  if (handle_value) {
    ::google::protobuf::Arena* submessage_arena = handle_value->GetArena();
    if (message_arena != submessage_arena) {
      handle_value = ::google::protobuf::internal::GetOwnedMessage(message_arena, handle_value, submessage_arena);
    }
    set_has_handle_value();
    _impl_.value_.handle_value_ = handle_value;
  }
}
void BamlOutboundValue::set_allocated_media_value(::baml_bridge::cffi::v1::BamlValueMedia* PROTOBUF_NULLABLE media_value) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_value();
  if (media_value) {
    ::google::protobuf::Arena* submessage_arena = media_value->GetArena();
    if (message_arena != submessage_arena) {
      media_value = ::google::protobuf::internal::GetOwnedMessage(message_arena, media_value, submessage_arena);
    }
    set_has_media_value();
    _impl_.value_.media_value_ = media_value;
  }
}
void BamlOutboundValue::set_allocated_prompt_ast_value(::baml_bridge::cffi::v1::BamlValuePromptAst* PROTOBUF_NULLABLE prompt_ast_value) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_value();
  if (prompt_ast_value) {
    ::google::protobuf::Arena* submessage_arena = prompt_ast_value->GetArena();
    if (message_arena != submessage_arena) {
      prompt_ast_value = ::google::protobuf::internal::GetOwnedMessage(message_arena, prompt_ast_value, submessage_arena);
    }
    set_has_prompt_ast_value();
    _impl_.value_.prompt_ast_value_ = prompt_ast_value;
  }
}
void BamlOutboundValue::set_allocated_ty_value(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE ty_value) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_value();
  if (ty_value) {
    ::google::protobuf::Arena* submessage_arena = reinterpret_cast<::google::protobuf::MessageLite*>(ty_value)->GetArena();
    if (message_arena != submessage_arena) {
      ty_value = ::google::protobuf::internal::GetOwnedMessage(message_arena, ty_value, submessage_arena);
    }
    set_has_ty_value();
    _impl_.value_.ty_value_ = ty_value;
  }
}
void BamlOutboundValue::clear_ty_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() == kTyValue) {
    if (GetArena() == nullptr) {
      delete _impl_.value_.ty_value_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.value_.ty_value_ != nullptr) {
        _impl_.value_.ty_value_->Clear();
      }
    }
    clear_has_value();
  }
}
void BamlOutboundValue::set_allocated_tuple_value(::baml_bridge::cffi::v1::BamlValueTuple* PROTOBUF_NULLABLE tuple_value) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_value();
  if (tuple_value) {
    ::google::protobuf::Arena* submessage_arena = tuple_value->GetArena();
    if (message_arena != submessage_arena) {
      tuple_value = ::google::protobuf::internal::GetOwnedMessage(message_arena, tuple_value, submessage_arena);
    }
    set_has_tuple_value();
    _impl_.value_.tuple_value_ = tuple_value;
  }
}
BamlOutboundValue::BamlOutboundValue(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlOutboundValue_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE BamlOutboundValue::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::BamlOutboundValue& from_msg)
      : value_{},
        _cached_size_{0},
        _oneof_case_{from._oneof_case_[0]} {}

BamlOutboundValue::BamlOutboundValue(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const BamlOutboundValue& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlOutboundValue_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  BamlOutboundValue* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);
  switch (value_case()) {
    case VALUE_NOT_SET:
      break;
      case kNullValue:
        _impl_.value_.null_value_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_.null_value_);
        break;
      case kStringValue:
        new (&_impl_.value_.string_value_) decltype(_impl_.value_.string_value_){arena, from._impl_.value_.string_value_};
        break;
      case kIntValue:
        _impl_.value_.int_value_ = from._impl_.value_.int_value_;
        break;
      case kFloatValue:
        _impl_.value_.float_value_ = from._impl_.value_.float_value_;
        break;
      case kBoolValue:
        _impl_.value_.bool_value_ = from._impl_.value_.bool_value_;
        break;
      case kClassValue:
        _impl_.value_.class_value_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_.class_value_);
        break;
      case kEnumValue:
        _impl_.value_.enum_value_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_.enum_value_);
        break;
      case kLiteralValue:
        _impl_.value_.literal_value_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_.literal_value_);
        break;
      case kListValue:
        _impl_.value_.list_value_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_.list_value_);
        break;
      case kMapValue:
        _impl_.value_.map_value_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_.map_value_);
        break;
      case kUnionVariantValue:
        _impl_.value_.union_variant_value_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_.union_variant_value_);
        break;
      case kHandleValue:
        _impl_.value_.handle_value_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_.handle_value_);
        break;
      case kMediaValue:
        _impl_.value_.media_value_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_.media_value_);
        break;
      case kPromptAstValue:
        _impl_.value_.prompt_ast_value_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_.prompt_ast_value_);
        break;
      case kUint8ArrayValue:
        new (&_impl_.value_.uint8array_value_) decltype(_impl_.value_.uint8array_value_){arena, from._impl_.value_.uint8array_value_};
        break;
      case kBigintValue:
        new (&_impl_.value_.bigint_value_) decltype(_impl_.value_.bigint_value_){arena, from._impl_.value_.bigint_value_};
        break;
      case kTyValue:
        _impl_.value_.ty_value_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_.ty_value_);
        break;
      case kTupleValue:
        _impl_.value_.tuple_value_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_.tuple_value_);
        break;
  }

}
PROTOBUF_NDEBUG_INLINE BamlOutboundValue::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : value_{},
        _cached_size_{0},
        _oneof_case_{} {}

inline void BamlOutboundValue::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
}
BamlOutboundValue::~BamlOutboundValue() {
  SharedDtor(*this);
}
inline void BamlOutboundValue::SharedDtor(MessageLite& self) {
  BamlOutboundValue& this_ = static_cast<BamlOutboundValue&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  if (this_.has_value()) {
    this_.clear_value();
  }
  this_._impl_.~Impl_();
}

void BamlOutboundValue::clear_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  switch (value_case()) {
    case kNullValue: {
      if (GetArena() == nullptr) {
        delete _impl_.value_.null_value_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.value_.null_value_ != nullptr) {
          _impl_.value_.null_value_->Clear();
        }
      }
      break;
    }
    case kStringValue: {
      _impl_.value_.string_value_.Destroy();
      break;
    }
    case kIntValue: {
      break;
    }
    case kFloatValue: {
      break;
    }
    case kBoolValue: {
      break;
    }
    case kClassValue: {
      if (GetArena() == nullptr) {
        delete _impl_.value_.class_value_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.value_.class_value_ != nullptr) {
          _impl_.value_.class_value_->Clear();
        }
      }
      break;
    }
    case kEnumValue: {
      if (GetArena() == nullptr) {
        delete _impl_.value_.enum_value_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.value_.enum_value_ != nullptr) {
          _impl_.value_.enum_value_->Clear();
        }
      }
      break;
    }
    case kLiteralValue: {
      if (GetArena() == nullptr) {
        delete _impl_.value_.literal_value_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.value_.literal_value_ != nullptr) {
          _impl_.value_.literal_value_->Clear();
        }
      }
      break;
    }
    case kListValue: {
      if (GetArena() == nullptr) {
        delete _impl_.value_.list_value_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.value_.list_value_ != nullptr) {
          _impl_.value_.list_value_->Clear();
        }
      }
      break;
    }
    case kMapValue: {
      if (GetArena() == nullptr) {
        delete _impl_.value_.map_value_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.value_.map_value_ != nullptr) {
          _impl_.value_.map_value_->Clear();
        }
      }
      break;
    }
    case kUnionVariantValue: {
      if (GetArena() == nullptr) {
        delete _impl_.value_.union_variant_value_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.value_.union_variant_value_ != nullptr) {
          _impl_.value_.union_variant_value_->Clear();
        }
      }
      break;
    }
    case kHandleValue: {
      if (GetArena() == nullptr) {
        delete _impl_.value_.handle_value_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.value_.handle_value_ != nullptr) {
          _impl_.value_.handle_value_->Clear();
        }
      }
      break;
    }
    case kMediaValue: {
      if (GetArena() == nullptr) {
        delete _impl_.value_.media_value_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.value_.media_value_ != nullptr) {
          _impl_.value_.media_value_->Clear();
        }
      }
      break;
    }
    case kPromptAstValue: {
      if (GetArena() == nullptr) {
        delete _impl_.value_.prompt_ast_value_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.value_.prompt_ast_value_ != nullptr) {
          _impl_.value_.prompt_ast_value_->Clear();
        }
      }
      break;
    }
    case kUint8ArrayValue: {
      _impl_.value_.uint8array_value_.Destroy();
      break;
    }
    case kBigintValue: {
      _impl_.value_.bigint_value_.Destroy();
      break;
    }
    case kTyValue: {
      if (GetArena() == nullptr) {
        delete _impl_.value_.ty_value_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.value_.ty_value_ != nullptr) {
          _impl_.value_.ty_value_->Clear();
        }
      }
      break;
    }
    case kTupleValue: {
      if (GetArena() == nullptr) {
        delete _impl_.value_.tuple_value_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.value_.tuple_value_ != nullptr) {
          _impl_.value_.tuple_value_->Clear();
        }
      }
      break;
    }
    case VALUE_NOT_SET: {
      break;
    }
  }
  _impl_._oneof_case_[0] = VALUE_NOT_SET;
}


inline void* PROTOBUF_NONNULL BamlOutboundValue::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlOutboundValue(arena);
}
constexpr auto BamlOutboundValue::InternalNewImpl_() {
  return ::google::protobuf::internal::MessageCreator::ZeroInit(sizeof(BamlOutboundValue),
                                            alignof(BamlOutboundValue));
}
constexpr auto BamlOutboundValue::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<38>{
      {
          &_BamlOutboundValue_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlOutboundValue::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlOutboundValue>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlOutboundValue::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlOutboundValue>(), &BamlOutboundValue::ByteSizeLong,
              &BamlOutboundValue::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlOutboundValue, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlOutboundValue",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<38> BamlOutboundValue_class_data_ =
    BamlOutboundValue::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlOutboundValue::GetClassData() const {
  return BamlOutboundValue_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<0, 18, 12, 86, 2>
BamlOutboundValue::_table_ = {
  {
    0,
    0,
    23, 0,
    offsetof(decltype(_table_), field_lookup_table),
    4288700929,
    offsetof(decltype(_table_), field_entries),
    18,
    12,
    offsetof(decltype(_table_), aux_entries),
    BamlOutboundValue_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlOutboundValue>(),
    #endif
  }, {{
    {::_pbi::TcParser::MiniParse, {}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(BamlOutboundValue, _impl_.value_.null_value_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlOutboundValue, _impl_.value_.string_value_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kUtf8String | ::_fl::kRepAString)},
    {PROTOBUF_FIELD_OFFSET(BamlOutboundValue, _impl_.value_.int_value_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kInt64)},
    {PROTOBUF_FIELD_OFFSET(BamlOutboundValue, _impl_.value_.float_value_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kDouble)},
    {PROTOBUF_FIELD_OFFSET(BamlOutboundValue, _impl_.value_.bool_value_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kBool)},
    {PROTOBUF_FIELD_OFFSET(BamlOutboundValue, _impl_.value_.class_value_), _Internal::kOneofCaseOffset + 0, 1,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlOutboundValue, _impl_.value_.enum_value_), _Internal::kOneofCaseOffset + 0, 2,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlOutboundValue, _impl_.value_.literal_value_), _Internal::kOneofCaseOffset + 0, 3,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlOutboundValue, _impl_.value_.list_value_), _Internal::kOneofCaseOffset + 0, 4,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlOutboundValue, _impl_.value_.map_value_), _Internal::kOneofCaseOffset + 0, 5,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlOutboundValue, _impl_.value_.union_variant_value_), _Internal::kOneofCaseOffset + 0, 6,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlOutboundValue, _impl_.value_.handle_value_), _Internal::kOneofCaseOffset + 0, 7,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlOutboundValue, _impl_.value_.media_value_), _Internal::kOneofCaseOffset + 0, 8,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlOutboundValue, _impl_.value_.prompt_ast_value_), _Internal::kOneofCaseOffset + 0, 9,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlOutboundValue, _impl_.value_.uint8array_value_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kBytes | ::_fl::kRepAString)},
    {PROTOBUF_FIELD_OFFSET(BamlOutboundValue, _impl_.value_.bigint_value_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kUtf8String | ::_fl::kRepAString)},
    {PROTOBUF_FIELD_OFFSET(BamlOutboundValue, _impl_.value_.ty_value_), _Internal::kOneofCaseOffset + 0, 10,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlOutboundValue, _impl_.value_.tuple_value_), _Internal::kOneofCaseOffset + 0, 11,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
  }},
  {{
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlValueNull>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlValueClass>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlValueEnum>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlLiteralValue>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlValueList>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlValueMap>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlValueUnionVariant>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlOutboundHandle>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlValueMedia>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlValuePromptAst>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTy>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlValueTuple>()},
  }},
  {{
    "\45\0\14\0\0\0\0\0\0\0\0\0\0\0\0\0\14\0\0\0\0\0\0\0"
    "baml_bridge.cffi.v1.BamlOutboundValue"
    "string_value"
    "bigint_value"
  }},
};
PROTOBUF_NOINLINE void BamlOutboundValue::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  clear_value();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlOutboundValue::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlOutboundValue& this_ = static_cast<const BamlOutboundValue&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlOutboundValue::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlOutboundValue& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  switch (this_.value_case()) {
    case kNullValue: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          2, *this_._impl_.value_.null_value_, this_._impl_.value_.null_value_->GetCachedSize(), target,
          stream);
      break;
    }
    case kStringValue: {
      const ::std::string& _s = this_._internal_string_value();
      ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
          _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.BamlOutboundValue.string_value");
      target = stream->WriteStringMaybeAliased(3, _s, target);
      break;
    }
    case kIntValue: {
      target =
          ::google::protobuf::internal::WireFormatLite::WriteInt64ToArrayWithField<4>(
              stream, this_._internal_int_value(), target);
      break;
    }
    case kFloatValue: {
      target = stream->EnsureSpace(target);
      target = ::_pbi::WireFormatLite::WriteDoubleToArray(
          5, this_._internal_float_value(), target);
      break;
    }
    case kBoolValue: {
      target = stream->EnsureSpace(target);
      target = ::_pbi::WireFormatLite::WriteBoolToArray(
          6, this_._internal_bool_value(), target);
      break;
    }
    case kClassValue: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          7, *this_._impl_.value_.class_value_, this_._impl_.value_.class_value_->GetCachedSize(), target,
          stream);
      break;
    }
    case kEnumValue: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          8, *this_._impl_.value_.enum_value_, this_._impl_.value_.enum_value_->GetCachedSize(), target,
          stream);
      break;
    }
    case kLiteralValue: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          9, *this_._impl_.value_.literal_value_, this_._impl_.value_.literal_value_->GetCachedSize(), target,
          stream);
      break;
    }
    case kListValue: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          11, *this_._impl_.value_.list_value_, this_._impl_.value_.list_value_->GetCachedSize(), target,
          stream);
      break;
    }
    case kMapValue: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          12, *this_._impl_.value_.map_value_, this_._impl_.value_.map_value_->GetCachedSize(), target,
          stream);
      break;
    }
    case kUnionVariantValue: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          13, *this_._impl_.value_.union_variant_value_, this_._impl_.value_.union_variant_value_->GetCachedSize(), target,
          stream);
      break;
    }
    case kHandleValue: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          16, *this_._impl_.value_.handle_value_, this_._impl_.value_.handle_value_->GetCachedSize(), target,
          stream);
      break;
    }
    case kMediaValue: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          17, *this_._impl_.value_.media_value_, this_._impl_.value_.media_value_->GetCachedSize(), target,
          stream);
      break;
    }
    case kPromptAstValue: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          18, *this_._impl_.value_.prompt_ast_value_, this_._impl_.value_.prompt_ast_value_->GetCachedSize(), target,
          stream);
      break;
    }
    case kUint8ArrayValue: {
      const ::std::string& _s = this_._internal_uint8array_value();
      target = stream->WriteBytesMaybeAliased(19, _s, target);
      break;
    }
    case kBigintValue: {
      const ::std::string& _s = this_._internal_bigint_value();
      ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
          _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.BamlOutboundValue.bigint_value");
      target = stream->WriteStringMaybeAliased(20, _s, target);
      break;
    }
    case kTyValue: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          21, *this_._impl_.value_.ty_value_, this_._impl_.value_.ty_value_->GetCachedSize(), target,
          stream);
      break;
    }
    case kTupleValue: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          23, *this_._impl_.value_.tuple_value_, this_._impl_.value_.tuple_value_->GetCachedSize(), target,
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
::size_t BamlOutboundValue::ByteSizeLong(const MessageLite& base) {
  const BamlOutboundValue& this_ = static_cast<const BamlOutboundValue&>(base);
#else
::size_t BamlOutboundValue::ByteSizeLong() const {
  const BamlOutboundValue& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  switch (this_.value_case()) {
    case kNullValue: {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.value_.null_value_);
      break;
    }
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
    case kFloatValue: {
      total_size += 9;
      break;
    }
    case kBoolValue: {
      total_size += 2;
      break;
    }
    case kClassValue: {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.value_.class_value_);
      break;
    }
    case kEnumValue: {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.value_.enum_value_);
      break;
    }
    case kLiteralValue: {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.value_.literal_value_);
      break;
    }
    case kListValue: {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.value_.list_value_);
      break;
    }
    case kMapValue: {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.value_.map_value_);
      break;
    }
    case kUnionVariantValue: {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.value_.union_variant_value_);
      break;
    }
    case kHandleValue: {
      total_size += 2 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.value_.handle_value_);
      break;
    }
    case kMediaValue: {
      total_size += 2 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.value_.media_value_);
      break;
    }
    case kPromptAstValue: {
      total_size += 2 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.value_.prompt_ast_value_);
      break;
    }
    case kUint8ArrayValue: {
      total_size += 2 + ::google::protobuf::internal::WireFormatLite::BytesSize(
                                      this_._internal_uint8array_value());
      break;
    }
    case kBigintValue: {
      total_size += 2 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                      this_._internal_bigint_value());
      break;
    }
    case kTyValue: {
      total_size += 2 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.value_.ty_value_);
      break;
    }
    case kTupleValue: {
      total_size += 2 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.value_.tuple_value_);
      break;
    }
    case VALUE_NOT_SET: {
      break;
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void BamlOutboundValue::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlOutboundValue*>(&to_msg);
  auto& from = static_cast<const BamlOutboundValue&>(from_msg);
  ::google::protobuf::Arena* arena = _this->GetArena();
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  if (const uint32_t oneof_from_case = from._impl_._oneof_case_[0]) {
    const uint32_t oneof_to_case = _this->_impl_._oneof_case_[0];
    const bool oneof_needs_init = oneof_to_case != oneof_from_case;
    if (oneof_needs_init) {
      if (oneof_to_case != 0) {
        _this->clear_value();
      }
      _this->_impl_._oneof_case_[0] = oneof_from_case;
    }

    switch (oneof_from_case) {
      case kNullValue: {
        if (oneof_needs_init) {
          _this->_impl_.value_.null_value_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_.null_value_);
        } else {
          _this->_impl_.value_.null_value_->CheckTypeAndMergeFrom(*from._impl_.value_.null_value_);
        }
        break;
      }
      case kStringValue: {
        if (oneof_needs_init) {
          _this->_impl_.value_.string_value_.InitDefault();
        }
        _this->_impl_.value_.string_value_.Set(from._internal_string_value(), arena);
        break;
      }
      case kIntValue: {
        _this->_impl_.value_.int_value_ = from._impl_.value_.int_value_;
        break;
      }
      case kFloatValue: {
        _this->_impl_.value_.float_value_ = from._impl_.value_.float_value_;
        break;
      }
      case kBoolValue: {
        _this->_impl_.value_.bool_value_ = from._impl_.value_.bool_value_;
        break;
      }
      case kClassValue: {
        if (oneof_needs_init) {
          _this->_impl_.value_.class_value_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_.class_value_);
        } else {
          _this->_impl_.value_.class_value_->CheckTypeAndMergeFrom(*from._impl_.value_.class_value_);
        }
        break;
      }
      case kEnumValue: {
        if (oneof_needs_init) {
          _this->_impl_.value_.enum_value_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_.enum_value_);
        } else {
          _this->_impl_.value_.enum_value_->CheckTypeAndMergeFrom(*from._impl_.value_.enum_value_);
        }
        break;
      }
      case kLiteralValue: {
        if (oneof_needs_init) {
          _this->_impl_.value_.literal_value_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_.literal_value_);
        } else {
          _this->_impl_.value_.literal_value_->CheckTypeAndMergeFrom(*from._impl_.value_.literal_value_);
        }
        break;
      }
      case kListValue: {
        if (oneof_needs_init) {
          _this->_impl_.value_.list_value_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_.list_value_);
        } else {
          _this->_impl_.value_.list_value_->CheckTypeAndMergeFrom(*from._impl_.value_.list_value_);
        }
        break;
      }
      case kMapValue: {
        if (oneof_needs_init) {
          _this->_impl_.value_.map_value_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_.map_value_);
        } else {
          _this->_impl_.value_.map_value_->CheckTypeAndMergeFrom(*from._impl_.value_.map_value_);
        }
        break;
      }
      case kUnionVariantValue: {
        if (oneof_needs_init) {
          _this->_impl_.value_.union_variant_value_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_.union_variant_value_);
        } else {
          _this->_impl_.value_.union_variant_value_->CheckTypeAndMergeFrom(*from._impl_.value_.union_variant_value_);
        }
        break;
      }
      case kHandleValue: {
        if (oneof_needs_init) {
          _this->_impl_.value_.handle_value_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_.handle_value_);
        } else {
          _this->_impl_.value_.handle_value_->CheckTypeAndMergeFrom(*from._impl_.value_.handle_value_);
        }
        break;
      }
      case kMediaValue: {
        if (oneof_needs_init) {
          _this->_impl_.value_.media_value_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_.media_value_);
        } else {
          _this->_impl_.value_.media_value_->CheckTypeAndMergeFrom(*from._impl_.value_.media_value_);
        }
        break;
      }
      case kPromptAstValue: {
        if (oneof_needs_init) {
          _this->_impl_.value_.prompt_ast_value_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_.prompt_ast_value_);
        } else {
          _this->_impl_.value_.prompt_ast_value_->CheckTypeAndMergeFrom(*from._impl_.value_.prompt_ast_value_);
        }
        break;
      }
      case kUint8ArrayValue: {
        if (oneof_needs_init) {
          _this->_impl_.value_.uint8array_value_.InitDefault();
        }
        _this->_impl_.value_.uint8array_value_.Set(from._internal_uint8array_value(), arena);
        break;
      }
      case kBigintValue: {
        if (oneof_needs_init) {
          _this->_impl_.value_.bigint_value_.InitDefault();
        }
        _this->_impl_.value_.bigint_value_.Set(from._internal_bigint_value(), arena);
        break;
      }
      case kTyValue: {
        if (oneof_needs_init) {
          _this->_impl_.value_.ty_value_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_.ty_value_);
        } else {
          _this->_impl_.value_.ty_value_->CheckTypeAndMergeFrom(*from._impl_.value_.ty_value_);
        }
        break;
      }
      case kTupleValue: {
        if (oneof_needs_init) {
          _this->_impl_.value_.tuple_value_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_.tuple_value_);
        } else {
          _this->_impl_.value_.tuple_value_->CheckTypeAndMergeFrom(*from._impl_.value_.tuple_value_);
        }
        break;
      }
      case VALUE_NOT_SET:
        break;
    }
  }
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlOutboundValue::CopyFrom(const BamlOutboundValue& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlOutboundValue::InternalSwap(BamlOutboundValue* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_.value_, other->_impl_.value_);
  swap(_impl_._oneof_case_[0], other->_impl_._oneof_case_[0]);
}

class BamlOutboundHandle::_Internal {
 public:
  using HasBits =
      decltype(::std::declval<BamlOutboundHandle>()._impl_._has_bits_);
  static constexpr ::int32_t kHasBitsOffset =
      8 * PROTOBUF_FIELD_OFFSET(BamlOutboundHandle, _impl_._has_bits_);
};

void BamlOutboundHandle::clear_ty() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.ty_ != nullptr) _impl_.ty_->Clear();
  _impl_._has_bits_[0] &= ~0x00000001u;
}
BamlOutboundHandle::BamlOutboundHandle(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlOutboundHandle_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE BamlOutboundHandle::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::BamlOutboundHandle& from_msg)
      : _has_bits_{from._has_bits_},
        _cached_size_{0} {}

BamlOutboundHandle::BamlOutboundHandle(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const BamlOutboundHandle& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlOutboundHandle_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  BamlOutboundHandle* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);
  ::uint32_t cached_has_bits = _impl_._has_bits_[0];
  _impl_.ty_ = ((cached_has_bits & 0x00000001u) != 0)
                ? ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_)
                : nullptr;
  ::memcpy(reinterpret_cast<char *>(&_impl_) +
               offsetof(Impl_, key_),
           reinterpret_cast<const char *>(&from._impl_) +
               offsetof(Impl_, key_),
           offsetof(Impl_, handle_type_) -
               offsetof(Impl_, key_) +
               sizeof(Impl_::handle_type_));

}
PROTOBUF_NDEBUG_INLINE BamlOutboundHandle::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : _cached_size_{0} {}

inline void BamlOutboundHandle::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
  ::memset(reinterpret_cast<char *>(&_impl_) +
               offsetof(Impl_, ty_),
           0,
           offsetof(Impl_, handle_type_) -
               offsetof(Impl_, ty_) +
               sizeof(Impl_::handle_type_));
}
BamlOutboundHandle::~BamlOutboundHandle() {
  SharedDtor(*this);
}
inline void BamlOutboundHandle::SharedDtor(MessageLite& self) {
  BamlOutboundHandle& this_ = static_cast<BamlOutboundHandle&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  delete this_._impl_.ty_;
  this_._impl_.~Impl_();
}

inline void* PROTOBUF_NONNULL BamlOutboundHandle::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlOutboundHandle(arena);
}
constexpr auto BamlOutboundHandle::InternalNewImpl_() {
  return ::google::protobuf::internal::MessageCreator::ZeroInit(sizeof(BamlOutboundHandle),
                                            alignof(BamlOutboundHandle));
}
constexpr auto BamlOutboundHandle::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<39>{
      {
          &_BamlOutboundHandle_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlOutboundHandle::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlOutboundHandle>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlOutboundHandle::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlOutboundHandle>(), &BamlOutboundHandle::ByteSizeLong,
              &BamlOutboundHandle::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlOutboundHandle, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlOutboundHandle",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<39> BamlOutboundHandle_class_data_ =
    BamlOutboundHandle::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlOutboundHandle::GetClassData() const {
  return BamlOutboundHandle_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<2, 4, 1, 0, 2>
BamlOutboundHandle::_table_ = {
  {
    PROTOBUF_FIELD_OFFSET(BamlOutboundHandle, _impl_._has_bits_),
    0,
    4, 24,
    offsetof(decltype(_table_), field_lookup_table),
    4294967280,
    offsetof(decltype(_table_), field_entries),
    4,
    1,
    offsetof(decltype(_table_), aux_entries),
    BamlOutboundHandle_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlOutboundHandle>(),
    #endif
  }, {{
    {::_pbi::TcParser::FastV64S1,
     {32, 2, 0, PROTOBUF_FIELD_OFFSET(BamlOutboundHandle, _impl_.pin_)}},
    {::_pbi::TcParser::FastV64S1,
     {8, 1, 0, PROTOBUF_FIELD_OFFSET(BamlOutboundHandle, _impl_.key_)}},
    {::_pbi::TcParser::FastV32S1,
     {16, 3, 0, PROTOBUF_FIELD_OFFSET(BamlOutboundHandle, _impl_.handle_type_)}},
    {::_pbi::TcParser::FastMtS1,
     {26, 0, 0, PROTOBUF_FIELD_OFFSET(BamlOutboundHandle, _impl_.ty_)}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(BamlOutboundHandle, _impl_.key_), _Internal::kHasBitsOffset + 1, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kUInt64)},
    {PROTOBUF_FIELD_OFFSET(BamlOutboundHandle, _impl_.handle_type_), _Internal::kHasBitsOffset + 3, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kOpenEnum)},
    {PROTOBUF_FIELD_OFFSET(BamlOutboundHandle, _impl_.ty_), _Internal::kHasBitsOffset + 0, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlOutboundHandle, _impl_.pin_), _Internal::kHasBitsOffset + 2, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kUInt64)},
  }},
  {{
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTy>()},
  }},
  {{
  }},
};
PROTOBUF_NOINLINE void BamlOutboundHandle::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = _impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000001u) != 0) {
    ABSL_DCHECK(_impl_.ty_ != nullptr);
    _impl_.ty_->Clear();
  }
  if ((cached_has_bits & 0x0000000eu) != 0) {
    ::memset(&_impl_.key_, 0, static_cast<::size_t>(
        reinterpret_cast<char*>(&_impl_.handle_type_) -
        reinterpret_cast<char*>(&_impl_.key_)) + sizeof(_impl_.handle_type_));
  }
  _impl_._has_bits_.Clear();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlOutboundHandle::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlOutboundHandle& this_ = static_cast<const BamlOutboundHandle&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlOutboundHandle::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlOutboundHandle& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  if ((this_._impl_._has_bits_[0] & 0x00000002u) != 0) {
    if (this_._internal_key() != 0) {
      target = stream->EnsureSpace(target);
      target = ::_pbi::WireFormatLite::WriteUInt64ToArray(
          1, this_._internal_key(), target);
    }
  }

  if ((this_._impl_._has_bits_[0] & 0x00000008u) != 0) {
    if (this_._internal_handle_type() != 0) {
      target = stream->EnsureSpace(target);
      target = ::_pbi::WireFormatLite::WriteEnumToArray(
          2, this_._internal_handle_type(), target);
    }
  }

  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000001u) != 0) {
    target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
        3, *this_._impl_.ty_, this_._impl_.ty_->GetCachedSize(), target,
        stream);
  }

  if ((cached_has_bits & 0x00000004u) != 0) {
    if (this_._internal_pin() != 0) {
      target = stream->EnsureSpace(target);
      target = ::_pbi::WireFormatLite::WriteUInt64ToArray(
          4, this_._internal_pin(), target);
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
::size_t BamlOutboundHandle::ByteSizeLong(const MessageLite& base) {
  const BamlOutboundHandle& this_ = static_cast<const BamlOutboundHandle&>(base);
#else
::size_t BamlOutboundHandle::ByteSizeLong() const {
  const BamlOutboundHandle& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  ::_pbi::Prefetch5LinesFrom7Lines(&this_);
  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x0000000fu) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.ty_);
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      if (this_._internal_key() != 0) {
        total_size += ::_pbi::WireFormatLite::UInt64SizePlusOne(
            this_._internal_key());
      }
    }
    if ((cached_has_bits & 0x00000004u) != 0) {
      if (this_._internal_pin() != 0) {
        total_size += ::_pbi::WireFormatLite::UInt64SizePlusOne(
            this_._internal_pin());
      }
    }
    if ((cached_has_bits & 0x00000008u) != 0) {
      if (this_._internal_handle_type() != 0) {
        total_size += 1 +
                      ::_pbi::WireFormatLite::EnumSize(this_._internal_handle_type());
      }
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void BamlOutboundHandle::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlOutboundHandle*>(&to_msg);
  auto& from = static_cast<const BamlOutboundHandle&>(from_msg);
  ::google::protobuf::Arena* arena = _this->GetArena();
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = from._impl_._has_bits_[0];
  if ((cached_has_bits & 0x0000000fu) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      ABSL_DCHECK(from._impl_.ty_ != nullptr);
      if (_this->_impl_.ty_ == nullptr) {
        _this->_impl_.ty_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.ty_);
      } else {
        _this->_impl_.ty_->MergeFrom(*from._impl_.ty_);
      }
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      if (from._internal_key() != 0) {
        _this->_impl_.key_ = from._impl_.key_;
      }
    }
    if ((cached_has_bits & 0x00000004u) != 0) {
      if (from._internal_pin() != 0) {
        _this->_impl_.pin_ = from._impl_.pin_;
      }
    }
    if ((cached_has_bits & 0x00000008u) != 0) {
      if (from._internal_handle_type() != 0) {
        _this->_impl_.handle_type_ = from._impl_.handle_type_;
      }
    }
  }
  _this->_impl_._has_bits_[0] |= cached_has_bits;
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlOutboundHandle::CopyFrom(const BamlOutboundHandle& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlOutboundHandle::InternalSwap(BamlOutboundHandle* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_._has_bits_[0], other->_impl_._has_bits_[0]);
  ::google::protobuf::internal::memswap<
      PROTOBUF_FIELD_OFFSET(BamlOutboundHandle, _impl_.handle_type_)
      + sizeof(BamlOutboundHandle::_impl_.handle_type_)
      - PROTOBUF_FIELD_OFFSET(BamlOutboundHandle, _impl_.ty_)>(
          reinterpret_cast<char*>(&_impl_.ty_),
          reinterpret_cast<char*>(&other->_impl_.ty_));
}

class BamlValueNull::_Internal {
 public:
};

BamlValueNull::BamlValueNull(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlValueNull_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
BamlValueNull::BamlValueNull(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlValueNull& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlValueNull_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(arena),
#endif
      _impl_(from._impl_) {
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
}
PROTOBUF_NDEBUG_INLINE BamlValueNull::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : _cached_size_{0} {}

inline void BamlValueNull::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
}
BamlValueNull::~BamlValueNull() {
  SharedDtor(*this);
}
inline void BamlValueNull::SharedDtor(MessageLite& self) {
  BamlValueNull& this_ = static_cast<BamlValueNull&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  this_._impl_.~Impl_();
}

inline void* PROTOBUF_NONNULL BamlValueNull::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlValueNull(arena);
}
constexpr auto BamlValueNull::InternalNewImpl_() {
  return ::google::protobuf::internal::MessageCreator::ZeroInit(sizeof(BamlValueNull),
                                            alignof(BamlValueNull));
}
constexpr auto BamlValueNull::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<34>{
      {
          &_BamlValueNull_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlValueNull::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlValueNull>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlValueNull::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlValueNull>(), &BamlValueNull::ByteSizeLong,
              &BamlValueNull::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlValueNull, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlValueNull",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<34> BamlValueNull_class_data_ =
    BamlValueNull::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlValueNull::GetClassData() const {
  return BamlValueNull_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<0, 0, 0, 0, 2>
BamlValueNull::_table_ = {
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
    BamlValueNull_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlValueNull>(),
    #endif
  }, {{
    {::_pbi::TcParser::MiniParse, {}},
  }}, {{
    65535, 65535
  }},
  {{
  }},
};
PROTOBUF_NOINLINE void BamlValueNull::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlValueNull::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlValueNull& this_ = static_cast<const BamlValueNull&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlValueNull::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlValueNull& this_ = *this;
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
::size_t BamlValueNull::ByteSizeLong(const MessageLite& base) {
  const BamlValueNull& this_ = static_cast<const BamlValueNull&>(base);
#else
::size_t BamlValueNull::ByteSizeLong() const {
  const BamlValueNull& this_ = *this;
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

void BamlValueNull::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlValueNull*>(&to_msg);
  auto& from = static_cast<const BamlValueNull&>(from_msg);
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlValueNull::CopyFrom(const BamlValueNull& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlValueNull::InternalSwap(BamlValueNull* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
}

class BamlValueList::_Internal {
 public:
  using HasBits =
      decltype(::std::declval<BamlValueList>()._impl_._has_bits_);
  static constexpr ::int32_t kHasBitsOffset =
      8 * PROTOBUF_FIELD_OFFSET(BamlValueList, _impl_._has_bits_);
};

void BamlValueList::clear_item_type() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.item_type_ != nullptr) _impl_.item_type_->Clear();
  _impl_._has_bits_[0] &= ~0x00000001u;
}
BamlValueList::BamlValueList(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlValueList_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE BamlValueList::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::BamlValueList& from_msg)
      : _has_bits_{from._has_bits_},
        _cached_size_{0},
        items_{visibility, arena, from.items_} {}

BamlValueList::BamlValueList(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const BamlValueList& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlValueList_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  BamlValueList* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);
  ::uint32_t cached_has_bits = _impl_._has_bits_[0];
  _impl_.item_type_ = ((cached_has_bits & 0x00000001u) != 0)
                ? ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.item_type_)
                : nullptr;

}
PROTOBUF_NDEBUG_INLINE BamlValueList::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : _cached_size_{0},
        items_{visibility, arena} {}

inline void BamlValueList::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
  _impl_.item_type_ = {};
}
BamlValueList::~BamlValueList() {
  SharedDtor(*this);
}
inline void BamlValueList::SharedDtor(MessageLite& self) {
  BamlValueList& this_ = static_cast<BamlValueList&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  delete this_._impl_.item_type_;
  this_._impl_.~Impl_();
}

inline void* PROTOBUF_NONNULL BamlValueList::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlValueList(arena);
}
constexpr auto BamlValueList::InternalNewImpl_() {
  constexpr auto arena_bits = ::google::protobuf::internal::EncodePlacementArenaOffsets({
      PROTOBUF_FIELD_OFFSET(BamlValueList, _impl_.items_) +
          decltype(BamlValueList::_impl_.items_)::
              InternalGetArenaOffset(
                  ::google::protobuf::MessageLite::internal_visibility()),
  });
  if (arena_bits.has_value()) {
    return ::google::protobuf::internal::MessageCreator::ZeroInit(
        sizeof(BamlValueList), alignof(BamlValueList), *arena_bits);
  } else {
    return ::google::protobuf::internal::MessageCreator(&BamlValueList::PlacementNew_,
                                 sizeof(BamlValueList),
                                 alignof(BamlValueList));
  }
}
constexpr auto BamlValueList::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<34>{
      {
          &_BamlValueList_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlValueList::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlValueList>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlValueList::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlValueList>(), &BamlValueList::ByteSizeLong,
              &BamlValueList::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlValueList, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlValueList",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<34> BamlValueList_class_data_ =
    BamlValueList::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlValueList::GetClassData() const {
  return BamlValueList_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<1, 2, 2, 0, 2>
BamlValueList::_table_ = {
  {
    PROTOBUF_FIELD_OFFSET(BamlValueList, _impl_._has_bits_),
    0,
    2, 8,
    offsetof(decltype(_table_), field_lookup_table),
    4294967292,
    offsetof(decltype(_table_), field_entries),
    2,
    2,
    offsetof(decltype(_table_), aux_entries),
    BamlValueList_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlValueList>(),
    #endif
  }, {{
    {::_pbi::TcParser::FastMtR1,
     {18, 63, 1, PROTOBUF_FIELD_OFFSET(BamlValueList, _impl_.items_)}},
    {::_pbi::TcParser::FastMtS1,
     {10, 0, 0, PROTOBUF_FIELD_OFFSET(BamlValueList, _impl_.item_type_)}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(BamlValueList, _impl_.item_type_), _Internal::kHasBitsOffset + 0, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlValueList, _impl_.items_), -1, 1,
    (0 | ::_fl::kFcRepeated | ::_fl::kMessage | ::_fl::kTvTable)},
  }},
  {{
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTy>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlOutboundValue>()},
  }},
  {{
  }},
};
PROTOBUF_NOINLINE void BamlValueList::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _impl_.items_.Clear();
  cached_has_bits = _impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000001u) != 0) {
    ABSL_DCHECK(_impl_.item_type_ != nullptr);
    _impl_.item_type_->Clear();
  }
  _impl_._has_bits_.Clear();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlValueList::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlValueList& this_ = static_cast<const BamlValueList&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlValueList::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlValueList& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000001u) != 0) {
    target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
        1, *this_._impl_.item_type_, this_._impl_.item_type_->GetCachedSize(), target,
        stream);
  }

  for (unsigned i = 0, n = static_cast<unsigned>(
                           this_._internal_items_size());
       i < n; i++) {
    const auto& repfield = this_._internal_items().Get(i);
    target =
        ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
            2, repfield, repfield.GetCachedSize(),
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
::size_t BamlValueList::ByteSizeLong(const MessageLite& base) {
  const BamlValueList& this_ = static_cast<const BamlValueList&>(base);
#else
::size_t BamlValueList::ByteSizeLong() const {
  const BamlValueList& this_ = *this;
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
   {
    cached_has_bits = this_._impl_._has_bits_[0];
    if ((cached_has_bits & 0x00000001u) != 0) {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.item_type_);
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void BamlValueList::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlValueList*>(&to_msg);
  auto& from = static_cast<const BamlValueList&>(from_msg);
  ::google::protobuf::Arena* arena = _this->GetArena();
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _this->_internal_mutable_items()->MergeFrom(
      from._internal_items());
  cached_has_bits = from._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000001u) != 0) {
    ABSL_DCHECK(from._impl_.item_type_ != nullptr);
    if (_this->_impl_.item_type_ == nullptr) {
      _this->_impl_.item_type_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.item_type_);
    } else {
      _this->_impl_.item_type_->MergeFrom(*from._impl_.item_type_);
    }
  }
  _this->_impl_._has_bits_[0] |= cached_has_bits;
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlValueList::CopyFrom(const BamlValueList& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlValueList::InternalSwap(BamlValueList* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_._has_bits_[0], other->_impl_._has_bits_[0]);
  _impl_.items_.InternalSwap(&other->_impl_.items_);
  swap(_impl_.item_type_, other->_impl_.item_type_);
}

class BamlValueTuple::_Internal {
 public:
  using HasBits =
      decltype(::std::declval<BamlValueTuple>()._impl_._has_bits_);
  static constexpr ::int32_t kHasBitsOffset =
      8 * PROTOBUF_FIELD_OFFSET(BamlValueTuple, _impl_._has_bits_);
};

void BamlValueTuple::clear_tuple_type() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.tuple_type_ != nullptr) _impl_.tuple_type_->Clear();
  _impl_._has_bits_[0] &= ~0x00000001u;
}
BamlValueTuple::BamlValueTuple(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlValueTuple_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE BamlValueTuple::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::BamlValueTuple& from_msg)
      : _has_bits_{from._has_bits_},
        _cached_size_{0},
        items_{visibility, arena, from.items_} {}

BamlValueTuple::BamlValueTuple(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const BamlValueTuple& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlValueTuple_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  BamlValueTuple* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);
  ::uint32_t cached_has_bits = _impl_._has_bits_[0];
  _impl_.tuple_type_ = ((cached_has_bits & 0x00000001u) != 0)
                ? ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.tuple_type_)
                : nullptr;

}
PROTOBUF_NDEBUG_INLINE BamlValueTuple::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : _cached_size_{0},
        items_{visibility, arena} {}

inline void BamlValueTuple::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
  _impl_.tuple_type_ = {};
}
BamlValueTuple::~BamlValueTuple() {
  SharedDtor(*this);
}
inline void BamlValueTuple::SharedDtor(MessageLite& self) {
  BamlValueTuple& this_ = static_cast<BamlValueTuple&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  delete this_._impl_.tuple_type_;
  this_._impl_.~Impl_();
}

inline void* PROTOBUF_NONNULL BamlValueTuple::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlValueTuple(arena);
}
constexpr auto BamlValueTuple::InternalNewImpl_() {
  constexpr auto arena_bits = ::google::protobuf::internal::EncodePlacementArenaOffsets({
      PROTOBUF_FIELD_OFFSET(BamlValueTuple, _impl_.items_) +
          decltype(BamlValueTuple::_impl_.items_)::
              InternalGetArenaOffset(
                  ::google::protobuf::MessageLite::internal_visibility()),
  });
  if (arena_bits.has_value()) {
    return ::google::protobuf::internal::MessageCreator::ZeroInit(
        sizeof(BamlValueTuple), alignof(BamlValueTuple), *arena_bits);
  } else {
    return ::google::protobuf::internal::MessageCreator(&BamlValueTuple::PlacementNew_,
                                 sizeof(BamlValueTuple),
                                 alignof(BamlValueTuple));
  }
}
constexpr auto BamlValueTuple::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<35>{
      {
          &_BamlValueTuple_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlValueTuple::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlValueTuple>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlValueTuple::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlValueTuple>(), &BamlValueTuple::ByteSizeLong,
              &BamlValueTuple::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlValueTuple, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlValueTuple",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<35> BamlValueTuple_class_data_ =
    BamlValueTuple::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlValueTuple::GetClassData() const {
  return BamlValueTuple_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<1, 2, 2, 0, 2>
BamlValueTuple::_table_ = {
  {
    PROTOBUF_FIELD_OFFSET(BamlValueTuple, _impl_._has_bits_),
    0,
    2, 8,
    offsetof(decltype(_table_), field_lookup_table),
    4294967292,
    offsetof(decltype(_table_), field_entries),
    2,
    2,
    offsetof(decltype(_table_), aux_entries),
    BamlValueTuple_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlValueTuple>(),
    #endif
  }, {{
    {::_pbi::TcParser::FastMtS1,
     {18, 0, 1, PROTOBUF_FIELD_OFFSET(BamlValueTuple, _impl_.tuple_type_)}},
    {::_pbi::TcParser::FastMtR1,
     {10, 63, 0, PROTOBUF_FIELD_OFFSET(BamlValueTuple, _impl_.items_)}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(BamlValueTuple, _impl_.items_), -1, 0,
    (0 | ::_fl::kFcRepeated | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlValueTuple, _impl_.tuple_type_), _Internal::kHasBitsOffset + 0, 1,
    (0 | ::_fl::kFcOptional | ::_fl::kMessage | ::_fl::kTvTable)},
  }},
  {{
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlOutboundValue>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTy>()},
  }},
  {{
  }},
};
PROTOBUF_NOINLINE void BamlValueTuple::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _impl_.items_.Clear();
  cached_has_bits = _impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000001u) != 0) {
    ABSL_DCHECK(_impl_.tuple_type_ != nullptr);
    _impl_.tuple_type_->Clear();
  }
  _impl_._has_bits_.Clear();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlValueTuple::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlValueTuple& this_ = static_cast<const BamlValueTuple&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlValueTuple::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlValueTuple& this_ = *this;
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

  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000001u) != 0) {
    target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
        2, *this_._impl_.tuple_type_, this_._impl_.tuple_type_->GetCachedSize(), target,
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
::size_t BamlValueTuple::ByteSizeLong(const MessageLite& base) {
  const BamlValueTuple& this_ = static_cast<const BamlValueTuple&>(base);
#else
::size_t BamlValueTuple::ByteSizeLong() const {
  const BamlValueTuple& this_ = *this;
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
   {
    cached_has_bits = this_._impl_._has_bits_[0];
    if ((cached_has_bits & 0x00000001u) != 0) {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.tuple_type_);
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void BamlValueTuple::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlValueTuple*>(&to_msg);
  auto& from = static_cast<const BamlValueTuple&>(from_msg);
  ::google::protobuf::Arena* arena = _this->GetArena();
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _this->_internal_mutable_items()->MergeFrom(
      from._internal_items());
  cached_has_bits = from._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000001u) != 0) {
    ABSL_DCHECK(from._impl_.tuple_type_ != nullptr);
    if (_this->_impl_.tuple_type_ == nullptr) {
      _this->_impl_.tuple_type_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.tuple_type_);
    } else {
      _this->_impl_.tuple_type_->MergeFrom(*from._impl_.tuple_type_);
    }
  }
  _this->_impl_._has_bits_[0] |= cached_has_bits;
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlValueTuple::CopyFrom(const BamlValueTuple& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlValueTuple::InternalSwap(BamlValueTuple* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_._has_bits_[0], other->_impl_._has_bits_[0]);
  _impl_.items_.InternalSwap(&other->_impl_.items_);
  swap(_impl_.tuple_type_, other->_impl_.tuple_type_);
}

class BamlOutboundMapEntry::_Internal {
 public:
  using HasBits =
      decltype(::std::declval<BamlOutboundMapEntry>()._impl_._has_bits_);
  static constexpr ::int32_t kHasBitsOffset =
      8 * PROTOBUF_FIELD_OFFSET(BamlOutboundMapEntry, _impl_._has_bits_);
};

BamlOutboundMapEntry::BamlOutboundMapEntry(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlOutboundMapEntry_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE BamlOutboundMapEntry::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::BamlOutboundMapEntry& from_msg)
      : _has_bits_{from._has_bits_},
        _cached_size_{0},
        key_(arena, from.key_) {}

BamlOutboundMapEntry::BamlOutboundMapEntry(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const BamlOutboundMapEntry& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlOutboundMapEntry_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  BamlOutboundMapEntry* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);
  ::uint32_t cached_has_bits = _impl_._has_bits_[0];
  _impl_.value_ = ((cached_has_bits & 0x00000002u) != 0)
                ? ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_)
                : nullptr;

}
PROTOBUF_NDEBUG_INLINE BamlOutboundMapEntry::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : _cached_size_{0},
        key_(arena) {}

inline void BamlOutboundMapEntry::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
  _impl_.value_ = {};
}
BamlOutboundMapEntry::~BamlOutboundMapEntry() {
  SharedDtor(*this);
}
inline void BamlOutboundMapEntry::SharedDtor(MessageLite& self) {
  BamlOutboundMapEntry& this_ = static_cast<BamlOutboundMapEntry&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  this_._impl_.key_.Destroy();
  delete this_._impl_.value_;
  this_._impl_.~Impl_();
}

inline void* PROTOBUF_NONNULL BamlOutboundMapEntry::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlOutboundMapEntry(arena);
}
constexpr auto BamlOutboundMapEntry::InternalNewImpl_() {
  return ::google::protobuf::internal::MessageCreator::CopyInit(sizeof(BamlOutboundMapEntry),
                                            alignof(BamlOutboundMapEntry));
}
constexpr auto BamlOutboundMapEntry::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<41>{
      {
          &_BamlOutboundMapEntry_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlOutboundMapEntry::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlOutboundMapEntry>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlOutboundMapEntry::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlOutboundMapEntry>(), &BamlOutboundMapEntry::ByteSizeLong,
              &BamlOutboundMapEntry::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlOutboundMapEntry, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlOutboundMapEntry",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<41> BamlOutboundMapEntry_class_data_ =
    BamlOutboundMapEntry::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlOutboundMapEntry::GetClassData() const {
  return BamlOutboundMapEntry_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<1, 2, 1, 52, 2>
BamlOutboundMapEntry::_table_ = {
  {
    PROTOBUF_FIELD_OFFSET(BamlOutboundMapEntry, _impl_._has_bits_),
    0,
    2, 8,
    offsetof(decltype(_table_), field_lookup_table),
    4294967292,
    offsetof(decltype(_table_), field_entries),
    2,
    1,
    offsetof(decltype(_table_), aux_entries),
    BamlOutboundMapEntry_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlOutboundMapEntry>(),
    #endif
  }, {{
    {::_pbi::TcParser::FastMtS1,
     {18, 1, 0, PROTOBUF_FIELD_OFFSET(BamlOutboundMapEntry, _impl_.value_)}},
    {::_pbi::TcParser::FastUS1,
     {10, 0, 0, PROTOBUF_FIELD_OFFSET(BamlOutboundMapEntry, _impl_.key_)}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(BamlOutboundMapEntry, _impl_.key_), _Internal::kHasBitsOffset + 0, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kUtf8String | ::_fl::kRepAString)},
    {PROTOBUF_FIELD_OFFSET(BamlOutboundMapEntry, _impl_.value_), _Internal::kHasBitsOffset + 1, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kMessage | ::_fl::kTvTable)},
  }},
  {{
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlOutboundValue>()},
  }},
  {{
    "\50\3\0\0\0\0\0\0"
    "baml_bridge.cffi.v1.BamlOutboundMapEntry"
    "key"
  }},
};
PROTOBUF_NOINLINE void BamlOutboundMapEntry::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = _impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000003u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      _impl_.key_.ClearNonDefaultToEmpty();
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
::uint8_t* PROTOBUF_NONNULL BamlOutboundMapEntry::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlOutboundMapEntry& this_ = static_cast<const BamlOutboundMapEntry&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlOutboundMapEntry::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlOutboundMapEntry& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  if ((this_._impl_._has_bits_[0] & 0x00000001u) != 0) {
    if (!this_._internal_key().empty()) {
      const ::std::string& _s = this_._internal_key();
      ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
          _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.BamlOutboundMapEntry.key");
      target = stream->WriteStringMaybeAliased(1, _s, target);
    }
  }

  cached_has_bits = this_._impl_._has_bits_[0];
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
::size_t BamlOutboundMapEntry::ByteSizeLong(const MessageLite& base) {
  const BamlOutboundMapEntry& this_ = static_cast<const BamlOutboundMapEntry&>(base);
#else
::size_t BamlOutboundMapEntry::ByteSizeLong() const {
  const BamlOutboundMapEntry& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  ::_pbi::Prefetch5LinesFrom7Lines(&this_);
  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000003u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      if (!this_._internal_key().empty()) {
        total_size += 1 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                        this_._internal_key());
      }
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

void BamlOutboundMapEntry::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlOutboundMapEntry*>(&to_msg);
  auto& from = static_cast<const BamlOutboundMapEntry&>(from_msg);
  ::google::protobuf::Arena* arena = _this->GetArena();
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = from._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000003u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      if (!from._internal_key().empty()) {
        _this->_internal_set_key(from._internal_key());
      } else {
        if (_this->_impl_.key_.IsDefault()) {
          _this->_internal_set_key("");
        }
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

void BamlOutboundMapEntry::CopyFrom(const BamlOutboundMapEntry& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlOutboundMapEntry::InternalSwap(BamlOutboundMapEntry* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  auto* arena = GetArena();
  ABSL_DCHECK_EQ(arena, other->GetArena());
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_._has_bits_[0], other->_impl_._has_bits_[0]);
  ::_pbi::ArenaStringPtr::InternalSwap(&_impl_.key_, &other->_impl_.key_, arena);
  swap(_impl_.value_, other->_impl_.value_);
}

class BamlValueMap::_Internal {
 public:
  using HasBits =
      decltype(::std::declval<BamlValueMap>()._impl_._has_bits_);
  static constexpr ::int32_t kHasBitsOffset =
      8 * PROTOBUF_FIELD_OFFSET(BamlValueMap, _impl_._has_bits_);
};

void BamlValueMap::clear_key_type() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.key_type_ != nullptr) _impl_.key_type_->Clear();
  _impl_._has_bits_[0] &= ~0x00000001u;
}
void BamlValueMap::clear_value_type() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.value_type_ != nullptr) _impl_.value_type_->Clear();
  _impl_._has_bits_[0] &= ~0x00000002u;
}
BamlValueMap::BamlValueMap(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlValueMap_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE BamlValueMap::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::BamlValueMap& from_msg)
      : _has_bits_{from._has_bits_},
        _cached_size_{0},
        entries_{visibility, arena, from.entries_} {}

BamlValueMap::BamlValueMap(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const BamlValueMap& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlValueMap_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  BamlValueMap* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);
  ::uint32_t cached_has_bits = _impl_._has_bits_[0];
  _impl_.key_type_ = ((cached_has_bits & 0x00000001u) != 0)
                ? ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.key_type_)
                : nullptr;
  _impl_.value_type_ = ((cached_has_bits & 0x00000002u) != 0)
                ? ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_type_)
                : nullptr;

}
PROTOBUF_NDEBUG_INLINE BamlValueMap::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : _cached_size_{0},
        entries_{visibility, arena} {}

inline void BamlValueMap::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
  ::memset(reinterpret_cast<char *>(&_impl_) +
               offsetof(Impl_, key_type_),
           0,
           offsetof(Impl_, value_type_) -
               offsetof(Impl_, key_type_) +
               sizeof(Impl_::value_type_));
}
BamlValueMap::~BamlValueMap() {
  SharedDtor(*this);
}
inline void BamlValueMap::SharedDtor(MessageLite& self) {
  BamlValueMap& this_ = static_cast<BamlValueMap&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  delete this_._impl_.key_type_;
  delete this_._impl_.value_type_;
  this_._impl_.~Impl_();
}

inline void* PROTOBUF_NONNULL BamlValueMap::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlValueMap(arena);
}
constexpr auto BamlValueMap::InternalNewImpl_() {
  constexpr auto arena_bits = ::google::protobuf::internal::EncodePlacementArenaOffsets({
      PROTOBUF_FIELD_OFFSET(BamlValueMap, _impl_.entries_) +
          decltype(BamlValueMap::_impl_.entries_)::
              InternalGetArenaOffset(
                  ::google::protobuf::MessageLite::internal_visibility()),
  });
  if (arena_bits.has_value()) {
    return ::google::protobuf::internal::MessageCreator::ZeroInit(
        sizeof(BamlValueMap), alignof(BamlValueMap), *arena_bits);
  } else {
    return ::google::protobuf::internal::MessageCreator(&BamlValueMap::PlacementNew_,
                                 sizeof(BamlValueMap),
                                 alignof(BamlValueMap));
  }
}
constexpr auto BamlValueMap::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<33>{
      {
          &_BamlValueMap_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlValueMap::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlValueMap>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlValueMap::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlValueMap>(), &BamlValueMap::ByteSizeLong,
              &BamlValueMap::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlValueMap, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlValueMap",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<33> BamlValueMap_class_data_ =
    BamlValueMap::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlValueMap::GetClassData() const {
  return BamlValueMap_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<2, 3, 3, 0, 2>
BamlValueMap::_table_ = {
  {
    PROTOBUF_FIELD_OFFSET(BamlValueMap, _impl_._has_bits_),
    0,
    3, 24,
    offsetof(decltype(_table_), field_lookup_table),
    4294967288,
    offsetof(decltype(_table_), field_entries),
    3,
    3,
    offsetof(decltype(_table_), aux_entries),
    BamlValueMap_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlValueMap>(),
    #endif
  }, {{
    {::_pbi::TcParser::MiniParse, {}},
    {::_pbi::TcParser::FastMtS1,
     {10, 0, 0, PROTOBUF_FIELD_OFFSET(BamlValueMap, _impl_.key_type_)}},
    {::_pbi::TcParser::FastMtS1,
     {18, 1, 1, PROTOBUF_FIELD_OFFSET(BamlValueMap, _impl_.value_type_)}},
    {::_pbi::TcParser::FastMtR1,
     {26, 63, 2, PROTOBUF_FIELD_OFFSET(BamlValueMap, _impl_.entries_)}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(BamlValueMap, _impl_.key_type_), _Internal::kHasBitsOffset + 0, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlValueMap, _impl_.value_type_), _Internal::kHasBitsOffset + 1, 1,
    (0 | ::_fl::kFcOptional | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlValueMap, _impl_.entries_), -1, 2,
    (0 | ::_fl::kFcRepeated | ::_fl::kMessage | ::_fl::kTvTable)},
  }},
  {{
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTy>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTy>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlOutboundMapEntry>()},
  }},
  {{
  }},
};
PROTOBUF_NOINLINE void BamlValueMap::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _impl_.entries_.Clear();
  cached_has_bits = _impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000003u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      ABSL_DCHECK(_impl_.key_type_ != nullptr);
      _impl_.key_type_->Clear();
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      ABSL_DCHECK(_impl_.value_type_ != nullptr);
      _impl_.value_type_->Clear();
    }
  }
  _impl_._has_bits_.Clear();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlValueMap::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlValueMap& this_ = static_cast<const BamlValueMap&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlValueMap::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlValueMap& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000001u) != 0) {
    target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
        1, *this_._impl_.key_type_, this_._impl_.key_type_->GetCachedSize(), target,
        stream);
  }

  if ((cached_has_bits & 0x00000002u) != 0) {
    target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
        2, *this_._impl_.value_type_, this_._impl_.value_type_->GetCachedSize(), target,
        stream);
  }

  for (unsigned i = 0, n = static_cast<unsigned>(
                           this_._internal_entries_size());
       i < n; i++) {
    const auto& repfield = this_._internal_entries().Get(i);
    target =
        ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
            3, repfield, repfield.GetCachedSize(),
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
::size_t BamlValueMap::ByteSizeLong(const MessageLite& base) {
  const BamlValueMap& this_ = static_cast<const BamlValueMap&>(base);
#else
::size_t BamlValueMap::ByteSizeLong() const {
  const BamlValueMap& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  ::_pbi::Prefetch5LinesFrom7Lines(&this_);
   {
    {
      total_size += 1UL * this_._internal_entries_size();
      for (const auto& msg : this_._internal_entries()) {
        total_size += ::google::protobuf::internal::WireFormatLite::MessageSize(msg);
      }
    }
  }
  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000003u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.key_type_);
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.value_type_);
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void BamlValueMap::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlValueMap*>(&to_msg);
  auto& from = static_cast<const BamlValueMap&>(from_msg);
  ::google::protobuf::Arena* arena = _this->GetArena();
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _this->_internal_mutable_entries()->MergeFrom(
      from._internal_entries());
  cached_has_bits = from._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000003u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      ABSL_DCHECK(from._impl_.key_type_ != nullptr);
      if (_this->_impl_.key_type_ == nullptr) {
        _this->_impl_.key_type_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.key_type_);
      } else {
        _this->_impl_.key_type_->MergeFrom(*from._impl_.key_type_);
      }
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      ABSL_DCHECK(from._impl_.value_type_ != nullptr);
      if (_this->_impl_.value_type_ == nullptr) {
        _this->_impl_.value_type_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_type_);
      } else {
        _this->_impl_.value_type_->MergeFrom(*from._impl_.value_type_);
      }
    }
  }
  _this->_impl_._has_bits_[0] |= cached_has_bits;
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlValueMap::CopyFrom(const BamlValueMap& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlValueMap::InternalSwap(BamlValueMap* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_._has_bits_[0], other->_impl_._has_bits_[0]);
  _impl_.entries_.InternalSwap(&other->_impl_.entries_);
  ::google::protobuf::internal::memswap<
      PROTOBUF_FIELD_OFFSET(BamlValueMap, _impl_.value_type_)
      + sizeof(BamlValueMap::_impl_.value_type_)
      - PROTOBUF_FIELD_OFFSET(BamlValueMap, _impl_.key_type_)>(
          reinterpret_cast<char*>(&_impl_.key_type_),
          reinterpret_cast<char*>(&other->_impl_.key_type_));
}

class BamlValueClass::_Internal {
 public:
  using HasBits =
      decltype(::std::declval<BamlValueClass>()._impl_._has_bits_);
  static constexpr ::int32_t kHasBitsOffset =
      8 * PROTOBUF_FIELD_OFFSET(BamlValueClass, _impl_._has_bits_);
};

void BamlValueClass::clear_type_args() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.type_args_.Clear();
}
BamlValueClass::BamlValueClass(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlValueClass_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE BamlValueClass::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::BamlValueClass& from_msg)
      : _has_bits_{from._has_bits_},
        _cached_size_{0},
        fields_{visibility, arena, from.fields_},
        type_args_{visibility, arena, from.type_args_},
        name_(arena, from.name_) {}

BamlValueClass::BamlValueClass(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const BamlValueClass& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlValueClass_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  BamlValueClass* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);

}
PROTOBUF_NDEBUG_INLINE BamlValueClass::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : _cached_size_{0},
        fields_{visibility, arena},
        type_args_{visibility, arena},
        name_(arena) {}

inline void BamlValueClass::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
}
BamlValueClass::~BamlValueClass() {
  SharedDtor(*this);
}
inline void BamlValueClass::SharedDtor(MessageLite& self) {
  BamlValueClass& this_ = static_cast<BamlValueClass&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  this_._impl_.name_.Destroy();
  this_._impl_.~Impl_();
}

inline void* PROTOBUF_NONNULL BamlValueClass::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlValueClass(arena);
}
constexpr auto BamlValueClass::InternalNewImpl_() {
  constexpr auto arena_bits = ::google::protobuf::internal::EncodePlacementArenaOffsets({
      PROTOBUF_FIELD_OFFSET(BamlValueClass, _impl_.fields_) +
          decltype(BamlValueClass::_impl_.fields_)::
              InternalGetArenaOffset(
                  ::google::protobuf::MessageLite::internal_visibility()),
      PROTOBUF_FIELD_OFFSET(BamlValueClass, _impl_.type_args_) +
          decltype(BamlValueClass::_impl_.type_args_)::
              InternalGetArenaOffset(
                  ::google::protobuf::MessageLite::internal_visibility()),
  });
  if (arena_bits.has_value()) {
    return ::google::protobuf::internal::MessageCreator::CopyInit(
        sizeof(BamlValueClass), alignof(BamlValueClass), *arena_bits);
  } else {
    return ::google::protobuf::internal::MessageCreator(&BamlValueClass::PlacementNew_,
                                 sizeof(BamlValueClass),
                                 alignof(BamlValueClass));
  }
}
constexpr auto BamlValueClass::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<35>{
      {
          &_BamlValueClass_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlValueClass::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlValueClass>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlValueClass::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlValueClass>(), &BamlValueClass::ByteSizeLong,
              &BamlValueClass::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlValueClass, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlValueClass",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<35> BamlValueClass_class_data_ =
    BamlValueClass::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlValueClass::GetClassData() const {
  return BamlValueClass_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<2, 3, 2, 47, 2>
BamlValueClass::_table_ = {
  {
    PROTOBUF_FIELD_OFFSET(BamlValueClass, _impl_._has_bits_),
    0,
    3, 24,
    offsetof(decltype(_table_), field_lookup_table),
    4294967288,
    offsetof(decltype(_table_), field_entries),
    3,
    2,
    offsetof(decltype(_table_), aux_entries),
    BamlValueClass_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlValueClass>(),
    #endif
  }, {{
    {::_pbi::TcParser::MiniParse, {}},
    {::_pbi::TcParser::FastUS1,
     {10, 0, 0, PROTOBUF_FIELD_OFFSET(BamlValueClass, _impl_.name_)}},
    {::_pbi::TcParser::FastMtR1,
     {18, 63, 0, PROTOBUF_FIELD_OFFSET(BamlValueClass, _impl_.fields_)}},
    {::_pbi::TcParser::FastMtR1,
     {26, 63, 1, PROTOBUF_FIELD_OFFSET(BamlValueClass, _impl_.type_args_)}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(BamlValueClass, _impl_.name_), _Internal::kHasBitsOffset + 0, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kUtf8String | ::_fl::kRepAString)},
    {PROTOBUF_FIELD_OFFSET(BamlValueClass, _impl_.fields_), -1, 0,
    (0 | ::_fl::kFcRepeated | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlValueClass, _impl_.type_args_), -1, 1,
    (0 | ::_fl::kFcRepeated | ::_fl::kMessage | ::_fl::kTvTable)},
  }},
  {{
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlOutboundMapEntry>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTy>()},
  }},
  {{
    "\42\4\0\0\0\0\0\0"
    "baml_bridge.cffi.v1.BamlValueClass"
    "name"
  }},
};
PROTOBUF_NOINLINE void BamlValueClass::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _impl_.fields_.Clear();
  _impl_.type_args_.Clear();
  cached_has_bits = _impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000001u) != 0) {
    _impl_.name_.ClearNonDefaultToEmpty();
  }
  _impl_._has_bits_.Clear();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlValueClass::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlValueClass& this_ = static_cast<const BamlValueClass&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlValueClass::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlValueClass& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  if ((this_._impl_._has_bits_[0] & 0x00000001u) != 0) {
    if (!this_._internal_name().empty()) {
      const ::std::string& _s = this_._internal_name();
      ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
          _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.BamlValueClass.name");
      target = stream->WriteStringMaybeAliased(1, _s, target);
    }
  }

  for (unsigned i = 0, n = static_cast<unsigned>(
                           this_._internal_fields_size());
       i < n; i++) {
    const auto& repfield = this_._internal_fields().Get(i);
    target =
        ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
            2, repfield, repfield.GetCachedSize(),
            target, stream);
  }

  for (unsigned i = 0, n = static_cast<unsigned>(
                           this_._internal_type_args_size());
       i < n; i++) {
    const auto& repfield = this_._internal_type_args().Get(i);
    target =
        ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
            3, repfield, repfield.GetCachedSize(),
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
::size_t BamlValueClass::ByteSizeLong(const MessageLite& base) {
  const BamlValueClass& this_ = static_cast<const BamlValueClass&>(base);
#else
::size_t BamlValueClass::ByteSizeLong() const {
  const BamlValueClass& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  ::_pbi::Prefetch5LinesFrom7Lines(&this_);
   {
    {
      total_size += 1UL * this_._internal_fields_size();
      for (const auto& msg : this_._internal_fields()) {
        total_size += ::google::protobuf::internal::WireFormatLite::MessageSize(msg);
      }
    }
    {
      total_size += 1UL * this_._internal_type_args_size();
      for (const auto& msg : this_._internal_type_args()) {
        total_size += ::google::protobuf::internal::WireFormatLite::MessageSize(msg);
      }
    }
  }
   {
    cached_has_bits = this_._impl_._has_bits_[0];
    if ((cached_has_bits & 0x00000001u) != 0) {
      if (!this_._internal_name().empty()) {
        total_size += 1 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                        this_._internal_name());
      }
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void BamlValueClass::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlValueClass*>(&to_msg);
  auto& from = static_cast<const BamlValueClass&>(from_msg);
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _this->_internal_mutable_fields()->MergeFrom(
      from._internal_fields());
  _this->_internal_mutable_type_args()->MergeFrom(
      from._internal_type_args());
  cached_has_bits = from._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000001u) != 0) {
    if (!from._internal_name().empty()) {
      _this->_internal_set_name(from._internal_name());
    } else {
      if (_this->_impl_.name_.IsDefault()) {
        _this->_internal_set_name("");
      }
    }
  }
  _this->_impl_._has_bits_[0] |= cached_has_bits;
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlValueClass::CopyFrom(const BamlValueClass& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlValueClass::InternalSwap(BamlValueClass* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  auto* arena = GetArena();
  ABSL_DCHECK_EQ(arena, other->GetArena());
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_._has_bits_[0], other->_impl_._has_bits_[0]);
  _impl_.fields_.InternalSwap(&other->_impl_.fields_);
  _impl_.type_args_.InternalSwap(&other->_impl_.type_args_);
  ::_pbi::ArenaStringPtr::InternalSwap(&_impl_.name_, &other->_impl_.name_, arena);
}

class BamlValueEnum::_Internal {
 public:
  using HasBits =
      decltype(::std::declval<BamlValueEnum>()._impl_._has_bits_);
  static constexpr ::int32_t kHasBitsOffset =
      8 * PROTOBUF_FIELD_OFFSET(BamlValueEnum, _impl_._has_bits_);
};

BamlValueEnum::BamlValueEnum(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlValueEnum_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE BamlValueEnum::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::BamlValueEnum& from_msg)
      : _has_bits_{from._has_bits_},
        _cached_size_{0},
        name_(arena, from.name_),
        value_(arena, from.value_) {}

BamlValueEnum::BamlValueEnum(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const BamlValueEnum& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlValueEnum_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  BamlValueEnum* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);
  _impl_.is_dynamic_ = from._impl_.is_dynamic_;

}
PROTOBUF_NDEBUG_INLINE BamlValueEnum::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : _cached_size_{0},
        name_(arena),
        value_(arena) {}

inline void BamlValueEnum::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
  _impl_.is_dynamic_ = {};
}
BamlValueEnum::~BamlValueEnum() {
  SharedDtor(*this);
}
inline void BamlValueEnum::SharedDtor(MessageLite& self) {
  BamlValueEnum& this_ = static_cast<BamlValueEnum&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  this_._impl_.name_.Destroy();
  this_._impl_.value_.Destroy();
  this_._impl_.~Impl_();
}

inline void* PROTOBUF_NONNULL BamlValueEnum::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlValueEnum(arena);
}
constexpr auto BamlValueEnum::InternalNewImpl_() {
  return ::google::protobuf::internal::MessageCreator::CopyInit(sizeof(BamlValueEnum),
                                            alignof(BamlValueEnum));
}
constexpr auto BamlValueEnum::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<34>{
      {
          &_BamlValueEnum_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlValueEnum::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlValueEnum>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlValueEnum::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlValueEnum>(), &BamlValueEnum::ByteSizeLong,
              &BamlValueEnum::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlValueEnum, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlValueEnum",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<34> BamlValueEnum_class_data_ =
    BamlValueEnum::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlValueEnum::GetClassData() const {
  return BamlValueEnum_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<2, 3, 0, 51, 2>
BamlValueEnum::_table_ = {
  {
    PROTOBUF_FIELD_OFFSET(BamlValueEnum, _impl_._has_bits_),
    0,
    3, 24,
    offsetof(decltype(_table_), field_lookup_table),
    4294967288,
    offsetof(decltype(_table_), field_entries),
    3,
    0,
    offsetof(decltype(_table_), field_names),
    BamlValueEnum_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlValueEnum>(),
    #endif
  }, {{
    {::_pbi::TcParser::MiniParse, {}},
    {::_pbi::TcParser::FastUS1,
     {10, 0, 0, PROTOBUF_FIELD_OFFSET(BamlValueEnum, _impl_.name_)}},
    {::_pbi::TcParser::FastUS1,
     {18, 1, 0, PROTOBUF_FIELD_OFFSET(BamlValueEnum, _impl_.value_)}},
    {::_pbi::TcParser::FastV8S1,
     {24, 2, 0, PROTOBUF_FIELD_OFFSET(BamlValueEnum, _impl_.is_dynamic_)}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(BamlValueEnum, _impl_.name_), _Internal::kHasBitsOffset + 0, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kUtf8String | ::_fl::kRepAString)},
    {PROTOBUF_FIELD_OFFSET(BamlValueEnum, _impl_.value_), _Internal::kHasBitsOffset + 1, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kUtf8String | ::_fl::kRepAString)},
    {PROTOBUF_FIELD_OFFSET(BamlValueEnum, _impl_.is_dynamic_), _Internal::kHasBitsOffset + 2, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kBool)},
  }},
  {{
    "\41\4\5\0\0\0\0\0"
    "baml_bridge.cffi.v1.BamlValueEnum"
    "name"
    "value"
  }},
};
PROTOBUF_NOINLINE void BamlValueEnum::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = _impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000003u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      _impl_.name_.ClearNonDefaultToEmpty();
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      _impl_.value_.ClearNonDefaultToEmpty();
    }
  }
  _impl_.is_dynamic_ = false;
  _impl_._has_bits_.Clear();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlValueEnum::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlValueEnum& this_ = static_cast<const BamlValueEnum&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlValueEnum::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlValueEnum& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  if ((this_._impl_._has_bits_[0] & 0x00000001u) != 0) {
    if (!this_._internal_name().empty()) {
      const ::std::string& _s = this_._internal_name();
      ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
          _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.BamlValueEnum.name");
      target = stream->WriteStringMaybeAliased(1, _s, target);
    }
  }

  if ((this_._impl_._has_bits_[0] & 0x00000002u) != 0) {
    if (!this_._internal_value().empty()) {
      const ::std::string& _s = this_._internal_value();
      ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
          _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.BamlValueEnum.value");
      target = stream->WriteStringMaybeAliased(2, _s, target);
    }
  }

  if ((this_._impl_._has_bits_[0] & 0x00000004u) != 0) {
    if (this_._internal_is_dynamic() != 0) {
      target = stream->EnsureSpace(target);
      target = ::_pbi::WireFormatLite::WriteBoolToArray(
          3, this_._internal_is_dynamic(), target);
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
::size_t BamlValueEnum::ByteSizeLong(const MessageLite& base) {
  const BamlValueEnum& this_ = static_cast<const BamlValueEnum&>(base);
#else
::size_t BamlValueEnum::ByteSizeLong() const {
  const BamlValueEnum& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  ::_pbi::Prefetch5LinesFrom7Lines(&this_);
  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000007u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      if (!this_._internal_name().empty()) {
        total_size += 1 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                        this_._internal_name());
      }
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      if (!this_._internal_value().empty()) {
        total_size += 1 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                        this_._internal_value());
      }
    }
    if ((cached_has_bits & 0x00000004u) != 0) {
      if (this_._internal_is_dynamic() != 0) {
        total_size += 2;
      }
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void BamlValueEnum::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlValueEnum*>(&to_msg);
  auto& from = static_cast<const BamlValueEnum&>(from_msg);
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = from._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000007u) != 0) {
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
      if (!from._internal_value().empty()) {
        _this->_internal_set_value(from._internal_value());
      } else {
        if (_this->_impl_.value_.IsDefault()) {
          _this->_internal_set_value("");
        }
      }
    }
    if ((cached_has_bits & 0x00000004u) != 0) {
      if (from._internal_is_dynamic() != 0) {
        _this->_impl_.is_dynamic_ = from._impl_.is_dynamic_;
      }
    }
  }
  _this->_impl_._has_bits_[0] |= cached_has_bits;
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlValueEnum::CopyFrom(const BamlValueEnum& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlValueEnum::InternalSwap(BamlValueEnum* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  auto* arena = GetArena();
  ABSL_DCHECK_EQ(arena, other->GetArena());
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_._has_bits_[0], other->_impl_._has_bits_[0]);
  ::_pbi::ArenaStringPtr::InternalSwap(&_impl_.name_, &other->_impl_.name_, arena);
  ::_pbi::ArenaStringPtr::InternalSwap(&_impl_.value_, &other->_impl_.value_, arena);
  swap(_impl_.is_dynamic_, other->_impl_.is_dynamic_);
}

class BamlValueUnionVariant::_Internal {
 public:
  using HasBits =
      decltype(::std::declval<BamlValueUnionVariant>()._impl_._has_bits_);
  static constexpr ::int32_t kHasBitsOffset =
      8 * PROTOBUF_FIELD_OFFSET(BamlValueUnionVariant, _impl_._has_bits_);
};

void BamlValueUnionVariant::clear_self_type() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.self_type_ != nullptr) _impl_.self_type_->Clear();
  _impl_._has_bits_[0] &= ~0x00000004u;
}
BamlValueUnionVariant::BamlValueUnionVariant(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlValueUnionVariant_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE BamlValueUnionVariant::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::BamlValueUnionVariant& from_msg)
      : _has_bits_{from._has_bits_},
        _cached_size_{0},
        name_(arena, from.name_),
        value_option_name_(arena, from.value_option_name_) {}

BamlValueUnionVariant::BamlValueUnionVariant(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const BamlValueUnionVariant& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlValueUnionVariant_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  BamlValueUnionVariant* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);
  ::uint32_t cached_has_bits = _impl_._has_bits_[0];
  _impl_.self_type_ = ((cached_has_bits & 0x00000004u) != 0)
                ? ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.self_type_)
                : nullptr;
  _impl_.value_ = ((cached_has_bits & 0x00000008u) != 0)
                ? ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_)
                : nullptr;
  ::memcpy(reinterpret_cast<char *>(&_impl_) +
               offsetof(Impl_, is_optional_),
           reinterpret_cast<const char *>(&from._impl_) +
               offsetof(Impl_, is_optional_),
           offsetof(Impl_, selected_option_index_) -
               offsetof(Impl_, is_optional_) +
               sizeof(Impl_::selected_option_index_));

}
PROTOBUF_NDEBUG_INLINE BamlValueUnionVariant::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : _cached_size_{0},
        name_(arena),
        value_option_name_(arena) {}

inline void BamlValueUnionVariant::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
  ::memset(reinterpret_cast<char *>(&_impl_) +
               offsetof(Impl_, self_type_),
           0,
           offsetof(Impl_, selected_option_index_) -
               offsetof(Impl_, self_type_) +
               sizeof(Impl_::selected_option_index_));
}
BamlValueUnionVariant::~BamlValueUnionVariant() {
  SharedDtor(*this);
}
inline void BamlValueUnionVariant::SharedDtor(MessageLite& self) {
  BamlValueUnionVariant& this_ = static_cast<BamlValueUnionVariant&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  this_._impl_.name_.Destroy();
  this_._impl_.value_option_name_.Destroy();
  delete this_._impl_.self_type_;
  delete this_._impl_.value_;
  this_._impl_.~Impl_();
}

inline void* PROTOBUF_NONNULL BamlValueUnionVariant::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlValueUnionVariant(arena);
}
constexpr auto BamlValueUnionVariant::InternalNewImpl_() {
  return ::google::protobuf::internal::MessageCreator::CopyInit(sizeof(BamlValueUnionVariant),
                                            alignof(BamlValueUnionVariant));
}
constexpr auto BamlValueUnionVariant::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<42>{
      {
          &_BamlValueUnionVariant_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlValueUnionVariant::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlValueUnionVariant>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlValueUnionVariant::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlValueUnionVariant>(), &BamlValueUnionVariant::ByteSizeLong,
              &BamlValueUnionVariant::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlValueUnionVariant, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlValueUnionVariant",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<42> BamlValueUnionVariant_class_data_ =
    BamlValueUnionVariant::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlValueUnionVariant::GetClassData() const {
  return BamlValueUnionVariant_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<3, 7, 2, 71, 2>
BamlValueUnionVariant::_table_ = {
  {
    PROTOBUF_FIELD_OFFSET(BamlValueUnionVariant, _impl_._has_bits_),
    0,
    8, 56,
    offsetof(decltype(_table_), field_lookup_table),
    4294967104,
    offsetof(decltype(_table_), field_entries),
    7,
    2,
    offsetof(decltype(_table_), aux_entries),
    BamlValueUnionVariant_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlValueUnionVariant>(),
    #endif
  }, {{
    {::_pbi::TcParser::FastV32S1,
     {64, 6, 0, PROTOBUF_FIELD_OFFSET(BamlValueUnionVariant, _impl_.selected_option_index_)}},
    {::_pbi::TcParser::FastUS1,
     {10, 0, 0, PROTOBUF_FIELD_OFFSET(BamlValueUnionVariant, _impl_.name_)}},
    {::_pbi::TcParser::FastV8S1,
     {16, 4, 0, PROTOBUF_FIELD_OFFSET(BamlValueUnionVariant, _impl_.is_optional_)}},
    {::_pbi::TcParser::FastV8S1,
     {24, 5, 0, PROTOBUF_FIELD_OFFSET(BamlValueUnionVariant, _impl_.is_single_pattern_)}},
    {::_pbi::TcParser::FastMtS1,
     {34, 2, 0, PROTOBUF_FIELD_OFFSET(BamlValueUnionVariant, _impl_.self_type_)}},
    {::_pbi::TcParser::FastUS1,
     {42, 1, 0, PROTOBUF_FIELD_OFFSET(BamlValueUnionVariant, _impl_.value_option_name_)}},
    {::_pbi::TcParser::FastMtS1,
     {50, 3, 1, PROTOBUF_FIELD_OFFSET(BamlValueUnionVariant, _impl_.value_)}},
    {::_pbi::TcParser::MiniParse, {}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(BamlValueUnionVariant, _impl_.name_), _Internal::kHasBitsOffset + 0, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kUtf8String | ::_fl::kRepAString)},
    {PROTOBUF_FIELD_OFFSET(BamlValueUnionVariant, _impl_.is_optional_), _Internal::kHasBitsOffset + 4, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kBool)},
    {PROTOBUF_FIELD_OFFSET(BamlValueUnionVariant, _impl_.is_single_pattern_), _Internal::kHasBitsOffset + 5, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kBool)},
    {PROTOBUF_FIELD_OFFSET(BamlValueUnionVariant, _impl_.self_type_), _Internal::kHasBitsOffset + 2, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlValueUnionVariant, _impl_.value_option_name_), _Internal::kHasBitsOffset + 1, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kUtf8String | ::_fl::kRepAString)},
    {PROTOBUF_FIELD_OFFSET(BamlValueUnionVariant, _impl_.value_), _Internal::kHasBitsOffset + 3, 1,
    (0 | ::_fl::kFcOptional | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlValueUnionVariant, _impl_.selected_option_index_), _Internal::kHasBitsOffset + 6, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kUInt32)},
  }},
  {{
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTy>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlOutboundValue>()},
  }},
  {{
    "\51\4\0\0\0\21\0\0"
    "baml_bridge.cffi.v1.BamlValueUnionVariant"
    "name"
    "value_option_name"
  }},
};
PROTOBUF_NOINLINE void BamlValueUnionVariant::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = _impl_._has_bits_[0];
  if ((cached_has_bits & 0x0000000fu) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      _impl_.name_.ClearNonDefaultToEmpty();
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      _impl_.value_option_name_.ClearNonDefaultToEmpty();
    }
    if ((cached_has_bits & 0x00000004u) != 0) {
      ABSL_DCHECK(_impl_.self_type_ != nullptr);
      _impl_.self_type_->Clear();
    }
    if ((cached_has_bits & 0x00000008u) != 0) {
      ABSL_DCHECK(_impl_.value_ != nullptr);
      _impl_.value_->Clear();
    }
  }
  if ((cached_has_bits & 0x00000070u) != 0) {
    ::memset(&_impl_.is_optional_, 0, static_cast<::size_t>(
        reinterpret_cast<char*>(&_impl_.selected_option_index_) -
        reinterpret_cast<char*>(&_impl_.is_optional_)) + sizeof(_impl_.selected_option_index_));
  }
  _impl_._has_bits_.Clear();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlValueUnionVariant::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlValueUnionVariant& this_ = static_cast<const BamlValueUnionVariant&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlValueUnionVariant::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlValueUnionVariant& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  if ((this_._impl_._has_bits_[0] & 0x00000001u) != 0) {
    if (!this_._internal_name().empty()) {
      const ::std::string& _s = this_._internal_name();
      ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
          _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.BamlValueUnionVariant.name");
      target = stream->WriteStringMaybeAliased(1, _s, target);
    }
  }

  if ((this_._impl_._has_bits_[0] & 0x00000010u) != 0) {
    if (this_._internal_is_optional() != 0) {
      target = stream->EnsureSpace(target);
      target = ::_pbi::WireFormatLite::WriteBoolToArray(
          2, this_._internal_is_optional(), target);
    }
  }

  if ((this_._impl_._has_bits_[0] & 0x00000020u) != 0) {
    if (this_._internal_is_single_pattern() != 0) {
      target = stream->EnsureSpace(target);
      target = ::_pbi::WireFormatLite::WriteBoolToArray(
          3, this_._internal_is_single_pattern(), target);
    }
  }

  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000004u) != 0) {
    target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
        4, *this_._impl_.self_type_, this_._impl_.self_type_->GetCachedSize(), target,
        stream);
  }

  if ((cached_has_bits & 0x00000002u) != 0) {
    if (!this_._internal_value_option_name().empty()) {
      const ::std::string& _s = this_._internal_value_option_name();
      ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
          _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.BamlValueUnionVariant.value_option_name");
      target = stream->WriteStringMaybeAliased(5, _s, target);
    }
  }

  if ((cached_has_bits & 0x00000008u) != 0) {
    target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
        6, *this_._impl_.value_, this_._impl_.value_->GetCachedSize(), target,
        stream);
  }

  if ((cached_has_bits & 0x00000040u) != 0) {
    target = stream->EnsureSpace(target);
    target = ::_pbi::WireFormatLite::WriteUInt32ToArray(
        8, this_._internal_selected_option_index(), target);
  }

  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    target = stream->WriteRaw(
        this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).data(),
        static_cast<int>(this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size()), target);
  }
  return target;
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::size_t BamlValueUnionVariant::ByteSizeLong(const MessageLite& base) {
  const BamlValueUnionVariant& this_ = static_cast<const BamlValueUnionVariant&>(base);
#else
::size_t BamlValueUnionVariant::ByteSizeLong() const {
  const BamlValueUnionVariant& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  ::_pbi::Prefetch5LinesFrom7Lines(&this_);
  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x0000007fu) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      if (!this_._internal_name().empty()) {
        total_size += 1 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                        this_._internal_name());
      }
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      if (!this_._internal_value_option_name().empty()) {
        total_size += 1 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                        this_._internal_value_option_name());
      }
    }
    if ((cached_has_bits & 0x00000004u) != 0) {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.self_type_);
    }
    if ((cached_has_bits & 0x00000008u) != 0) {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.value_);
    }
    if ((cached_has_bits & 0x00000010u) != 0) {
      if (this_._internal_is_optional() != 0) {
        total_size += 2;
      }
    }
    if ((cached_has_bits & 0x00000020u) != 0) {
      if (this_._internal_is_single_pattern() != 0) {
        total_size += 2;
      }
    }
    if ((cached_has_bits & 0x00000040u) != 0) {
      total_size += ::_pbi::WireFormatLite::UInt32SizePlusOne(
          this_._internal_selected_option_index());
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void BamlValueUnionVariant::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlValueUnionVariant*>(&to_msg);
  auto& from = static_cast<const BamlValueUnionVariant&>(from_msg);
  ::google::protobuf::Arena* arena = _this->GetArena();
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = from._impl_._has_bits_[0];
  if ((cached_has_bits & 0x0000007fu) != 0) {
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
      if (!from._internal_value_option_name().empty()) {
        _this->_internal_set_value_option_name(from._internal_value_option_name());
      } else {
        if (_this->_impl_.value_option_name_.IsDefault()) {
          _this->_internal_set_value_option_name("");
        }
      }
    }
    if ((cached_has_bits & 0x00000004u) != 0) {
      ABSL_DCHECK(from._impl_.self_type_ != nullptr);
      if (_this->_impl_.self_type_ == nullptr) {
        _this->_impl_.self_type_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.self_type_);
      } else {
        _this->_impl_.self_type_->MergeFrom(*from._impl_.self_type_);
      }
    }
    if ((cached_has_bits & 0x00000008u) != 0) {
      ABSL_DCHECK(from._impl_.value_ != nullptr);
      if (_this->_impl_.value_ == nullptr) {
        _this->_impl_.value_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_);
      } else {
        _this->_impl_.value_->MergeFrom(*from._impl_.value_);
      }
    }
    if ((cached_has_bits & 0x00000010u) != 0) {
      if (from._internal_is_optional() != 0) {
        _this->_impl_.is_optional_ = from._impl_.is_optional_;
      }
    }
    if ((cached_has_bits & 0x00000020u) != 0) {
      if (from._internal_is_single_pattern() != 0) {
        _this->_impl_.is_single_pattern_ = from._impl_.is_single_pattern_;
      }
    }
    if ((cached_has_bits & 0x00000040u) != 0) {
      _this->_impl_.selected_option_index_ = from._impl_.selected_option_index_;
    }
  }
  _this->_impl_._has_bits_[0] |= cached_has_bits;
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlValueUnionVariant::CopyFrom(const BamlValueUnionVariant& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlValueUnionVariant::InternalSwap(BamlValueUnionVariant* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  auto* arena = GetArena();
  ABSL_DCHECK_EQ(arena, other->GetArena());
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_._has_bits_[0], other->_impl_._has_bits_[0]);
  ::_pbi::ArenaStringPtr::InternalSwap(&_impl_.name_, &other->_impl_.name_, arena);
  ::_pbi::ArenaStringPtr::InternalSwap(&_impl_.value_option_name_, &other->_impl_.value_option_name_, arena);
  ::google::protobuf::internal::memswap<
      PROTOBUF_FIELD_OFFSET(BamlValueUnionVariant, _impl_.selected_option_index_)
      + sizeof(BamlValueUnionVariant::_impl_.selected_option_index_)
      - PROTOBUF_FIELD_OFFSET(BamlValueUnionVariant, _impl_.self_type_)>(
          reinterpret_cast<char*>(&_impl_.self_type_),
          reinterpret_cast<char*>(&other->_impl_.self_type_));
}

class BamlValueMedia::_Internal {
 public:
  using HasBits =
      decltype(::std::declval<BamlValueMedia>()._impl_._has_bits_);
  static constexpr ::int32_t kHasBitsOffset =
      8 * PROTOBUF_FIELD_OFFSET(BamlValueMedia, _impl_._has_bits_);
  static constexpr ::int32_t kOneofCaseOffset =
      PROTOBUF_FIELD_OFFSET(::baml_bridge::cffi::v1::BamlValueMedia, _impl_._oneof_case_);
};

void BamlValueMedia::set_allocated_file_content(::baml_bridge::cffi::v1::BamlValueMediaFileContent* PROTOBUF_NULLABLE file_content) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_value();
  if (file_content) {
    ::google::protobuf::Arena* submessage_arena = file_content->GetArena();
    if (message_arena != submessage_arena) {
      file_content = ::google::protobuf::internal::GetOwnedMessage(message_arena, file_content, submessage_arena);
    }
    set_has_file_content();
    _impl_.value_.file_content_ = file_content;
  }
}
BamlValueMedia::BamlValueMedia(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlValueMedia_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE BamlValueMedia::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::BamlValueMedia& from_msg)
      : _has_bits_{from._has_bits_},
        _cached_size_{0},
        mime_type_(arena, from.mime_type_),
        value_{},
        _oneof_case_{from._oneof_case_[0]} {}

BamlValueMedia::BamlValueMedia(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const BamlValueMedia& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlValueMedia_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  BamlValueMedia* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);
  _impl_.media_ = from._impl_.media_;
  switch (value_case()) {
    case VALUE_NOT_SET:
      break;
      case kUrl:
        new (&_impl_.value_.url_) decltype(_impl_.value_.url_){arena, from._impl_.value_.url_};
        break;
      case kBase64:
        new (&_impl_.value_.base64_) decltype(_impl_.value_.base64_){arena, from._impl_.value_.base64_};
        break;
      case kFileContent:
        _impl_.value_.file_content_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_.file_content_);
        break;
  }

}
PROTOBUF_NDEBUG_INLINE BamlValueMedia::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : _cached_size_{0},
        mime_type_(arena),
        value_{},
        _oneof_case_{} {}

inline void BamlValueMedia::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
  _impl_.media_ = {};
}
BamlValueMedia::~BamlValueMedia() {
  SharedDtor(*this);
}
inline void BamlValueMedia::SharedDtor(MessageLite& self) {
  BamlValueMedia& this_ = static_cast<BamlValueMedia&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  this_._impl_.mime_type_.Destroy();
  if (this_.has_value()) {
    this_.clear_value();
  }
  this_._impl_.~Impl_();
}

void BamlValueMedia::clear_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  switch (value_case()) {
    case kUrl: {
      _impl_.value_.url_.Destroy();
      break;
    }
    case kBase64: {
      _impl_.value_.base64_.Destroy();
      break;
    }
    case kFileContent: {
      if (GetArena() == nullptr) {
        delete _impl_.value_.file_content_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.value_.file_content_ != nullptr) {
          _impl_.value_.file_content_->Clear();
        }
      }
      break;
    }
    case VALUE_NOT_SET: {
      break;
    }
  }
  _impl_._oneof_case_[0] = VALUE_NOT_SET;
}


inline void* PROTOBUF_NONNULL BamlValueMedia::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlValueMedia(arena);
}
constexpr auto BamlValueMedia::InternalNewImpl_() {
  return ::google::protobuf::internal::MessageCreator::CopyInit(sizeof(BamlValueMedia),
                                            alignof(BamlValueMedia));
}
constexpr auto BamlValueMedia::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<35>{
      {
          &_BamlValueMedia_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlValueMedia::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlValueMedia>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlValueMedia::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlValueMedia>(), &BamlValueMedia::ByteSizeLong,
              &BamlValueMedia::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlValueMedia, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlValueMedia",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<35> BamlValueMedia_class_data_ =
    BamlValueMedia::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlValueMedia::GetClassData() const {
  return BamlValueMedia_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<1, 5, 1, 61, 2>
BamlValueMedia::_table_ = {
  {
    PROTOBUF_FIELD_OFFSET(BamlValueMedia, _impl_._has_bits_),
    0,
    6, 8,
    offsetof(decltype(_table_), field_lookup_table),
    4294967248,
    offsetof(decltype(_table_), field_entries),
    5,
    1,
    offsetof(decltype(_table_), aux_entries),
    BamlValueMedia_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlValueMedia>(),
    #endif
  }, {{
    {::_pbi::TcParser::FastUS1,
     {18, 0, 0, PROTOBUF_FIELD_OFFSET(BamlValueMedia, _impl_.mime_type_)}},
    {::_pbi::TcParser::FastV32S1,
     {8, 1, 0, PROTOBUF_FIELD_OFFSET(BamlValueMedia, _impl_.media_)}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(BamlValueMedia, _impl_.media_), _Internal::kHasBitsOffset + 1, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kOpenEnum)},
    {PROTOBUF_FIELD_OFFSET(BamlValueMedia, _impl_.mime_type_), _Internal::kHasBitsOffset + 0, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kUtf8String | ::_fl::kRepAString)},
    {PROTOBUF_FIELD_OFFSET(BamlValueMedia, _impl_.value_.url_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kUtf8String | ::_fl::kRepAString)},
    {PROTOBUF_FIELD_OFFSET(BamlValueMedia, _impl_.value_.base64_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kUtf8String | ::_fl::kRepAString)},
    {PROTOBUF_FIELD_OFFSET(BamlValueMedia, _impl_.value_.file_content_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
  }},
  {{
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlValueMediaFileContent>()},
  }},
  {{
    "\42\0\11\3\6\0\0\0"
    "baml_bridge.cffi.v1.BamlValueMedia"
    "mime_type"
    "url"
    "base64"
  }},
};
PROTOBUF_NOINLINE void BamlValueMedia::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = _impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000001u) != 0) {
    _impl_.mime_type_.ClearNonDefaultToEmpty();
  }
  _impl_.media_ = 0;
  clear_value();
  _impl_._has_bits_.Clear();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlValueMedia::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlValueMedia& this_ = static_cast<const BamlValueMedia&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlValueMedia::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlValueMedia& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  if ((this_._impl_._has_bits_[0] & 0x00000002u) != 0) {
    if (this_._internal_media() != 0) {
      target = stream->EnsureSpace(target);
      target = ::_pbi::WireFormatLite::WriteEnumToArray(
          1, this_._internal_media(), target);
    }
  }

  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000001u) != 0) {
    const ::std::string& _s = this_._internal_mime_type();
    ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
        _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.BamlValueMedia.mime_type");
    target = stream->WriteStringMaybeAliased(2, _s, target);
  }

  switch (this_.value_case()) {
    case kUrl: {
      const ::std::string& _s = this_._internal_url();
      ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
          _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.BamlValueMedia.url");
      target = stream->WriteStringMaybeAliased(3, _s, target);
      break;
    }
    case kBase64: {
      const ::std::string& _s = this_._internal_base64();
      ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
          _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.BamlValueMedia.base64");
      target = stream->WriteStringMaybeAliased(4, _s, target);
      break;
    }
    case kFileContent: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          6, *this_._impl_.value_.file_content_, this_._impl_.value_.file_content_->GetCachedSize(), target,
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
::size_t BamlValueMedia::ByteSizeLong(const MessageLite& base) {
  const BamlValueMedia& this_ = static_cast<const BamlValueMedia&>(base);
#else
::size_t BamlValueMedia::ByteSizeLong() const {
  const BamlValueMedia& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  ::_pbi::Prefetch5LinesFrom7Lines(&this_);
  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000003u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      total_size += 1 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                      this_._internal_mime_type());
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      if (this_._internal_media() != 0) {
        total_size += 1 +
                      ::_pbi::WireFormatLite::EnumSize(this_._internal_media());
      }
    }
  }
  switch (this_.value_case()) {
    case kUrl: {
      total_size += 1 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                      this_._internal_url());
      break;
    }
    case kBase64: {
      total_size += 1 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                      this_._internal_base64());
      break;
    }
    case kFileContent: {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.value_.file_content_);
      break;
    }
    case VALUE_NOT_SET: {
      break;
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void BamlValueMedia::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlValueMedia*>(&to_msg);
  auto& from = static_cast<const BamlValueMedia&>(from_msg);
  ::google::protobuf::Arena* arena = _this->GetArena();
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = from._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000003u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      _this->_internal_set_mime_type(from._internal_mime_type());
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      if (from._internal_media() != 0) {
        _this->_impl_.media_ = from._impl_.media_;
      }
    }
  }
  _this->_impl_._has_bits_[0] |= cached_has_bits;
  if (const uint32_t oneof_from_case = from._impl_._oneof_case_[0]) {
    const uint32_t oneof_to_case = _this->_impl_._oneof_case_[0];
    const bool oneof_needs_init = oneof_to_case != oneof_from_case;
    if (oneof_needs_init) {
      if (oneof_to_case != 0) {
        _this->clear_value();
      }
      _this->_impl_._oneof_case_[0] = oneof_from_case;
    }

    switch (oneof_from_case) {
      case kUrl: {
        if (oneof_needs_init) {
          _this->_impl_.value_.url_.InitDefault();
        }
        _this->_impl_.value_.url_.Set(from._internal_url(), arena);
        break;
      }
      case kBase64: {
        if (oneof_needs_init) {
          _this->_impl_.value_.base64_.InitDefault();
        }
        _this->_impl_.value_.base64_.Set(from._internal_base64(), arena);
        break;
      }
      case kFileContent: {
        if (oneof_needs_init) {
          _this->_impl_.value_.file_content_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_.file_content_);
        } else {
          _this->_impl_.value_.file_content_->MergeFrom(*from._impl_.value_.file_content_);
        }
        break;
      }
      case VALUE_NOT_SET:
        break;
    }
  }
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlValueMedia::CopyFrom(const BamlValueMedia& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlValueMedia::InternalSwap(BamlValueMedia* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  auto* arena = GetArena();
  ABSL_DCHECK_EQ(arena, other->GetArena());
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_._has_bits_[0], other->_impl_._has_bits_[0]);
  ::_pbi::ArenaStringPtr::InternalSwap(&_impl_.mime_type_, &other->_impl_.mime_type_, arena);
  swap(_impl_.media_, other->_impl_.media_);
  swap(_impl_.value_, other->_impl_.value_);
  swap(_impl_._oneof_case_[0], other->_impl_._oneof_case_[0]);
}

class BamlValueMediaFileContent::_Internal {
 public:
  using HasBits =
      decltype(::std::declval<BamlValueMediaFileContent>()._impl_._has_bits_);
  static constexpr ::int32_t kHasBitsOffset =
      8 * PROTOBUF_FIELD_OFFSET(BamlValueMediaFileContent, _impl_._has_bits_);
};

BamlValueMediaFileContent::BamlValueMediaFileContent(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlValueMediaFileContent_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE BamlValueMediaFileContent::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::BamlValueMediaFileContent& from_msg)
      : _has_bits_{from._has_bits_},
        _cached_size_{0},
        name_(arena, from.name_),
        base64_(arena, from.base64_) {}

BamlValueMediaFileContent::BamlValueMediaFileContent(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const BamlValueMediaFileContent& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlValueMediaFileContent_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  BamlValueMediaFileContent* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);

}
PROTOBUF_NDEBUG_INLINE BamlValueMediaFileContent::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : _cached_size_{0},
        name_(arena),
        base64_(arena) {}

inline void BamlValueMediaFileContent::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
}
BamlValueMediaFileContent::~BamlValueMediaFileContent() {
  SharedDtor(*this);
}
inline void BamlValueMediaFileContent::SharedDtor(MessageLite& self) {
  BamlValueMediaFileContent& this_ = static_cast<BamlValueMediaFileContent&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  this_._impl_.name_.Destroy();
  this_._impl_.base64_.Destroy();
  this_._impl_.~Impl_();
}

inline void* PROTOBUF_NONNULL BamlValueMediaFileContent::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlValueMediaFileContent(arena);
}
constexpr auto BamlValueMediaFileContent::InternalNewImpl_() {
  return ::google::protobuf::internal::MessageCreator::CopyInit(sizeof(BamlValueMediaFileContent),
                                            alignof(BamlValueMediaFileContent));
}
constexpr auto BamlValueMediaFileContent::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<46>{
      {
          &_BamlValueMediaFileContent_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlValueMediaFileContent::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlValueMediaFileContent>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlValueMediaFileContent::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlValueMediaFileContent>(), &BamlValueMediaFileContent::ByteSizeLong,
              &BamlValueMediaFileContent::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlValueMediaFileContent, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlValueMediaFileContent",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<46> BamlValueMediaFileContent_class_data_ =
    BamlValueMediaFileContent::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlValueMediaFileContent::GetClassData() const {
  return BamlValueMediaFileContent_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<1, 2, 0, 64, 2>
BamlValueMediaFileContent::_table_ = {
  {
    PROTOBUF_FIELD_OFFSET(BamlValueMediaFileContent, _impl_._has_bits_),
    0,
    2, 8,
    offsetof(decltype(_table_), field_lookup_table),
    4294967292,
    offsetof(decltype(_table_), field_entries),
    2,
    0,
    offsetof(decltype(_table_), field_names),
    BamlValueMediaFileContent_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlValueMediaFileContent>(),
    #endif
  }, {{
    {::_pbi::TcParser::FastUS1,
     {18, 1, 0, PROTOBUF_FIELD_OFFSET(BamlValueMediaFileContent, _impl_.base64_)}},
    {::_pbi::TcParser::FastUS1,
     {10, 0, 0, PROTOBUF_FIELD_OFFSET(BamlValueMediaFileContent, _impl_.name_)}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(BamlValueMediaFileContent, _impl_.name_), _Internal::kHasBitsOffset + 0, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kUtf8String | ::_fl::kRepAString)},
    {PROTOBUF_FIELD_OFFSET(BamlValueMediaFileContent, _impl_.base64_), _Internal::kHasBitsOffset + 1, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kUtf8String | ::_fl::kRepAString)},
  }},
  {{
    "\55\4\6\0\0\0\0\0"
    "baml_bridge.cffi.v1.BamlValueMediaFileContent"
    "name"
    "base64"
  }},
};
PROTOBUF_NOINLINE void BamlValueMediaFileContent::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = _impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000003u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      _impl_.name_.ClearNonDefaultToEmpty();
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      _impl_.base64_.ClearNonDefaultToEmpty();
    }
  }
  _impl_._has_bits_.Clear();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlValueMediaFileContent::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlValueMediaFileContent& this_ = static_cast<const BamlValueMediaFileContent&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlValueMediaFileContent::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlValueMediaFileContent& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  if ((this_._impl_._has_bits_[0] & 0x00000001u) != 0) {
    if (!this_._internal_name().empty()) {
      const ::std::string& _s = this_._internal_name();
      ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
          _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.BamlValueMediaFileContent.name");
      target = stream->WriteStringMaybeAliased(1, _s, target);
    }
  }

  if ((this_._impl_._has_bits_[0] & 0x00000002u) != 0) {
    if (!this_._internal_base64().empty()) {
      const ::std::string& _s = this_._internal_base64();
      ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
          _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.BamlValueMediaFileContent.base64");
      target = stream->WriteStringMaybeAliased(2, _s, target);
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
::size_t BamlValueMediaFileContent::ByteSizeLong(const MessageLite& base) {
  const BamlValueMediaFileContent& this_ = static_cast<const BamlValueMediaFileContent&>(base);
#else
::size_t BamlValueMediaFileContent::ByteSizeLong() const {
  const BamlValueMediaFileContent& this_ = *this;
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
      if (!this_._internal_base64().empty()) {
        total_size += 1 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                        this_._internal_base64());
      }
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void BamlValueMediaFileContent::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlValueMediaFileContent*>(&to_msg);
  auto& from = static_cast<const BamlValueMediaFileContent&>(from_msg);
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
      if (!from._internal_base64().empty()) {
        _this->_internal_set_base64(from._internal_base64());
      } else {
        if (_this->_impl_.base64_.IsDefault()) {
          _this->_internal_set_base64("");
        }
      }
    }
  }
  _this->_impl_._has_bits_[0] |= cached_has_bits;
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlValueMediaFileContent::CopyFrom(const BamlValueMediaFileContent& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlValueMediaFileContent::InternalSwap(BamlValueMediaFileContent* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  auto* arena = GetArena();
  ABSL_DCHECK_EQ(arena, other->GetArena());
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_._has_bits_[0], other->_impl_._has_bits_[0]);
  ::_pbi::ArenaStringPtr::InternalSwap(&_impl_.name_, &other->_impl_.name_, arena);
  ::_pbi::ArenaStringPtr::InternalSwap(&_impl_.base64_, &other->_impl_.base64_, arena);
}

class BamlValuePromptAst::_Internal {
 public:
  static constexpr ::int32_t kOneofCaseOffset =
      PROTOBUF_FIELD_OFFSET(::baml_bridge::cffi::v1::BamlValuePromptAst, _impl_._oneof_case_);
};

void BamlValuePromptAst::set_allocated_simple(::baml_bridge::cffi::v1::BamlValuePromptAstSimple* PROTOBUF_NULLABLE simple) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_value();
  if (simple) {
    ::google::protobuf::Arena* submessage_arena = simple->GetArena();
    if (message_arena != submessage_arena) {
      simple = ::google::protobuf::internal::GetOwnedMessage(message_arena, simple, submessage_arena);
    }
    set_has_simple();
    _impl_.value_.simple_ = simple;
  }
}
void BamlValuePromptAst::set_allocated_message(::baml_bridge::cffi::v1::BamlValuePromptAstMessage* PROTOBUF_NULLABLE message) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_value();
  if (message) {
    ::google::protobuf::Arena* submessage_arena = message->GetArena();
    if (message_arena != submessage_arena) {
      message = ::google::protobuf::internal::GetOwnedMessage(message_arena, message, submessage_arena);
    }
    set_has_message();
    _impl_.value_.message_ = message;
  }
}
void BamlValuePromptAst::set_allocated_multiple(::baml_bridge::cffi::v1::BamlValuePromptAstMultiple* PROTOBUF_NULLABLE multiple) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_value();
  if (multiple) {
    ::google::protobuf::Arena* submessage_arena = multiple->GetArena();
    if (message_arena != submessage_arena) {
      multiple = ::google::protobuf::internal::GetOwnedMessage(message_arena, multiple, submessage_arena);
    }
    set_has_multiple();
    _impl_.value_.multiple_ = multiple;
  }
}
BamlValuePromptAst::BamlValuePromptAst(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlValuePromptAst_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE BamlValuePromptAst::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::BamlValuePromptAst& from_msg)
      : value_{},
        _cached_size_{0},
        _oneof_case_{from._oneof_case_[0]} {}

BamlValuePromptAst::BamlValuePromptAst(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const BamlValuePromptAst& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlValuePromptAst_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  BamlValuePromptAst* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);
  switch (value_case()) {
    case VALUE_NOT_SET:
      break;
      case kSimple:
        _impl_.value_.simple_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_.simple_);
        break;
      case kMessage:
        _impl_.value_.message_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_.message_);
        break;
      case kMultiple:
        _impl_.value_.multiple_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_.multiple_);
        break;
  }

}
PROTOBUF_NDEBUG_INLINE BamlValuePromptAst::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : value_{},
        _cached_size_{0},
        _oneof_case_{} {}

inline void BamlValuePromptAst::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
}
BamlValuePromptAst::~BamlValuePromptAst() {
  SharedDtor(*this);
}
inline void BamlValuePromptAst::SharedDtor(MessageLite& self) {
  BamlValuePromptAst& this_ = static_cast<BamlValuePromptAst&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  if (this_.has_value()) {
    this_.clear_value();
  }
  this_._impl_.~Impl_();
}

void BamlValuePromptAst::clear_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  switch (value_case()) {
    case kSimple: {
      if (GetArena() == nullptr) {
        delete _impl_.value_.simple_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.value_.simple_ != nullptr) {
          _impl_.value_.simple_->Clear();
        }
      }
      break;
    }
    case kMessage: {
      if (GetArena() == nullptr) {
        delete _impl_.value_.message_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.value_.message_ != nullptr) {
          _impl_.value_.message_->Clear();
        }
      }
      break;
    }
    case kMultiple: {
      if (GetArena() == nullptr) {
        delete _impl_.value_.multiple_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.value_.multiple_ != nullptr) {
          _impl_.value_.multiple_->Clear();
        }
      }
      break;
    }
    case VALUE_NOT_SET: {
      break;
    }
  }
  _impl_._oneof_case_[0] = VALUE_NOT_SET;
}


inline void* PROTOBUF_NONNULL BamlValuePromptAst::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlValuePromptAst(arena);
}
constexpr auto BamlValuePromptAst::InternalNewImpl_() {
  return ::google::protobuf::internal::MessageCreator::ZeroInit(sizeof(BamlValuePromptAst),
                                            alignof(BamlValuePromptAst));
}
constexpr auto BamlValuePromptAst::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<39>{
      {
          &_BamlValuePromptAst_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlValuePromptAst::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlValuePromptAst>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlValuePromptAst::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlValuePromptAst>(), &BamlValuePromptAst::ByteSizeLong,
              &BamlValuePromptAst::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlValuePromptAst, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlValuePromptAst",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<39> BamlValuePromptAst_class_data_ =
    BamlValuePromptAst::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlValuePromptAst::GetClassData() const {
  return BamlValuePromptAst_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<0, 3, 3, 0, 2>
BamlValuePromptAst::_table_ = {
  {
    0,
    0,
    3, 0,
    offsetof(decltype(_table_), field_lookup_table),
    4294967288,
    offsetof(decltype(_table_), field_entries),
    3,
    3,
    offsetof(decltype(_table_), aux_entries),
    BamlValuePromptAst_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlValuePromptAst>(),
    #endif
  }, {{
    {::_pbi::TcParser::MiniParse, {}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(BamlValuePromptAst, _impl_.value_.simple_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlValuePromptAst, _impl_.value_.message_), _Internal::kOneofCaseOffset + 0, 1,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlValuePromptAst, _impl_.value_.multiple_), _Internal::kOneofCaseOffset + 0, 2,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
  }},
  {{
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlValuePromptAstSimple>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlValuePromptAstMessage>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlValuePromptAstMultiple>()},
  }},
  {{
  }},
};
PROTOBUF_NOINLINE void BamlValuePromptAst::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  clear_value();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlValuePromptAst::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlValuePromptAst& this_ = static_cast<const BamlValuePromptAst&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlValuePromptAst::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlValuePromptAst& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  switch (this_.value_case()) {
    case kSimple: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          1, *this_._impl_.value_.simple_, this_._impl_.value_.simple_->GetCachedSize(), target,
          stream);
      break;
    }
    case kMessage: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          2, *this_._impl_.value_.message_, this_._impl_.value_.message_->GetCachedSize(), target,
          stream);
      break;
    }
    case kMultiple: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          3, *this_._impl_.value_.multiple_, this_._impl_.value_.multiple_->GetCachedSize(), target,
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
::size_t BamlValuePromptAst::ByteSizeLong(const MessageLite& base) {
  const BamlValuePromptAst& this_ = static_cast<const BamlValuePromptAst&>(base);
#else
::size_t BamlValuePromptAst::ByteSizeLong() const {
  const BamlValuePromptAst& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  switch (this_.value_case()) {
    case kSimple: {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.value_.simple_);
      break;
    }
    case kMessage: {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.value_.message_);
      break;
    }
    case kMultiple: {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.value_.multiple_);
      break;
    }
    case VALUE_NOT_SET: {
      break;
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void BamlValuePromptAst::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlValuePromptAst*>(&to_msg);
  auto& from = static_cast<const BamlValuePromptAst&>(from_msg);
  ::google::protobuf::Arena* arena = _this->GetArena();
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  if (const uint32_t oneof_from_case = from._impl_._oneof_case_[0]) {
    const uint32_t oneof_to_case = _this->_impl_._oneof_case_[0];
    const bool oneof_needs_init = oneof_to_case != oneof_from_case;
    if (oneof_needs_init) {
      if (oneof_to_case != 0) {
        _this->clear_value();
      }
      _this->_impl_._oneof_case_[0] = oneof_from_case;
    }

    switch (oneof_from_case) {
      case kSimple: {
        if (oneof_needs_init) {
          _this->_impl_.value_.simple_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_.simple_);
        } else {
          _this->_impl_.value_.simple_->CheckTypeAndMergeFrom(*from._impl_.value_.simple_);
        }
        break;
      }
      case kMessage: {
        if (oneof_needs_init) {
          _this->_impl_.value_.message_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_.message_);
        } else {
          _this->_impl_.value_.message_->CheckTypeAndMergeFrom(*from._impl_.value_.message_);
        }
        break;
      }
      case kMultiple: {
        if (oneof_needs_init) {
          _this->_impl_.value_.multiple_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_.multiple_);
        } else {
          _this->_impl_.value_.multiple_->CheckTypeAndMergeFrom(*from._impl_.value_.multiple_);
        }
        break;
      }
      case VALUE_NOT_SET:
        break;
    }
  }
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlValuePromptAst::CopyFrom(const BamlValuePromptAst& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlValuePromptAst::InternalSwap(BamlValuePromptAst* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_.value_, other->_impl_.value_);
  swap(_impl_._oneof_case_[0], other->_impl_._oneof_case_[0]);
}

class BamlValuePromptAstMessage::_Internal {
 public:
  using HasBits =
      decltype(::std::declval<BamlValuePromptAstMessage>()._impl_._has_bits_);
  static constexpr ::int32_t kHasBitsOffset =
      8 * PROTOBUF_FIELD_OFFSET(BamlValuePromptAstMessage, _impl_._has_bits_);
};

BamlValuePromptAstMessage::BamlValuePromptAstMessage(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlValuePromptAstMessage_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE BamlValuePromptAstMessage::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::BamlValuePromptAstMessage& from_msg)
      : _has_bits_{from._has_bits_},
        _cached_size_{0},
        role_(arena, from.role_),
        metadata_as_json_(arena, from.metadata_as_json_) {}

BamlValuePromptAstMessage::BamlValuePromptAstMessage(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const BamlValuePromptAstMessage& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlValuePromptAstMessage_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  BamlValuePromptAstMessage* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);
  ::uint32_t cached_has_bits = _impl_._has_bits_[0];
  _impl_.content_ = ((cached_has_bits & 0x00000004u) != 0)
                ? ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.content_)
                : nullptr;

}
PROTOBUF_NDEBUG_INLINE BamlValuePromptAstMessage::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : _cached_size_{0},
        role_(arena),
        metadata_as_json_(arena) {}

inline void BamlValuePromptAstMessage::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
  _impl_.content_ = {};
}
BamlValuePromptAstMessage::~BamlValuePromptAstMessage() {
  SharedDtor(*this);
}
inline void BamlValuePromptAstMessage::SharedDtor(MessageLite& self) {
  BamlValuePromptAstMessage& this_ = static_cast<BamlValuePromptAstMessage&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  this_._impl_.role_.Destroy();
  this_._impl_.metadata_as_json_.Destroy();
  delete this_._impl_.content_;
  this_._impl_.~Impl_();
}

inline void* PROTOBUF_NONNULL BamlValuePromptAstMessage::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlValuePromptAstMessage(arena);
}
constexpr auto BamlValuePromptAstMessage::InternalNewImpl_() {
  return ::google::protobuf::internal::MessageCreator::CopyInit(sizeof(BamlValuePromptAstMessage),
                                            alignof(BamlValuePromptAstMessage));
}
constexpr auto BamlValuePromptAstMessage::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<46>{
      {
          &_BamlValuePromptAstMessage_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlValuePromptAstMessage::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlValuePromptAstMessage>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlValuePromptAstMessage::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlValuePromptAstMessage>(), &BamlValuePromptAstMessage::ByteSizeLong,
              &BamlValuePromptAstMessage::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlValuePromptAstMessage, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlValuePromptAstMessage",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<46> BamlValuePromptAstMessage_class_data_ =
    BamlValuePromptAstMessage::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlValuePromptAstMessage::GetClassData() const {
  return BamlValuePromptAstMessage_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<2, 3, 1, 74, 2>
BamlValuePromptAstMessage::_table_ = {
  {
    PROTOBUF_FIELD_OFFSET(BamlValuePromptAstMessage, _impl_._has_bits_),
    0,
    3, 24,
    offsetof(decltype(_table_), field_lookup_table),
    4294967288,
    offsetof(decltype(_table_), field_entries),
    3,
    1,
    offsetof(decltype(_table_), aux_entries),
    BamlValuePromptAstMessage_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlValuePromptAstMessage>(),
    #endif
  }, {{
    {::_pbi::TcParser::MiniParse, {}},
    {::_pbi::TcParser::FastUS1,
     {10, 0, 0, PROTOBUF_FIELD_OFFSET(BamlValuePromptAstMessage, _impl_.role_)}},
    {::_pbi::TcParser::FastMtS1,
     {18, 2, 0, PROTOBUF_FIELD_OFFSET(BamlValuePromptAstMessage, _impl_.content_)}},
    {::_pbi::TcParser::FastUS1,
     {26, 1, 0, PROTOBUF_FIELD_OFFSET(BamlValuePromptAstMessage, _impl_.metadata_as_json_)}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(BamlValuePromptAstMessage, _impl_.role_), _Internal::kHasBitsOffset + 0, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kUtf8String | ::_fl::kRepAString)},
    {PROTOBUF_FIELD_OFFSET(BamlValuePromptAstMessage, _impl_.content_), _Internal::kHasBitsOffset + 2, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlValuePromptAstMessage, _impl_.metadata_as_json_), _Internal::kHasBitsOffset + 1, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kUtf8String | ::_fl::kRepAString)},
  }},
  {{
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlValuePromptAstSimple>()},
  }},
  {{
    "\55\4\0\20\0\0\0\0"
    "baml_bridge.cffi.v1.BamlValuePromptAstMessage"
    "role"
    "metadata_as_json"
  }},
};
PROTOBUF_NOINLINE void BamlValuePromptAstMessage::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = _impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000007u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      _impl_.role_.ClearNonDefaultToEmpty();
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      _impl_.metadata_as_json_.ClearNonDefaultToEmpty();
    }
    if ((cached_has_bits & 0x00000004u) != 0) {
      ABSL_DCHECK(_impl_.content_ != nullptr);
      _impl_.content_->Clear();
    }
  }
  _impl_._has_bits_.Clear();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlValuePromptAstMessage::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlValuePromptAstMessage& this_ = static_cast<const BamlValuePromptAstMessage&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlValuePromptAstMessage::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlValuePromptAstMessage& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  if ((this_._impl_._has_bits_[0] & 0x00000001u) != 0) {
    if (!this_._internal_role().empty()) {
      const ::std::string& _s = this_._internal_role();
      ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
          _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.BamlValuePromptAstMessage.role");
      target = stream->WriteStringMaybeAliased(1, _s, target);
    }
  }

  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000004u) != 0) {
    target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
        2, *this_._impl_.content_, this_._impl_.content_->GetCachedSize(), target,
        stream);
  }

  if ((cached_has_bits & 0x00000002u) != 0) {
    if (!this_._internal_metadata_as_json().empty()) {
      const ::std::string& _s = this_._internal_metadata_as_json();
      ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
          _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.BamlValuePromptAstMessage.metadata_as_json");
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
::size_t BamlValuePromptAstMessage::ByteSizeLong(const MessageLite& base) {
  const BamlValuePromptAstMessage& this_ = static_cast<const BamlValuePromptAstMessage&>(base);
#else
::size_t BamlValuePromptAstMessage::ByteSizeLong() const {
  const BamlValuePromptAstMessage& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  ::_pbi::Prefetch5LinesFrom7Lines(&this_);
  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000007u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      if (!this_._internal_role().empty()) {
        total_size += 1 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                        this_._internal_role());
      }
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      if (!this_._internal_metadata_as_json().empty()) {
        total_size += 1 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                        this_._internal_metadata_as_json());
      }
    }
    if ((cached_has_bits & 0x00000004u) != 0) {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.content_);
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void BamlValuePromptAstMessage::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlValuePromptAstMessage*>(&to_msg);
  auto& from = static_cast<const BamlValuePromptAstMessage&>(from_msg);
  ::google::protobuf::Arena* arena = _this->GetArena();
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = from._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000007u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      if (!from._internal_role().empty()) {
        _this->_internal_set_role(from._internal_role());
      } else {
        if (_this->_impl_.role_.IsDefault()) {
          _this->_internal_set_role("");
        }
      }
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      if (!from._internal_metadata_as_json().empty()) {
        _this->_internal_set_metadata_as_json(from._internal_metadata_as_json());
      } else {
        if (_this->_impl_.metadata_as_json_.IsDefault()) {
          _this->_internal_set_metadata_as_json("");
        }
      }
    }
    if ((cached_has_bits & 0x00000004u) != 0) {
      ABSL_DCHECK(from._impl_.content_ != nullptr);
      if (_this->_impl_.content_ == nullptr) {
        _this->_impl_.content_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.content_);
      } else {
        _this->_impl_.content_->MergeFrom(*from._impl_.content_);
      }
    }
  }
  _this->_impl_._has_bits_[0] |= cached_has_bits;
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlValuePromptAstMessage::CopyFrom(const BamlValuePromptAstMessage& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlValuePromptAstMessage::InternalSwap(BamlValuePromptAstMessage* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  auto* arena = GetArena();
  ABSL_DCHECK_EQ(arena, other->GetArena());
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_._has_bits_[0], other->_impl_._has_bits_[0]);
  ::_pbi::ArenaStringPtr::InternalSwap(&_impl_.role_, &other->_impl_.role_, arena);
  ::_pbi::ArenaStringPtr::InternalSwap(&_impl_.metadata_as_json_, &other->_impl_.metadata_as_json_, arena);
  swap(_impl_.content_, other->_impl_.content_);
}

class BamlValuePromptAstMultiple::_Internal {
 public:
};

BamlValuePromptAstMultiple::BamlValuePromptAstMultiple(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlValuePromptAstMultiple_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE BamlValuePromptAstMultiple::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::BamlValuePromptAstMultiple& from_msg)
      : items_{visibility, arena, from.items_},
        _cached_size_{0} {}

BamlValuePromptAstMultiple::BamlValuePromptAstMultiple(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const BamlValuePromptAstMultiple& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlValuePromptAstMultiple_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  BamlValuePromptAstMultiple* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);

}
PROTOBUF_NDEBUG_INLINE BamlValuePromptAstMultiple::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : items_{visibility, arena},
        _cached_size_{0} {}

inline void BamlValuePromptAstMultiple::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
}
BamlValuePromptAstMultiple::~BamlValuePromptAstMultiple() {
  SharedDtor(*this);
}
inline void BamlValuePromptAstMultiple::SharedDtor(MessageLite& self) {
  BamlValuePromptAstMultiple& this_ = static_cast<BamlValuePromptAstMultiple&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  this_._impl_.~Impl_();
}

inline void* PROTOBUF_NONNULL BamlValuePromptAstMultiple::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlValuePromptAstMultiple(arena);
}
constexpr auto BamlValuePromptAstMultiple::InternalNewImpl_() {
  constexpr auto arena_bits = ::google::protobuf::internal::EncodePlacementArenaOffsets({
      PROTOBUF_FIELD_OFFSET(BamlValuePromptAstMultiple, _impl_.items_) +
          decltype(BamlValuePromptAstMultiple::_impl_.items_)::
              InternalGetArenaOffset(
                  ::google::protobuf::MessageLite::internal_visibility()),
  });
  if (arena_bits.has_value()) {
    return ::google::protobuf::internal::MessageCreator::ZeroInit(
        sizeof(BamlValuePromptAstMultiple), alignof(BamlValuePromptAstMultiple), *arena_bits);
  } else {
    return ::google::protobuf::internal::MessageCreator(&BamlValuePromptAstMultiple::PlacementNew_,
                                 sizeof(BamlValuePromptAstMultiple),
                                 alignof(BamlValuePromptAstMultiple));
  }
}
constexpr auto BamlValuePromptAstMultiple::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<47>{
      {
          &_BamlValuePromptAstMultiple_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlValuePromptAstMultiple::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlValuePromptAstMultiple>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlValuePromptAstMultiple::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlValuePromptAstMultiple>(), &BamlValuePromptAstMultiple::ByteSizeLong,
              &BamlValuePromptAstMultiple::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlValuePromptAstMultiple, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlValuePromptAstMultiple",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<47> BamlValuePromptAstMultiple_class_data_ =
    BamlValuePromptAstMultiple::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlValuePromptAstMultiple::GetClassData() const {
  return BamlValuePromptAstMultiple_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<0, 1, 1, 0, 2>
BamlValuePromptAstMultiple::_table_ = {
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
    BamlValuePromptAstMultiple_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlValuePromptAstMultiple>(),
    #endif
  }, {{
    {::_pbi::TcParser::FastMtR1,
     {10, 63, 0, PROTOBUF_FIELD_OFFSET(BamlValuePromptAstMultiple, _impl_.items_)}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(BamlValuePromptAstMultiple, _impl_.items_), 0, 0,
    (0 | ::_fl::kFcRepeated | ::_fl::kMessage | ::_fl::kTvTable)},
  }},
  {{
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlValuePromptAst>()},
  }},
  {{
  }},
};
PROTOBUF_NOINLINE void BamlValuePromptAstMultiple::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _impl_.items_.Clear();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlValuePromptAstMultiple::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlValuePromptAstMultiple& this_ = static_cast<const BamlValuePromptAstMultiple&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlValuePromptAstMultiple::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlValuePromptAstMultiple& this_ = *this;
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
::size_t BamlValuePromptAstMultiple::ByteSizeLong(const MessageLite& base) {
  const BamlValuePromptAstMultiple& this_ = static_cast<const BamlValuePromptAstMultiple&>(base);
#else
::size_t BamlValuePromptAstMultiple::ByteSizeLong() const {
  const BamlValuePromptAstMultiple& this_ = *this;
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

void BamlValuePromptAstMultiple::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlValuePromptAstMultiple*>(&to_msg);
  auto& from = static_cast<const BamlValuePromptAstMultiple&>(from_msg);
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _this->_internal_mutable_items()->MergeFrom(
      from._internal_items());
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlValuePromptAstMultiple::CopyFrom(const BamlValuePromptAstMultiple& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlValuePromptAstMultiple::InternalSwap(BamlValuePromptAstMultiple* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  _impl_.items_.InternalSwap(&other->_impl_.items_);
}

class BamlValuePromptAstSimple::_Internal {
 public:
  static constexpr ::int32_t kOneofCaseOffset =
      PROTOBUF_FIELD_OFFSET(::baml_bridge::cffi::v1::BamlValuePromptAstSimple, _impl_._oneof_case_);
};

void BamlValuePromptAstSimple::set_allocated_media(::baml_bridge::cffi::v1::BamlValueMedia* PROTOBUF_NULLABLE media) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_value();
  if (media) {
    ::google::protobuf::Arena* submessage_arena = media->GetArena();
    if (message_arena != submessage_arena) {
      media = ::google::protobuf::internal::GetOwnedMessage(message_arena, media, submessage_arena);
    }
    set_has_media();
    _impl_.value_.media_ = media;
  }
}
void BamlValuePromptAstSimple::set_allocated_multiple(::baml_bridge::cffi::v1::BamlValuePromptAstSimpleMultiple* PROTOBUF_NULLABLE multiple) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_value();
  if (multiple) {
    ::google::protobuf::Arena* submessage_arena = multiple->GetArena();
    if (message_arena != submessage_arena) {
      multiple = ::google::protobuf::internal::GetOwnedMessage(message_arena, multiple, submessage_arena);
    }
    set_has_multiple();
    _impl_.value_.multiple_ = multiple;
  }
}
BamlValuePromptAstSimple::BamlValuePromptAstSimple(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlValuePromptAstSimple_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE BamlValuePromptAstSimple::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::BamlValuePromptAstSimple& from_msg)
      : value_{},
        _cached_size_{0},
        _oneof_case_{from._oneof_case_[0]} {}

BamlValuePromptAstSimple::BamlValuePromptAstSimple(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const BamlValuePromptAstSimple& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlValuePromptAstSimple_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  BamlValuePromptAstSimple* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);
  switch (value_case()) {
    case VALUE_NOT_SET:
      break;
      case kString:
        new (&_impl_.value_.string_) decltype(_impl_.value_.string_){arena, from._impl_.value_.string_};
        break;
      case kMedia:
        _impl_.value_.media_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_.media_);
        break;
      case kMultiple:
        _impl_.value_.multiple_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_.multiple_);
        break;
  }

}
PROTOBUF_NDEBUG_INLINE BamlValuePromptAstSimple::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : value_{},
        _cached_size_{0},
        _oneof_case_{} {}

inline void BamlValuePromptAstSimple::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
}
BamlValuePromptAstSimple::~BamlValuePromptAstSimple() {
  SharedDtor(*this);
}
inline void BamlValuePromptAstSimple::SharedDtor(MessageLite& self) {
  BamlValuePromptAstSimple& this_ = static_cast<BamlValuePromptAstSimple&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  if (this_.has_value()) {
    this_.clear_value();
  }
  this_._impl_.~Impl_();
}

void BamlValuePromptAstSimple::clear_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  switch (value_case()) {
    case kString: {
      _impl_.value_.string_.Destroy();
      break;
    }
    case kMedia: {
      if (GetArena() == nullptr) {
        delete _impl_.value_.media_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.value_.media_ != nullptr) {
          _impl_.value_.media_->Clear();
        }
      }
      break;
    }
    case kMultiple: {
      if (GetArena() == nullptr) {
        delete _impl_.value_.multiple_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.value_.multiple_ != nullptr) {
          _impl_.value_.multiple_->Clear();
        }
      }
      break;
    }
    case VALUE_NOT_SET: {
      break;
    }
  }
  _impl_._oneof_case_[0] = VALUE_NOT_SET;
}


inline void* PROTOBUF_NONNULL BamlValuePromptAstSimple::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlValuePromptAstSimple(arena);
}
constexpr auto BamlValuePromptAstSimple::InternalNewImpl_() {
  return ::google::protobuf::internal::MessageCreator::ZeroInit(sizeof(BamlValuePromptAstSimple),
                                            alignof(BamlValuePromptAstSimple));
}
constexpr auto BamlValuePromptAstSimple::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<45>{
      {
          &_BamlValuePromptAstSimple_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlValuePromptAstSimple::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlValuePromptAstSimple>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlValuePromptAstSimple::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlValuePromptAstSimple>(), &BamlValuePromptAstSimple::ByteSizeLong,
              &BamlValuePromptAstSimple::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlValuePromptAstSimple, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlValuePromptAstSimple",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<45> BamlValuePromptAstSimple_class_data_ =
    BamlValuePromptAstSimple::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlValuePromptAstSimple::GetClassData() const {
  return BamlValuePromptAstSimple_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<0, 3, 2, 59, 2>
BamlValuePromptAstSimple::_table_ = {
  {
    0,
    0,
    3, 0,
    offsetof(decltype(_table_), field_lookup_table),
    4294967288,
    offsetof(decltype(_table_), field_entries),
    3,
    2,
    offsetof(decltype(_table_), aux_entries),
    BamlValuePromptAstSimple_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlValuePromptAstSimple>(),
    #endif
  }, {{
    {::_pbi::TcParser::MiniParse, {}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(BamlValuePromptAstSimple, _impl_.value_.string_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kUtf8String | ::_fl::kRepAString)},
    {PROTOBUF_FIELD_OFFSET(BamlValuePromptAstSimple, _impl_.value_.media_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlValuePromptAstSimple, _impl_.value_.multiple_), _Internal::kOneofCaseOffset + 0, 1,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
  }},
  {{
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlValueMedia>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlValuePromptAstSimpleMultiple>()},
  }},
  {{
    "\54\6\0\0\0\0\0\0"
    "baml_bridge.cffi.v1.BamlValuePromptAstSimple"
    "string"
  }},
};
PROTOBUF_NOINLINE void BamlValuePromptAstSimple::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  clear_value();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlValuePromptAstSimple::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlValuePromptAstSimple& this_ = static_cast<const BamlValuePromptAstSimple&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlValuePromptAstSimple::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlValuePromptAstSimple& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  switch (this_.value_case()) {
    case kString: {
      const ::std::string& _s = this_._internal_string();
      ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
          _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.BamlValuePromptAstSimple.string");
      target = stream->WriteStringMaybeAliased(1, _s, target);
      break;
    }
    case kMedia: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          2, *this_._impl_.value_.media_, this_._impl_.value_.media_->GetCachedSize(), target,
          stream);
      break;
    }
    case kMultiple: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          3, *this_._impl_.value_.multiple_, this_._impl_.value_.multiple_->GetCachedSize(), target,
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
::size_t BamlValuePromptAstSimple::ByteSizeLong(const MessageLite& base) {
  const BamlValuePromptAstSimple& this_ = static_cast<const BamlValuePromptAstSimple&>(base);
#else
::size_t BamlValuePromptAstSimple::ByteSizeLong() const {
  const BamlValuePromptAstSimple& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  switch (this_.value_case()) {
    case kString: {
      total_size += 1 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                      this_._internal_string());
      break;
    }
    case kMedia: {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.value_.media_);
      break;
    }
    case kMultiple: {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.value_.multiple_);
      break;
    }
    case VALUE_NOT_SET: {
      break;
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void BamlValuePromptAstSimple::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlValuePromptAstSimple*>(&to_msg);
  auto& from = static_cast<const BamlValuePromptAstSimple&>(from_msg);
  ::google::protobuf::Arena* arena = _this->GetArena();
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  if (const uint32_t oneof_from_case = from._impl_._oneof_case_[0]) {
    const uint32_t oneof_to_case = _this->_impl_._oneof_case_[0];
    const bool oneof_needs_init = oneof_to_case != oneof_from_case;
    if (oneof_needs_init) {
      if (oneof_to_case != 0) {
        _this->clear_value();
      }
      _this->_impl_._oneof_case_[0] = oneof_from_case;
    }

    switch (oneof_from_case) {
      case kString: {
        if (oneof_needs_init) {
          _this->_impl_.value_.string_.InitDefault();
        }
        _this->_impl_.value_.string_.Set(from._internal_string(), arena);
        break;
      }
      case kMedia: {
        if (oneof_needs_init) {
          _this->_impl_.value_.media_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_.media_);
        } else {
          _this->_impl_.value_.media_->MergeFrom(*from._impl_.value_.media_);
        }
        break;
      }
      case kMultiple: {
        if (oneof_needs_init) {
          _this->_impl_.value_.multiple_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_.multiple_);
        } else {
          _this->_impl_.value_.multiple_->MergeFrom(*from._impl_.value_.multiple_);
        }
        break;
      }
      case VALUE_NOT_SET:
        break;
    }
  }
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlValuePromptAstSimple::CopyFrom(const BamlValuePromptAstSimple& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlValuePromptAstSimple::InternalSwap(BamlValuePromptAstSimple* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_.value_, other->_impl_.value_);
  swap(_impl_._oneof_case_[0], other->_impl_._oneof_case_[0]);
}

class BamlValuePromptAstSimpleMultiple::_Internal {
 public:
};

BamlValuePromptAstSimpleMultiple::BamlValuePromptAstSimpleMultiple(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlValuePromptAstSimpleMultiple_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE BamlValuePromptAstSimpleMultiple::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::BamlValuePromptAstSimpleMultiple& from_msg)
      : items_{visibility, arena, from.items_},
        _cached_size_{0} {}

BamlValuePromptAstSimpleMultiple::BamlValuePromptAstSimpleMultiple(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const BamlValuePromptAstSimpleMultiple& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlValuePromptAstSimpleMultiple_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  BamlValuePromptAstSimpleMultiple* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);

}
PROTOBUF_NDEBUG_INLINE BamlValuePromptAstSimpleMultiple::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : items_{visibility, arena},
        _cached_size_{0} {}

inline void BamlValuePromptAstSimpleMultiple::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
}
BamlValuePromptAstSimpleMultiple::~BamlValuePromptAstSimpleMultiple() {
  SharedDtor(*this);
}
inline void BamlValuePromptAstSimpleMultiple::SharedDtor(MessageLite& self) {
  BamlValuePromptAstSimpleMultiple& this_ = static_cast<BamlValuePromptAstSimpleMultiple&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  this_._impl_.~Impl_();
}

inline void* PROTOBUF_NONNULL BamlValuePromptAstSimpleMultiple::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlValuePromptAstSimpleMultiple(arena);
}
constexpr auto BamlValuePromptAstSimpleMultiple::InternalNewImpl_() {
  constexpr auto arena_bits = ::google::protobuf::internal::EncodePlacementArenaOffsets({
      PROTOBUF_FIELD_OFFSET(BamlValuePromptAstSimpleMultiple, _impl_.items_) +
          decltype(BamlValuePromptAstSimpleMultiple::_impl_.items_)::
              InternalGetArenaOffset(
                  ::google::protobuf::MessageLite::internal_visibility()),
  });
  if (arena_bits.has_value()) {
    return ::google::protobuf::internal::MessageCreator::ZeroInit(
        sizeof(BamlValuePromptAstSimpleMultiple), alignof(BamlValuePromptAstSimpleMultiple), *arena_bits);
  } else {
    return ::google::protobuf::internal::MessageCreator(&BamlValuePromptAstSimpleMultiple::PlacementNew_,
                                 sizeof(BamlValuePromptAstSimpleMultiple),
                                 alignof(BamlValuePromptAstSimpleMultiple));
  }
}
constexpr auto BamlValuePromptAstSimpleMultiple::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<53>{
      {
          &_BamlValuePromptAstSimpleMultiple_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlValuePromptAstSimpleMultiple::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlValuePromptAstSimpleMultiple>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlValuePromptAstSimpleMultiple::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlValuePromptAstSimpleMultiple>(), &BamlValuePromptAstSimpleMultiple::ByteSizeLong,
              &BamlValuePromptAstSimpleMultiple::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlValuePromptAstSimpleMultiple, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlValuePromptAstSimpleMultiple",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<53> BamlValuePromptAstSimpleMultiple_class_data_ =
    BamlValuePromptAstSimpleMultiple::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlValuePromptAstSimpleMultiple::GetClassData() const {
  return BamlValuePromptAstSimpleMultiple_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<0, 1, 1, 0, 2>
BamlValuePromptAstSimpleMultiple::_table_ = {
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
    BamlValuePromptAstSimpleMultiple_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlValuePromptAstSimpleMultiple>(),
    #endif
  }, {{
    {::_pbi::TcParser::FastMtR1,
     {10, 63, 0, PROTOBUF_FIELD_OFFSET(BamlValuePromptAstSimpleMultiple, _impl_.items_)}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(BamlValuePromptAstSimpleMultiple, _impl_.items_), 0, 0,
    (0 | ::_fl::kFcRepeated | ::_fl::kMessage | ::_fl::kTvTable)},
  }},
  {{
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlValuePromptAstSimple>()},
  }},
  {{
  }},
};
PROTOBUF_NOINLINE void BamlValuePromptAstSimpleMultiple::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _impl_.items_.Clear();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlValuePromptAstSimpleMultiple::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlValuePromptAstSimpleMultiple& this_ = static_cast<const BamlValuePromptAstSimpleMultiple&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlValuePromptAstSimpleMultiple::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlValuePromptAstSimpleMultiple& this_ = *this;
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
::size_t BamlValuePromptAstSimpleMultiple::ByteSizeLong(const MessageLite& base) {
  const BamlValuePromptAstSimpleMultiple& this_ = static_cast<const BamlValuePromptAstSimpleMultiple&>(base);
#else
::size_t BamlValuePromptAstSimpleMultiple::ByteSizeLong() const {
  const BamlValuePromptAstSimpleMultiple& this_ = *this;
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

void BamlValuePromptAstSimpleMultiple::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlValuePromptAstSimpleMultiple*>(&to_msg);
  auto& from = static_cast<const BamlValuePromptAstSimpleMultiple&>(from_msg);
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _this->_internal_mutable_items()->MergeFrom(
      from._internal_items());
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlValuePromptAstSimpleMultiple::CopyFrom(const BamlValuePromptAstSimpleMultiple& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlValuePromptAstSimpleMultiple::InternalSwap(BamlValuePromptAstSimpleMultiple* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  _impl_.items_.InternalSwap(&other->_impl_.items_);
}

class BamlToHostCall::_Internal {
 public:
};

BamlToHostCall::BamlToHostCall(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlToHostCall_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE BamlToHostCall::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::BamlToHostCall& from_msg)
      : args_{visibility, arena, from.args_},
        _cached_size_{0} {}

BamlToHostCall::BamlToHostCall(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const BamlToHostCall& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlToHostCall_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  BamlToHostCall* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);

}
PROTOBUF_NDEBUG_INLINE BamlToHostCall::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : args_{visibility, arena},
        _cached_size_{0} {}

inline void BamlToHostCall::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
}
BamlToHostCall::~BamlToHostCall() {
  SharedDtor(*this);
}
inline void BamlToHostCall::SharedDtor(MessageLite& self) {
  BamlToHostCall& this_ = static_cast<BamlToHostCall&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  this_._impl_.~Impl_();
}

inline void* PROTOBUF_NONNULL BamlToHostCall::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlToHostCall(arena);
}
constexpr auto BamlToHostCall::InternalNewImpl_() {
  constexpr auto arena_bits = ::google::protobuf::internal::EncodePlacementArenaOffsets({
      PROTOBUF_FIELD_OFFSET(BamlToHostCall, _impl_.args_) +
          decltype(BamlToHostCall::_impl_.args_)::
              InternalGetArenaOffset(
                  ::google::protobuf::MessageLite::internal_visibility()),
  });
  if (arena_bits.has_value()) {
    return ::google::protobuf::internal::MessageCreator::ZeroInit(
        sizeof(BamlToHostCall), alignof(BamlToHostCall), *arena_bits);
  } else {
    return ::google::protobuf::internal::MessageCreator(&BamlToHostCall::PlacementNew_,
                                 sizeof(BamlToHostCall),
                                 alignof(BamlToHostCall));
  }
}
constexpr auto BamlToHostCall::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<35>{
      {
          &_BamlToHostCall_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlToHostCall::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlToHostCall>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlToHostCall::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlToHostCall>(), &BamlToHostCall::ByteSizeLong,
              &BamlToHostCall::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlToHostCall, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlToHostCall",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<35> BamlToHostCall_class_data_ =
    BamlToHostCall::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlToHostCall::GetClassData() const {
  return BamlToHostCall_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<0, 1, 1, 0, 2>
BamlToHostCall::_table_ = {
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
    BamlToHostCall_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlToHostCall>(),
    #endif
  }, {{
    {::_pbi::TcParser::FastMtR1,
     {10, 63, 0, PROTOBUF_FIELD_OFFSET(BamlToHostCall, _impl_.args_)}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(BamlToHostCall, _impl_.args_), 0, 0,
    (0 | ::_fl::kFcRepeated | ::_fl::kMessage | ::_fl::kTvTable)},
  }},
  {{
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlToHostArg>()},
  }},
  {{
  }},
};
PROTOBUF_NOINLINE void BamlToHostCall::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _impl_.args_.Clear();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlToHostCall::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlToHostCall& this_ = static_cast<const BamlToHostCall&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlToHostCall::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlToHostCall& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  for (unsigned i = 0, n = static_cast<unsigned>(
                           this_._internal_args_size());
       i < n; i++) {
    const auto& repfield = this_._internal_args().Get(i);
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
::size_t BamlToHostCall::ByteSizeLong(const MessageLite& base) {
  const BamlToHostCall& this_ = static_cast<const BamlToHostCall&>(base);
#else
::size_t BamlToHostCall::ByteSizeLong() const {
  const BamlToHostCall& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  ::_pbi::Prefetch5LinesFrom7Lines(&this_);
   {
    {
      total_size += 1UL * this_._internal_args_size();
      for (const auto& msg : this_._internal_args()) {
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

void BamlToHostCall::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlToHostCall*>(&to_msg);
  auto& from = static_cast<const BamlToHostCall&>(from_msg);
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _this->_internal_mutable_args()->MergeFrom(
      from._internal_args());
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlToHostCall::CopyFrom(const BamlToHostCall& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlToHostCall::InternalSwap(BamlToHostCall* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  _impl_.args_.InternalSwap(&other->_impl_.args_);
}

class HostInvocation::_Internal {
 public:
  using HasBits =
      decltype(::std::declval<HostInvocation>()._impl_._has_bits_);
  static constexpr ::int32_t kHasBitsOffset =
      8 * PROTOBUF_FIELD_OFFSET(HostInvocation, _impl_._has_bits_);
};

HostInvocation::HostInvocation(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, HostInvocation_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE HostInvocation::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::HostInvocation& from_msg)
      : _has_bits_{from._has_bits_},
        _cached_size_{0},
        application_args_(arena, from.application_args_) {}

HostInvocation::HostInvocation(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const HostInvocation& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, HostInvocation_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  HostInvocation* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);
  ::uint32_t cached_has_bits = _impl_._has_bits_[0];
  _impl_.cancel_ = ((cached_has_bits & 0x00000002u) != 0)
                ? ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.cancel_)
                : nullptr;
  ::memcpy(reinterpret_cast<char *>(&_impl_) +
               offsetof(Impl_, host_value_key_),
           reinterpret_cast<const char *>(&from._impl_) +
               offsetof(Impl_, host_value_key_),
           offsetof(Impl_, callback_id_) -
               offsetof(Impl_, host_value_key_) +
               sizeof(Impl_::callback_id_));

}
PROTOBUF_NDEBUG_INLINE HostInvocation::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : _cached_size_{0},
        application_args_(arena) {}

inline void HostInvocation::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
  ::memset(reinterpret_cast<char *>(&_impl_) +
               offsetof(Impl_, cancel_),
           0,
           offsetof(Impl_, callback_id_) -
               offsetof(Impl_, cancel_) +
               sizeof(Impl_::callback_id_));
}
HostInvocation::~HostInvocation() {
  SharedDtor(*this);
}
inline void HostInvocation::SharedDtor(MessageLite& self) {
  HostInvocation& this_ = static_cast<HostInvocation&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  this_._impl_.application_args_.Destroy();
  delete this_._impl_.cancel_;
  this_._impl_.~Impl_();
}

inline void* PROTOBUF_NONNULL HostInvocation::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) HostInvocation(arena);
}
constexpr auto HostInvocation::InternalNewImpl_() {
  return ::google::protobuf::internal::MessageCreator::CopyInit(sizeof(HostInvocation),
                                            alignof(HostInvocation));
}
constexpr auto HostInvocation::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<35>{
      {
          &_HostInvocation_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &HostInvocation::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<HostInvocation>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &HostInvocation::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<HostInvocation>(), &HostInvocation::ByteSizeLong,
              &HostInvocation::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(HostInvocation, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.HostInvocation",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<35> HostInvocation_class_data_ =
    HostInvocation::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
HostInvocation::GetClassData() const {
  return HostInvocation_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<3, 7, 1, 0, 2>
HostInvocation::_table_ = {
  {
    PROTOBUF_FIELD_OFFSET(HostInvocation, _impl_._has_bits_),
    0,
    7, 56,
    offsetof(decltype(_table_), field_lookup_table),
    4294967168,
    offsetof(decltype(_table_), field_entries),
    7,
    1,
    offsetof(decltype(_table_), aux_entries),
    HostInvocation_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::HostInvocation>(),
    #endif
  }, {{
    {::_pbi::TcParser::MiniParse, {}},
    {::_pbi::TcParser::FastV64S1,
     {8, 2, 0, PROTOBUF_FIELD_OFFSET(HostInvocation, _impl_.host_value_key_)}},
    {::_pbi::TcParser::FastV32S1,
     {16, 6, 0, PROTOBUF_FIELD_OFFSET(HostInvocation, _impl_.callback_id_)}},
    {::_pbi::TcParser::FastBS1,
     {26, 0, 0, PROTOBUF_FIELD_OFFSET(HostInvocation, _impl_.application_args_)}},
    {::_pbi::TcParser::FastV64S1,
     {32, 3, 0, PROTOBUF_FIELD_OFFSET(HostInvocation, _impl_.effective_state_)}},
    {::_pbi::TcParser::FastV64S1,
     {40, 4, 0, PROTOBUF_FIELD_OFFSET(HostInvocation, _impl_.host_environment_)}},
    {::_pbi::TcParser::FastMtS1,
     {50, 1, 0, PROTOBUF_FIELD_OFFSET(HostInvocation, _impl_.cancel_)}},
    {::_pbi::TcParser::FastV64S1,
     {56, 5, 0, PROTOBUF_FIELD_OFFSET(HostInvocation, _impl_.deadline_ns_)}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(HostInvocation, _impl_.host_value_key_), _Internal::kHasBitsOffset + 2, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kUInt64)},
    {PROTOBUF_FIELD_OFFSET(HostInvocation, _impl_.callback_id_), _Internal::kHasBitsOffset + 6, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kUInt32)},
    {PROTOBUF_FIELD_OFFSET(HostInvocation, _impl_.application_args_), _Internal::kHasBitsOffset + 0, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kBytes | ::_fl::kRepAString)},
    {PROTOBUF_FIELD_OFFSET(HostInvocation, _impl_.effective_state_), _Internal::kHasBitsOffset + 3, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kUInt64)},
    {PROTOBUF_FIELD_OFFSET(HostInvocation, _impl_.host_environment_), _Internal::kHasBitsOffset + 4, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kUInt64)},
    {PROTOBUF_FIELD_OFFSET(HostInvocation, _impl_.cancel_), _Internal::kHasBitsOffset + 1, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(HostInvocation, _impl_.deadline_ns_), _Internal::kHasBitsOffset + 5, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kUInt64)},
  }},
  {{
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlOutboundValue>()},
  }},
  {{
  }},
};
PROTOBUF_NOINLINE void HostInvocation::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = _impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000003u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      _impl_.application_args_.ClearNonDefaultToEmpty();
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      ABSL_DCHECK(_impl_.cancel_ != nullptr);
      _impl_.cancel_->Clear();
    }
  }
  if ((cached_has_bits & 0x0000007cu) != 0) {
    ::memset(&_impl_.host_value_key_, 0, static_cast<::size_t>(
        reinterpret_cast<char*>(&_impl_.callback_id_) -
        reinterpret_cast<char*>(&_impl_.host_value_key_)) + sizeof(_impl_.callback_id_));
  }
  _impl_._has_bits_.Clear();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL HostInvocation::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const HostInvocation& this_ = static_cast<const HostInvocation&>(base);
#else
::uint8_t* PROTOBUF_NONNULL HostInvocation::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const HostInvocation& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  if ((this_._impl_._has_bits_[0] & 0x00000004u) != 0) {
    if (this_._internal_host_value_key() != 0) {
      target = stream->EnsureSpace(target);
      target = ::_pbi::WireFormatLite::WriteUInt64ToArray(
          1, this_._internal_host_value_key(), target);
    }
  }

  if ((this_._impl_._has_bits_[0] & 0x00000040u) != 0) {
    if (this_._internal_callback_id() != 0) {
      target = stream->EnsureSpace(target);
      target = ::_pbi::WireFormatLite::WriteUInt32ToArray(
          2, this_._internal_callback_id(), target);
    }
  }

  if ((this_._impl_._has_bits_[0] & 0x00000001u) != 0) {
    if (!this_._internal_application_args().empty()) {
      const ::std::string& _s = this_._internal_application_args();
      target = stream->WriteBytesMaybeAliased(3, _s, target);
    }
  }

  if ((this_._impl_._has_bits_[0] & 0x00000008u) != 0) {
    if (this_._internal_effective_state() != 0) {
      target = stream->EnsureSpace(target);
      target = ::_pbi::WireFormatLite::WriteUInt64ToArray(
          4, this_._internal_effective_state(), target);
    }
  }

  if ((this_._impl_._has_bits_[0] & 0x00000010u) != 0) {
    if (this_._internal_host_environment() != 0) {
      target = stream->EnsureSpace(target);
      target = ::_pbi::WireFormatLite::WriteUInt64ToArray(
          5, this_._internal_host_environment(), target);
    }
  }

  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000002u) != 0) {
    target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
        6, *this_._impl_.cancel_, this_._impl_.cancel_->GetCachedSize(), target,
        stream);
  }

  if ((cached_has_bits & 0x00000020u) != 0) {
    target = stream->EnsureSpace(target);
    target = ::_pbi::WireFormatLite::WriteUInt64ToArray(
        7, this_._internal_deadline_ns(), target);
  }

  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    target = stream->WriteRaw(
        this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).data(),
        static_cast<int>(this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size()), target);
  }
  return target;
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::size_t HostInvocation::ByteSizeLong(const MessageLite& base) {
  const HostInvocation& this_ = static_cast<const HostInvocation&>(base);
#else
::size_t HostInvocation::ByteSizeLong() const {
  const HostInvocation& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  ::_pbi::Prefetch5LinesFrom7Lines(&this_);
  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x0000007fu) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      if (!this_._internal_application_args().empty()) {
        total_size += 1 + ::google::protobuf::internal::WireFormatLite::BytesSize(
                                        this_._internal_application_args());
      }
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.cancel_);
    }
    if ((cached_has_bits & 0x00000004u) != 0) {
      if (this_._internal_host_value_key() != 0) {
        total_size += ::_pbi::WireFormatLite::UInt64SizePlusOne(
            this_._internal_host_value_key());
      }
    }
    if ((cached_has_bits & 0x00000008u) != 0) {
      if (this_._internal_effective_state() != 0) {
        total_size += ::_pbi::WireFormatLite::UInt64SizePlusOne(
            this_._internal_effective_state());
      }
    }
    if ((cached_has_bits & 0x00000010u) != 0) {
      if (this_._internal_host_environment() != 0) {
        total_size += ::_pbi::WireFormatLite::UInt64SizePlusOne(
            this_._internal_host_environment());
      }
    }
    if ((cached_has_bits & 0x00000020u) != 0) {
      total_size += ::_pbi::WireFormatLite::UInt64SizePlusOne(
          this_._internal_deadline_ns());
    }
    if ((cached_has_bits & 0x00000040u) != 0) {
      if (this_._internal_callback_id() != 0) {
        total_size += ::_pbi::WireFormatLite::UInt32SizePlusOne(
            this_._internal_callback_id());
      }
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void HostInvocation::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<HostInvocation*>(&to_msg);
  auto& from = static_cast<const HostInvocation&>(from_msg);
  ::google::protobuf::Arena* arena = _this->GetArena();
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = from._impl_._has_bits_[0];
  if ((cached_has_bits & 0x0000007fu) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      if (!from._internal_application_args().empty()) {
        _this->_internal_set_application_args(from._internal_application_args());
      } else {
        if (_this->_impl_.application_args_.IsDefault()) {
          _this->_internal_set_application_args("");
        }
      }
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      ABSL_DCHECK(from._impl_.cancel_ != nullptr);
      if (_this->_impl_.cancel_ == nullptr) {
        _this->_impl_.cancel_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.cancel_);
      } else {
        _this->_impl_.cancel_->MergeFrom(*from._impl_.cancel_);
      }
    }
    if ((cached_has_bits & 0x00000004u) != 0) {
      if (from._internal_host_value_key() != 0) {
        _this->_impl_.host_value_key_ = from._impl_.host_value_key_;
      }
    }
    if ((cached_has_bits & 0x00000008u) != 0) {
      if (from._internal_effective_state() != 0) {
        _this->_impl_.effective_state_ = from._impl_.effective_state_;
      }
    }
    if ((cached_has_bits & 0x00000010u) != 0) {
      if (from._internal_host_environment() != 0) {
        _this->_impl_.host_environment_ = from._impl_.host_environment_;
      }
    }
    if ((cached_has_bits & 0x00000020u) != 0) {
      _this->_impl_.deadline_ns_ = from._impl_.deadline_ns_;
    }
    if ((cached_has_bits & 0x00000040u) != 0) {
      if (from._internal_callback_id() != 0) {
        _this->_impl_.callback_id_ = from._impl_.callback_id_;
      }
    }
  }
  _this->_impl_._has_bits_[0] |= cached_has_bits;
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void HostInvocation::CopyFrom(const HostInvocation& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void HostInvocation::InternalSwap(HostInvocation* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  auto* arena = GetArena();
  ABSL_DCHECK_EQ(arena, other->GetArena());
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_._has_bits_[0], other->_impl_._has_bits_[0]);
  ::_pbi::ArenaStringPtr::InternalSwap(&_impl_.application_args_, &other->_impl_.application_args_, arena);
  ::google::protobuf::internal::memswap<
      PROTOBUF_FIELD_OFFSET(HostInvocation, _impl_.callback_id_)
      + sizeof(HostInvocation::_impl_.callback_id_)
      - PROTOBUF_FIELD_OFFSET(HostInvocation, _impl_.cancel_)>(
          reinterpret_cast<char*>(&_impl_.cancel_),
          reinterpret_cast<char*>(&other->_impl_.cancel_));
}

class BamlToHostArg::_Internal {
 public:
  using HasBits =
      decltype(::std::declval<BamlToHostArg>()._impl_._has_bits_);
  static constexpr ::int32_t kHasBitsOffset =
      8 * PROTOBUF_FIELD_OFFSET(BamlToHostArg, _impl_._has_bits_);
};

BamlToHostArg::BamlToHostArg(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlToHostArg_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE BamlToHostArg::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::BamlToHostArg& from_msg)
      : _has_bits_{from._has_bits_},
        _cached_size_{0},
        arg_name_(arena, from.arg_name_) {}

BamlToHostArg::BamlToHostArg(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const BamlToHostArg& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlToHostArg_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  BamlToHostArg* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);
  ::uint32_t cached_has_bits = _impl_._has_bits_[0];
  _impl_.value_ = ((cached_has_bits & 0x00000002u) != 0)
                ? ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_)
                : nullptr;
  _impl_.is_optional_arg_ = from._impl_.is_optional_arg_;

}
PROTOBUF_NDEBUG_INLINE BamlToHostArg::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : _cached_size_{0},
        arg_name_(arena) {}

inline void BamlToHostArg::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
  ::memset(reinterpret_cast<char *>(&_impl_) +
               offsetof(Impl_, value_),
           0,
           offsetof(Impl_, is_optional_arg_) -
               offsetof(Impl_, value_) +
               sizeof(Impl_::is_optional_arg_));
}
BamlToHostArg::~BamlToHostArg() {
  SharedDtor(*this);
}
inline void BamlToHostArg::SharedDtor(MessageLite& self) {
  BamlToHostArg& this_ = static_cast<BamlToHostArg&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  this_._impl_.arg_name_.Destroy();
  delete this_._impl_.value_;
  this_._impl_.~Impl_();
}

inline void* PROTOBUF_NONNULL BamlToHostArg::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlToHostArg(arena);
}
constexpr auto BamlToHostArg::InternalNewImpl_() {
  return ::google::protobuf::internal::MessageCreator::CopyInit(sizeof(BamlToHostArg),
                                            alignof(BamlToHostArg));
}
constexpr auto BamlToHostArg::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<34>{
      {
          &_BamlToHostArg_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlToHostArg::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlToHostArg>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlToHostArg::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlToHostArg>(), &BamlToHostArg::ByteSizeLong,
              &BamlToHostArg::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlToHostArg, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlToHostArg",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<34> BamlToHostArg_class_data_ =
    BamlToHostArg::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlToHostArg::GetClassData() const {
  return BamlToHostArg_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<2, 3, 1, 50, 2>
BamlToHostArg::_table_ = {
  {
    PROTOBUF_FIELD_OFFSET(BamlToHostArg, _impl_._has_bits_),
    0,
    3, 24,
    offsetof(decltype(_table_), field_lookup_table),
    4294967288,
    offsetof(decltype(_table_), field_entries),
    3,
    1,
    offsetof(decltype(_table_), aux_entries),
    BamlToHostArg_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlToHostArg>(),
    #endif
  }, {{
    {::_pbi::TcParser::MiniParse, {}},
    {::_pbi::TcParser::FastMtS1,
     {10, 1, 0, PROTOBUF_FIELD_OFFSET(BamlToHostArg, _impl_.value_)}},
    {::_pbi::TcParser::FastUS1,
     {18, 0, 0, PROTOBUF_FIELD_OFFSET(BamlToHostArg, _impl_.arg_name_)}},
    {::_pbi::TcParser::FastV8S1,
     {24, 2, 0, PROTOBUF_FIELD_OFFSET(BamlToHostArg, _impl_.is_optional_arg_)}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(BamlToHostArg, _impl_.value_), _Internal::kHasBitsOffset + 1, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(BamlToHostArg, _impl_.arg_name_), _Internal::kHasBitsOffset + 0, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kUtf8String | ::_fl::kRepAString)},
    {PROTOBUF_FIELD_OFFSET(BamlToHostArg, _impl_.is_optional_arg_), _Internal::kHasBitsOffset + 2, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kBool)},
  }},
  {{
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlOutboundValue>()},
  }},
  {{
    "\41\0\10\0\0\0\0\0"
    "baml_bridge.cffi.v1.BamlToHostArg"
    "arg_name"
  }},
};
PROTOBUF_NOINLINE void BamlToHostArg::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = _impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000003u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      _impl_.arg_name_.ClearNonDefaultToEmpty();
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      ABSL_DCHECK(_impl_.value_ != nullptr);
      _impl_.value_->Clear();
    }
  }
  _impl_.is_optional_arg_ = false;
  _impl_._has_bits_.Clear();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlToHostArg::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlToHostArg& this_ = static_cast<const BamlToHostArg&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlToHostArg::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlToHostArg& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000002u) != 0) {
    target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
        1, *this_._impl_.value_, this_._impl_.value_->GetCachedSize(), target,
        stream);
  }

  if ((cached_has_bits & 0x00000001u) != 0) {
    if (!this_._internal_arg_name().empty()) {
      const ::std::string& _s = this_._internal_arg_name();
      ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
          _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.BamlToHostArg.arg_name");
      target = stream->WriteStringMaybeAliased(2, _s, target);
    }
  }

  if ((cached_has_bits & 0x00000004u) != 0) {
    if (this_._internal_is_optional_arg() != 0) {
      target = stream->EnsureSpace(target);
      target = ::_pbi::WireFormatLite::WriteBoolToArray(
          3, this_._internal_is_optional_arg(), target);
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
::size_t BamlToHostArg::ByteSizeLong(const MessageLite& base) {
  const BamlToHostArg& this_ = static_cast<const BamlToHostArg&>(base);
#else
::size_t BamlToHostArg::ByteSizeLong() const {
  const BamlToHostArg& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  ::_pbi::Prefetch5LinesFrom7Lines(&this_);
  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000007u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      if (!this_._internal_arg_name().empty()) {
        total_size += 1 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                        this_._internal_arg_name());
      }
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.value_);
    }
    if ((cached_has_bits & 0x00000004u) != 0) {
      if (this_._internal_is_optional_arg() != 0) {
        total_size += 2;
      }
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void BamlToHostArg::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlToHostArg*>(&to_msg);
  auto& from = static_cast<const BamlToHostArg&>(from_msg);
  ::google::protobuf::Arena* arena = _this->GetArena();
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = from._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000007u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      if (!from._internal_arg_name().empty()) {
        _this->_internal_set_arg_name(from._internal_arg_name());
      } else {
        if (_this->_impl_.arg_name_.IsDefault()) {
          _this->_internal_set_arg_name("");
        }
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
    if ((cached_has_bits & 0x00000004u) != 0) {
      if (from._internal_is_optional_arg() != 0) {
        _this->_impl_.is_optional_arg_ = from._impl_.is_optional_arg_;
      }
    }
  }
  _this->_impl_._has_bits_[0] |= cached_has_bits;
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlToHostArg::CopyFrom(const BamlToHostArg& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlToHostArg::InternalSwap(BamlToHostArg* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  auto* arena = GetArena();
  ABSL_DCHECK_EQ(arena, other->GetArena());
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_._has_bits_[0], other->_impl_._has_bits_[0]);
  ::_pbi::ArenaStringPtr::InternalSwap(&_impl_.arg_name_, &other->_impl_.arg_name_, arena);
  ::google::protobuf::internal::memswap<
      PROTOBUF_FIELD_OFFSET(BamlToHostArg, _impl_.is_optional_arg_)
      + sizeof(BamlToHostArg::_impl_.is_optional_arg_)
      - PROTOBUF_FIELD_OFFSET(BamlToHostArg, _impl_.value_)>(
          reinterpret_cast<char*>(&_impl_.value_),
          reinterpret_cast<char*>(&other->_impl_.value_));
}

class BamlLiteralValue::_Internal {
 public:
  static constexpr ::int32_t kOneofCaseOffset =
      PROTOBUF_FIELD_OFFSET(::baml_bridge::cffi::v1::BamlLiteralValue, _impl_._oneof_case_);
};

BamlLiteralValue::BamlLiteralValue(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlLiteralValue_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE BamlLiteralValue::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::BamlLiteralValue& from_msg)
      : literal_{},
        _cached_size_{0},
        _oneof_case_{from._oneof_case_[0]} {}

BamlLiteralValue::BamlLiteralValue(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const BamlLiteralValue& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlLiteralValue_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  BamlLiteralValue* const _this = this;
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
PROTOBUF_NDEBUG_INLINE BamlLiteralValue::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : literal_{},
        _cached_size_{0},
        _oneof_case_{} {}

inline void BamlLiteralValue::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
}
BamlLiteralValue::~BamlLiteralValue() {
  SharedDtor(*this);
}
inline void BamlLiteralValue::SharedDtor(MessageLite& self) {
  BamlLiteralValue& this_ = static_cast<BamlLiteralValue&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  if (this_.has_literal()) {
    this_.clear_literal();
  }
  this_._impl_.~Impl_();
}

void BamlLiteralValue::clear_literal() {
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


inline void* PROTOBUF_NONNULL BamlLiteralValue::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlLiteralValue(arena);
}
constexpr auto BamlLiteralValue::InternalNewImpl_() {
  return ::google::protobuf::internal::MessageCreator::ZeroInit(sizeof(BamlLiteralValue),
                                            alignof(BamlLiteralValue));
}
constexpr auto BamlLiteralValue::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<37>{
      {
          &_BamlLiteralValue_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlLiteralValue::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlLiteralValue>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlLiteralValue::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlLiteralValue>(), &BamlLiteralValue::ByteSizeLong,
              &BamlLiteralValue::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlLiteralValue, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlLiteralValue",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<37> BamlLiteralValue_class_data_ =
    BamlLiteralValue::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlLiteralValue::GetClassData() const {
  return BamlLiteralValue_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<0, 5, 0, 80, 2>
BamlLiteralValue::_table_ = {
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
    BamlLiteralValue_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlLiteralValue>(),
    #endif
  }, {{
    {::_pbi::TcParser::MiniParse, {}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(BamlLiteralValue, _impl_.literal_.string_value_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kUtf8String | ::_fl::kRepAString)},
    {PROTOBUF_FIELD_OFFSET(BamlLiteralValue, _impl_.literal_.int_value_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kInt64)},
    {PROTOBUF_FIELD_OFFSET(BamlLiteralValue, _impl_.literal_.bool_value_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kBool)},
    {PROTOBUF_FIELD_OFFSET(BamlLiteralValue, _impl_.literal_.bigint_value_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kUtf8String | ::_fl::kRepAString)},
    {PROTOBUF_FIELD_OFFSET(BamlLiteralValue, _impl_.literal_.float_value_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kUtf8String | ::_fl::kRepAString)},
  }},
  {{
    "\44\14\0\0\14\13\0\0"
    "baml_bridge.cffi.v1.BamlLiteralValue"
    "string_value"
    "bigint_value"
    "float_value"
  }},
};
PROTOBUF_NOINLINE void BamlLiteralValue::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  clear_literal();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlLiteralValue::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlLiteralValue& this_ = static_cast<const BamlLiteralValue&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlLiteralValue::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlLiteralValue& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  switch (this_.literal_case()) {
    case kStringValue: {
      const ::std::string& _s = this_._internal_string_value();
      ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
          _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.BamlLiteralValue.string_value");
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
          _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.BamlLiteralValue.bigint_value");
      target = stream->WriteStringMaybeAliased(4, _s, target);
      break;
    }
    case kFloatValue: {
      const ::std::string& _s = this_._internal_float_value();
      ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
          _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.BamlLiteralValue.float_value");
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
::size_t BamlLiteralValue::ByteSizeLong(const MessageLite& base) {
  const BamlLiteralValue& this_ = static_cast<const BamlLiteralValue&>(base);
#else
::size_t BamlLiteralValue::ByteSizeLong() const {
  const BamlLiteralValue& this_ = *this;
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

void BamlLiteralValue::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlLiteralValue*>(&to_msg);
  auto& from = static_cast<const BamlLiteralValue&>(from_msg);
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

void BamlLiteralValue::CopyFrom(const BamlLiteralValue& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlLiteralValue::InternalSwap(BamlLiteralValue* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_.literal_, other->_impl_.literal_);
  swap(_impl_._oneof_case_[0], other->_impl_._oneof_case_[0]);
}

}
}
}
namespace google {
namespace protobuf {
}
}
#include "google/protobuf/port_undef.inc"
