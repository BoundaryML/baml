#include "baml_bridge/cffi/v1/baml_inbound.pb.h"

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

inline constexpr TraceMetadataValue::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : value_{},
        _cached_size_{0},
        _oneof_case_{} {}

template <typename>
PROTOBUF_CONSTEXPR TraceMetadataValue::TraceMetadataValue(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(TraceMetadataValue_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct TraceMetadataValueDefaultTypeInternal {
  PROTOBUF_CONSTEXPR TraceMetadataValueDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~TraceMetadataValueDefaultTypeInternal() {}
  union {
    TraceMetadataValue _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 TraceMetadataValueDefaultTypeInternal _TraceMetadataValue_default_instance_;

inline constexpr InboundEnumValue::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : _cached_size_{0},
        name_(
            &::google::protobuf::internal::fixed_address_empty_string,
            ::_pbi::ConstantInitialized()),
        value_(
            &::google::protobuf::internal::fixed_address_empty_string,
            ::_pbi::ConstantInitialized()) {}

template <typename>
PROTOBUF_CONSTEXPR InboundEnumValue::InboundEnumValue(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(InboundEnumValue_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct InboundEnumValueDefaultTypeInternal {
  PROTOBUF_CONSTEXPR InboundEnumValueDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~InboundEnumValueDefaultTypeInternal() {}
  union {
    InboundEnumValue _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 InboundEnumValueDefaultTypeInternal _InboundEnumValue_default_instance_;

inline constexpr HostException::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : _cached_size_{0},
        message_(
            &::google::protobuf::internal::fixed_address_empty_string,
            ::_pbi::ConstantInitialized()),
        class_name_(
            &::google::protobuf::internal::fixed_address_empty_string,
            ::_pbi::ConstantInitialized()),
        language_(
            &::google::protobuf::internal::fixed_address_empty_string,
            ::_pbi::ConstantInitialized()),
        traceback_(
            &::google::protobuf::internal::fixed_address_empty_string,
            ::_pbi::ConstantInitialized()),
        handle_{::uint64_t{0u}} {}

template <typename>
PROTOBUF_CONSTEXPR HostException::HostException(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(HostException_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct HostExceptionDefaultTypeInternal {
  PROTOBUF_CONSTEXPR HostExceptionDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~HostExceptionDefaultTypeInternal() {}
  union {
    HostException _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 HostExceptionDefaultTypeInternal _HostException_default_instance_;

inline constexpr CallAck::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : response_{},
        _cached_size_{0},
        _oneof_case_{} {}

template <typename>
PROTOBUF_CONSTEXPR CallAck::CallAck(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(CallAck_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct CallAckDefaultTypeInternal {
  PROTOBUF_CONSTEXPR CallAckDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~CallAckDefaultTypeInternal() {}
  union {
    CallAck _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 CallAckDefaultTypeInternal _CallAck_default_instance_;

inline constexpr TraceOptions::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : _cached_size_{0},
        metadata_{},
        distinct_id_(
            &::google::protobuf::internal::fixed_address_empty_string,
            ::_pbi::ConstantInitialized()),
        mode_{static_cast< ::baml_bridge::cffi::v1::TraceMode >(0)},
        inputs_{false},
        output_{false},
        error_{false} {}

template <typename>
PROTOBUF_CONSTEXPR TraceOptions::TraceOptions(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(TraceOptions_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct TraceOptionsDefaultTypeInternal {
  PROTOBUF_CONSTEXPR TraceOptionsDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~TraceOptionsDefaultTypeInternal() {}
  union {
    TraceOptions _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 TraceOptionsDefaultTypeInternal _TraceOptions_default_instance_;

inline constexpr BamlTyArg::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : _cached_size_{0},
        type_var_(
            &::google::protobuf::internal::fixed_address_empty_string,
            ::_pbi::ConstantInitialized()),
        type_value_{nullptr} {}

template <typename>
PROTOBUF_CONSTEXPR BamlTyArg::BamlTyArg(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlTyArg_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlTyArgDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlTyArgDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlTyArgDefaultTypeInternal() {}
  union {
    BamlTyArg _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlTyArgDefaultTypeInternal _BamlTyArg_default_instance_;

inline constexpr TraceSelection::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : selection_{},
        _cached_size_{0},
        _oneof_case_{} {}

template <typename>
PROTOBUF_CONSTEXPR TraceSelection::TraceSelection(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(TraceSelection_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct TraceSelectionDefaultTypeInternal {
  PROTOBUF_CONSTEXPR TraceSelectionDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~TraceSelectionDefaultTypeInternal() {}
  union {
    TraceSelection _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 TraceSelectionDefaultTypeInternal _TraceSelection_default_instance_;

inline constexpr InboundClassValue::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : fields_{},
        _cached_size_{0} {}

template <typename>
PROTOBUF_CONSTEXPR InboundClassValue::InboundClassValue(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(InboundClassValue_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct InboundClassValueDefaultTypeInternal {
  PROTOBUF_CONSTEXPR InboundClassValueDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~InboundClassValueDefaultTypeInternal() {}
  union {
    InboundClassValue _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 InboundClassValueDefaultTypeInternal _InboundClassValue_default_instance_;

inline constexpr InboundListValue::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : values_{},
        _cached_size_{0} {}

template <typename>
PROTOBUF_CONSTEXPR InboundListValue::InboundListValue(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(InboundListValue_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct InboundListValueDefaultTypeInternal {
  PROTOBUF_CONSTEXPR InboundListValueDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~InboundListValueDefaultTypeInternal() {}
  union {
    InboundListValue _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 InboundListValueDefaultTypeInternal _InboundListValue_default_instance_;

inline constexpr InboundMapEntry::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : _cached_size_{0},
        value_{nullptr},
        key_{},
        _oneof_case_{} {}

template <typename>
PROTOBUF_CONSTEXPR InboundMapEntry::InboundMapEntry(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(InboundMapEntry_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct InboundMapEntryDefaultTypeInternal {
  PROTOBUF_CONSTEXPR InboundMapEntryDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~InboundMapEntryDefaultTypeInternal() {}
  union {
    InboundMapEntry _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 InboundMapEntryDefaultTypeInternal _InboundMapEntry_default_instance_;

inline constexpr InboundMapValue::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : entries_{},
        _cached_size_{0} {}

template <typename>
PROTOBUF_CONSTEXPR InboundMapValue::InboundMapValue(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(InboundMapValue_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct InboundMapValueDefaultTypeInternal {
  PROTOBUF_CONSTEXPR InboundMapValueDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~InboundMapValueDefaultTypeInternal() {}
  union {
    InboundMapValue _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 InboundMapValueDefaultTypeInternal _InboundMapValue_default_instance_;

inline constexpr InboundValue::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : _cached_size_{0},
        value_type_{nullptr},
        value_{},
        _oneof_case_{} {}

template <typename>
PROTOBUF_CONSTEXPR InboundValue::InboundValue(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(InboundValue_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct InboundValueDefaultTypeInternal {
  PROTOBUF_CONSTEXPR InboundValueDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~InboundValueDefaultTypeInternal() {}
  union {
    InboundValue _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 InboundValueDefaultTypeInternal _InboundValue_default_instance_;

inline constexpr InvocationOptions::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : _cached_size_{0},
        trace_{nullptr},
        cancel_{nullptr},
        deadline_ns_{::uint64_t{0u}},
        inherited_state_{::uint64_t{0u}},
        host_environment_{::uint64_t{0u}} {}

template <typename>
PROTOBUF_CONSTEXPR InvocationOptions::InvocationOptions(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(InvocationOptions_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct InvocationOptionsDefaultTypeInternal {
  PROTOBUF_CONSTEXPR InvocationOptionsDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~InvocationOptionsDefaultTypeInternal() {}
  union {
    InvocationOptions _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 InvocationOptionsDefaultTypeInternal _InvocationOptions_default_instance_;

inline constexpr HostCallCompletion::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : outcome_{},
        _cached_size_{0},
        _oneof_case_{} {}

template <typename>
PROTOBUF_CONSTEXPR HostCallCompletion::HostCallCompletion(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(HostCallCompletion_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct HostCallCompletionDefaultTypeInternal {
  PROTOBUF_CONSTEXPR HostCallCompletionDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~HostCallCompletionDefaultTypeInternal() {}
  union {
    HostCallCompletion _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 HostCallCompletionDefaultTypeInternal _HostCallCompletion_default_instance_;

inline constexpr CallFunctionArgs::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : _cached_size_{0},
        kwargs_{},
        type_args_{},
        invocation_{nullptr},
        call_id_{::uint64_t{0u}},
        call_target_{},
        _oneof_case_{} {}

template <typename>
PROTOBUF_CONSTEXPR CallFunctionArgs::CallFunctionArgs(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(CallFunctionArgs_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct CallFunctionArgsDefaultTypeInternal {
  PROTOBUF_CONSTEXPR CallFunctionArgsDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~CallFunctionArgsDefaultTypeInternal() {}
  union {
    CallFunctionArgs _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 CallFunctionArgsDefaultTypeInternal _CallFunctionArgs_default_instance_;
}
}
}
namespace baml_bridge {
namespace cffi {
namespace v1 {
PROTOBUF_CONSTINIT const uint32_t TraceMode_internal_data_[] = {
    262144u, 0u, };
static ::google::protobuf::internal::ExplicitlyConstructed<::std::string>
    TraceMode_strings[4] = {};

static const char TraceMode_names[] = {
    "TRACE_MODE_HIDDEN"
    "TRACE_MODE_SPAN"
    "TRACE_MODE_TIMING"
    "TRACE_MODE_UNSPECIFIED"
};

static const ::google::protobuf::internal::EnumEntry TraceMode_entries[] = {
    {{&TraceMode_names[0], 17}, 1},
    {{&TraceMode_names[17], 15}, 3},
    {{&TraceMode_names[32], 17}, 2},
    {{&TraceMode_names[49], 22}, 0},
};

static const int TraceMode_entries_by_number[] = {
    3,
    0,
    2,
    1,
};

const ::std::string& TraceMode_Name(TraceMode value) {
  static const bool kDummy = ::google::protobuf::internal::InitializeEnumStrings(
      TraceMode_entries, TraceMode_entries_by_number, 4,
      TraceMode_strings);
  (void)kDummy;

  int idx = ::google::protobuf::internal::LookUpEnumName(TraceMode_entries,
                                  TraceMode_entries_by_number,
                                  4, value);
  return idx == -1 ? ::google::protobuf::internal::GetEmptyString() : TraceMode_strings[idx].get();
}

bool TraceMode_Parse(::absl::string_view name, TraceMode* PROTOBUF_NONNULL value) {
  int int_value;
  bool success = ::google::protobuf::internal::LookUpEnumValue(
      TraceMode_entries, 4, name, &int_value);
  if (success) {
    *value = static_cast<TraceMode>(int_value);
  }
  return success;
}

class InboundValue::_Internal {
 public:
  using HasBits =
      decltype(::std::declval<InboundValue>()._impl_._has_bits_);
  static constexpr ::int32_t kHasBitsOffset =
      8 * PROTOBUF_FIELD_OFFSET(InboundValue, _impl_._has_bits_);
  static constexpr ::int32_t kOneofCaseOffset =
      PROTOBUF_FIELD_OFFSET(::baml_bridge::cffi::v1::InboundValue, _impl_._oneof_case_);
};

void InboundValue::clear_value_type() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.value_type_ != nullptr) _impl_.value_type_->Clear();
  _impl_._has_bits_[0] &= ~0x00000001u;
}
void InboundValue::set_allocated_list_value(::baml_bridge::cffi::v1::InboundListValue* PROTOBUF_NULLABLE list_value) {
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
void InboundValue::set_allocated_map_value(::baml_bridge::cffi::v1::InboundMapValue* PROTOBUF_NULLABLE map_value) {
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
void InboundValue::set_allocated_class_value(::baml_bridge::cffi::v1::InboundClassValue* PROTOBUF_NULLABLE class_value) {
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
void InboundValue::set_allocated_enum_value(::baml_bridge::cffi::v1::InboundEnumValue* PROTOBUF_NULLABLE enum_value) {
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
void InboundValue::set_allocated_handle(::baml_bridge::cffi::v1::BamlHandle* PROTOBUF_NULLABLE handle) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_value();
  if (handle) {
    ::google::protobuf::Arena* submessage_arena = reinterpret_cast<::google::protobuf::MessageLite*>(handle)->GetArena();
    if (message_arena != submessage_arena) {
      handle = ::google::protobuf::internal::GetOwnedMessage(message_arena, handle, submessage_arena);
    }
    set_has_handle();
    _impl_.value_.handle_ = handle;
  }
}
void InboundValue::clear_handle() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() == kHandle) {
    if (GetArena() == nullptr) {
      delete _impl_.value_.handle_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.value_.handle_ != nullptr) {
        _impl_.value_.handle_->Clear();
      }
    }
    clear_has_value();
  }
}
void InboundValue::set_allocated_ty_value(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE ty_value) {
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
void InboundValue::clear_ty_value() {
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
void InboundValue::set_allocated_media_value(::baml_bridge::cffi::v1::BamlValueMedia* PROTOBUF_NULLABLE media_value) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_value();
  if (media_value) {
    ::google::protobuf::Arena* submessage_arena = reinterpret_cast<::google::protobuf::MessageLite*>(media_value)->GetArena();
    if (message_arena != submessage_arena) {
      media_value = ::google::protobuf::internal::GetOwnedMessage(message_arena, media_value, submessage_arena);
    }
    set_has_media_value();
    _impl_.value_.media_value_ = media_value;
  }
}
void InboundValue::clear_media_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() == kMediaValue) {
    if (GetArena() == nullptr) {
      delete _impl_.value_.media_value_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.value_.media_value_ != nullptr) {
        _impl_.value_.media_value_->Clear();
      }
    }
    clear_has_value();
  }
}
void InboundValue::set_allocated_prompt_ast_value(::baml_bridge::cffi::v1::BamlValuePromptAst* PROTOBUF_NULLABLE prompt_ast_value) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_value();
  if (prompt_ast_value) {
    ::google::protobuf::Arena* submessage_arena = reinterpret_cast<::google::protobuf::MessageLite*>(prompt_ast_value)->GetArena();
    if (message_arena != submessage_arena) {
      prompt_ast_value = ::google::protobuf::internal::GetOwnedMessage(message_arena, prompt_ast_value, submessage_arena);
    }
    set_has_prompt_ast_value();
    _impl_.value_.prompt_ast_value_ = prompt_ast_value;
  }
}
void InboundValue::clear_prompt_ast_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() == kPromptAstValue) {
    if (GetArena() == nullptr) {
      delete _impl_.value_.prompt_ast_value_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.value_.prompt_ast_value_ != nullptr) {
        _impl_.value_.prompt_ast_value_->Clear();
      }
    }
    clear_has_value();
  }
}
InboundValue::InboundValue(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, InboundValue_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE InboundValue::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::InboundValue& from_msg)
      : _has_bits_{from._has_bits_},
        _cached_size_{0},
        value_{},
        _oneof_case_{from._oneof_case_[0]} {}

InboundValue::InboundValue(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const InboundValue& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, InboundValue_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  InboundValue* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);
  ::uint32_t cached_has_bits = _impl_._has_bits_[0];
  _impl_.value_type_ = ((cached_has_bits & 0x00000001u) != 0)
                ? ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_type_)
                : nullptr;
  switch (value_case()) {
    case VALUE_NOT_SET:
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
      case kListValue:
        _impl_.value_.list_value_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_.list_value_);
        break;
      case kMapValue:
        _impl_.value_.map_value_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_.map_value_);
        break;
      case kClassValue:
        _impl_.value_.class_value_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_.class_value_);
        break;
      case kEnumValue:
        _impl_.value_.enum_value_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_.enum_value_);
        break;
      case kHandle:
        _impl_.value_.handle_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_.handle_);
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
      case kMediaValue:
        _impl_.value_.media_value_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_.media_value_);
        break;
      case kPromptAstValue:
        _impl_.value_.prompt_ast_value_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_.prompt_ast_value_);
        break;
      case kJsNumberValue:
        _impl_.value_.js_number_value_ = from._impl_.value_.js_number_value_;
        break;
  }

}
PROTOBUF_NDEBUG_INLINE InboundValue::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : _cached_size_{0},
        value_{},
        _oneof_case_{} {}

inline void InboundValue::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
  _impl_.value_type_ = {};
}
InboundValue::~InboundValue() {
  SharedDtor(*this);
}
inline void InboundValue::SharedDtor(MessageLite& self) {
  InboundValue& this_ = static_cast<InboundValue&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  delete this_._impl_.value_type_;
  if (this_.has_value()) {
    this_.clear_value();
  }
  this_._impl_.~Impl_();
}

void InboundValue::clear_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  switch (value_case()) {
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
    case kHandle: {
      if (GetArena() == nullptr) {
        delete _impl_.value_.handle_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.value_.handle_ != nullptr) {
          _impl_.value_.handle_->Clear();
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
    case kJsNumberValue: {
      break;
    }
    case VALUE_NOT_SET: {
      break;
    }
  }
  _impl_._oneof_case_[0] = VALUE_NOT_SET;
}


inline void* PROTOBUF_NONNULL InboundValue::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) InboundValue(arena);
}
constexpr auto InboundValue::InternalNewImpl_() {
  return ::google::protobuf::internal::MessageCreator::ZeroInit(sizeof(InboundValue),
                                            alignof(InboundValue));
}
constexpr auto InboundValue::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<33>{
      {
          &_InboundValue_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &InboundValue::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<InboundValue>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &InboundValue::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<InboundValue>(), &InboundValue::ByteSizeLong,
              &InboundValue::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(InboundValue, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.InboundValue",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<33> InboundValue_class_data_ =
    InboundValue::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
InboundValue::GetClassData() const {
  return InboundValue_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<0, 16, 9, 81, 2>
InboundValue::_table_ = {
  {
    PROTOBUF_FIELD_OFFSET(InboundValue, _impl_._has_bits_),
    0,
    17, 0,
    offsetof(decltype(_table_), field_lookup_table),
    4294844416,
    offsetof(decltype(_table_), field_entries),
    16,
    9,
    offsetof(decltype(_table_), aux_entries),
    InboundValue_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::InboundValue>(),
    #endif
  }, {{
    {::_pbi::TcParser::FastMtS1,
     {10, 0, 0, PROTOBUF_FIELD_OFFSET(InboundValue, _impl_.value_type_)}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(InboundValue, _impl_.value_type_), _Internal::kHasBitsOffset + 0, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(InboundValue, _impl_.value_.string_value_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kUtf8String | ::_fl::kRepAString)},
    {PROTOBUF_FIELD_OFFSET(InboundValue, _impl_.value_.int_value_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kInt64)},
    {PROTOBUF_FIELD_OFFSET(InboundValue, _impl_.value_.float_value_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kDouble)},
    {PROTOBUF_FIELD_OFFSET(InboundValue, _impl_.value_.bool_value_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kBool)},
    {PROTOBUF_FIELD_OFFSET(InboundValue, _impl_.value_.list_value_), _Internal::kOneofCaseOffset + 0, 1,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(InboundValue, _impl_.value_.map_value_), _Internal::kOneofCaseOffset + 0, 2,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(InboundValue, _impl_.value_.class_value_), _Internal::kOneofCaseOffset + 0, 3,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(InboundValue, _impl_.value_.enum_value_), _Internal::kOneofCaseOffset + 0, 4,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(InboundValue, _impl_.value_.handle_), _Internal::kOneofCaseOffset + 0, 5,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(InboundValue, _impl_.value_.uint8array_value_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kBytes | ::_fl::kRepAString)},
    {PROTOBUF_FIELD_OFFSET(InboundValue, _impl_.value_.bigint_value_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kUtf8String | ::_fl::kRepAString)},
    {PROTOBUF_FIELD_OFFSET(InboundValue, _impl_.value_.ty_value_), _Internal::kOneofCaseOffset + 0, 6,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(InboundValue, _impl_.value_.media_value_), _Internal::kOneofCaseOffset + 0, 7,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(InboundValue, _impl_.value_.prompt_ast_value_), _Internal::kOneofCaseOffset + 0, 8,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(InboundValue, _impl_.value_.js_number_value_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kDouble)},
  }},
  {{
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTy>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::InboundListValue>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::InboundMapValue>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::InboundClassValue>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::InboundEnumValue>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlHandle>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTy>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlValueMedia>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlValuePromptAst>()},
  }},
  {{
    "\40\0\14\0\0\0\0\0\0\0\0\0\14\0\0\0\0\0\0\0\0\0\0\0"
    "baml_bridge.cffi.v1.InboundValue"
    "string_value"
    "bigint_value"
  }},
};
PROTOBUF_NOINLINE void InboundValue::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = _impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000001u) != 0) {
    ABSL_DCHECK(_impl_.value_type_ != nullptr);
    _impl_.value_type_->Clear();
  }
  clear_value();
  _impl_._has_bits_.Clear();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL InboundValue::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const InboundValue& this_ = static_cast<const InboundValue&>(base);
#else
::uint8_t* PROTOBUF_NONNULL InboundValue::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const InboundValue& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000001u) != 0) {
    target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
        1, *this_._impl_.value_type_, this_._impl_.value_type_->GetCachedSize(), target,
        stream);
  }

  switch (this_.value_case()) {
    case kStringValue: {
      const ::std::string& _s = this_._internal_string_value();
      ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
          _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.InboundValue.string_value");
      target = stream->WriteStringMaybeAliased(2, _s, target);
      break;
    }
    case kIntValue: {
      target =
          ::google::protobuf::internal::WireFormatLite::WriteInt64ToArrayWithField<3>(
              stream, this_._internal_int_value(), target);
      break;
    }
    case kFloatValue: {
      target = stream->EnsureSpace(target);
      target = ::_pbi::WireFormatLite::WriteDoubleToArray(
          4, this_._internal_float_value(), target);
      break;
    }
    case kBoolValue: {
      target = stream->EnsureSpace(target);
      target = ::_pbi::WireFormatLite::WriteBoolToArray(
          5, this_._internal_bool_value(), target);
      break;
    }
    case kListValue: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          6, *this_._impl_.value_.list_value_, this_._impl_.value_.list_value_->GetCachedSize(), target,
          stream);
      break;
    }
    case kMapValue: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          7, *this_._impl_.value_.map_value_, this_._impl_.value_.map_value_->GetCachedSize(), target,
          stream);
      break;
    }
    case kClassValue: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          8, *this_._impl_.value_.class_value_, this_._impl_.value_.class_value_->GetCachedSize(), target,
          stream);
      break;
    }
    case kEnumValue: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          9, *this_._impl_.value_.enum_value_, this_._impl_.value_.enum_value_->GetCachedSize(), target,
          stream);
      break;
    }
    case kHandle: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          10, *this_._impl_.value_.handle_, this_._impl_.value_.handle_->GetCachedSize(), target,
          stream);
      break;
    }
    case kUint8ArrayValue: {
      const ::std::string& _s = this_._internal_uint8array_value();
      target = stream->WriteBytesMaybeAliased(11, _s, target);
      break;
    }
    case kBigintValue: {
      const ::std::string& _s = this_._internal_bigint_value();
      ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
          _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.InboundValue.bigint_value");
      target = stream->WriteStringMaybeAliased(12, _s, target);
      break;
    }
    case kTyValue: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          13, *this_._impl_.value_.ty_value_, this_._impl_.value_.ty_value_->GetCachedSize(), target,
          stream);
      break;
    }
    case kMediaValue: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          15, *this_._impl_.value_.media_value_, this_._impl_.value_.media_value_->GetCachedSize(), target,
          stream);
      break;
    }
    case kPromptAstValue: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          16, *this_._impl_.value_.prompt_ast_value_, this_._impl_.value_.prompt_ast_value_->GetCachedSize(), target,
          stream);
      break;
    }
    case kJsNumberValue: {
      target = stream->EnsureSpace(target);
      target = ::_pbi::WireFormatLite::WriteDoubleToArray(
          17, this_._internal_js_number_value(), target);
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
::size_t InboundValue::ByteSizeLong(const MessageLite& base) {
  const InboundValue& this_ = static_cast<const InboundValue&>(base);
#else
::size_t InboundValue::ByteSizeLong() const {
  const InboundValue& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

   {
    cached_has_bits = this_._impl_._has_bits_[0];
    if ((cached_has_bits & 0x00000001u) != 0) {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.value_type_);
    }
  }
  switch (this_.value_case()) {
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
    case kHandle: {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.value_.handle_);
      break;
    }
    case kUint8ArrayValue: {
      total_size += 1 + ::google::protobuf::internal::WireFormatLite::BytesSize(
                                      this_._internal_uint8array_value());
      break;
    }
    case kBigintValue: {
      total_size += 1 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                      this_._internal_bigint_value());
      break;
    }
    case kTyValue: {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.value_.ty_value_);
      break;
    }
    case kMediaValue: {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.value_.media_value_);
      break;
    }
    case kPromptAstValue: {
      total_size += 2 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.value_.prompt_ast_value_);
      break;
    }
    case kJsNumberValue: {
      total_size += 10;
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

void InboundValue::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<InboundValue*>(&to_msg);
  auto& from = static_cast<const InboundValue&>(from_msg);
  ::google::protobuf::Arena* arena = _this->GetArena();
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = from._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000001u) != 0) {
    ABSL_DCHECK(from._impl_.value_type_ != nullptr);
    if (_this->_impl_.value_type_ == nullptr) {
      _this->_impl_.value_type_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_type_);
    } else {
      _this->_impl_.value_type_->MergeFrom(*from._impl_.value_type_);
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
      case kHandle: {
        if (oneof_needs_init) {
          _this->_impl_.value_.handle_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_.handle_);
        } else {
          _this->_impl_.value_.handle_->CheckTypeAndMergeFrom(*from._impl_.value_.handle_);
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
      case kJsNumberValue: {
        _this->_impl_.value_.js_number_value_ = from._impl_.value_.js_number_value_;
        break;
      }
      case VALUE_NOT_SET:
        break;
    }
  }
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void InboundValue::CopyFrom(const InboundValue& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void InboundValue::InternalSwap(InboundValue* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_._has_bits_[0], other->_impl_._has_bits_[0]);
  swap(_impl_.value_type_, other->_impl_.value_type_);
  swap(_impl_.value_, other->_impl_.value_);
  swap(_impl_._oneof_case_[0], other->_impl_._oneof_case_[0]);
}

class InboundListValue::_Internal {
 public:
};

InboundListValue::InboundListValue(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, InboundListValue_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE InboundListValue::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::InboundListValue& from_msg)
      : values_{visibility, arena, from.values_},
        _cached_size_{0} {}

InboundListValue::InboundListValue(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const InboundListValue& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, InboundListValue_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  InboundListValue* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);

}
PROTOBUF_NDEBUG_INLINE InboundListValue::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : values_{visibility, arena},
        _cached_size_{0} {}

inline void InboundListValue::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
}
InboundListValue::~InboundListValue() {
  SharedDtor(*this);
}
inline void InboundListValue::SharedDtor(MessageLite& self) {
  InboundListValue& this_ = static_cast<InboundListValue&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  this_._impl_.~Impl_();
}

inline void* PROTOBUF_NONNULL InboundListValue::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) InboundListValue(arena);
}
constexpr auto InboundListValue::InternalNewImpl_() {
  constexpr auto arena_bits = ::google::protobuf::internal::EncodePlacementArenaOffsets({
      PROTOBUF_FIELD_OFFSET(InboundListValue, _impl_.values_) +
          decltype(InboundListValue::_impl_.values_)::
              InternalGetArenaOffset(
                  ::google::protobuf::MessageLite::internal_visibility()),
  });
  if (arena_bits.has_value()) {
    return ::google::protobuf::internal::MessageCreator::ZeroInit(
        sizeof(InboundListValue), alignof(InboundListValue), *arena_bits);
  } else {
    return ::google::protobuf::internal::MessageCreator(&InboundListValue::PlacementNew_,
                                 sizeof(InboundListValue),
                                 alignof(InboundListValue));
  }
}
constexpr auto InboundListValue::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<37>{
      {
          &_InboundListValue_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &InboundListValue::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<InboundListValue>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &InboundListValue::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<InboundListValue>(), &InboundListValue::ByteSizeLong,
              &InboundListValue::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(InboundListValue, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.InboundListValue",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<37> InboundListValue_class_data_ =
    InboundListValue::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
InboundListValue::GetClassData() const {
  return InboundListValue_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<0, 1, 1, 0, 2>
InboundListValue::_table_ = {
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
    InboundListValue_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::InboundListValue>(),
    #endif
  }, {{
    {::_pbi::TcParser::FastMtR1,
     {10, 63, 0, PROTOBUF_FIELD_OFFSET(InboundListValue, _impl_.values_)}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(InboundListValue, _impl_.values_), 0, 0,
    (0 | ::_fl::kFcRepeated | ::_fl::kMessage | ::_fl::kTvTable)},
  }},
  {{
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::InboundValue>()},
  }},
  {{
  }},
};
PROTOBUF_NOINLINE void InboundListValue::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _impl_.values_.Clear();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL InboundListValue::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const InboundListValue& this_ = static_cast<const InboundListValue&>(base);
#else
::uint8_t* PROTOBUF_NONNULL InboundListValue::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const InboundListValue& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  for (unsigned i = 0, n = static_cast<unsigned>(
                           this_._internal_values_size());
       i < n; i++) {
    const auto& repfield = this_._internal_values().Get(i);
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
::size_t InboundListValue::ByteSizeLong(const MessageLite& base) {
  const InboundListValue& this_ = static_cast<const InboundListValue&>(base);
#else
::size_t InboundListValue::ByteSizeLong() const {
  const InboundListValue& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  ::_pbi::Prefetch5LinesFrom7Lines(&this_);
   {
    {
      total_size += 1UL * this_._internal_values_size();
      for (const auto& msg : this_._internal_values()) {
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

void InboundListValue::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<InboundListValue*>(&to_msg);
  auto& from = static_cast<const InboundListValue&>(from_msg);
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _this->_internal_mutable_values()->MergeFrom(
      from._internal_values());
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void InboundListValue::CopyFrom(const InboundListValue& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void InboundListValue::InternalSwap(InboundListValue* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  _impl_.values_.InternalSwap(&other->_impl_.values_);
}

class InboundMapValue::_Internal {
 public:
};

InboundMapValue::InboundMapValue(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, InboundMapValue_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE InboundMapValue::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::InboundMapValue& from_msg)
      : entries_{visibility, arena, from.entries_},
        _cached_size_{0} {}

InboundMapValue::InboundMapValue(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const InboundMapValue& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, InboundMapValue_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  InboundMapValue* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);

}
PROTOBUF_NDEBUG_INLINE InboundMapValue::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : entries_{visibility, arena},
        _cached_size_{0} {}

inline void InboundMapValue::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
}
InboundMapValue::~InboundMapValue() {
  SharedDtor(*this);
}
inline void InboundMapValue::SharedDtor(MessageLite& self) {
  InboundMapValue& this_ = static_cast<InboundMapValue&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  this_._impl_.~Impl_();
}

inline void* PROTOBUF_NONNULL InboundMapValue::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) InboundMapValue(arena);
}
constexpr auto InboundMapValue::InternalNewImpl_() {
  constexpr auto arena_bits = ::google::protobuf::internal::EncodePlacementArenaOffsets({
      PROTOBUF_FIELD_OFFSET(InboundMapValue, _impl_.entries_) +
          decltype(InboundMapValue::_impl_.entries_)::
              InternalGetArenaOffset(
                  ::google::protobuf::MessageLite::internal_visibility()),
  });
  if (arena_bits.has_value()) {
    return ::google::protobuf::internal::MessageCreator::ZeroInit(
        sizeof(InboundMapValue), alignof(InboundMapValue), *arena_bits);
  } else {
    return ::google::protobuf::internal::MessageCreator(&InboundMapValue::PlacementNew_,
                                 sizeof(InboundMapValue),
                                 alignof(InboundMapValue));
  }
}
constexpr auto InboundMapValue::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<36>{
      {
          &_InboundMapValue_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &InboundMapValue::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<InboundMapValue>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &InboundMapValue::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<InboundMapValue>(), &InboundMapValue::ByteSizeLong,
              &InboundMapValue::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(InboundMapValue, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.InboundMapValue",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<36> InboundMapValue_class_data_ =
    InboundMapValue::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
InboundMapValue::GetClassData() const {
  return InboundMapValue_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<0, 1, 1, 0, 2>
InboundMapValue::_table_ = {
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
    InboundMapValue_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::InboundMapValue>(),
    #endif
  }, {{
    {::_pbi::TcParser::FastMtR1,
     {10, 63, 0, PROTOBUF_FIELD_OFFSET(InboundMapValue, _impl_.entries_)}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(InboundMapValue, _impl_.entries_), 0, 0,
    (0 | ::_fl::kFcRepeated | ::_fl::kMessage | ::_fl::kTvTable)},
  }},
  {{
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::InboundMapEntry>()},
  }},
  {{
  }},
};
PROTOBUF_NOINLINE void InboundMapValue::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _impl_.entries_.Clear();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL InboundMapValue::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const InboundMapValue& this_ = static_cast<const InboundMapValue&>(base);
#else
::uint8_t* PROTOBUF_NONNULL InboundMapValue::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const InboundMapValue& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  for (unsigned i = 0, n = static_cast<unsigned>(
                           this_._internal_entries_size());
       i < n; i++) {
    const auto& repfield = this_._internal_entries().Get(i);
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
::size_t InboundMapValue::ByteSizeLong(const MessageLite& base) {
  const InboundMapValue& this_ = static_cast<const InboundMapValue&>(base);
#else
::size_t InboundMapValue::ByteSizeLong() const {
  const InboundMapValue& this_ = *this;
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
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void InboundMapValue::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<InboundMapValue*>(&to_msg);
  auto& from = static_cast<const InboundMapValue&>(from_msg);
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _this->_internal_mutable_entries()->MergeFrom(
      from._internal_entries());
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void InboundMapValue::CopyFrom(const InboundMapValue& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void InboundMapValue::InternalSwap(InboundMapValue* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  _impl_.entries_.InternalSwap(&other->_impl_.entries_);
}

class InboundMapEntry::_Internal {
 public:
  using HasBits =
      decltype(::std::declval<InboundMapEntry>()._impl_._has_bits_);
  static constexpr ::int32_t kHasBitsOffset =
      8 * PROTOBUF_FIELD_OFFSET(InboundMapEntry, _impl_._has_bits_);
  static constexpr ::int32_t kOneofCaseOffset =
      PROTOBUF_FIELD_OFFSET(::baml_bridge::cffi::v1::InboundMapEntry, _impl_._oneof_case_);
};

void InboundMapEntry::set_allocated_enum_key(::baml_bridge::cffi::v1::InboundEnumValue* PROTOBUF_NULLABLE enum_key) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_key();
  if (enum_key) {
    ::google::protobuf::Arena* submessage_arena = enum_key->GetArena();
    if (message_arena != submessage_arena) {
      enum_key = ::google::protobuf::internal::GetOwnedMessage(message_arena, enum_key, submessage_arena);
    }
    set_has_enum_key();
    _impl_.key_.enum_key_ = enum_key;
  }
}
InboundMapEntry::InboundMapEntry(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, InboundMapEntry_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE InboundMapEntry::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::InboundMapEntry& from_msg)
      : _has_bits_{from._has_bits_},
        _cached_size_{0},
        key_{},
        _oneof_case_{from._oneof_case_[0]} {}

InboundMapEntry::InboundMapEntry(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const InboundMapEntry& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, InboundMapEntry_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  InboundMapEntry* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);
  ::uint32_t cached_has_bits = _impl_._has_bits_[0];
  _impl_.value_ = ((cached_has_bits & 0x00000001u) != 0)
                ? ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.value_)
                : nullptr;
  switch (key_case()) {
    case KEY_NOT_SET:
      break;
      case kStringKey:
        new (&_impl_.key_.string_key_) decltype(_impl_.key_.string_key_){arena, from._impl_.key_.string_key_};
        break;
      case kIntKey:
        _impl_.key_.int_key_ = from._impl_.key_.int_key_;
        break;
      case kBoolKey:
        _impl_.key_.bool_key_ = from._impl_.key_.bool_key_;
        break;
      case kEnumKey:
        _impl_.key_.enum_key_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.key_.enum_key_);
        break;
  }

}
PROTOBUF_NDEBUG_INLINE InboundMapEntry::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : _cached_size_{0},
        key_{},
        _oneof_case_{} {}

inline void InboundMapEntry::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
  _impl_.value_ = {};
}
InboundMapEntry::~InboundMapEntry() {
  SharedDtor(*this);
}
inline void InboundMapEntry::SharedDtor(MessageLite& self) {
  InboundMapEntry& this_ = static_cast<InboundMapEntry&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  delete this_._impl_.value_;
  if (this_.has_key()) {
    this_.clear_key();
  }
  this_._impl_.~Impl_();
}

void InboundMapEntry::clear_key() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  switch (key_case()) {
    case kStringKey: {
      _impl_.key_.string_key_.Destroy();
      break;
    }
    case kIntKey: {
      break;
    }
    case kBoolKey: {
      break;
    }
    case kEnumKey: {
      if (GetArena() == nullptr) {
        delete _impl_.key_.enum_key_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.key_.enum_key_ != nullptr) {
          _impl_.key_.enum_key_->Clear();
        }
      }
      break;
    }
    case KEY_NOT_SET: {
      break;
    }
  }
  _impl_._oneof_case_[0] = KEY_NOT_SET;
}


inline void* PROTOBUF_NONNULL InboundMapEntry::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) InboundMapEntry(arena);
}
constexpr auto InboundMapEntry::InternalNewImpl_() {
  return ::google::protobuf::internal::MessageCreator::ZeroInit(sizeof(InboundMapEntry),
                                            alignof(InboundMapEntry));
}
constexpr auto InboundMapEntry::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<36>{
      {
          &_InboundMapEntry_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &InboundMapEntry::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<InboundMapEntry>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &InboundMapEntry::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<InboundMapEntry>(), &InboundMapEntry::ByteSizeLong,
              &InboundMapEntry::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(InboundMapEntry, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.InboundMapEntry",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<36> InboundMapEntry_class_data_ =
    InboundMapEntry::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
InboundMapEntry::GetClassData() const {
  return InboundMapEntry_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<0, 5, 2, 54, 2>
InboundMapEntry::_table_ = {
  {
    PROTOBUF_FIELD_OFFSET(InboundMapEntry, _impl_._has_bits_),
    0,
    6, 0,
    offsetof(decltype(_table_), field_lookup_table),
    4294967240,
    offsetof(decltype(_table_), field_entries),
    5,
    2,
    offsetof(decltype(_table_), aux_entries),
    InboundMapEntry_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::InboundMapEntry>(),
    #endif
  }, {{
    {::_pbi::TcParser::FastMtS1,
     {50, 0, 1, PROTOBUF_FIELD_OFFSET(InboundMapEntry, _impl_.value_)}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(InboundMapEntry, _impl_.key_.string_key_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kUtf8String | ::_fl::kRepAString)},
    {PROTOBUF_FIELD_OFFSET(InboundMapEntry, _impl_.key_.int_key_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kInt64)},
    {PROTOBUF_FIELD_OFFSET(InboundMapEntry, _impl_.key_.bool_key_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kBool)},
    {PROTOBUF_FIELD_OFFSET(InboundMapEntry, _impl_.key_.enum_key_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(InboundMapEntry, _impl_.value_), _Internal::kHasBitsOffset + 0, 1,
    (0 | ::_fl::kFcOptional | ::_fl::kMessage | ::_fl::kTvTable)},
  }},
  {{
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::InboundEnumValue>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::InboundValue>()},
  }},
  {{
    "\43\12\0\0\0\0\0\0"
    "baml_bridge.cffi.v1.InboundMapEntry"
    "string_key"
  }},
};
PROTOBUF_NOINLINE void InboundMapEntry::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = _impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000001u) != 0) {
    ABSL_DCHECK(_impl_.value_ != nullptr);
    _impl_.value_->Clear();
  }
  clear_key();
  _impl_._has_bits_.Clear();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL InboundMapEntry::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const InboundMapEntry& this_ = static_cast<const InboundMapEntry&>(base);
#else
::uint8_t* PROTOBUF_NONNULL InboundMapEntry::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const InboundMapEntry& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  switch (this_.key_case()) {
    case kStringKey: {
      const ::std::string& _s = this_._internal_string_key();
      ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
          _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.InboundMapEntry.string_key");
      target = stream->WriteStringMaybeAliased(1, _s, target);
      break;
    }
    case kIntKey: {
      target =
          ::google::protobuf::internal::WireFormatLite::WriteInt64ToArrayWithField<2>(
              stream, this_._internal_int_key(), target);
      break;
    }
    case kBoolKey: {
      target = stream->EnsureSpace(target);
      target = ::_pbi::WireFormatLite::WriteBoolToArray(
          3, this_._internal_bool_key(), target);
      break;
    }
    case kEnumKey: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          5, *this_._impl_.key_.enum_key_, this_._impl_.key_.enum_key_->GetCachedSize(), target,
          stream);
      break;
    }
    default:
      break;
  }
  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000001u) != 0) {
    target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
        6, *this_._impl_.value_, this_._impl_.value_->GetCachedSize(), target,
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
::size_t InboundMapEntry::ByteSizeLong(const MessageLite& base) {
  const InboundMapEntry& this_ = static_cast<const InboundMapEntry&>(base);
#else
::size_t InboundMapEntry::ByteSizeLong() const {
  const InboundMapEntry& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

   {
    cached_has_bits = this_._impl_._has_bits_[0];
    if ((cached_has_bits & 0x00000001u) != 0) {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.value_);
    }
  }
  switch (this_.key_case()) {
    case kStringKey: {
      total_size += 1 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                      this_._internal_string_key());
      break;
    }
    case kIntKey: {
      total_size += ::_pbi::WireFormatLite::Int64SizePlusOne(
          this_._internal_int_key());
      break;
    }
    case kBoolKey: {
      total_size += 2;
      break;
    }
    case kEnumKey: {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.key_.enum_key_);
      break;
    }
    case KEY_NOT_SET: {
      break;
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void InboundMapEntry::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<InboundMapEntry*>(&to_msg);
  auto& from = static_cast<const InboundMapEntry&>(from_msg);
  ::google::protobuf::Arena* arena = _this->GetArena();
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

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
  if (const uint32_t oneof_from_case = from._impl_._oneof_case_[0]) {
    const uint32_t oneof_to_case = _this->_impl_._oneof_case_[0];
    const bool oneof_needs_init = oneof_to_case != oneof_from_case;
    if (oneof_needs_init) {
      if (oneof_to_case != 0) {
        _this->clear_key();
      }
      _this->_impl_._oneof_case_[0] = oneof_from_case;
    }

    switch (oneof_from_case) {
      case kStringKey: {
        if (oneof_needs_init) {
          _this->_impl_.key_.string_key_.InitDefault();
        }
        _this->_impl_.key_.string_key_.Set(from._internal_string_key(), arena);
        break;
      }
      case kIntKey: {
        _this->_impl_.key_.int_key_ = from._impl_.key_.int_key_;
        break;
      }
      case kBoolKey: {
        _this->_impl_.key_.bool_key_ = from._impl_.key_.bool_key_;
        break;
      }
      case kEnumKey: {
        if (oneof_needs_init) {
          _this->_impl_.key_.enum_key_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.key_.enum_key_);
        } else {
          _this->_impl_.key_.enum_key_->MergeFrom(*from._impl_.key_.enum_key_);
        }
        break;
      }
      case KEY_NOT_SET:
        break;
    }
  }
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void InboundMapEntry::CopyFrom(const InboundMapEntry& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void InboundMapEntry::InternalSwap(InboundMapEntry* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_._has_bits_[0], other->_impl_._has_bits_[0]);
  swap(_impl_.value_, other->_impl_.value_);
  swap(_impl_.key_, other->_impl_.key_);
  swap(_impl_._oneof_case_[0], other->_impl_._oneof_case_[0]);
}

class InboundClassValue::_Internal {
 public:
};

InboundClassValue::InboundClassValue(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, InboundClassValue_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE InboundClassValue::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::InboundClassValue& from_msg)
      : fields_{visibility, arena, from.fields_},
        _cached_size_{0} {}

InboundClassValue::InboundClassValue(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const InboundClassValue& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, InboundClassValue_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  InboundClassValue* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);

}
PROTOBUF_NDEBUG_INLINE InboundClassValue::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : fields_{visibility, arena},
        _cached_size_{0} {}

inline void InboundClassValue::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
}
InboundClassValue::~InboundClassValue() {
  SharedDtor(*this);
}
inline void InboundClassValue::SharedDtor(MessageLite& self) {
  InboundClassValue& this_ = static_cast<InboundClassValue&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  this_._impl_.~Impl_();
}

inline void* PROTOBUF_NONNULL InboundClassValue::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) InboundClassValue(arena);
}
constexpr auto InboundClassValue::InternalNewImpl_() {
  constexpr auto arena_bits = ::google::protobuf::internal::EncodePlacementArenaOffsets({
      PROTOBUF_FIELD_OFFSET(InboundClassValue, _impl_.fields_) +
          decltype(InboundClassValue::_impl_.fields_)::
              InternalGetArenaOffset(
                  ::google::protobuf::MessageLite::internal_visibility()),
  });
  if (arena_bits.has_value()) {
    return ::google::protobuf::internal::MessageCreator::ZeroInit(
        sizeof(InboundClassValue), alignof(InboundClassValue), *arena_bits);
  } else {
    return ::google::protobuf::internal::MessageCreator(&InboundClassValue::PlacementNew_,
                                 sizeof(InboundClassValue),
                                 alignof(InboundClassValue));
  }
}
constexpr auto InboundClassValue::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<38>{
      {
          &_InboundClassValue_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &InboundClassValue::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<InboundClassValue>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &InboundClassValue::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<InboundClassValue>(), &InboundClassValue::ByteSizeLong,
              &InboundClassValue::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(InboundClassValue, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.InboundClassValue",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<38> InboundClassValue_class_data_ =
    InboundClassValue::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
InboundClassValue::GetClassData() const {
  return InboundClassValue_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<0, 1, 1, 0, 2>
InboundClassValue::_table_ = {
  {
    0,
    0,
    2, 0,
    offsetof(decltype(_table_), field_lookup_table),
    4294967293,
    offsetof(decltype(_table_), field_entries),
    1,
    1,
    offsetof(decltype(_table_), aux_entries),
    InboundClassValue_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::InboundClassValue>(),
    #endif
  }, {{
    {::_pbi::TcParser::FastMtR1,
     {18, 63, 0, PROTOBUF_FIELD_OFFSET(InboundClassValue, _impl_.fields_)}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(InboundClassValue, _impl_.fields_), 0, 0,
    (0 | ::_fl::kFcRepeated | ::_fl::kMessage | ::_fl::kTvTable)},
  }},
  {{
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::InboundMapEntry>()},
  }},
  {{
  }},
};
PROTOBUF_NOINLINE void InboundClassValue::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _impl_.fields_.Clear();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL InboundClassValue::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const InboundClassValue& this_ = static_cast<const InboundClassValue&>(base);
#else
::uint8_t* PROTOBUF_NONNULL InboundClassValue::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const InboundClassValue& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  for (unsigned i = 0, n = static_cast<unsigned>(
                           this_._internal_fields_size());
       i < n; i++) {
    const auto& repfield = this_._internal_fields().Get(i);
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
::size_t InboundClassValue::ByteSizeLong(const MessageLite& base) {
  const InboundClassValue& this_ = static_cast<const InboundClassValue&>(base);
#else
::size_t InboundClassValue::ByteSizeLong() const {
  const InboundClassValue& this_ = *this;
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
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void InboundClassValue::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<InboundClassValue*>(&to_msg);
  auto& from = static_cast<const InboundClassValue&>(from_msg);
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _this->_internal_mutable_fields()->MergeFrom(
      from._internal_fields());
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void InboundClassValue::CopyFrom(const InboundClassValue& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void InboundClassValue::InternalSwap(InboundClassValue* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  _impl_.fields_.InternalSwap(&other->_impl_.fields_);
}

class InboundEnumValue::_Internal {
 public:
  using HasBits =
      decltype(::std::declval<InboundEnumValue>()._impl_._has_bits_);
  static constexpr ::int32_t kHasBitsOffset =
      8 * PROTOBUF_FIELD_OFFSET(InboundEnumValue, _impl_._has_bits_);
};

InboundEnumValue::InboundEnumValue(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, InboundEnumValue_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE InboundEnumValue::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::InboundEnumValue& from_msg)
      : _has_bits_{from._has_bits_},
        _cached_size_{0},
        name_(arena, from.name_),
        value_(arena, from.value_) {}

InboundEnumValue::InboundEnumValue(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const InboundEnumValue& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, InboundEnumValue_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  InboundEnumValue* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);

}
PROTOBUF_NDEBUG_INLINE InboundEnumValue::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : _cached_size_{0},
        name_(arena),
        value_(arena) {}

inline void InboundEnumValue::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
}
InboundEnumValue::~InboundEnumValue() {
  SharedDtor(*this);
}
inline void InboundEnumValue::SharedDtor(MessageLite& self) {
  InboundEnumValue& this_ = static_cast<InboundEnumValue&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  this_._impl_.name_.Destroy();
  this_._impl_.value_.Destroy();
  this_._impl_.~Impl_();
}

inline void* PROTOBUF_NONNULL InboundEnumValue::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) InboundEnumValue(arena);
}
constexpr auto InboundEnumValue::InternalNewImpl_() {
  return ::google::protobuf::internal::MessageCreator::CopyInit(sizeof(InboundEnumValue),
                                            alignof(InboundEnumValue));
}
constexpr auto InboundEnumValue::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<37>{
      {
          &_InboundEnumValue_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &InboundEnumValue::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<InboundEnumValue>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &InboundEnumValue::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<InboundEnumValue>(), &InboundEnumValue::ByteSizeLong,
              &InboundEnumValue::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(InboundEnumValue, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.InboundEnumValue",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<37> InboundEnumValue_class_data_ =
    InboundEnumValue::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
InboundEnumValue::GetClassData() const {
  return InboundEnumValue_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<1, 2, 0, 54, 2>
InboundEnumValue::_table_ = {
  {
    PROTOBUF_FIELD_OFFSET(InboundEnumValue, _impl_._has_bits_),
    0,
    2, 8,
    offsetof(decltype(_table_), field_lookup_table),
    4294967292,
    offsetof(decltype(_table_), field_entries),
    2,
    0,
    offsetof(decltype(_table_), field_names),
    InboundEnumValue_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::InboundEnumValue>(),
    #endif
  }, {{
    {::_pbi::TcParser::FastUS1,
     {18, 1, 0, PROTOBUF_FIELD_OFFSET(InboundEnumValue, _impl_.value_)}},
    {::_pbi::TcParser::FastUS1,
     {10, 0, 0, PROTOBUF_FIELD_OFFSET(InboundEnumValue, _impl_.name_)}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(InboundEnumValue, _impl_.name_), _Internal::kHasBitsOffset + 0, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kUtf8String | ::_fl::kRepAString)},
    {PROTOBUF_FIELD_OFFSET(InboundEnumValue, _impl_.value_), _Internal::kHasBitsOffset + 1, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kUtf8String | ::_fl::kRepAString)},
  }},
  {{
    "\44\4\5\0\0\0\0\0"
    "baml_bridge.cffi.v1.InboundEnumValue"
    "name"
    "value"
  }},
};
PROTOBUF_NOINLINE void InboundEnumValue::Clear() {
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
  _impl_._has_bits_.Clear();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL InboundEnumValue::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const InboundEnumValue& this_ = static_cast<const InboundEnumValue&>(base);
#else
::uint8_t* PROTOBUF_NONNULL InboundEnumValue::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const InboundEnumValue& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  if ((this_._impl_._has_bits_[0] & 0x00000001u) != 0) {
    if (!this_._internal_name().empty()) {
      const ::std::string& _s = this_._internal_name();
      ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
          _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.InboundEnumValue.name");
      target = stream->WriteStringMaybeAliased(1, _s, target);
    }
  }

  if ((this_._impl_._has_bits_[0] & 0x00000002u) != 0) {
    if (!this_._internal_value().empty()) {
      const ::std::string& _s = this_._internal_value();
      ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
          _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.InboundEnumValue.value");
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
::size_t InboundEnumValue::ByteSizeLong(const MessageLite& base) {
  const InboundEnumValue& this_ = static_cast<const InboundEnumValue&>(base);
#else
::size_t InboundEnumValue::ByteSizeLong() const {
  const InboundEnumValue& this_ = *this;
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
      if (!this_._internal_value().empty()) {
        total_size += 1 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                        this_._internal_value());
      }
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void InboundEnumValue::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<InboundEnumValue*>(&to_msg);
  auto& from = static_cast<const InboundEnumValue&>(from_msg);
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
      if (!from._internal_value().empty()) {
        _this->_internal_set_value(from._internal_value());
      } else {
        if (_this->_impl_.value_.IsDefault()) {
          _this->_internal_set_value("");
        }
      }
    }
  }
  _this->_impl_._has_bits_[0] |= cached_has_bits;
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void InboundEnumValue::CopyFrom(const InboundEnumValue& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void InboundEnumValue::InternalSwap(InboundEnumValue* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  auto* arena = GetArena();
  ABSL_DCHECK_EQ(arena, other->GetArena());
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_._has_bits_[0], other->_impl_._has_bits_[0]);
  ::_pbi::ArenaStringPtr::InternalSwap(&_impl_.name_, &other->_impl_.name_, arena);
  ::_pbi::ArenaStringPtr::InternalSwap(&_impl_.value_, &other->_impl_.value_, arena);
}

class BamlTyArg::_Internal {
 public:
  using HasBits =
      decltype(::std::declval<BamlTyArg>()._impl_._has_bits_);
  static constexpr ::int32_t kHasBitsOffset =
      8 * PROTOBUF_FIELD_OFFSET(BamlTyArg, _impl_._has_bits_);
};

void BamlTyArg::clear_type_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.type_value_ != nullptr) _impl_.type_value_->Clear();
  _impl_._has_bits_[0] &= ~0x00000002u;
}
BamlTyArg::BamlTyArg(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyArg_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE BamlTyArg::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::BamlTyArg& from_msg)
      : _has_bits_{from._has_bits_},
        _cached_size_{0},
        type_var_(arena, from.type_var_) {}

BamlTyArg::BamlTyArg(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const BamlTyArg& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlTyArg_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  BamlTyArg* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);
  ::uint32_t cached_has_bits = _impl_._has_bits_[0];
  _impl_.type_value_ = ((cached_has_bits & 0x00000002u) != 0)
                ? ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.type_value_)
                : nullptr;

}
PROTOBUF_NDEBUG_INLINE BamlTyArg::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : _cached_size_{0},
        type_var_(arena) {}

inline void BamlTyArg::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
  _impl_.type_value_ = {};
}
BamlTyArg::~BamlTyArg() {
  SharedDtor(*this);
}
inline void BamlTyArg::SharedDtor(MessageLite& self) {
  BamlTyArg& this_ = static_cast<BamlTyArg&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  this_._impl_.type_var_.Destroy();
  delete this_._impl_.type_value_;
  this_._impl_.~Impl_();
}

inline void* PROTOBUF_NONNULL BamlTyArg::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlTyArg(arena);
}
constexpr auto BamlTyArg::InternalNewImpl_() {
  return ::google::protobuf::internal::MessageCreator::CopyInit(sizeof(BamlTyArg),
                                            alignof(BamlTyArg));
}
constexpr auto BamlTyArg::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<30>{
      {
          &_BamlTyArg_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlTyArg::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlTyArg>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlTyArg::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlTyArg>(), &BamlTyArg::ByteSizeLong,
              &BamlTyArg::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlTyArg, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlTyArg",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<30> BamlTyArg_class_data_ =
    BamlTyArg::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlTyArg::GetClassData() const {
  return BamlTyArg_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<1, 2, 1, 46, 2>
BamlTyArg::_table_ = {
  {
    PROTOBUF_FIELD_OFFSET(BamlTyArg, _impl_._has_bits_),
    0,
    2, 8,
    offsetof(decltype(_table_), field_lookup_table),
    4294967292,
    offsetof(decltype(_table_), field_entries),
    2,
    1,
    offsetof(decltype(_table_), aux_entries),
    BamlTyArg_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyArg>(),
    #endif
  }, {{
    {::_pbi::TcParser::FastMtS1,
     {18, 1, 0, PROTOBUF_FIELD_OFFSET(BamlTyArg, _impl_.type_value_)}},
    {::_pbi::TcParser::FastUS1,
     {10, 0, 0, PROTOBUF_FIELD_OFFSET(BamlTyArg, _impl_.type_var_)}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(BamlTyArg, _impl_.type_var_), _Internal::kHasBitsOffset + 0, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kUtf8String | ::_fl::kRepAString)},
    {PROTOBUF_FIELD_OFFSET(BamlTyArg, _impl_.type_value_), _Internal::kHasBitsOffset + 1, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kMessage | ::_fl::kTvTable)},
  }},
  {{
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTy>()},
  }},
  {{
    "\35\10\0\0\0\0\0\0"
    "baml_bridge.cffi.v1.BamlTyArg"
    "type_var"
  }},
};
PROTOBUF_NOINLINE void BamlTyArg::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = _impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000003u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      _impl_.type_var_.ClearNonDefaultToEmpty();
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      ABSL_DCHECK(_impl_.type_value_ != nullptr);
      _impl_.type_value_->Clear();
    }
  }
  _impl_._has_bits_.Clear();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlTyArg::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlTyArg& this_ = static_cast<const BamlTyArg&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlTyArg::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlTyArg& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  if ((this_._impl_._has_bits_[0] & 0x00000001u) != 0) {
    if (!this_._internal_type_var().empty()) {
      const ::std::string& _s = this_._internal_type_var();
      ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
          _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.BamlTyArg.type_var");
      target = stream->WriteStringMaybeAliased(1, _s, target);
    }
  }

  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000002u) != 0) {
    target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
        2, *this_._impl_.type_value_, this_._impl_.type_value_->GetCachedSize(), target,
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
::size_t BamlTyArg::ByteSizeLong(const MessageLite& base) {
  const BamlTyArg& this_ = static_cast<const BamlTyArg&>(base);
#else
::size_t BamlTyArg::ByteSizeLong() const {
  const BamlTyArg& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  ::_pbi::Prefetch5LinesFrom7Lines(&this_);
  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000003u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      if (!this_._internal_type_var().empty()) {
        total_size += 1 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                        this_._internal_type_var());
      }
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.type_value_);
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void BamlTyArg::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlTyArg*>(&to_msg);
  auto& from = static_cast<const BamlTyArg&>(from_msg);
  ::google::protobuf::Arena* arena = _this->GetArena();
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = from._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000003u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      if (!from._internal_type_var().empty()) {
        _this->_internal_set_type_var(from._internal_type_var());
      } else {
        if (_this->_impl_.type_var_.IsDefault()) {
          _this->_internal_set_type_var("");
        }
      }
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      ABSL_DCHECK(from._impl_.type_value_ != nullptr);
      if (_this->_impl_.type_value_ == nullptr) {
        _this->_impl_.type_value_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.type_value_);
      } else {
        _this->_impl_.type_value_->MergeFrom(*from._impl_.type_value_);
      }
    }
  }
  _this->_impl_._has_bits_[0] |= cached_has_bits;
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlTyArg::CopyFrom(const BamlTyArg& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlTyArg::InternalSwap(BamlTyArg* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  auto* arena = GetArena();
  ABSL_DCHECK_EQ(arena, other->GetArena());
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_._has_bits_[0], other->_impl_._has_bits_[0]);
  ::_pbi::ArenaStringPtr::InternalSwap(&_impl_.type_var_, &other->_impl_.type_var_, arena);
  swap(_impl_.type_value_, other->_impl_.type_value_);
}

class CallFunctionArgs::_Internal {
 public:
  using HasBits =
      decltype(::std::declval<CallFunctionArgs>()._impl_._has_bits_);
  static constexpr ::int32_t kHasBitsOffset =
      8 * PROTOBUF_FIELD_OFFSET(CallFunctionArgs, _impl_._has_bits_);
  static constexpr ::int32_t kOneofCaseOffset =
      PROTOBUF_FIELD_OFFSET(::baml_bridge::cffi::v1::CallFunctionArgs, _impl_._oneof_case_);
};

CallFunctionArgs::CallFunctionArgs(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, CallFunctionArgs_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE CallFunctionArgs::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::CallFunctionArgs& from_msg)
      : _has_bits_{from._has_bits_},
        _cached_size_{0},
        kwargs_{visibility, arena, from.kwargs_},
        type_args_{visibility, arena, from.type_args_},
        call_target_{},
        _oneof_case_{from._oneof_case_[0]} {}

CallFunctionArgs::CallFunctionArgs(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const CallFunctionArgs& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, CallFunctionArgs_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  CallFunctionArgs* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);
  ::uint32_t cached_has_bits = _impl_._has_bits_[0];
  _impl_.invocation_ = ((cached_has_bits & 0x00000001u) != 0)
                ? ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.invocation_)
                : nullptr;
  _impl_.call_id_ = from._impl_.call_id_;
  switch (call_target_case()) {
    case CALL_TARGET_NOT_SET:
      break;
      case kFunctionName:
        new (&_impl_.call_target_.function_name_) decltype(_impl_.call_target_.function_name_){arena, from._impl_.call_target_.function_name_};
        break;
      case kFunctionHandle:
        _impl_.call_target_.function_handle_ = from._impl_.call_target_.function_handle_;
        break;
  }

}
PROTOBUF_NDEBUG_INLINE CallFunctionArgs::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : _cached_size_{0},
        kwargs_{visibility, arena},
        type_args_{visibility, arena},
        call_target_{},
        _oneof_case_{} {}

inline void CallFunctionArgs::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
  ::memset(reinterpret_cast<char *>(&_impl_) +
               offsetof(Impl_, invocation_),
           0,
           offsetof(Impl_, call_id_) -
               offsetof(Impl_, invocation_) +
               sizeof(Impl_::call_id_));
}
CallFunctionArgs::~CallFunctionArgs() {
  SharedDtor(*this);
}
inline void CallFunctionArgs::SharedDtor(MessageLite& self) {
  CallFunctionArgs& this_ = static_cast<CallFunctionArgs&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  delete this_._impl_.invocation_;
  if (this_.has_call_target()) {
    this_.clear_call_target();
  }
  this_._impl_.~Impl_();
}

void CallFunctionArgs::clear_call_target() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  switch (call_target_case()) {
    case kFunctionName: {
      _impl_.call_target_.function_name_.Destroy();
      break;
    }
    case kFunctionHandle: {
      break;
    }
    case CALL_TARGET_NOT_SET: {
      break;
    }
  }
  _impl_._oneof_case_[0] = CALL_TARGET_NOT_SET;
}


inline void* PROTOBUF_NONNULL CallFunctionArgs::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) CallFunctionArgs(arena);
}
constexpr auto CallFunctionArgs::InternalNewImpl_() {
  constexpr auto arena_bits = ::google::protobuf::internal::EncodePlacementArenaOffsets({
      PROTOBUF_FIELD_OFFSET(CallFunctionArgs, _impl_.kwargs_) +
          decltype(CallFunctionArgs::_impl_.kwargs_)::
              InternalGetArenaOffset(
                  ::google::protobuf::MessageLite::internal_visibility()),
      PROTOBUF_FIELD_OFFSET(CallFunctionArgs, _impl_.type_args_) +
          decltype(CallFunctionArgs::_impl_.type_args_)::
              InternalGetArenaOffset(
                  ::google::protobuf::MessageLite::internal_visibility()),
  });
  if (arena_bits.has_value()) {
    return ::google::protobuf::internal::MessageCreator::ZeroInit(
        sizeof(CallFunctionArgs), alignof(CallFunctionArgs), *arena_bits);
  } else {
    return ::google::protobuf::internal::MessageCreator(&CallFunctionArgs::PlacementNew_,
                                 sizeof(CallFunctionArgs),
                                 alignof(CallFunctionArgs));
  }
}
constexpr auto CallFunctionArgs::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<37>{
      {
          &_CallFunctionArgs_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &CallFunctionArgs::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<CallFunctionArgs>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &CallFunctionArgs::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<CallFunctionArgs>(), &CallFunctionArgs::ByteSizeLong,
              &CallFunctionArgs::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(CallFunctionArgs, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.CallFunctionArgs",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<37> CallFunctionArgs_class_data_ =
    CallFunctionArgs::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
CallFunctionArgs::GetClassData() const {
  return CallFunctionArgs_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<3, 6, 3, 58, 2>
CallFunctionArgs::_table_ = {
  {
    PROTOBUF_FIELD_OFFSET(CallFunctionArgs, _impl_._has_bits_),
    0,
    6, 56,
    offsetof(decltype(_table_), field_lookup_table),
    4294967232,
    offsetof(decltype(_table_), field_entries),
    6,
    3,
    offsetof(decltype(_table_), aux_entries),
    CallFunctionArgs_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::CallFunctionArgs>(),
    #endif
  }, {{
    {::_pbi::TcParser::MiniParse, {}},
    {::_pbi::TcParser::FastMtR1,
     {10, 63, 0, PROTOBUF_FIELD_OFFSET(CallFunctionArgs, _impl_.kwargs_)}},
    {::_pbi::TcParser::FastV64S1,
     {16, 1, 0, PROTOBUF_FIELD_OFFSET(CallFunctionArgs, _impl_.call_id_)}},
    {::_pbi::TcParser::FastMtR1,
     {26, 63, 1, PROTOBUF_FIELD_OFFSET(CallFunctionArgs, _impl_.type_args_)}},
    {::_pbi::TcParser::MiniParse, {}},
    {::_pbi::TcParser::MiniParse, {}},
    {::_pbi::TcParser::FastMtS1,
     {50, 0, 2, PROTOBUF_FIELD_OFFSET(CallFunctionArgs, _impl_.invocation_)}},
    {::_pbi::TcParser::MiniParse, {}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(CallFunctionArgs, _impl_.kwargs_), -1, 0,
    (0 | ::_fl::kFcRepeated | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(CallFunctionArgs, _impl_.call_id_), _Internal::kHasBitsOffset + 1, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kUInt64)},
    {PROTOBUF_FIELD_OFFSET(CallFunctionArgs, _impl_.type_args_), -1, 1,
    (0 | ::_fl::kFcRepeated | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(CallFunctionArgs, _impl_.call_target_.function_name_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kUtf8String | ::_fl::kRepAString)},
    {PROTOBUF_FIELD_OFFSET(CallFunctionArgs, _impl_.call_target_.function_handle_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kUInt64)},
    {PROTOBUF_FIELD_OFFSET(CallFunctionArgs, _impl_.invocation_), _Internal::kHasBitsOffset + 0, 2,
    (0 | ::_fl::kFcOptional | ::_fl::kMessage | ::_fl::kTvTable)},
  }},
  {{
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::InboundMapEntry>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlTyArg>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::InvocationOptions>()},
  }},
  {{
    "\44\0\0\0\15\0\0\0"
    "baml_bridge.cffi.v1.CallFunctionArgs"
    "function_name"
  }},
};
PROTOBUF_NOINLINE void CallFunctionArgs::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _impl_.kwargs_.Clear();
  _impl_.type_args_.Clear();
  cached_has_bits = _impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000001u) != 0) {
    ABSL_DCHECK(_impl_.invocation_ != nullptr);
    _impl_.invocation_->Clear();
  }
  _impl_.call_id_ = ::uint64_t{0u};
  clear_call_target();
  _impl_._has_bits_.Clear();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL CallFunctionArgs::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const CallFunctionArgs& this_ = static_cast<const CallFunctionArgs&>(base);
#else
::uint8_t* PROTOBUF_NONNULL CallFunctionArgs::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const CallFunctionArgs& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  for (unsigned i = 0, n = static_cast<unsigned>(
                           this_._internal_kwargs_size());
       i < n; i++) {
    const auto& repfield = this_._internal_kwargs().Get(i);
    target =
        ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
            1, repfield, repfield.GetCachedSize(),
            target, stream);
  }

  if ((this_._impl_._has_bits_[0] & 0x00000002u) != 0) {
    if (this_._internal_call_id() != 0) {
      target = stream->EnsureSpace(target);
      target = ::_pbi::WireFormatLite::WriteUInt64ToArray(
          2, this_._internal_call_id(), target);
    }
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

  switch (this_.call_target_case()) {
    case kFunctionName: {
      const ::std::string& _s = this_._internal_function_name();
      ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
          _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.CallFunctionArgs.function_name");
      target = stream->WriteStringMaybeAliased(4, _s, target);
      break;
    }
    case kFunctionHandle: {
      target = stream->EnsureSpace(target);
      target = ::_pbi::WireFormatLite::WriteUInt64ToArray(
          5, this_._internal_function_handle(), target);
      break;
    }
    default:
      break;
  }
  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000001u) != 0) {
    target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
        6, *this_._impl_.invocation_, this_._impl_.invocation_->GetCachedSize(), target,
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
::size_t CallFunctionArgs::ByteSizeLong(const MessageLite& base) {
  const CallFunctionArgs& this_ = static_cast<const CallFunctionArgs&>(base);
#else
::size_t CallFunctionArgs::ByteSizeLong() const {
  const CallFunctionArgs& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  ::_pbi::Prefetch5LinesFrom7Lines(&this_);
   {
    {
      total_size += 1UL * this_._internal_kwargs_size();
      for (const auto& msg : this_._internal_kwargs()) {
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
  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000003u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.invocation_);
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      if (this_._internal_call_id() != 0) {
        total_size += ::_pbi::WireFormatLite::UInt64SizePlusOne(
            this_._internal_call_id());
      }
    }
  }
  switch (this_.call_target_case()) {
    case kFunctionName: {
      total_size += 1 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                      this_._internal_function_name());
      break;
    }
    case kFunctionHandle: {
      total_size += ::_pbi::WireFormatLite::UInt64SizePlusOne(
          this_._internal_function_handle());
      break;
    }
    case CALL_TARGET_NOT_SET: {
      break;
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void CallFunctionArgs::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<CallFunctionArgs*>(&to_msg);
  auto& from = static_cast<const CallFunctionArgs&>(from_msg);
  ::google::protobuf::Arena* arena = _this->GetArena();
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _this->_internal_mutable_kwargs()->MergeFrom(
      from._internal_kwargs());
  _this->_internal_mutable_type_args()->MergeFrom(
      from._internal_type_args());
  cached_has_bits = from._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000003u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      ABSL_DCHECK(from._impl_.invocation_ != nullptr);
      if (_this->_impl_.invocation_ == nullptr) {
        _this->_impl_.invocation_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.invocation_);
      } else {
        _this->_impl_.invocation_->MergeFrom(*from._impl_.invocation_);
      }
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      if (from._internal_call_id() != 0) {
        _this->_impl_.call_id_ = from._impl_.call_id_;
      }
    }
  }
  _this->_impl_._has_bits_[0] |= cached_has_bits;
  if (const uint32_t oneof_from_case = from._impl_._oneof_case_[0]) {
    const uint32_t oneof_to_case = _this->_impl_._oneof_case_[0];
    const bool oneof_needs_init = oneof_to_case != oneof_from_case;
    if (oneof_needs_init) {
      if (oneof_to_case != 0) {
        _this->clear_call_target();
      }
      _this->_impl_._oneof_case_[0] = oneof_from_case;
    }

    switch (oneof_from_case) {
      case kFunctionName: {
        if (oneof_needs_init) {
          _this->_impl_.call_target_.function_name_.InitDefault();
        }
        _this->_impl_.call_target_.function_name_.Set(from._internal_function_name(), arena);
        break;
      }
      case kFunctionHandle: {
        _this->_impl_.call_target_.function_handle_ = from._impl_.call_target_.function_handle_;
        break;
      }
      case CALL_TARGET_NOT_SET:
        break;
    }
  }
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void CallFunctionArgs::CopyFrom(const CallFunctionArgs& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void CallFunctionArgs::InternalSwap(CallFunctionArgs* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_._has_bits_[0], other->_impl_._has_bits_[0]);
  _impl_.kwargs_.InternalSwap(&other->_impl_.kwargs_);
  _impl_.type_args_.InternalSwap(&other->_impl_.type_args_);
  ::google::protobuf::internal::memswap<
      PROTOBUF_FIELD_OFFSET(CallFunctionArgs, _impl_.call_id_)
      + sizeof(CallFunctionArgs::_impl_.call_id_)
      - PROTOBUF_FIELD_OFFSET(CallFunctionArgs, _impl_.invocation_)>(
          reinterpret_cast<char*>(&_impl_.invocation_),
          reinterpret_cast<char*>(&other->_impl_.invocation_));
  swap(_impl_.call_target_, other->_impl_.call_target_);
  swap(_impl_._oneof_case_[0], other->_impl_._oneof_case_[0]);
}

class InvocationOptions::_Internal {
 public:
  using HasBits =
      decltype(::std::declval<InvocationOptions>()._impl_._has_bits_);
  static constexpr ::int32_t kHasBitsOffset =
      8 * PROTOBUF_FIELD_OFFSET(InvocationOptions, _impl_._has_bits_);
};

InvocationOptions::InvocationOptions(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, InvocationOptions_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE InvocationOptions::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::InvocationOptions& from_msg)
      : _has_bits_{from._has_bits_},
        _cached_size_{0} {}

InvocationOptions::InvocationOptions(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const InvocationOptions& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, InvocationOptions_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  InvocationOptions* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);
  ::uint32_t cached_has_bits = _impl_._has_bits_[0];
  _impl_.trace_ = ((cached_has_bits & 0x00000001u) != 0)
                ? ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.trace_)
                : nullptr;
  _impl_.cancel_ = ((cached_has_bits & 0x00000002u) != 0)
                ? ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.cancel_)
                : nullptr;
  ::memcpy(reinterpret_cast<char *>(&_impl_) +
               offsetof(Impl_, deadline_ns_),
           reinterpret_cast<const char *>(&from._impl_) +
               offsetof(Impl_, deadline_ns_),
           offsetof(Impl_, host_environment_) -
               offsetof(Impl_, deadline_ns_) +
               sizeof(Impl_::host_environment_));

}
PROTOBUF_NDEBUG_INLINE InvocationOptions::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : _cached_size_{0} {}

inline void InvocationOptions::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
  ::memset(reinterpret_cast<char *>(&_impl_) +
               offsetof(Impl_, trace_),
           0,
           offsetof(Impl_, host_environment_) -
               offsetof(Impl_, trace_) +
               sizeof(Impl_::host_environment_));
}
InvocationOptions::~InvocationOptions() {
  SharedDtor(*this);
}
inline void InvocationOptions::SharedDtor(MessageLite& self) {
  InvocationOptions& this_ = static_cast<InvocationOptions&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  delete this_._impl_.trace_;
  delete this_._impl_.cancel_;
  this_._impl_.~Impl_();
}

inline void* PROTOBUF_NONNULL InvocationOptions::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) InvocationOptions(arena);
}
constexpr auto InvocationOptions::InternalNewImpl_() {
  return ::google::protobuf::internal::MessageCreator::ZeroInit(sizeof(InvocationOptions),
                                            alignof(InvocationOptions));
}
constexpr auto InvocationOptions::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<38>{
      {
          &_InvocationOptions_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &InvocationOptions::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<InvocationOptions>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &InvocationOptions::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<InvocationOptions>(), &InvocationOptions::ByteSizeLong,
              &InvocationOptions::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(InvocationOptions, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.InvocationOptions",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<38> InvocationOptions_class_data_ =
    InvocationOptions::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
InvocationOptions::GetClassData() const {
  return InvocationOptions_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<3, 5, 2, 0, 2>
InvocationOptions::_table_ = {
  {
    PROTOBUF_FIELD_OFFSET(InvocationOptions, _impl_._has_bits_),
    0,
    5, 56,
    offsetof(decltype(_table_), field_lookup_table),
    4294967264,
    offsetof(decltype(_table_), field_entries),
    5,
    2,
    offsetof(decltype(_table_), aux_entries),
    InvocationOptions_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::InvocationOptions>(),
    #endif
  }, {{
    {::_pbi::TcParser::MiniParse, {}},
    {::_pbi::TcParser::FastMtS1,
     {10, 0, 0, PROTOBUF_FIELD_OFFSET(InvocationOptions, _impl_.trace_)}},
    {::_pbi::TcParser::FastMtS1,
     {18, 1, 1, PROTOBUF_FIELD_OFFSET(InvocationOptions, _impl_.cancel_)}},
    {::_pbi::TcParser::FastV64S1,
     {24, 2, 0, PROTOBUF_FIELD_OFFSET(InvocationOptions, _impl_.deadline_ns_)}},
    {::_pbi::TcParser::FastV64S1,
     {32, 3, 0, PROTOBUF_FIELD_OFFSET(InvocationOptions, _impl_.inherited_state_)}},
    {::_pbi::TcParser::FastV64S1,
     {40, 4, 0, PROTOBUF_FIELD_OFFSET(InvocationOptions, _impl_.host_environment_)}},
    {::_pbi::TcParser::MiniParse, {}},
    {::_pbi::TcParser::MiniParse, {}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(InvocationOptions, _impl_.trace_), _Internal::kHasBitsOffset + 0, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(InvocationOptions, _impl_.cancel_), _Internal::kHasBitsOffset + 1, 1,
    (0 | ::_fl::kFcOptional | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(InvocationOptions, _impl_.deadline_ns_), _Internal::kHasBitsOffset + 2, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kUInt64)},
    {PROTOBUF_FIELD_OFFSET(InvocationOptions, _impl_.inherited_state_), _Internal::kHasBitsOffset + 3, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kUInt64)},
    {PROTOBUF_FIELD_OFFSET(InvocationOptions, _impl_.host_environment_), _Internal::kHasBitsOffset + 4, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kUInt64)},
  }},
  {{
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::TraceSelection>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::InboundValue>()},
  }},
  {{
  }},
};
PROTOBUF_NOINLINE void InvocationOptions::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = _impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000003u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      ABSL_DCHECK(_impl_.trace_ != nullptr);
      _impl_.trace_->Clear();
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      ABSL_DCHECK(_impl_.cancel_ != nullptr);
      _impl_.cancel_->Clear();
    }
  }
  if ((cached_has_bits & 0x0000001cu) != 0) {
    ::memset(&_impl_.deadline_ns_, 0, static_cast<::size_t>(
        reinterpret_cast<char*>(&_impl_.host_environment_) -
        reinterpret_cast<char*>(&_impl_.deadline_ns_)) + sizeof(_impl_.host_environment_));
  }
  _impl_._has_bits_.Clear();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL InvocationOptions::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const InvocationOptions& this_ = static_cast<const InvocationOptions&>(base);
#else
::uint8_t* PROTOBUF_NONNULL InvocationOptions::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const InvocationOptions& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000001u) != 0) {
    target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
        1, *this_._impl_.trace_, this_._impl_.trace_->GetCachedSize(), target,
        stream);
  }

  if ((cached_has_bits & 0x00000002u) != 0) {
    target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
        2, *this_._impl_.cancel_, this_._impl_.cancel_->GetCachedSize(), target,
        stream);
  }

  if ((cached_has_bits & 0x00000004u) != 0) {
    target = stream->EnsureSpace(target);
    target = ::_pbi::WireFormatLite::WriteUInt64ToArray(
        3, this_._internal_deadline_ns(), target);
  }

  if ((cached_has_bits & 0x00000008u) != 0) {
    if (this_._internal_inherited_state() != 0) {
      target = stream->EnsureSpace(target);
      target = ::_pbi::WireFormatLite::WriteUInt64ToArray(
          4, this_._internal_inherited_state(), target);
    }
  }

  if ((cached_has_bits & 0x00000010u) != 0) {
    if (this_._internal_host_environment() != 0) {
      target = stream->EnsureSpace(target);
      target = ::_pbi::WireFormatLite::WriteUInt64ToArray(
          5, this_._internal_host_environment(), target);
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
::size_t InvocationOptions::ByteSizeLong(const MessageLite& base) {
  const InvocationOptions& this_ = static_cast<const InvocationOptions&>(base);
#else
::size_t InvocationOptions::ByteSizeLong() const {
  const InvocationOptions& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  ::_pbi::Prefetch5LinesFrom7Lines(&this_);
  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x0000001fu) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.trace_);
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.cancel_);
    }
    if ((cached_has_bits & 0x00000004u) != 0) {
      total_size += ::_pbi::WireFormatLite::UInt64SizePlusOne(
          this_._internal_deadline_ns());
    }
    if ((cached_has_bits & 0x00000008u) != 0) {
      if (this_._internal_inherited_state() != 0) {
        total_size += ::_pbi::WireFormatLite::UInt64SizePlusOne(
            this_._internal_inherited_state());
      }
    }
    if ((cached_has_bits & 0x00000010u) != 0) {
      if (this_._internal_host_environment() != 0) {
        total_size += ::_pbi::WireFormatLite::UInt64SizePlusOne(
            this_._internal_host_environment());
      }
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void InvocationOptions::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<InvocationOptions*>(&to_msg);
  auto& from = static_cast<const InvocationOptions&>(from_msg);
  ::google::protobuf::Arena* arena = _this->GetArena();
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = from._impl_._has_bits_[0];
  if ((cached_has_bits & 0x0000001fu) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      ABSL_DCHECK(from._impl_.trace_ != nullptr);
      if (_this->_impl_.trace_ == nullptr) {
        _this->_impl_.trace_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.trace_);
      } else {
        _this->_impl_.trace_->MergeFrom(*from._impl_.trace_);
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
      _this->_impl_.deadline_ns_ = from._impl_.deadline_ns_;
    }
    if ((cached_has_bits & 0x00000008u) != 0) {
      if (from._internal_inherited_state() != 0) {
        _this->_impl_.inherited_state_ = from._impl_.inherited_state_;
      }
    }
    if ((cached_has_bits & 0x00000010u) != 0) {
      if (from._internal_host_environment() != 0) {
        _this->_impl_.host_environment_ = from._impl_.host_environment_;
      }
    }
  }
  _this->_impl_._has_bits_[0] |= cached_has_bits;
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void InvocationOptions::CopyFrom(const InvocationOptions& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void InvocationOptions::InternalSwap(InvocationOptions* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_._has_bits_[0], other->_impl_._has_bits_[0]);
  ::google::protobuf::internal::memswap<
      PROTOBUF_FIELD_OFFSET(InvocationOptions, _impl_.host_environment_)
      + sizeof(InvocationOptions::_impl_.host_environment_)
      - PROTOBUF_FIELD_OFFSET(InvocationOptions, _impl_.trace_)>(
          reinterpret_cast<char*>(&_impl_.trace_),
          reinterpret_cast<char*>(&other->_impl_.trace_));
}

class TraceSelection::_Internal {
 public:
  static constexpr ::int32_t kOneofCaseOffset =
      PROTOBUF_FIELD_OFFSET(::baml_bridge::cffi::v1::TraceSelection, _impl_._oneof_case_);
};

void TraceSelection::set_allocated_options(::baml_bridge::cffi::v1::TraceOptions* PROTOBUF_NULLABLE options) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_selection();
  if (options) {
    ::google::protobuf::Arena* submessage_arena = options->GetArena();
    if (message_arena != submessage_arena) {
      options = ::google::protobuf::internal::GetOwnedMessage(message_arena, options, submessage_arena);
    }
    set_has_options();
    _impl_.selection_.options_ = options;
  }
}
TraceSelection::TraceSelection(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, TraceSelection_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE TraceSelection::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::TraceSelection& from_msg)
      : selection_{},
        _cached_size_{0},
        _oneof_case_{from._oneof_case_[0]} {}

TraceSelection::TraceSelection(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const TraceSelection& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, TraceSelection_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  TraceSelection* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);
  switch (selection_case()) {
    case SELECTION_NOT_SET:
      break;
      case kOptions:
        _impl_.selection_.options_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.selection_.options_);
        break;
      case kReservation:
        _impl_.selection_.reservation_ = from._impl_.selection_.reservation_;
        break;
  }

}
PROTOBUF_NDEBUG_INLINE TraceSelection::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : selection_{},
        _cached_size_{0},
        _oneof_case_{} {}

inline void TraceSelection::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
}
TraceSelection::~TraceSelection() {
  SharedDtor(*this);
}
inline void TraceSelection::SharedDtor(MessageLite& self) {
  TraceSelection& this_ = static_cast<TraceSelection&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  if (this_.has_selection()) {
    this_.clear_selection();
  }
  this_._impl_.~Impl_();
}

void TraceSelection::clear_selection() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  switch (selection_case()) {
    case kOptions: {
      if (GetArena() == nullptr) {
        delete _impl_.selection_.options_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.selection_.options_ != nullptr) {
          _impl_.selection_.options_->Clear();
        }
      }
      break;
    }
    case kReservation: {
      break;
    }
    case SELECTION_NOT_SET: {
      break;
    }
  }
  _impl_._oneof_case_[0] = SELECTION_NOT_SET;
}


inline void* PROTOBUF_NONNULL TraceSelection::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) TraceSelection(arena);
}
constexpr auto TraceSelection::InternalNewImpl_() {
  return ::google::protobuf::internal::MessageCreator::ZeroInit(sizeof(TraceSelection),
                                            alignof(TraceSelection));
}
constexpr auto TraceSelection::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<35>{
      {
          &_TraceSelection_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &TraceSelection::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<TraceSelection>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &TraceSelection::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<TraceSelection>(), &TraceSelection::ByteSizeLong,
              &TraceSelection::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(TraceSelection, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.TraceSelection",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<35> TraceSelection_class_data_ =
    TraceSelection::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
TraceSelection::GetClassData() const {
  return TraceSelection_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<0, 2, 1, 0, 2>
TraceSelection::_table_ = {
  {
    0,
    0,
    2, 0,
    offsetof(decltype(_table_), field_lookup_table),
    4294967292,
    offsetof(decltype(_table_), field_entries),
    2,
    1,
    offsetof(decltype(_table_), aux_entries),
    TraceSelection_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::TraceSelection>(),
    #endif
  }, {{
    {::_pbi::TcParser::MiniParse, {}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(TraceSelection, _impl_.selection_.options_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(TraceSelection, _impl_.selection_.reservation_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kUInt64)},
  }},
  {{
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::TraceOptions>()},
  }},
  {{
  }},
};
PROTOBUF_NOINLINE void TraceSelection::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  clear_selection();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL TraceSelection::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const TraceSelection& this_ = static_cast<const TraceSelection&>(base);
#else
::uint8_t* PROTOBUF_NONNULL TraceSelection::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const TraceSelection& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  switch (this_.selection_case()) {
    case kOptions: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          1, *this_._impl_.selection_.options_, this_._impl_.selection_.options_->GetCachedSize(), target,
          stream);
      break;
    }
    case kReservation: {
      target = stream->EnsureSpace(target);
      target = ::_pbi::WireFormatLite::WriteUInt64ToArray(
          2, this_._internal_reservation(), target);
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
::size_t TraceSelection::ByteSizeLong(const MessageLite& base) {
  const TraceSelection& this_ = static_cast<const TraceSelection&>(base);
#else
::size_t TraceSelection::ByteSizeLong() const {
  const TraceSelection& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  switch (this_.selection_case()) {
    case kOptions: {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.selection_.options_);
      break;
    }
    case kReservation: {
      total_size += ::_pbi::WireFormatLite::UInt64SizePlusOne(
          this_._internal_reservation());
      break;
    }
    case SELECTION_NOT_SET: {
      break;
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void TraceSelection::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<TraceSelection*>(&to_msg);
  auto& from = static_cast<const TraceSelection&>(from_msg);
  ::google::protobuf::Arena* arena = _this->GetArena();
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  if (const uint32_t oneof_from_case = from._impl_._oneof_case_[0]) {
    const uint32_t oneof_to_case = _this->_impl_._oneof_case_[0];
    const bool oneof_needs_init = oneof_to_case != oneof_from_case;
    if (oneof_needs_init) {
      if (oneof_to_case != 0) {
        _this->clear_selection();
      }
      _this->_impl_._oneof_case_[0] = oneof_from_case;
    }

    switch (oneof_from_case) {
      case kOptions: {
        if (oneof_needs_init) {
          _this->_impl_.selection_.options_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.selection_.options_);
        } else {
          _this->_impl_.selection_.options_->MergeFrom(*from._impl_.selection_.options_);
        }
        break;
      }
      case kReservation: {
        _this->_impl_.selection_.reservation_ = from._impl_.selection_.reservation_;
        break;
      }
      case SELECTION_NOT_SET:
        break;
    }
  }
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void TraceSelection::CopyFrom(const TraceSelection& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void TraceSelection::InternalSwap(TraceSelection* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_.selection_, other->_impl_.selection_);
  swap(_impl_._oneof_case_[0], other->_impl_._oneof_case_[0]);
}

class TraceOptions::_Internal {
 public:
  using HasBits =
      decltype(::std::declval<TraceOptions>()._impl_._has_bits_);
  static constexpr ::int32_t kHasBitsOffset =
      8 * PROTOBUF_FIELD_OFFSET(TraceOptions, _impl_._has_bits_);
};

TraceOptions::TraceOptions(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, TraceOptions_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE TraceOptions::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::TraceOptions& from_msg)
      : _has_bits_{from._has_bits_},
        _cached_size_{0},
        metadata_{visibility, arena, from.metadata_},
        distinct_id_(arena, from.distinct_id_) {}

TraceOptions::TraceOptions(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const TraceOptions& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, TraceOptions_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  TraceOptions* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);
  ::memcpy(reinterpret_cast<char *>(&_impl_) +
               offsetof(Impl_, mode_),
           reinterpret_cast<const char *>(&from._impl_) +
               offsetof(Impl_, mode_),
           offsetof(Impl_, error_) -
               offsetof(Impl_, mode_) +
               sizeof(Impl_::error_));

}
PROTOBUF_NDEBUG_INLINE TraceOptions::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : _cached_size_{0},
        metadata_{visibility, arena},
        distinct_id_(arena) {}

inline void TraceOptions::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
  ::memset(reinterpret_cast<char *>(&_impl_) +
               offsetof(Impl_, mode_),
           0,
           offsetof(Impl_, error_) -
               offsetof(Impl_, mode_) +
               sizeof(Impl_::error_));
}
TraceOptions::~TraceOptions() {
  SharedDtor(*this);
}
inline void TraceOptions::SharedDtor(MessageLite& self) {
  TraceOptions& this_ = static_cast<TraceOptions&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  this_._impl_.distinct_id_.Destroy();
  this_._impl_.~Impl_();
}

inline void* PROTOBUF_NONNULL TraceOptions::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) TraceOptions(arena);
}
constexpr auto TraceOptions::InternalNewImpl_() {
  constexpr auto arena_bits = ::google::protobuf::internal::EncodePlacementArenaOffsets({
      PROTOBUF_FIELD_OFFSET(TraceOptions, _impl_.metadata_) +
          decltype(TraceOptions::_impl_.metadata_)::
              InternalGetArenaOffset(
                  ::google::protobuf::MessageLite::internal_visibility()),
  });
  if (arena_bits.has_value()) {
    return ::google::protobuf::internal::MessageCreator::CopyInit(
        sizeof(TraceOptions), alignof(TraceOptions), *arena_bits);
  } else {
    return ::google::protobuf::internal::MessageCreator(&TraceOptions::PlacementNew_,
                                 sizeof(TraceOptions),
                                 alignof(TraceOptions));
  }
}
constexpr auto TraceOptions::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<33>{
      {
          &_TraceOptions_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &TraceOptions::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<TraceOptions>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &TraceOptions::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<TraceOptions>(), &TraceOptions::ByteSizeLong,
              &TraceOptions::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(TraceOptions, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.TraceOptions",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<33> TraceOptions_class_data_ =
    TraceOptions::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
TraceOptions::GetClassData() const {
  return TraceOptions_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<3, 6, 2, 60, 2>
TraceOptions::_table_ = {
  {
    PROTOBUF_FIELD_OFFSET(TraceOptions, _impl_._has_bits_),
    0,
    6, 56,
    offsetof(decltype(_table_), field_lookup_table),
    4294967232,
    offsetof(decltype(_table_), field_entries),
    6,
    2,
    offsetof(decltype(_table_), aux_entries),
    TraceOptions_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::TraceOptions>(),
    #endif
  }, {{
    {::_pbi::TcParser::MiniParse, {}},
    {::_pbi::TcParser::FastV32S1,
     {8, 1, 0, PROTOBUF_FIELD_OFFSET(TraceOptions, _impl_.mode_)}},
    {::_pbi::TcParser::FastV8S1,
     {16, 2, 0, PROTOBUF_FIELD_OFFSET(TraceOptions, _impl_.inputs_)}},
    {::_pbi::TcParser::FastV8S1,
     {24, 3, 0, PROTOBUF_FIELD_OFFSET(TraceOptions, _impl_.output_)}},
    {::_pbi::TcParser::FastV8S1,
     {32, 4, 0, PROTOBUF_FIELD_OFFSET(TraceOptions, _impl_.error_)}},
    {::_pbi::TcParser::FastUS1,
     {42, 0, 0, PROTOBUF_FIELD_OFFSET(TraceOptions, _impl_.distinct_id_)}},
    {::_pbi::TcParser::MiniParse, {}},
    {::_pbi::TcParser::MiniParse, {}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(TraceOptions, _impl_.mode_), _Internal::kHasBitsOffset + 1, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kOpenEnum)},
    {PROTOBUF_FIELD_OFFSET(TraceOptions, _impl_.inputs_), _Internal::kHasBitsOffset + 2, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kBool)},
    {PROTOBUF_FIELD_OFFSET(TraceOptions, _impl_.output_), _Internal::kHasBitsOffset + 3, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kBool)},
    {PROTOBUF_FIELD_OFFSET(TraceOptions, _impl_.error_), _Internal::kHasBitsOffset + 4, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kBool)},
    {PROTOBUF_FIELD_OFFSET(TraceOptions, _impl_.distinct_id_), _Internal::kHasBitsOffset + 0, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kUtf8String | ::_fl::kRepAString)},
    {PROTOBUF_FIELD_OFFSET(TraceOptions, _impl_.metadata_), -1, 0,
    (0 | ::_fl::kFcRepeated | ::_fl::kMap)},
  }},
  {{
      {::_pbi::TcParser::GetMapAuxInfo(1, 0, 0,
                                       9, 11,
                                       1)},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::TraceMetadataValue>()},
  }},
  {{
    "\40\0\0\0\0\13\10\0"
    "baml_bridge.cffi.v1.TraceOptions"
    "distinct_id"
    "metadata"
  }},
};
PROTOBUF_NOINLINE void TraceOptions::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _impl_.metadata_.Clear();
  cached_has_bits = _impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000001u) != 0) {
    _impl_.distinct_id_.ClearNonDefaultToEmpty();
  }
  if ((cached_has_bits & 0x0000001eu) != 0) {
    ::memset(&_impl_.mode_, 0, static_cast<::size_t>(
        reinterpret_cast<char*>(&_impl_.error_) -
        reinterpret_cast<char*>(&_impl_.mode_)) + sizeof(_impl_.error_));
  }
  _impl_._has_bits_.Clear();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL TraceOptions::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const TraceOptions& this_ = static_cast<const TraceOptions&>(base);
#else
::uint8_t* PROTOBUF_NONNULL TraceOptions::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const TraceOptions& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000002u) != 0) {
    target = stream->EnsureSpace(target);
    target = ::_pbi::WireFormatLite::WriteEnumToArray(
        1, this_._internal_mode(), target);
  }

  if ((cached_has_bits & 0x00000004u) != 0) {
    target = stream->EnsureSpace(target);
    target = ::_pbi::WireFormatLite::WriteBoolToArray(
        2, this_._internal_inputs(), target);
  }

  if ((cached_has_bits & 0x00000008u) != 0) {
    target = stream->EnsureSpace(target);
    target = ::_pbi::WireFormatLite::WriteBoolToArray(
        3, this_._internal_output(), target);
  }

  if ((cached_has_bits & 0x00000010u) != 0) {
    target = stream->EnsureSpace(target);
    target = ::_pbi::WireFormatLite::WriteBoolToArray(
        4, this_._internal_error(), target);
  }

  if ((cached_has_bits & 0x00000001u) != 0) {
    const ::std::string& _s = this_._internal_distinct_id();
    ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
        _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.TraceOptions.distinct_id");
    target = stream->WriteStringMaybeAliased(5, _s, target);
  }

  if (!this_._internal_metadata().empty()) {
    using MapType = ::google::protobuf::Map<std::string, ::baml_bridge::cffi::v1::TraceMetadataValue>;
    using WireHelper = _pbi::MapEntryFuncs<std::string, ::baml_bridge::cffi::v1::TraceMetadataValue,
                                   _pbi::WireFormatLite::TYPE_STRING,
                                   _pbi::WireFormatLite::TYPE_MESSAGE>;
    const auto& field = this_._internal_metadata();

    if (stream->IsSerializationDeterministic() && field.size() > 1) {
      for (const auto& entry : ::google::protobuf::internal::MapSorterPtr<MapType>(field)) {
        target = WireHelper::InternalSerialize(
            6, entry.first, entry.second, target, stream);
        ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
            entry.first.data(), static_cast<int>(entry.first.length()),
 ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.TraceOptions.metadata");
      }
    } else {
      for (const auto& entry : field) {
        target = WireHelper::InternalSerialize(
            6, entry.first, entry.second, target, stream);
        ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
            entry.first.data(), static_cast<int>(entry.first.length()),
 ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.TraceOptions.metadata");
      }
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
::size_t TraceOptions::ByteSizeLong(const MessageLite& base) {
  const TraceOptions& this_ = static_cast<const TraceOptions&>(base);
#else
::size_t TraceOptions::ByteSizeLong() const {
  const TraceOptions& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  ::_pbi::Prefetch5LinesFrom7Lines(&this_);
   {
    {
      total_size +=
          1 * ::google::protobuf::internal::FromIntSize(this_._internal_metadata_size());
      for (const auto& entry : this_._internal_metadata()) {
        total_size += _pbi::MapEntryFuncs<std::string, ::baml_bridge::cffi::v1::TraceMetadataValue,
                                       _pbi::WireFormatLite::TYPE_STRING,
                                       _pbi::WireFormatLite::TYPE_MESSAGE>::ByteSizeLong(entry.first, entry.second);
      }
    }
  }
  cached_has_bits = this_._impl_._has_bits_[0];
  total_size += ::absl::popcount(0x0000001cu & cached_has_bits) * 2;
  if ((cached_has_bits & 0x00000003u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      total_size += 1 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                      this_._internal_distinct_id());
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      total_size += 1 +
                    ::_pbi::WireFormatLite::EnumSize(this_._internal_mode());
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void TraceOptions::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<TraceOptions*>(&to_msg);
  auto& from = static_cast<const TraceOptions&>(from_msg);
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  _this->_impl_.metadata_.MergeFrom(from._impl_.metadata_);
  cached_has_bits = from._impl_._has_bits_[0];
  if ((cached_has_bits & 0x0000001fu) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      _this->_internal_set_distinct_id(from._internal_distinct_id());
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      _this->_impl_.mode_ = from._impl_.mode_;
    }
    if ((cached_has_bits & 0x00000004u) != 0) {
      _this->_impl_.inputs_ = from._impl_.inputs_;
    }
    if ((cached_has_bits & 0x00000008u) != 0) {
      _this->_impl_.output_ = from._impl_.output_;
    }
    if ((cached_has_bits & 0x00000010u) != 0) {
      _this->_impl_.error_ = from._impl_.error_;
    }
  }
  _this->_impl_._has_bits_[0] |= cached_has_bits;
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void TraceOptions::CopyFrom(const TraceOptions& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void TraceOptions::InternalSwap(TraceOptions* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  auto* arena = GetArena();
  ABSL_DCHECK_EQ(arena, other->GetArena());
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_._has_bits_[0], other->_impl_._has_bits_[0]);
  _impl_.metadata_.InternalSwap(&other->_impl_.metadata_);
  ::_pbi::ArenaStringPtr::InternalSwap(&_impl_.distinct_id_, &other->_impl_.distinct_id_, arena);
  ::google::protobuf::internal::memswap<
      PROTOBUF_FIELD_OFFSET(TraceOptions, _impl_.error_)
      + sizeof(TraceOptions::_impl_.error_)
      - PROTOBUF_FIELD_OFFSET(TraceOptions, _impl_.mode_)>(
          reinterpret_cast<char*>(&_impl_.mode_),
          reinterpret_cast<char*>(&other->_impl_.mode_));
}

class TraceMetadataValue::_Internal {
 public:
  static constexpr ::int32_t kOneofCaseOffset =
      PROTOBUF_FIELD_OFFSET(::baml_bridge::cffi::v1::TraceMetadataValue, _impl_._oneof_case_);
};

TraceMetadataValue::TraceMetadataValue(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, TraceMetadataValue_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE TraceMetadataValue::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::TraceMetadataValue& from_msg)
      : value_{},
        _cached_size_{0},
        _oneof_case_{from._oneof_case_[0]} {}

TraceMetadataValue::TraceMetadataValue(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const TraceMetadataValue& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, TraceMetadataValue_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  TraceMetadataValue* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);
  switch (value_case()) {
    case VALUE_NOT_SET:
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
      case kRemove:
        _impl_.value_.remove_ = from._impl_.value_.remove_;
        break;
  }

}
PROTOBUF_NDEBUG_INLINE TraceMetadataValue::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : value_{},
        _cached_size_{0},
        _oneof_case_{} {}

inline void TraceMetadataValue::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
}
TraceMetadataValue::~TraceMetadataValue() {
  SharedDtor(*this);
}
inline void TraceMetadataValue::SharedDtor(MessageLite& self) {
  TraceMetadataValue& this_ = static_cast<TraceMetadataValue&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  if (this_.has_value()) {
    this_.clear_value();
  }
  this_._impl_.~Impl_();
}

void TraceMetadataValue::clear_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  switch (value_case()) {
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
    case kRemove: {
      break;
    }
    case VALUE_NOT_SET: {
      break;
    }
  }
  _impl_._oneof_case_[0] = VALUE_NOT_SET;
}


inline void* PROTOBUF_NONNULL TraceMetadataValue::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) TraceMetadataValue(arena);
}
constexpr auto TraceMetadataValue::InternalNewImpl_() {
  return ::google::protobuf::internal::MessageCreator::ZeroInit(sizeof(TraceMetadataValue),
                                            alignof(TraceMetadataValue));
}
constexpr auto TraceMetadataValue::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<39>{
      {
          &_TraceMetadataValue_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &TraceMetadataValue::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<TraceMetadataValue>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &TraceMetadataValue::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<TraceMetadataValue>(), &TraceMetadataValue::ByteSizeLong,
              &TraceMetadataValue::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(TraceMetadataValue, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.TraceMetadataValue",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<39> TraceMetadataValue_class_data_ =
    TraceMetadataValue::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
TraceMetadataValue::GetClassData() const {
  return TraceMetadataValue_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<0, 5, 0, 59, 2>
TraceMetadataValue::_table_ = {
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
    TraceMetadataValue_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::TraceMetadataValue>(),
    #endif
  }, {{
    {::_pbi::TcParser::MiniParse, {}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(TraceMetadataValue, _impl_.value_.string_value_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kUtf8String | ::_fl::kRepAString)},
    {PROTOBUF_FIELD_OFFSET(TraceMetadataValue, _impl_.value_.int_value_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kSInt64)},
    {PROTOBUF_FIELD_OFFSET(TraceMetadataValue, _impl_.value_.float_value_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kDouble)},
    {PROTOBUF_FIELD_OFFSET(TraceMetadataValue, _impl_.value_.bool_value_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kBool)},
    {PROTOBUF_FIELD_OFFSET(TraceMetadataValue, _impl_.value_.remove_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kBool)},
  }},
  {{
    "\46\14\0\0\0\0\0\0"
    "baml_bridge.cffi.v1.TraceMetadataValue"
    "string_value"
  }},
};
PROTOBUF_NOINLINE void TraceMetadataValue::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  clear_value();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL TraceMetadataValue::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const TraceMetadataValue& this_ = static_cast<const TraceMetadataValue&>(base);
#else
::uint8_t* PROTOBUF_NONNULL TraceMetadataValue::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const TraceMetadataValue& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  switch (this_.value_case()) {
    case kStringValue: {
      const ::std::string& _s = this_._internal_string_value();
      ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
          _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.TraceMetadataValue.string_value");
      target = stream->WriteStringMaybeAliased(1, _s, target);
      break;
    }
    case kIntValue: {
      target = stream->EnsureSpace(target);
      target = ::_pbi::WireFormatLite::WriteSInt64ToArray(
          2, this_._internal_int_value(), target);
      break;
    }
    case kFloatValue: {
      target = stream->EnsureSpace(target);
      target = ::_pbi::WireFormatLite::WriteDoubleToArray(
          3, this_._internal_float_value(), target);
      break;
    }
    case kBoolValue: {
      target = stream->EnsureSpace(target);
      target = ::_pbi::WireFormatLite::WriteBoolToArray(
          4, this_._internal_bool_value(), target);
      break;
    }
    case kRemove: {
      target = stream->EnsureSpace(target);
      target = ::_pbi::WireFormatLite::WriteBoolToArray(
          5, this_._internal_remove(), target);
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
::size_t TraceMetadataValue::ByteSizeLong(const MessageLite& base) {
  const TraceMetadataValue& this_ = static_cast<const TraceMetadataValue&>(base);
#else
::size_t TraceMetadataValue::ByteSizeLong() const {
  const TraceMetadataValue& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  switch (this_.value_case()) {
    case kStringValue: {
      total_size += 1 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                      this_._internal_string_value());
      break;
    }
    case kIntValue: {
      total_size += ::_pbi::WireFormatLite::SInt64SizePlusOne(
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
    case kRemove: {
      total_size += 2;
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

void TraceMetadataValue::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<TraceMetadataValue*>(&to_msg);
  auto& from = static_cast<const TraceMetadataValue&>(from_msg);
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
      case kRemove: {
        _this->_impl_.value_.remove_ = from._impl_.value_.remove_;
        break;
      }
      case VALUE_NOT_SET:
        break;
    }
  }
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void TraceMetadataValue::CopyFrom(const TraceMetadataValue& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void TraceMetadataValue::InternalSwap(TraceMetadataValue* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_.value_, other->_impl_.value_);
  swap(_impl_._oneof_case_[0], other->_impl_._oneof_case_[0]);
}

class CallAck::_Internal {
 public:
  static constexpr ::int32_t kOneofCaseOffset =
      PROTOBUF_FIELD_OFFSET(::baml_bridge::cffi::v1::CallAck, _impl_._oneof_case_);
};

CallAck::CallAck(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, CallAck_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE CallAck::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::CallAck& from_msg)
      : response_{},
        _cached_size_{0},
        _oneof_case_{from._oneof_case_[0]} {}

CallAck::CallAck(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const CallAck& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, CallAck_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  CallAck* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);
  switch (response_case()) {
    case RESPONSE_NOT_SET:
      break;
      case kError:
        new (&_impl_.response_.error_) decltype(_impl_.response_.error_){arena, from._impl_.response_.error_};
        break;
  }

}
PROTOBUF_NDEBUG_INLINE CallAck::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : response_{},
        _cached_size_{0},
        _oneof_case_{} {}

inline void CallAck::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
}
CallAck::~CallAck() {
  SharedDtor(*this);
}
inline void CallAck::SharedDtor(MessageLite& self) {
  CallAck& this_ = static_cast<CallAck&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  if (this_.has_response()) {
    this_.clear_response();
  }
  this_._impl_.~Impl_();
}

void CallAck::clear_response() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  switch (response_case()) {
    case kError: {
      _impl_.response_.error_.Destroy();
      break;
    }
    case RESPONSE_NOT_SET: {
      break;
    }
  }
  _impl_._oneof_case_[0] = RESPONSE_NOT_SET;
}


inline void* PROTOBUF_NONNULL CallAck::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) CallAck(arena);
}
constexpr auto CallAck::InternalNewImpl_() {
  return ::google::protobuf::internal::MessageCreator::ZeroInit(sizeof(CallAck),
                                            alignof(CallAck));
}
constexpr auto CallAck::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<28>{
      {
          &_CallAck_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &CallAck::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<CallAck>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &CallAck::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<CallAck>(), &CallAck::ByteSizeLong,
              &CallAck::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(CallAck, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.CallAck",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<28> CallAck_class_data_ =
    CallAck::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
CallAck::GetClassData() const {
  return CallAck_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<0, 1, 0, 41, 2>
CallAck::_table_ = {
  {
    0,
    0,
    1, 0,
    offsetof(decltype(_table_), field_lookup_table),
    4294967294,
    offsetof(decltype(_table_), field_entries),
    1,
    0,
    offsetof(decltype(_table_), field_names),
    CallAck_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::CallAck>(),
    #endif
  }, {{
    {::_pbi::TcParser::MiniParse, {}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(CallAck, _impl_.response_.error_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kUtf8String | ::_fl::kRepAString)},
  }},
  {{
    "\33\5\0\0\0\0\0\0"
    "baml_bridge.cffi.v1.CallAck"
    "error"
  }},
};
PROTOBUF_NOINLINE void CallAck::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  clear_response();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL CallAck::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const CallAck& this_ = static_cast<const CallAck&>(base);
#else
::uint8_t* PROTOBUF_NONNULL CallAck::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const CallAck& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  if (this_.response_case() == kError) {
    const ::std::string& _s = this_._internal_error();
    ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
        _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.CallAck.error");
    target = stream->WriteStringMaybeAliased(1, _s, target);
  }

  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    target = stream->WriteRaw(
        this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).data(),
        static_cast<int>(this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size()), target);
  }
  return target;
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::size_t CallAck::ByteSizeLong(const MessageLite& base) {
  const CallAck& this_ = static_cast<const CallAck&>(base);
#else
::size_t CallAck::ByteSizeLong() const {
  const CallAck& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  switch (this_.response_case()) {
    case kError: {
      total_size += 1 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                      this_._internal_error());
      break;
    }
    case RESPONSE_NOT_SET: {
      break;
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void CallAck::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<CallAck*>(&to_msg);
  auto& from = static_cast<const CallAck&>(from_msg);
  ::google::protobuf::Arena* arena = _this->GetArena();
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  if (const uint32_t oneof_from_case = from._impl_._oneof_case_[0]) {
    const uint32_t oneof_to_case = _this->_impl_._oneof_case_[0];
    const bool oneof_needs_init = oneof_to_case != oneof_from_case;
    if (oneof_needs_init) {
      if (oneof_to_case != 0) {
        _this->clear_response();
      }
      _this->_impl_._oneof_case_[0] = oneof_from_case;
    }

    switch (oneof_from_case) {
      case kError: {
        if (oneof_needs_init) {
          _this->_impl_.response_.error_.InitDefault();
        }
        _this->_impl_.response_.error_.Set(from._internal_error(), arena);
        break;
      }
      case RESPONSE_NOT_SET:
        break;
    }
  }
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void CallAck::CopyFrom(const CallAck& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void CallAck::InternalSwap(CallAck* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_.response_, other->_impl_.response_);
  swap(_impl_._oneof_case_[0], other->_impl_._oneof_case_[0]);
}

class HostCallCompletion::_Internal {
 public:
  static constexpr ::int32_t kOneofCaseOffset =
      PROTOBUF_FIELD_OFFSET(::baml_bridge::cffi::v1::HostCallCompletion, _impl_._oneof_case_);
};

void HostCallCompletion::set_allocated_returned(::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NULLABLE returned) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_outcome();
  if (returned) {
    ::google::protobuf::Arena* submessage_arena = returned->GetArena();
    if (message_arena != submessage_arena) {
      returned = ::google::protobuf::internal::GetOwnedMessage(message_arena, returned, submessage_arena);
    }
    set_has_returned();
    _impl_.outcome_.returned_ = returned;
  }
}
void HostCallCompletion::set_allocated_thrown(::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NULLABLE thrown) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_outcome();
  if (thrown) {
    ::google::protobuf::Arena* submessage_arena = thrown->GetArena();
    if (message_arena != submessage_arena) {
      thrown = ::google::protobuf::internal::GetOwnedMessage(message_arena, thrown, submessage_arena);
    }
    set_has_thrown();
    _impl_.outcome_.thrown_ = thrown;
  }
}
void HostCallCompletion::set_allocated_raised(::baml_bridge::cffi::v1::HostException* PROTOBUF_NULLABLE raised) {
  ::google::protobuf::Arena* message_arena = GetArena();
  clear_outcome();
  if (raised) {
    ::google::protobuf::Arena* submessage_arena = raised->GetArena();
    if (message_arena != submessage_arena) {
      raised = ::google::protobuf::internal::GetOwnedMessage(message_arena, raised, submessage_arena);
    }
    set_has_raised();
    _impl_.outcome_.raised_ = raised;
  }
}
HostCallCompletion::HostCallCompletion(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, HostCallCompletion_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE HostCallCompletion::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::HostCallCompletion& from_msg)
      : outcome_{},
        _cached_size_{0},
        _oneof_case_{from._oneof_case_[0]} {}

HostCallCompletion::HostCallCompletion(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const HostCallCompletion& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, HostCallCompletion_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  HostCallCompletion* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);
  switch (outcome_case()) {
    case OUTCOME_NOT_SET:
      break;
      case kReturned:
        _impl_.outcome_.returned_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.outcome_.returned_);
        break;
      case kThrown:
        _impl_.outcome_.thrown_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.outcome_.thrown_);
        break;
      case kRaised:
        _impl_.outcome_.raised_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.outcome_.raised_);
        break;
      case kContractViolation:
        new (&_impl_.outcome_.contract_violation_) decltype(_impl_.outcome_.contract_violation_){arena, from._impl_.outcome_.contract_violation_};
        break;
      case kBridgeFailure:
        new (&_impl_.outcome_.bridge_failure_) decltype(_impl_.outcome_.bridge_failure_){arena, from._impl_.outcome_.bridge_failure_};
        break;
  }

}
PROTOBUF_NDEBUG_INLINE HostCallCompletion::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : outcome_{},
        _cached_size_{0},
        _oneof_case_{} {}

inline void HostCallCompletion::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
}
HostCallCompletion::~HostCallCompletion() {
  SharedDtor(*this);
}
inline void HostCallCompletion::SharedDtor(MessageLite& self) {
  HostCallCompletion& this_ = static_cast<HostCallCompletion&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  if (this_.has_outcome()) {
    this_.clear_outcome();
  }
  this_._impl_.~Impl_();
}

void HostCallCompletion::clear_outcome() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  switch (outcome_case()) {
    case kReturned: {
      if (GetArena() == nullptr) {
        delete _impl_.outcome_.returned_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.outcome_.returned_ != nullptr) {
          _impl_.outcome_.returned_->Clear();
        }
      }
      break;
    }
    case kThrown: {
      if (GetArena() == nullptr) {
        delete _impl_.outcome_.thrown_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.outcome_.thrown_ != nullptr) {
          _impl_.outcome_.thrown_->Clear();
        }
      }
      break;
    }
    case kRaised: {
      if (GetArena() == nullptr) {
        delete _impl_.outcome_.raised_;
      } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
        if (_impl_.outcome_.raised_ != nullptr) {
          _impl_.outcome_.raised_->Clear();
        }
      }
      break;
    }
    case kContractViolation: {
      _impl_.outcome_.contract_violation_.Destroy();
      break;
    }
    case kBridgeFailure: {
      _impl_.outcome_.bridge_failure_.Destroy();
      break;
    }
    case OUTCOME_NOT_SET: {
      break;
    }
  }
  _impl_._oneof_case_[0] = OUTCOME_NOT_SET;
}


inline void* PROTOBUF_NONNULL HostCallCompletion::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) HostCallCompletion(arena);
}
constexpr auto HostCallCompletion::InternalNewImpl_() {
  return ::google::protobuf::internal::MessageCreator::ZeroInit(sizeof(HostCallCompletion),
                                            alignof(HostCallCompletion));
}
constexpr auto HostCallCompletion::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<39>{
      {
          &_HostCallCompletion_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &HostCallCompletion::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<HostCallCompletion>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &HostCallCompletion::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<HostCallCompletion>(), &HostCallCompletion::ByteSizeLong,
              &HostCallCompletion::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(HostCallCompletion, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.HostCallCompletion",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<39> HostCallCompletion_class_data_ =
    HostCallCompletion::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
HostCallCompletion::GetClassData() const {
  return HostCallCompletion_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<0, 5, 3, 79, 2>
HostCallCompletion::_table_ = {
  {
    0,
    0,
    5, 0,
    offsetof(decltype(_table_), field_lookup_table),
    4294967264,
    offsetof(decltype(_table_), field_entries),
    5,
    3,
    offsetof(decltype(_table_), aux_entries),
    HostCallCompletion_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::HostCallCompletion>(),
    #endif
  }, {{
    {::_pbi::TcParser::MiniParse, {}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(HostCallCompletion, _impl_.outcome_.returned_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(HostCallCompletion, _impl_.outcome_.thrown_), _Internal::kOneofCaseOffset + 0, 1,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(HostCallCompletion, _impl_.outcome_.raised_), _Internal::kOneofCaseOffset + 0, 2,
    (0 | ::_fl::kFcOneof | ::_fl::kMessage | ::_fl::kTvTable)},
    {PROTOBUF_FIELD_OFFSET(HostCallCompletion, _impl_.outcome_.contract_violation_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kUtf8String | ::_fl::kRepAString)},
    {PROTOBUF_FIELD_OFFSET(HostCallCompletion, _impl_.outcome_.bridge_failure_), _Internal::kOneofCaseOffset + 0, 0,
    (0 | ::_fl::kFcOneof | ::_fl::kUtf8String | ::_fl::kRepAString)},
  }},
  {{
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::InboundValue>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::InboundValue>()},
      {::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::HostException>()},
  }},
  {{
    "\46\0\0\0\22\16\0\0"
    "baml_bridge.cffi.v1.HostCallCompletion"
    "contract_violation"
    "bridge_failure"
  }},
};
PROTOBUF_NOINLINE void HostCallCompletion::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  clear_outcome();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL HostCallCompletion::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const HostCallCompletion& this_ = static_cast<const HostCallCompletion&>(base);
#else
::uint8_t* PROTOBUF_NONNULL HostCallCompletion::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const HostCallCompletion& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  switch (this_.outcome_case()) {
    case kReturned: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          1, *this_._impl_.outcome_.returned_, this_._impl_.outcome_.returned_->GetCachedSize(), target,
          stream);
      break;
    }
    case kThrown: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          2, *this_._impl_.outcome_.thrown_, this_._impl_.outcome_.thrown_->GetCachedSize(), target,
          stream);
      break;
    }
    case kRaised: {
      target = ::google::protobuf::internal::WireFormatLite::InternalWriteMessage(
          3, *this_._impl_.outcome_.raised_, this_._impl_.outcome_.raised_->GetCachedSize(), target,
          stream);
      break;
    }
    case kContractViolation: {
      const ::std::string& _s = this_._internal_contract_violation();
      ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
          _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.HostCallCompletion.contract_violation");
      target = stream->WriteStringMaybeAliased(4, _s, target);
      break;
    }
    case kBridgeFailure: {
      const ::std::string& _s = this_._internal_bridge_failure();
      ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
          _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.HostCallCompletion.bridge_failure");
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
::size_t HostCallCompletion::ByteSizeLong(const MessageLite& base) {
  const HostCallCompletion& this_ = static_cast<const HostCallCompletion&>(base);
#else
::size_t HostCallCompletion::ByteSizeLong() const {
  const HostCallCompletion& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  switch (this_.outcome_case()) {
    case kReturned: {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.outcome_.returned_);
      break;
    }
    case kThrown: {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.outcome_.thrown_);
      break;
    }
    case kRaised: {
      total_size += 1 +
                    ::google::protobuf::internal::WireFormatLite::MessageSize(*this_._impl_.outcome_.raised_);
      break;
    }
    case kContractViolation: {
      total_size += 1 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                      this_._internal_contract_violation());
      break;
    }
    case kBridgeFailure: {
      total_size += 1 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                      this_._internal_bridge_failure());
      break;
    }
    case OUTCOME_NOT_SET: {
      break;
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void HostCallCompletion::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<HostCallCompletion*>(&to_msg);
  auto& from = static_cast<const HostCallCompletion&>(from_msg);
  ::google::protobuf::Arena* arena = _this->GetArena();
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  if (const uint32_t oneof_from_case = from._impl_._oneof_case_[0]) {
    const uint32_t oneof_to_case = _this->_impl_._oneof_case_[0];
    const bool oneof_needs_init = oneof_to_case != oneof_from_case;
    if (oneof_needs_init) {
      if (oneof_to_case != 0) {
        _this->clear_outcome();
      }
      _this->_impl_._oneof_case_[0] = oneof_from_case;
    }

    switch (oneof_from_case) {
      case kReturned: {
        if (oneof_needs_init) {
          _this->_impl_.outcome_.returned_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.outcome_.returned_);
        } else {
          _this->_impl_.outcome_.returned_->CheckTypeAndMergeFrom(*from._impl_.outcome_.returned_);
        }
        break;
      }
      case kThrown: {
        if (oneof_needs_init) {
          _this->_impl_.outcome_.thrown_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.outcome_.thrown_);
        } else {
          _this->_impl_.outcome_.thrown_->CheckTypeAndMergeFrom(*from._impl_.outcome_.thrown_);
        }
        break;
      }
      case kRaised: {
        if (oneof_needs_init) {
          _this->_impl_.outcome_.raised_ = ::google::protobuf::MessageLite::CopyConstruct(arena, *from._impl_.outcome_.raised_);
        } else {
          _this->_impl_.outcome_.raised_->CheckTypeAndMergeFrom(*from._impl_.outcome_.raised_);
        }
        break;
      }
      case kContractViolation: {
        if (oneof_needs_init) {
          _this->_impl_.outcome_.contract_violation_.InitDefault();
        }
        _this->_impl_.outcome_.contract_violation_.Set(from._internal_contract_violation(), arena);
        break;
      }
      case kBridgeFailure: {
        if (oneof_needs_init) {
          _this->_impl_.outcome_.bridge_failure_.InitDefault();
        }
        _this->_impl_.outcome_.bridge_failure_.Set(from._internal_bridge_failure(), arena);
        break;
      }
      case OUTCOME_NOT_SET:
        break;
    }
  }
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void HostCallCompletion::CopyFrom(const HostCallCompletion& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void HostCallCompletion::InternalSwap(HostCallCompletion* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_.outcome_, other->_impl_.outcome_);
  swap(_impl_._oneof_case_[0], other->_impl_._oneof_case_[0]);
}

class HostException::_Internal {
 public:
  using HasBits =
      decltype(::std::declval<HostException>()._impl_._has_bits_);
  static constexpr ::int32_t kHasBitsOffset =
      8 * PROTOBUF_FIELD_OFFSET(HostException, _impl_._has_bits_);
};

HostException::HostException(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, HostException_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
PROTOBUF_NDEBUG_INLINE HostException::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
    const ::baml_bridge::cffi::v1::HostException& from_msg)
      : _has_bits_{from._has_bits_},
        _cached_size_{0},
        message_(arena, from.message_),
        class_name_(arena, from.class_name_),
        language_(arena, from.language_),
        traceback_(arena, from.traceback_) {}

HostException::HostException(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena,
    const HostException& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, HostException_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  HostException* const _this = this;
  (void)_this;
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
  new (&_impl_) Impl_(internal_visibility(), arena, from._impl_, from);
  _impl_.handle_ = from._impl_.handle_;

}
PROTOBUF_NDEBUG_INLINE HostException::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : _cached_size_{0},
        message_(arena),
        class_name_(arena),
        language_(arena),
        traceback_(arena) {}

inline void HostException::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
  _impl_.handle_ = {};
}
HostException::~HostException() {
  SharedDtor(*this);
}
inline void HostException::SharedDtor(MessageLite& self) {
  HostException& this_ = static_cast<HostException&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  this_._impl_.message_.Destroy();
  this_._impl_.class_name_.Destroy();
  this_._impl_.language_.Destroy();
  this_._impl_.traceback_.Destroy();
  this_._impl_.~Impl_();
}

inline void* PROTOBUF_NONNULL HostException::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) HostException(arena);
}
constexpr auto HostException::InternalNewImpl_() {
  return ::google::protobuf::internal::MessageCreator::CopyInit(sizeof(HostException),
                                            alignof(HostException));
}
constexpr auto HostException::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<34>{
      {
          &_HostException_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &HostException::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<HostException>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &HostException::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<HostException>(), &HostException::ByteSizeLong,
              &HostException::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(HostException, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.HostException",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<34> HostException_class_data_ =
    HostException::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
HostException::GetClassData() const {
  return HostException_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<3, 5, 0, 76, 2>
HostException::_table_ = {
  {
    PROTOBUF_FIELD_OFFSET(HostException, _impl_._has_bits_),
    0,
    5, 56,
    offsetof(decltype(_table_), field_lookup_table),
    4294967264,
    offsetof(decltype(_table_), field_entries),
    5,
    0,
    offsetof(decltype(_table_), field_names),
    HostException_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::HostException>(),
    #endif
  }, {{
    {::_pbi::TcParser::MiniParse, {}},
    {::_pbi::TcParser::FastUS1,
     {10, 0, 0, PROTOBUF_FIELD_OFFSET(HostException, _impl_.message_)}},
    {::_pbi::TcParser::FastUS1,
     {18, 1, 0, PROTOBUF_FIELD_OFFSET(HostException, _impl_.class_name_)}},
    {::_pbi::TcParser::FastUS1,
     {26, 2, 0, PROTOBUF_FIELD_OFFSET(HostException, _impl_.language_)}},
    {::_pbi::TcParser::FastUS1,
     {34, 3, 0, PROTOBUF_FIELD_OFFSET(HostException, _impl_.traceback_)}},
    {::_pbi::TcParser::FastV64S1,
     {40, 4, 0, PROTOBUF_FIELD_OFFSET(HostException, _impl_.handle_)}},
    {::_pbi::TcParser::MiniParse, {}},
    {::_pbi::TcParser::MiniParse, {}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(HostException, _impl_.message_), _Internal::kHasBitsOffset + 0, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kUtf8String | ::_fl::kRepAString)},
    {PROTOBUF_FIELD_OFFSET(HostException, _impl_.class_name_), _Internal::kHasBitsOffset + 1, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kUtf8String | ::_fl::kRepAString)},
    {PROTOBUF_FIELD_OFFSET(HostException, _impl_.language_), _Internal::kHasBitsOffset + 2, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kUtf8String | ::_fl::kRepAString)},
    {PROTOBUF_FIELD_OFFSET(HostException, _impl_.traceback_), _Internal::kHasBitsOffset + 3, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kUtf8String | ::_fl::kRepAString)},
    {PROTOBUF_FIELD_OFFSET(HostException, _impl_.handle_), _Internal::kHasBitsOffset + 4, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kUInt64)},
  }},
  {{
    "\41\7\12\10\11\0\0\0"
    "baml_bridge.cffi.v1.HostException"
    "message"
    "class_name"
    "language"
    "traceback"
  }},
};
PROTOBUF_NOINLINE void HostException::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = _impl_._has_bits_[0];
  if ((cached_has_bits & 0x0000000fu) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      _impl_.message_.ClearNonDefaultToEmpty();
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      _impl_.class_name_.ClearNonDefaultToEmpty();
    }
    if ((cached_has_bits & 0x00000004u) != 0) {
      _impl_.language_.ClearNonDefaultToEmpty();
    }
    if ((cached_has_bits & 0x00000008u) != 0) {
      _impl_.traceback_.ClearNonDefaultToEmpty();
    }
  }
  _impl_.handle_ = ::uint64_t{0u};
  _impl_._has_bits_.Clear();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL HostException::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const HostException& this_ = static_cast<const HostException&>(base);
#else
::uint8_t* PROTOBUF_NONNULL HostException::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const HostException& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  if ((this_._impl_._has_bits_[0] & 0x00000001u) != 0) {
    if (!this_._internal_message().empty()) {
      const ::std::string& _s = this_._internal_message();
      ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
          _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.HostException.message");
      target = stream->WriteStringMaybeAliased(1, _s, target);
    }
  }

  if ((this_._impl_._has_bits_[0] & 0x00000002u) != 0) {
    if (!this_._internal_class_name().empty()) {
      const ::std::string& _s = this_._internal_class_name();
      ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
          _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.HostException.class_name");
      target = stream->WriteStringMaybeAliased(2, _s, target);
    }
  }

  if ((this_._impl_._has_bits_[0] & 0x00000004u) != 0) {
    if (!this_._internal_language().empty()) {
      const ::std::string& _s = this_._internal_language();
      ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
          _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.HostException.language");
      target = stream->WriteStringMaybeAliased(3, _s, target);
    }
  }

  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000008u) != 0) {
    const ::std::string& _s = this_._internal_traceback();
    ::google::protobuf::internal::WireFormatLite::VerifyUtf8String(
        _s.data(), static_cast<int>(_s.length()), ::google::protobuf::internal::WireFormatLite::SERIALIZE, "baml_bridge.cffi.v1.HostException.traceback");
    target = stream->WriteStringMaybeAliased(4, _s, target);
  }

  if ((cached_has_bits & 0x00000010u) != 0) {
    if (this_._internal_handle() != 0) {
      target = stream->EnsureSpace(target);
      target = ::_pbi::WireFormatLite::WriteUInt64ToArray(
          5, this_._internal_handle(), target);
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
::size_t HostException::ByteSizeLong(const MessageLite& base) {
  const HostException& this_ = static_cast<const HostException&>(base);
#else
::size_t HostException::ByteSizeLong() const {
  const HostException& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  ::_pbi::Prefetch5LinesFrom7Lines(&this_);
  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x0000001fu) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      if (!this_._internal_message().empty()) {
        total_size += 1 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                        this_._internal_message());
      }
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      if (!this_._internal_class_name().empty()) {
        total_size += 1 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                        this_._internal_class_name());
      }
    }
    if ((cached_has_bits & 0x00000004u) != 0) {
      if (!this_._internal_language().empty()) {
        total_size += 1 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                        this_._internal_language());
      }
    }
    if ((cached_has_bits & 0x00000008u) != 0) {
      total_size += 1 + ::google::protobuf::internal::WireFormatLite::StringSize(
                                      this_._internal_traceback());
    }
    if ((cached_has_bits & 0x00000010u) != 0) {
      if (this_._internal_handle() != 0) {
        total_size += ::_pbi::WireFormatLite::UInt64SizePlusOne(
            this_._internal_handle());
      }
    }
  }
  if (ABSL_PREDICT_FALSE(this_._internal_metadata_.have_unknown_fields())) {
    total_size += this_._internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString).size();
  }
  this_._impl_._cached_size_.Set(::_pbi::ToCachedSize(total_size));
  return total_size;
}

void HostException::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<HostException*>(&to_msg);
  auto& from = static_cast<const HostException&>(from_msg);
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = from._impl_._has_bits_[0];
  if ((cached_has_bits & 0x0000001fu) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      if (!from._internal_message().empty()) {
        _this->_internal_set_message(from._internal_message());
      } else {
        if (_this->_impl_.message_.IsDefault()) {
          _this->_internal_set_message("");
        }
      }
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      if (!from._internal_class_name().empty()) {
        _this->_internal_set_class_name(from._internal_class_name());
      } else {
        if (_this->_impl_.class_name_.IsDefault()) {
          _this->_internal_set_class_name("");
        }
      }
    }
    if ((cached_has_bits & 0x00000004u) != 0) {
      if (!from._internal_language().empty()) {
        _this->_internal_set_language(from._internal_language());
      } else {
        if (_this->_impl_.language_.IsDefault()) {
          _this->_internal_set_language("");
        }
      }
    }
    if ((cached_has_bits & 0x00000008u) != 0) {
      _this->_internal_set_traceback(from._internal_traceback());
    }
    if ((cached_has_bits & 0x00000010u) != 0) {
      if (from._internal_handle() != 0) {
        _this->_impl_.handle_ = from._impl_.handle_;
      }
    }
  }
  _this->_impl_._has_bits_[0] |= cached_has_bits;
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void HostException::CopyFrom(const HostException& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void HostException::InternalSwap(HostException* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  auto* arena = GetArena();
  ABSL_DCHECK_EQ(arena, other->GetArena());
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_._has_bits_[0], other->_impl_._has_bits_[0]);
  ::_pbi::ArenaStringPtr::InternalSwap(&_impl_.message_, &other->_impl_.message_, arena);
  ::_pbi::ArenaStringPtr::InternalSwap(&_impl_.class_name_, &other->_impl_.class_name_, arena);
  ::_pbi::ArenaStringPtr::InternalSwap(&_impl_.language_, &other->_impl_.language_, arena);
  ::_pbi::ArenaStringPtr::InternalSwap(&_impl_.traceback_, &other->_impl_.traceback_, arena);
  swap(_impl_.handle_, other->_impl_.handle_);
}

}
}
}
namespace google {
namespace protobuf {
}
}
#include "google/protobuf/port_undef.inc"
