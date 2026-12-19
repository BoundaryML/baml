#ifndef baml_5fbridge_2fcffi_2fv1_2fbaml_5finbound_2eproto_2epb_2eh
#define baml_5fbridge_2fcffi_2fv1_2fbaml_5finbound_2eproto_2epb_2eh

#include <limits>
#include <string>
#include <type_traits>
#include <utility>

#include "google/protobuf/runtime_version.h"
#if PROTOBUF_VERSION != 6031001
#error "Protobuf C++ gencode is built with an incompatible version of"
#error "Protobuf C++ headers/runtime. See"
#error "https://protobuf.dev/support/cross-version-runtime-guarantee/#cpp"
#endif
#include "google/protobuf/io/coded_stream.h"
#include "google/protobuf/arena.h"
#include "google/protobuf/arenastring.h"
#include "google/protobuf/generated_message_tctable_decl.h"
#include "google/protobuf/generated_message_util.h"
#include "google/protobuf/metadata_lite.h"
#include "google/protobuf/message_lite.h"
#include "google/protobuf/repeated_field.h"  // IWYU pragma: export
#include "google/protobuf/extension_set.h"  // IWYU pragma: export
#include "google/protobuf/map.h"  // IWYU pragma: export
#include "google/protobuf/map_type_handler.h"  // IWYU pragma: export
#include "google/protobuf/map_field_lite.h"
#include "google/protobuf/generated_enum_util.h"
#include "baml_bridge/cffi/v1/baml_handle.pb.h"
#include "baml_bridge/cffi/v1/baml_type.pb.h"
#include "baml_bridge/cffi/v1/baml_outbound.pb.h"

#include "google/protobuf/port_def.inc"

#define PROTOBUF_INTERNAL_EXPORT_baml_5fbridge_2fcffi_2fv1_2fbaml_5finbound_2eproto

namespace google {
namespace protobuf {
namespace internal {
template <typename T>
::absl::string_view GetAnyMessageName();
}
}
}

struct TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5finbound_2eproto {
  static const ::uint32_t offsets[];
};
namespace baml_bridge {
namespace cffi {
namespace v1 {
enum TraceMode : int;
extern const uint32_t TraceMode_internal_data_[];
class BamlTyArg;
struct BamlTyArgDefaultTypeInternal;
extern BamlTyArgDefaultTypeInternal _BamlTyArg_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<30> BamlTyArg_class_data_;
class CallAck;
struct CallAckDefaultTypeInternal;
extern CallAckDefaultTypeInternal _CallAck_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<28> CallAck_class_data_;
class CallFunctionArgs;
struct CallFunctionArgsDefaultTypeInternal;
extern CallFunctionArgsDefaultTypeInternal _CallFunctionArgs_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<37> CallFunctionArgs_class_data_;
class HostCallCompletion;
struct HostCallCompletionDefaultTypeInternal;
extern HostCallCompletionDefaultTypeInternal _HostCallCompletion_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<39> HostCallCompletion_class_data_;
class HostException;
struct HostExceptionDefaultTypeInternal;
extern HostExceptionDefaultTypeInternal _HostException_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<34> HostException_class_data_;
class InboundClassValue;
struct InboundClassValueDefaultTypeInternal;
extern InboundClassValueDefaultTypeInternal _InboundClassValue_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<38> InboundClassValue_class_data_;
class InboundEnumValue;
struct InboundEnumValueDefaultTypeInternal;
extern InboundEnumValueDefaultTypeInternal _InboundEnumValue_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<37> InboundEnumValue_class_data_;
class InboundListValue;
struct InboundListValueDefaultTypeInternal;
extern InboundListValueDefaultTypeInternal _InboundListValue_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<37> InboundListValue_class_data_;
class InboundMapEntry;
struct InboundMapEntryDefaultTypeInternal;
extern InboundMapEntryDefaultTypeInternal _InboundMapEntry_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<36> InboundMapEntry_class_data_;
class InboundMapValue;
struct InboundMapValueDefaultTypeInternal;
extern InboundMapValueDefaultTypeInternal _InboundMapValue_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<36> InboundMapValue_class_data_;
class InboundValue;
struct InboundValueDefaultTypeInternal;
extern InboundValueDefaultTypeInternal _InboundValue_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<33> InboundValue_class_data_;
class InvocationOptions;
struct InvocationOptionsDefaultTypeInternal;
extern InvocationOptionsDefaultTypeInternal _InvocationOptions_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<38> InvocationOptions_class_data_;
class TraceMetadataValue;
struct TraceMetadataValueDefaultTypeInternal;
extern TraceMetadataValueDefaultTypeInternal _TraceMetadataValue_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<39> TraceMetadataValue_class_data_;
class TraceOptions;
struct TraceOptionsDefaultTypeInternal;
extern TraceOptionsDefaultTypeInternal _TraceOptions_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<33> TraceOptions_class_data_;
class TraceSelection;
struct TraceSelectionDefaultTypeInternal;
extern TraceSelectionDefaultTypeInternal _TraceSelection_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<35> TraceSelection_class_data_;
}
}
}
namespace google {
namespace protobuf {
template <>
internal::EnumTraitsT<::baml_bridge::cffi::v1::TraceMode_internal_data_>
    internal::EnumTraitsImpl::value<::baml_bridge::cffi::v1::TraceMode>;
}
}

namespace baml_bridge {
namespace cffi {
namespace v1 {
enum TraceMode : int {
  TRACE_MODE_UNSPECIFIED = 0,
  TRACE_MODE_HIDDEN = 1,
  TRACE_MODE_TIMING = 2,
  TRACE_MODE_SPAN = 3,
  TraceMode_INT_MIN_SENTINEL_DO_NOT_USE_ =
      ::std::numeric_limits<::int32_t>::min(),
  TraceMode_INT_MAX_SENTINEL_DO_NOT_USE_ =
      ::std::numeric_limits<::int32_t>::max(),
};

extern const uint32_t TraceMode_internal_data_[];
inline constexpr TraceMode TraceMode_MIN =
    static_cast<TraceMode>(0);
inline constexpr TraceMode TraceMode_MAX =
    static_cast<TraceMode>(3);
inline bool TraceMode_IsValid(int value) {
  return 0 <= value && value <= 3;
}
inline constexpr int TraceMode_ARRAYSIZE = 3 + 1;
const ::std::string& TraceMode_Name(TraceMode value);
template <typename T>
const ::std::string& TraceMode_Name(T value) {
  static_assert(::std::is_same<T, TraceMode>::value ||
                    ::std::is_integral<T>::value,
                "Incorrect type passed to TraceMode_Name().");
  return TraceMode_Name(static_cast<TraceMode>(value));
}
bool TraceMode_Parse(
    ::absl::string_view name, TraceMode* PROTOBUF_NONNULL value);

class TraceMetadataValue final : public ::google::protobuf::MessageLite
 {
 public:
  inline TraceMetadataValue() : TraceMetadataValue(nullptr) {}
  ~TraceMetadataValue() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(TraceMetadataValue* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(TraceMetadataValue));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR TraceMetadataValue(::google::protobuf::internal::ConstantInitialized);

  inline TraceMetadataValue(const TraceMetadataValue& from) : TraceMetadataValue(nullptr, from) {}
  inline TraceMetadataValue(TraceMetadataValue&& from) noexcept
      : TraceMetadataValue(nullptr, ::std::move(from)) {}
  inline TraceMetadataValue& operator=(const TraceMetadataValue& from) {
    CopyFrom(from);
    return *this;
  }
  inline TraceMetadataValue& operator=(TraceMetadataValue&& from) noexcept {
    if (this == &from) return *this;
    if (::google::protobuf::internal::CanMoveWithInternalSwap(GetArena(), from.GetArena())) {
      InternalSwap(&from);
    } else {
      CopyFrom(from);
    }
    return *this;
  }

  inline const std::string& unknown_fields() const
      ABSL_ATTRIBUTE_LIFETIME_BOUND {
    return _internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString);
  }
  inline std::string* PROTOBUF_NONNULL mutable_unknown_fields()
      ABSL_ATTRIBUTE_LIFETIME_BOUND {
    return _internal_metadata_.mutable_unknown_fields<std::string>();
  }

  static const TraceMetadataValue& default_instance() {
    return *reinterpret_cast<const TraceMetadataValue*>(
        &_TraceMetadataValue_default_instance_);
  }
  enum ValueCase {
    kStringValue = 1,
    kIntValue = 2,
    kFloatValue = 3,
    kBoolValue = 4,
    kRemove = 5,
    VALUE_NOT_SET = 0,
  };
  static constexpr int kIndexInFileMessages = 12;
  friend void swap(TraceMetadataValue& a, TraceMetadataValue& b) { a.Swap(&b); }
  inline void Swap(TraceMetadataValue* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(TraceMetadataValue* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  TraceMetadataValue* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<TraceMetadataValue>(arena);
  }
  void CopyFrom(const TraceMetadataValue& from);
  void MergeFrom(const TraceMetadataValue& from) { TraceMetadataValue::MergeImpl(*this, from); }

  private:
  static void MergeImpl(::google::protobuf::MessageLite& to_msg,
                        const ::google::protobuf::MessageLite& from_msg);

  public:
  bool IsInitialized() const {
    return true;
  }
  ABSL_ATTRIBUTE_REINITIALIZES void Clear() PROTOBUF_FINAL;
  #if defined(PROTOBUF_CUSTOM_VTABLE)
  private:
  static ::size_t ByteSizeLong(const ::google::protobuf::MessageLite& msg);
  static ::uint8_t* PROTOBUF_NONNULL _InternalSerialize(
      const ::google::protobuf::MessageLite& msg, ::uint8_t* PROTOBUF_NONNULL target,
      ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream);

  public:
  ::size_t ByteSizeLong() const { return ByteSizeLong(*this); }
  ::uint8_t* PROTOBUF_NONNULL _InternalSerialize(
      ::uint8_t* PROTOBUF_NONNULL target,
      ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
    return _InternalSerialize(*this, target, stream);
  }
  #else
  ::size_t ByteSizeLong() const final;
  ::uint8_t* PROTOBUF_NONNULL _InternalSerialize(
      ::uint8_t* PROTOBUF_NONNULL target,
      ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const final;
  #endif
  int GetCachedSize() const { return _impl_._cached_size_.Get(); }

  private:
  void SharedCtor(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  static void SharedDtor(MessageLite& self);
  void InternalSwap(TraceMetadataValue* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.TraceMetadataValue"; }

 protected:
  explicit TraceMetadataValue(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  TraceMetadataValue(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const TraceMetadataValue& from);
  TraceMetadataValue(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, TraceMetadataValue&& from) noexcept
      : TraceMetadataValue(arena) {
    *this = ::std::move(from);
  }
  const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL GetClassData() const PROTOBUF_FINAL;
  static void* PROTOBUF_NONNULL PlacementNew_(
      const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  static constexpr auto InternalNewImpl_();

 public:
  static constexpr auto InternalGenerateClassData_();

  enum : int {
    kStringValueFieldNumber = 1,
    kIntValueFieldNumber = 2,
    kFloatValueFieldNumber = 3,
    kBoolValueFieldNumber = 4,
    kRemoveFieldNumber = 5,
  };
  bool has_string_value() const;
  void clear_string_value() ;
  const ::std::string& string_value() const;
  template <typename Arg_ = const ::std::string&, typename... Args_>
  void set_string_value(Arg_&& arg, Args_... args);
  ::std::string* PROTOBUF_NONNULL mutable_string_value();
  [[nodiscard]] ::std::string* PROTOBUF_NULLABLE release_string_value();
  void set_allocated_string_value(::std::string* PROTOBUF_NULLABLE value);

  private:
  const ::std::string& _internal_string_value() const;
  PROTOBUF_ALWAYS_INLINE void _internal_set_string_value(const ::std::string& value);
  ::std::string* PROTOBUF_NONNULL _internal_mutable_string_value();

  public:
  bool has_int_value() const;
  void clear_int_value() ;
  ::int64_t int_value() const;
  void set_int_value(::int64_t value);

  private:
  ::int64_t _internal_int_value() const;
  void _internal_set_int_value(::int64_t value);

  public:
  bool has_float_value() const;
  void clear_float_value() ;
  double float_value() const;
  void set_float_value(double value);

  private:
  double _internal_float_value() const;
  void _internal_set_float_value(double value);

  public:
  bool has_bool_value() const;
  void clear_bool_value() ;
  bool bool_value() const;
  void set_bool_value(bool value);

  private:
  bool _internal_bool_value() const;
  void _internal_set_bool_value(bool value);

  public:
  bool has_remove() const;
  void clear_remove() ;
  bool remove() const;
  void set_remove(bool value);

  private:
  bool _internal_remove() const;
  void _internal_set_remove(bool value);

  public:
  void clear_value();
  ValueCase value_case() const;
 private:
  class _Internal;
  void set_has_string_value();
  void set_has_int_value();
  void set_has_float_value();
  void set_has_bool_value();
  void set_has_remove();
  inline bool has_value() const;
  inline void clear_has_value();
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<0, 5,
                                   0, 59,
                                   2>
      _table_;

  friend class ::google::protobuf::MessageLite;
  friend class ::google::protobuf::Arena;
  template <typename T>
  friend class ::google::protobuf::Arena::InternalHelper;
  using InternalArenaConstructable_ = void;
  using DestructorSkippable_ = void;
  struct Impl_ {
    inline explicit constexpr Impl_(::google::protobuf::internal::ConstantInitialized) noexcept;
    inline explicit Impl_(
        ::google::protobuf::internal::InternalVisibility visibility,
        ::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
    inline explicit Impl_(
        ::google::protobuf::internal::InternalVisibility visibility,
        ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
        const TraceMetadataValue& from_msg);
    union ValueUnion {
      constexpr ValueUnion() : _constinit_{} {}
      ::google::protobuf::internal::ConstantInitialized _constinit_;
      ::google::protobuf::internal::ArenaStringPtr string_value_;
      ::int64_t int_value_;
      double float_value_;
      bool bool_value_;
      bool remove_;
    } value_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::uint32_t _oneof_case_[1];
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5finbound_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<39> TraceMetadataValue_class_data_;

class InboundEnumValue final : public ::google::protobuf::MessageLite
 {
 public:
  inline InboundEnumValue() : InboundEnumValue(nullptr) {}
  ~InboundEnumValue() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(InboundEnumValue* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(InboundEnumValue));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR InboundEnumValue(::google::protobuf::internal::ConstantInitialized);

  inline InboundEnumValue(const InboundEnumValue& from) : InboundEnumValue(nullptr, from) {}
  inline InboundEnumValue(InboundEnumValue&& from) noexcept
      : InboundEnumValue(nullptr, ::std::move(from)) {}
  inline InboundEnumValue& operator=(const InboundEnumValue& from) {
    CopyFrom(from);
    return *this;
  }
  inline InboundEnumValue& operator=(InboundEnumValue&& from) noexcept {
    if (this == &from) return *this;
    if (::google::protobuf::internal::CanMoveWithInternalSwap(GetArena(), from.GetArena())) {
      InternalSwap(&from);
    } else {
      CopyFrom(from);
    }
    return *this;
  }

  inline const std::string& unknown_fields() const
      ABSL_ATTRIBUTE_LIFETIME_BOUND {
    return _internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString);
  }
  inline std::string* PROTOBUF_NONNULL mutable_unknown_fields()
      ABSL_ATTRIBUTE_LIFETIME_BOUND {
    return _internal_metadata_.mutable_unknown_fields<std::string>();
  }

  static const InboundEnumValue& default_instance() {
    return *reinterpret_cast<const InboundEnumValue*>(
        &_InboundEnumValue_default_instance_);
  }
  static constexpr int kIndexInFileMessages = 5;
  friend void swap(InboundEnumValue& a, InboundEnumValue& b) { a.Swap(&b); }
  inline void Swap(InboundEnumValue* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(InboundEnumValue* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  InboundEnumValue* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<InboundEnumValue>(arena);
  }
  void CopyFrom(const InboundEnumValue& from);
  void MergeFrom(const InboundEnumValue& from) { InboundEnumValue::MergeImpl(*this, from); }

  private:
  static void MergeImpl(::google::protobuf::MessageLite& to_msg,
                        const ::google::protobuf::MessageLite& from_msg);

  public:
  bool IsInitialized() const {
    return true;
  }
  ABSL_ATTRIBUTE_REINITIALIZES void Clear() PROTOBUF_FINAL;
  #if defined(PROTOBUF_CUSTOM_VTABLE)
  private:
  static ::size_t ByteSizeLong(const ::google::protobuf::MessageLite& msg);
  static ::uint8_t* PROTOBUF_NONNULL _InternalSerialize(
      const ::google::protobuf::MessageLite& msg, ::uint8_t* PROTOBUF_NONNULL target,
      ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream);

  public:
  ::size_t ByteSizeLong() const { return ByteSizeLong(*this); }
  ::uint8_t* PROTOBUF_NONNULL _InternalSerialize(
      ::uint8_t* PROTOBUF_NONNULL target,
      ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
    return _InternalSerialize(*this, target, stream);
  }
  #else
  ::size_t ByteSizeLong() const final;
  ::uint8_t* PROTOBUF_NONNULL _InternalSerialize(
      ::uint8_t* PROTOBUF_NONNULL target,
      ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const final;
  #endif
  int GetCachedSize() const { return _impl_._cached_size_.Get(); }

  private:
  void SharedCtor(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  static void SharedDtor(MessageLite& self);
  void InternalSwap(InboundEnumValue* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.InboundEnumValue"; }

 protected:
  explicit InboundEnumValue(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  InboundEnumValue(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const InboundEnumValue& from);
  InboundEnumValue(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, InboundEnumValue&& from) noexcept
      : InboundEnumValue(arena) {
    *this = ::std::move(from);
  }
  const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL GetClassData() const PROTOBUF_FINAL;
  static void* PROTOBUF_NONNULL PlacementNew_(
      const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  static constexpr auto InternalNewImpl_();

 public:
  static constexpr auto InternalGenerateClassData_();

  enum : int {
    kNameFieldNumber = 1,
    kValueFieldNumber = 2,
  };
  void clear_name() ;
  const ::std::string& name() const;
  template <typename Arg_ = const ::std::string&, typename... Args_>
  void set_name(Arg_&& arg, Args_... args);
  ::std::string* PROTOBUF_NONNULL mutable_name();
  [[nodiscard]] ::std::string* PROTOBUF_NULLABLE release_name();
  void set_allocated_name(::std::string* PROTOBUF_NULLABLE value);

  private:
  const ::std::string& _internal_name() const;
  PROTOBUF_ALWAYS_INLINE void _internal_set_name(const ::std::string& value);
  ::std::string* PROTOBUF_NONNULL _internal_mutable_name();

  public:
  void clear_value() ;
  const ::std::string& value() const;
  template <typename Arg_ = const ::std::string&, typename... Args_>
  void set_value(Arg_&& arg, Args_... args);
  ::std::string* PROTOBUF_NONNULL mutable_value();
  [[nodiscard]] ::std::string* PROTOBUF_NULLABLE release_value();
  void set_allocated_value(::std::string* PROTOBUF_NULLABLE value);

  private:
  const ::std::string& _internal_value() const;
  PROTOBUF_ALWAYS_INLINE void _internal_set_value(const ::std::string& value);
  ::std::string* PROTOBUF_NONNULL _internal_mutable_value();

  public:
 private:
  class _Internal;
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<1, 2,
                                   0, 54,
                                   2>
      _table_;

  friend class ::google::protobuf::MessageLite;
  friend class ::google::protobuf::Arena;
  template <typename T>
  friend class ::google::protobuf::Arena::InternalHelper;
  using InternalArenaConstructable_ = void;
  using DestructorSkippable_ = void;
  struct Impl_ {
    inline explicit constexpr Impl_(::google::protobuf::internal::ConstantInitialized) noexcept;
    inline explicit Impl_(
        ::google::protobuf::internal::InternalVisibility visibility,
        ::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
    inline explicit Impl_(
        ::google::protobuf::internal::InternalVisibility visibility,
        ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
        const InboundEnumValue& from_msg);
    ::google::protobuf::internal::HasBits<1> _has_bits_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::google::protobuf::internal::ArenaStringPtr name_;
    ::google::protobuf::internal::ArenaStringPtr value_;
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5finbound_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<37> InboundEnumValue_class_data_;

class HostException final : public ::google::protobuf::MessageLite
 {
 public:
  inline HostException() : HostException(nullptr) {}
  ~HostException() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(HostException* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(HostException));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR HostException(::google::protobuf::internal::ConstantInitialized);

  inline HostException(const HostException& from) : HostException(nullptr, from) {}
  inline HostException(HostException&& from) noexcept
      : HostException(nullptr, ::std::move(from)) {}
  inline HostException& operator=(const HostException& from) {
    CopyFrom(from);
    return *this;
  }
  inline HostException& operator=(HostException&& from) noexcept {
    if (this == &from) return *this;
    if (::google::protobuf::internal::CanMoveWithInternalSwap(GetArena(), from.GetArena())) {
      InternalSwap(&from);
    } else {
      CopyFrom(from);
    }
    return *this;
  }

  inline const std::string& unknown_fields() const
      ABSL_ATTRIBUTE_LIFETIME_BOUND {
    return _internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString);
  }
  inline std::string* PROTOBUF_NONNULL mutable_unknown_fields()
      ABSL_ATTRIBUTE_LIFETIME_BOUND {
    return _internal_metadata_.mutable_unknown_fields<std::string>();
  }

  static const HostException& default_instance() {
    return *reinterpret_cast<const HostException*>(
        &_HostException_default_instance_);
  }
  static constexpr int kIndexInFileMessages = 15;
  friend void swap(HostException& a, HostException& b) { a.Swap(&b); }
  inline void Swap(HostException* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(HostException* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  HostException* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<HostException>(arena);
  }
  void CopyFrom(const HostException& from);
  void MergeFrom(const HostException& from) { HostException::MergeImpl(*this, from); }

  private:
  static void MergeImpl(::google::protobuf::MessageLite& to_msg,
                        const ::google::protobuf::MessageLite& from_msg);

  public:
  bool IsInitialized() const {
    return true;
  }
  ABSL_ATTRIBUTE_REINITIALIZES void Clear() PROTOBUF_FINAL;
  #if defined(PROTOBUF_CUSTOM_VTABLE)
  private:
  static ::size_t ByteSizeLong(const ::google::protobuf::MessageLite& msg);
  static ::uint8_t* PROTOBUF_NONNULL _InternalSerialize(
      const ::google::protobuf::MessageLite& msg, ::uint8_t* PROTOBUF_NONNULL target,
      ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream);

  public:
  ::size_t ByteSizeLong() const { return ByteSizeLong(*this); }
  ::uint8_t* PROTOBUF_NONNULL _InternalSerialize(
      ::uint8_t* PROTOBUF_NONNULL target,
      ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
    return _InternalSerialize(*this, target, stream);
  }
  #else
  ::size_t ByteSizeLong() const final;
  ::uint8_t* PROTOBUF_NONNULL _InternalSerialize(
      ::uint8_t* PROTOBUF_NONNULL target,
      ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const final;
  #endif
  int GetCachedSize() const { return _impl_._cached_size_.Get(); }

  private:
  void SharedCtor(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  static void SharedDtor(MessageLite& self);
  void InternalSwap(HostException* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.HostException"; }

 protected:
  explicit HostException(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  HostException(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const HostException& from);
  HostException(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, HostException&& from) noexcept
      : HostException(arena) {
    *this = ::std::move(from);
  }
  const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL GetClassData() const PROTOBUF_FINAL;
  static void* PROTOBUF_NONNULL PlacementNew_(
      const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  static constexpr auto InternalNewImpl_();

 public:
  static constexpr auto InternalGenerateClassData_();

  enum : int {
    kMessageFieldNumber = 1,
    kClassNameFieldNumber = 2,
    kLanguageFieldNumber = 3,
    kTracebackFieldNumber = 4,
    kHandleFieldNumber = 5,
  };
  void clear_message() ;
  const ::std::string& message() const;
  template <typename Arg_ = const ::std::string&, typename... Args_>
  void set_message(Arg_&& arg, Args_... args);
  ::std::string* PROTOBUF_NONNULL mutable_message();
  [[nodiscard]] ::std::string* PROTOBUF_NULLABLE release_message();
  void set_allocated_message(::std::string* PROTOBUF_NULLABLE value);

  private:
  const ::std::string& _internal_message() const;
  PROTOBUF_ALWAYS_INLINE void _internal_set_message(const ::std::string& value);
  ::std::string* PROTOBUF_NONNULL _internal_mutable_message();

  public:
  void clear_class_name() ;
  const ::std::string& class_name() const;
  template <typename Arg_ = const ::std::string&, typename... Args_>
  void set_class_name(Arg_&& arg, Args_... args);
  ::std::string* PROTOBUF_NONNULL mutable_class_name();
  [[nodiscard]] ::std::string* PROTOBUF_NULLABLE release_class_name();
  void set_allocated_class_name(::std::string* PROTOBUF_NULLABLE value);

  private:
  const ::std::string& _internal_class_name() const;
  PROTOBUF_ALWAYS_INLINE void _internal_set_class_name(const ::std::string& value);
  ::std::string* PROTOBUF_NONNULL _internal_mutable_class_name();

  public:
  void clear_language() ;
  const ::std::string& language() const;
  template <typename Arg_ = const ::std::string&, typename... Args_>
  void set_language(Arg_&& arg, Args_... args);
  ::std::string* PROTOBUF_NONNULL mutable_language();
  [[nodiscard]] ::std::string* PROTOBUF_NULLABLE release_language();
  void set_allocated_language(::std::string* PROTOBUF_NULLABLE value);

  private:
  const ::std::string& _internal_language() const;
  PROTOBUF_ALWAYS_INLINE void _internal_set_language(const ::std::string& value);
  ::std::string* PROTOBUF_NONNULL _internal_mutable_language();

  public:
  bool has_traceback() const;
  void clear_traceback() ;
  const ::std::string& traceback() const;
  template <typename Arg_ = const ::std::string&, typename... Args_>
  void set_traceback(Arg_&& arg, Args_... args);
  ::std::string* PROTOBUF_NONNULL mutable_traceback();
  [[nodiscard]] ::std::string* PROTOBUF_NULLABLE release_traceback();
  void set_allocated_traceback(::std::string* PROTOBUF_NULLABLE value);

  private:
  const ::std::string& _internal_traceback() const;
  PROTOBUF_ALWAYS_INLINE void _internal_set_traceback(const ::std::string& value);
  ::std::string* PROTOBUF_NONNULL _internal_mutable_traceback();

  public:
  void clear_handle() ;
  ::uint64_t handle() const;
  void set_handle(::uint64_t value);

  private:
  ::uint64_t _internal_handle() const;
  void _internal_set_handle(::uint64_t value);

  public:
 private:
  class _Internal;
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<3, 5,
                                   0, 76,
                                   2>
      _table_;

  friend class ::google::protobuf::MessageLite;
  friend class ::google::protobuf::Arena;
  template <typename T>
  friend class ::google::protobuf::Arena::InternalHelper;
  using InternalArenaConstructable_ = void;
  using DestructorSkippable_ = void;
  struct Impl_ {
    inline explicit constexpr Impl_(::google::protobuf::internal::ConstantInitialized) noexcept;
    inline explicit Impl_(
        ::google::protobuf::internal::InternalVisibility visibility,
        ::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
    inline explicit Impl_(
        ::google::protobuf::internal::InternalVisibility visibility,
        ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
        const HostException& from_msg);
    ::google::protobuf::internal::HasBits<1> _has_bits_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::google::protobuf::internal::ArenaStringPtr message_;
    ::google::protobuf::internal::ArenaStringPtr class_name_;
    ::google::protobuf::internal::ArenaStringPtr language_;
    ::google::protobuf::internal::ArenaStringPtr traceback_;
    ::uint64_t handle_;
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5finbound_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<34> HostException_class_data_;

class CallAck final : public ::google::protobuf::MessageLite
 {
 public:
  inline CallAck() : CallAck(nullptr) {}
  ~CallAck() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(CallAck* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(CallAck));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR CallAck(::google::protobuf::internal::ConstantInitialized);

  inline CallAck(const CallAck& from) : CallAck(nullptr, from) {}
  inline CallAck(CallAck&& from) noexcept
      : CallAck(nullptr, ::std::move(from)) {}
  inline CallAck& operator=(const CallAck& from) {
    CopyFrom(from);
    return *this;
  }
  inline CallAck& operator=(CallAck&& from) noexcept {
    if (this == &from) return *this;
    if (::google::protobuf::internal::CanMoveWithInternalSwap(GetArena(), from.GetArena())) {
      InternalSwap(&from);
    } else {
      CopyFrom(from);
    }
    return *this;
  }

  inline const std::string& unknown_fields() const
      ABSL_ATTRIBUTE_LIFETIME_BOUND {
    return _internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString);
  }
  inline std::string* PROTOBUF_NONNULL mutable_unknown_fields()
      ABSL_ATTRIBUTE_LIFETIME_BOUND {
    return _internal_metadata_.mutable_unknown_fields<std::string>();
  }

  static const CallAck& default_instance() {
    return *reinterpret_cast<const CallAck*>(
        &_CallAck_default_instance_);
  }
  enum ResponseCase {
    kError = 1,
    RESPONSE_NOT_SET = 0,
  };
  static constexpr int kIndexInFileMessages = 13;
  friend void swap(CallAck& a, CallAck& b) { a.Swap(&b); }
  inline void Swap(CallAck* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(CallAck* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  CallAck* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<CallAck>(arena);
  }
  void CopyFrom(const CallAck& from);
  void MergeFrom(const CallAck& from) { CallAck::MergeImpl(*this, from); }

  private:
  static void MergeImpl(::google::protobuf::MessageLite& to_msg,
                        const ::google::protobuf::MessageLite& from_msg);

  public:
  bool IsInitialized() const {
    return true;
  }
  ABSL_ATTRIBUTE_REINITIALIZES void Clear() PROTOBUF_FINAL;
  #if defined(PROTOBUF_CUSTOM_VTABLE)
  private:
  static ::size_t ByteSizeLong(const ::google::protobuf::MessageLite& msg);
  static ::uint8_t* PROTOBUF_NONNULL _InternalSerialize(
      const ::google::protobuf::MessageLite& msg, ::uint8_t* PROTOBUF_NONNULL target,
      ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream);

  public:
  ::size_t ByteSizeLong() const { return ByteSizeLong(*this); }
  ::uint8_t* PROTOBUF_NONNULL _InternalSerialize(
      ::uint8_t* PROTOBUF_NONNULL target,
      ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
    return _InternalSerialize(*this, target, stream);
  }
  #else
  ::size_t ByteSizeLong() const final;
  ::uint8_t* PROTOBUF_NONNULL _InternalSerialize(
      ::uint8_t* PROTOBUF_NONNULL target,
      ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const final;
  #endif
  int GetCachedSize() const { return _impl_._cached_size_.Get(); }

  private:
  void SharedCtor(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  static void SharedDtor(MessageLite& self);
  void InternalSwap(CallAck* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.CallAck"; }

 protected:
  explicit CallAck(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  CallAck(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const CallAck& from);
  CallAck(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, CallAck&& from) noexcept
      : CallAck(arena) {
    *this = ::std::move(from);
  }
  const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL GetClassData() const PROTOBUF_FINAL;
  static void* PROTOBUF_NONNULL PlacementNew_(
      const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  static constexpr auto InternalNewImpl_();

 public:
  static constexpr auto InternalGenerateClassData_();

  enum : int {
    kErrorFieldNumber = 1,
  };
  bool has_error() const;
  void clear_error() ;
  const ::std::string& error() const;
  template <typename Arg_ = const ::std::string&, typename... Args_>
  void set_error(Arg_&& arg, Args_... args);
  ::std::string* PROTOBUF_NONNULL mutable_error();
  [[nodiscard]] ::std::string* PROTOBUF_NULLABLE release_error();
  void set_allocated_error(::std::string* PROTOBUF_NULLABLE value);

  private:
  const ::std::string& _internal_error() const;
  PROTOBUF_ALWAYS_INLINE void _internal_set_error(const ::std::string& value);
  ::std::string* PROTOBUF_NONNULL _internal_mutable_error();

  public:
  void clear_response();
  ResponseCase response_case() const;
 private:
  class _Internal;
  void set_has_error();
  inline bool has_response() const;
  inline void clear_has_response();
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<0, 1,
                                   0, 41,
                                   2>
      _table_;

  friend class ::google::protobuf::MessageLite;
  friend class ::google::protobuf::Arena;
  template <typename T>
  friend class ::google::protobuf::Arena::InternalHelper;
  using InternalArenaConstructable_ = void;
  using DestructorSkippable_ = void;
  struct Impl_ {
    inline explicit constexpr Impl_(::google::protobuf::internal::ConstantInitialized) noexcept;
    inline explicit Impl_(
        ::google::protobuf::internal::InternalVisibility visibility,
        ::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
    inline explicit Impl_(
        ::google::protobuf::internal::InternalVisibility visibility,
        ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
        const CallAck& from_msg);
    union ResponseUnion {
      constexpr ResponseUnion() : _constinit_{} {}
      ::google::protobuf::internal::ConstantInitialized _constinit_;
      ::google::protobuf::internal::ArenaStringPtr error_;
    } response_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::uint32_t _oneof_case_[1];
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5finbound_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<28> CallAck_class_data_;

class TraceOptions final : public ::google::protobuf::MessageLite
 {
 public:
  inline TraceOptions() : TraceOptions(nullptr) {}
  ~TraceOptions() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(TraceOptions* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(TraceOptions));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR TraceOptions(::google::protobuf::internal::ConstantInitialized);

  inline TraceOptions(const TraceOptions& from) : TraceOptions(nullptr, from) {}
  inline TraceOptions(TraceOptions&& from) noexcept
      : TraceOptions(nullptr, ::std::move(from)) {}
  inline TraceOptions& operator=(const TraceOptions& from) {
    CopyFrom(from);
    return *this;
  }
  inline TraceOptions& operator=(TraceOptions&& from) noexcept {
    if (this == &from) return *this;
    if (::google::protobuf::internal::CanMoveWithInternalSwap(GetArena(), from.GetArena())) {
      InternalSwap(&from);
    } else {
      CopyFrom(from);
    }
    return *this;
  }

  inline const std::string& unknown_fields() const
      ABSL_ATTRIBUTE_LIFETIME_BOUND {
    return _internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString);
  }
  inline std::string* PROTOBUF_NONNULL mutable_unknown_fields()
      ABSL_ATTRIBUTE_LIFETIME_BOUND {
    return _internal_metadata_.mutable_unknown_fields<std::string>();
  }

  static const TraceOptions& default_instance() {
    return *reinterpret_cast<const TraceOptions*>(
        &_TraceOptions_default_instance_);
  }
  static constexpr int kIndexInFileMessages = 11;
  friend void swap(TraceOptions& a, TraceOptions& b) { a.Swap(&b); }
  inline void Swap(TraceOptions* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(TraceOptions* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  TraceOptions* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<TraceOptions>(arena);
  }
  void CopyFrom(const TraceOptions& from);
  void MergeFrom(const TraceOptions& from) { TraceOptions::MergeImpl(*this, from); }

  private:
  static void MergeImpl(::google::protobuf::MessageLite& to_msg,
                        const ::google::protobuf::MessageLite& from_msg);

  public:
  bool IsInitialized() const {
    return true;
  }
  ABSL_ATTRIBUTE_REINITIALIZES void Clear() PROTOBUF_FINAL;
  #if defined(PROTOBUF_CUSTOM_VTABLE)
  private:
  static ::size_t ByteSizeLong(const ::google::protobuf::MessageLite& msg);
  static ::uint8_t* PROTOBUF_NONNULL _InternalSerialize(
      const ::google::protobuf::MessageLite& msg, ::uint8_t* PROTOBUF_NONNULL target,
      ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream);

  public:
  ::size_t ByteSizeLong() const { return ByteSizeLong(*this); }
  ::uint8_t* PROTOBUF_NONNULL _InternalSerialize(
      ::uint8_t* PROTOBUF_NONNULL target,
      ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
    return _InternalSerialize(*this, target, stream);
  }
  #else
  ::size_t ByteSizeLong() const final;
  ::uint8_t* PROTOBUF_NONNULL _InternalSerialize(
      ::uint8_t* PROTOBUF_NONNULL target,
      ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const final;
  #endif
  int GetCachedSize() const { return _impl_._cached_size_.Get(); }

  private:
  void SharedCtor(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  static void SharedDtor(MessageLite& self);
  void InternalSwap(TraceOptions* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.TraceOptions"; }

 protected:
  explicit TraceOptions(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  TraceOptions(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const TraceOptions& from);
  TraceOptions(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, TraceOptions&& from) noexcept
      : TraceOptions(arena) {
    *this = ::std::move(from);
  }
  const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL GetClassData() const PROTOBUF_FINAL;
  static void* PROTOBUF_NONNULL PlacementNew_(
      const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  static constexpr auto InternalNewImpl_();

 public:
  static constexpr auto InternalGenerateClassData_();

  enum : int {
    kMetadataFieldNumber = 6,
    kDistinctIdFieldNumber = 5,
    kModeFieldNumber = 1,
    kInputsFieldNumber = 2,
    kOutputFieldNumber = 3,
    kErrorFieldNumber = 4,
  };
  int metadata_size() const;
  private:
  int _internal_metadata_size() const;

  public:
  void clear_metadata() ;
  const ::google::protobuf::Map<std::string, ::baml_bridge::cffi::v1::TraceMetadataValue>& metadata() const;
  ::google::protobuf::Map<std::string, ::baml_bridge::cffi::v1::TraceMetadataValue>* PROTOBUF_NONNULL mutable_metadata();

  private:
  const ::google::protobuf::Map<std::string, ::baml_bridge::cffi::v1::TraceMetadataValue>& _internal_metadata() const;
  ::google::protobuf::Map<std::string, ::baml_bridge::cffi::v1::TraceMetadataValue>* PROTOBUF_NONNULL _internal_mutable_metadata();

  public:
  bool has_distinct_id() const;
  void clear_distinct_id() ;
  const ::std::string& distinct_id() const;
  template <typename Arg_ = const ::std::string&, typename... Args_>
  void set_distinct_id(Arg_&& arg, Args_... args);
  ::std::string* PROTOBUF_NONNULL mutable_distinct_id();
  [[nodiscard]] ::std::string* PROTOBUF_NULLABLE release_distinct_id();
  void set_allocated_distinct_id(::std::string* PROTOBUF_NULLABLE value);

  private:
  const ::std::string& _internal_distinct_id() const;
  PROTOBUF_ALWAYS_INLINE void _internal_set_distinct_id(const ::std::string& value);
  ::std::string* PROTOBUF_NONNULL _internal_mutable_distinct_id();

  public:
  bool has_mode() const;
  void clear_mode() ;
  ::baml_bridge::cffi::v1::TraceMode mode() const;
  void set_mode(::baml_bridge::cffi::v1::TraceMode value);

  private:
  ::baml_bridge::cffi::v1::TraceMode _internal_mode() const;
  void _internal_set_mode(::baml_bridge::cffi::v1::TraceMode value);

  public:
  bool has_inputs() const;
  void clear_inputs() ;
  bool inputs() const;
  void set_inputs(bool value);

  private:
  bool _internal_inputs() const;
  void _internal_set_inputs(bool value);

  public:
  bool has_output() const;
  void clear_output() ;
  bool output() const;
  void set_output(bool value);

  private:
  bool _internal_output() const;
  void _internal_set_output(bool value);

  public:
  bool has_error() const;
  void clear_error() ;
  bool error() const;
  void set_error(bool value);

  private:
  bool _internal_error() const;
  void _internal_set_error(bool value);

  public:
 private:
  class _Internal;
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<3, 6,
                                   2, 60,
                                   2>
      _table_;

  friend class ::google::protobuf::MessageLite;
  friend class ::google::protobuf::Arena;
  template <typename T>
  friend class ::google::protobuf::Arena::InternalHelper;
  using InternalArenaConstructable_ = void;
  using DestructorSkippable_ = void;
  struct Impl_ {
    inline explicit constexpr Impl_(::google::protobuf::internal::ConstantInitialized) noexcept;
    inline explicit Impl_(
        ::google::protobuf::internal::InternalVisibility visibility,
        ::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
    inline explicit Impl_(
        ::google::protobuf::internal::InternalVisibility visibility,
        ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
        const TraceOptions& from_msg);
    ::google::protobuf::internal::HasBits<1> _has_bits_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::google::protobuf::internal::MapFieldLite<std::string, ::baml_bridge::cffi::v1::TraceMetadataValue> metadata_;
    ::google::protobuf::internal::ArenaStringPtr distinct_id_;
    int mode_;
    bool inputs_;
    bool output_;
    bool error_;
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5finbound_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<33> TraceOptions_class_data_;

class BamlTyArg final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlTyArg() : BamlTyArg(nullptr) {}
  ~BamlTyArg() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlTyArg* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlTyArg));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlTyArg(::google::protobuf::internal::ConstantInitialized);

  inline BamlTyArg(const BamlTyArg& from) : BamlTyArg(nullptr, from) {}
  inline BamlTyArg(BamlTyArg&& from) noexcept
      : BamlTyArg(nullptr, ::std::move(from)) {}
  inline BamlTyArg& operator=(const BamlTyArg& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlTyArg& operator=(BamlTyArg&& from) noexcept {
    if (this == &from) return *this;
    if (::google::protobuf::internal::CanMoveWithInternalSwap(GetArena(), from.GetArena())) {
      InternalSwap(&from);
    } else {
      CopyFrom(from);
    }
    return *this;
  }

  inline const std::string& unknown_fields() const
      ABSL_ATTRIBUTE_LIFETIME_BOUND {
    return _internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString);
  }
  inline std::string* PROTOBUF_NONNULL mutable_unknown_fields()
      ABSL_ATTRIBUTE_LIFETIME_BOUND {
    return _internal_metadata_.mutable_unknown_fields<std::string>();
  }

  static const BamlTyArg& default_instance() {
    return *reinterpret_cast<const BamlTyArg*>(
        &_BamlTyArg_default_instance_);
  }
  static constexpr int kIndexInFileMessages = 6;
  friend void swap(BamlTyArg& a, BamlTyArg& b) { a.Swap(&b); }
  inline void Swap(BamlTyArg* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlTyArg* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlTyArg* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlTyArg>(arena);
  }
  void CopyFrom(const BamlTyArg& from);
  void MergeFrom(const BamlTyArg& from) { BamlTyArg::MergeImpl(*this, from); }

  private:
  static void MergeImpl(::google::protobuf::MessageLite& to_msg,
                        const ::google::protobuf::MessageLite& from_msg);

  public:
  bool IsInitialized() const {
    return true;
  }
  ABSL_ATTRIBUTE_REINITIALIZES void Clear() PROTOBUF_FINAL;
  #if defined(PROTOBUF_CUSTOM_VTABLE)
  private:
  static ::size_t ByteSizeLong(const ::google::protobuf::MessageLite& msg);
  static ::uint8_t* PROTOBUF_NONNULL _InternalSerialize(
      const ::google::protobuf::MessageLite& msg, ::uint8_t* PROTOBUF_NONNULL target,
      ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream);

  public:
  ::size_t ByteSizeLong() const { return ByteSizeLong(*this); }
  ::uint8_t* PROTOBUF_NONNULL _InternalSerialize(
      ::uint8_t* PROTOBUF_NONNULL target,
      ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
    return _InternalSerialize(*this, target, stream);
  }
  #else
  ::size_t ByteSizeLong() const final;
  ::uint8_t* PROTOBUF_NONNULL _InternalSerialize(
      ::uint8_t* PROTOBUF_NONNULL target,
      ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const final;
  #endif
  int GetCachedSize() const { return _impl_._cached_size_.Get(); }

  private:
  void SharedCtor(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  static void SharedDtor(MessageLite& self);
  void InternalSwap(BamlTyArg* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlTyArg"; }

 protected:
  explicit BamlTyArg(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlTyArg(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlTyArg& from);
  BamlTyArg(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlTyArg&& from) noexcept
      : BamlTyArg(arena) {
    *this = ::std::move(from);
  }
  const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL GetClassData() const PROTOBUF_FINAL;
  static void* PROTOBUF_NONNULL PlacementNew_(
      const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  static constexpr auto InternalNewImpl_();

 public:
  static constexpr auto InternalGenerateClassData_();

  enum : int {
    kTypeVarFieldNumber = 1,
    kTypeValueFieldNumber = 2,
  };
  void clear_type_var() ;
  const ::std::string& type_var() const;
  template <typename Arg_ = const ::std::string&, typename... Args_>
  void set_type_var(Arg_&& arg, Args_... args);
  ::std::string* PROTOBUF_NONNULL mutable_type_var();
  [[nodiscard]] ::std::string* PROTOBUF_NULLABLE release_type_var();
  void set_allocated_type_var(::std::string* PROTOBUF_NULLABLE value);

  private:
  const ::std::string& _internal_type_var() const;
  PROTOBUF_ALWAYS_INLINE void _internal_set_type_var(const ::std::string& value);
  ::std::string* PROTOBUF_NONNULL _internal_mutable_type_var();

  public:
  bool has_type_value() const;
  void clear_type_value() ;
  const ::baml_bridge::cffi::v1::BamlTy& type_value() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE release_type_value();
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL mutable_type_value();
  void set_allocated_type_value(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_type_value(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE unsafe_arena_release_type_value();

  private:
  const ::baml_bridge::cffi::v1::BamlTy& _internal_type_value() const;
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL _internal_mutable_type_value();

  public:
 private:
  class _Internal;
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<1, 2,
                                   1, 46,
                                   2>
      _table_;

  friend class ::google::protobuf::MessageLite;
  friend class ::google::protobuf::Arena;
  template <typename T>
  friend class ::google::protobuf::Arena::InternalHelper;
  using InternalArenaConstructable_ = void;
  using DestructorSkippable_ = void;
  struct Impl_ {
    inline explicit constexpr Impl_(::google::protobuf::internal::ConstantInitialized) noexcept;
    inline explicit Impl_(
        ::google::protobuf::internal::InternalVisibility visibility,
        ::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
    inline explicit Impl_(
        ::google::protobuf::internal::InternalVisibility visibility,
        ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
        const BamlTyArg& from_msg);
    ::google::protobuf::internal::HasBits<1> _has_bits_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::google::protobuf::internal::ArenaStringPtr type_var_;
    ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE type_value_;
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5finbound_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<30> BamlTyArg_class_data_;

class TraceSelection final : public ::google::protobuf::MessageLite
 {
 public:
  inline TraceSelection() : TraceSelection(nullptr) {}
  ~TraceSelection() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(TraceSelection* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(TraceSelection));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR TraceSelection(::google::protobuf::internal::ConstantInitialized);

  inline TraceSelection(const TraceSelection& from) : TraceSelection(nullptr, from) {}
  inline TraceSelection(TraceSelection&& from) noexcept
      : TraceSelection(nullptr, ::std::move(from)) {}
  inline TraceSelection& operator=(const TraceSelection& from) {
    CopyFrom(from);
    return *this;
  }
  inline TraceSelection& operator=(TraceSelection&& from) noexcept {
    if (this == &from) return *this;
    if (::google::protobuf::internal::CanMoveWithInternalSwap(GetArena(), from.GetArena())) {
      InternalSwap(&from);
    } else {
      CopyFrom(from);
    }
    return *this;
  }

  inline const std::string& unknown_fields() const
      ABSL_ATTRIBUTE_LIFETIME_BOUND {
    return _internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString);
  }
  inline std::string* PROTOBUF_NONNULL mutable_unknown_fields()
      ABSL_ATTRIBUTE_LIFETIME_BOUND {
    return _internal_metadata_.mutable_unknown_fields<std::string>();
  }

  static const TraceSelection& default_instance() {
    return *reinterpret_cast<const TraceSelection*>(
        &_TraceSelection_default_instance_);
  }
  enum SelectionCase {
    kOptions = 1,
    kReservation = 2,
    SELECTION_NOT_SET = 0,
  };
  static constexpr int kIndexInFileMessages = 9;
  friend void swap(TraceSelection& a, TraceSelection& b) { a.Swap(&b); }
  inline void Swap(TraceSelection* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(TraceSelection* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  TraceSelection* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<TraceSelection>(arena);
  }
  void CopyFrom(const TraceSelection& from);
  void MergeFrom(const TraceSelection& from) { TraceSelection::MergeImpl(*this, from); }

  private:
  static void MergeImpl(::google::protobuf::MessageLite& to_msg,
                        const ::google::protobuf::MessageLite& from_msg);

  public:
  bool IsInitialized() const {
    return true;
  }
  ABSL_ATTRIBUTE_REINITIALIZES void Clear() PROTOBUF_FINAL;
  #if defined(PROTOBUF_CUSTOM_VTABLE)
  private:
  static ::size_t ByteSizeLong(const ::google::protobuf::MessageLite& msg);
  static ::uint8_t* PROTOBUF_NONNULL _InternalSerialize(
      const ::google::protobuf::MessageLite& msg, ::uint8_t* PROTOBUF_NONNULL target,
      ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream);

  public:
  ::size_t ByteSizeLong() const { return ByteSizeLong(*this); }
  ::uint8_t* PROTOBUF_NONNULL _InternalSerialize(
      ::uint8_t* PROTOBUF_NONNULL target,
      ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
    return _InternalSerialize(*this, target, stream);
  }
  #else
  ::size_t ByteSizeLong() const final;
  ::uint8_t* PROTOBUF_NONNULL _InternalSerialize(
      ::uint8_t* PROTOBUF_NONNULL target,
      ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const final;
  #endif
  int GetCachedSize() const { return _impl_._cached_size_.Get(); }

  private:
  void SharedCtor(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  static void SharedDtor(MessageLite& self);
  void InternalSwap(TraceSelection* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.TraceSelection"; }

 protected:
  explicit TraceSelection(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  TraceSelection(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const TraceSelection& from);
  TraceSelection(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, TraceSelection&& from) noexcept
      : TraceSelection(arena) {
    *this = ::std::move(from);
  }
  const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL GetClassData() const PROTOBUF_FINAL;
  static void* PROTOBUF_NONNULL PlacementNew_(
      const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  static constexpr auto InternalNewImpl_();

 public:
  static constexpr auto InternalGenerateClassData_();

  enum : int {
    kOptionsFieldNumber = 1,
    kReservationFieldNumber = 2,
  };
  bool has_options() const;
  private:
  bool _internal_has_options() const;

  public:
  void clear_options() ;
  const ::baml_bridge::cffi::v1::TraceOptions& options() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::TraceOptions* PROTOBUF_NULLABLE release_options();
  ::baml_bridge::cffi::v1::TraceOptions* PROTOBUF_NONNULL mutable_options();
  void set_allocated_options(::baml_bridge::cffi::v1::TraceOptions* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_options(::baml_bridge::cffi::v1::TraceOptions* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::TraceOptions* PROTOBUF_NULLABLE unsafe_arena_release_options();

  private:
  const ::baml_bridge::cffi::v1::TraceOptions& _internal_options() const;
  ::baml_bridge::cffi::v1::TraceOptions* PROTOBUF_NONNULL _internal_mutable_options();

  public:
  bool has_reservation() const;
  void clear_reservation() ;
  ::uint64_t reservation() const;
  void set_reservation(::uint64_t value);

  private:
  ::uint64_t _internal_reservation() const;
  void _internal_set_reservation(::uint64_t value);

  public:
  void clear_selection();
  SelectionCase selection_case() const;
 private:
  class _Internal;
  void set_has_options();
  void set_has_reservation();
  inline bool has_selection() const;
  inline void clear_has_selection();
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<0, 2,
                                   1, 0,
                                   2>
      _table_;

  friend class ::google::protobuf::MessageLite;
  friend class ::google::protobuf::Arena;
  template <typename T>
  friend class ::google::protobuf::Arena::InternalHelper;
  using InternalArenaConstructable_ = void;
  using DestructorSkippable_ = void;
  struct Impl_ {
    inline explicit constexpr Impl_(::google::protobuf::internal::ConstantInitialized) noexcept;
    inline explicit Impl_(
        ::google::protobuf::internal::InternalVisibility visibility,
        ::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
    inline explicit Impl_(
        ::google::protobuf::internal::InternalVisibility visibility,
        ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
        const TraceSelection& from_msg);
    union SelectionUnion {
      constexpr SelectionUnion() : _constinit_{} {}
      ::google::protobuf::internal::ConstantInitialized _constinit_;
      ::baml_bridge::cffi::v1::TraceOptions* PROTOBUF_NULLABLE options_;
      ::uint64_t reservation_;
    } selection_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::uint32_t _oneof_case_[1];
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5finbound_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<35> TraceSelection_class_data_;

class InboundClassValue final : public ::google::protobuf::MessageLite
 {
 public:
  inline InboundClassValue() : InboundClassValue(nullptr) {}
  ~InboundClassValue() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(InboundClassValue* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(InboundClassValue));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR InboundClassValue(::google::protobuf::internal::ConstantInitialized);

  inline InboundClassValue(const InboundClassValue& from) : InboundClassValue(nullptr, from) {}
  inline InboundClassValue(InboundClassValue&& from) noexcept
      : InboundClassValue(nullptr, ::std::move(from)) {}
  inline InboundClassValue& operator=(const InboundClassValue& from) {
    CopyFrom(from);
    return *this;
  }
  inline InboundClassValue& operator=(InboundClassValue&& from) noexcept {
    if (this == &from) return *this;
    if (::google::protobuf::internal::CanMoveWithInternalSwap(GetArena(), from.GetArena())) {
      InternalSwap(&from);
    } else {
      CopyFrom(from);
    }
    return *this;
  }

  inline const std::string& unknown_fields() const
      ABSL_ATTRIBUTE_LIFETIME_BOUND {
    return _internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString);
  }
  inline std::string* PROTOBUF_NONNULL mutable_unknown_fields()
      ABSL_ATTRIBUTE_LIFETIME_BOUND {
    return _internal_metadata_.mutable_unknown_fields<std::string>();
  }

  static const InboundClassValue& default_instance() {
    return *reinterpret_cast<const InboundClassValue*>(
        &_InboundClassValue_default_instance_);
  }
  static constexpr int kIndexInFileMessages = 4;
  friend void swap(InboundClassValue& a, InboundClassValue& b) { a.Swap(&b); }
  inline void Swap(InboundClassValue* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(InboundClassValue* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  InboundClassValue* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<InboundClassValue>(arena);
  }
  void CopyFrom(const InboundClassValue& from);
  void MergeFrom(const InboundClassValue& from) { InboundClassValue::MergeImpl(*this, from); }

  private:
  static void MergeImpl(::google::protobuf::MessageLite& to_msg,
                        const ::google::protobuf::MessageLite& from_msg);

  public:
  bool IsInitialized() const {
    return true;
  }
  ABSL_ATTRIBUTE_REINITIALIZES void Clear() PROTOBUF_FINAL;
  #if defined(PROTOBUF_CUSTOM_VTABLE)
  private:
  static ::size_t ByteSizeLong(const ::google::protobuf::MessageLite& msg);
  static ::uint8_t* PROTOBUF_NONNULL _InternalSerialize(
      const ::google::protobuf::MessageLite& msg, ::uint8_t* PROTOBUF_NONNULL target,
      ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream);

  public:
  ::size_t ByteSizeLong() const { return ByteSizeLong(*this); }
  ::uint8_t* PROTOBUF_NONNULL _InternalSerialize(
      ::uint8_t* PROTOBUF_NONNULL target,
      ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
    return _InternalSerialize(*this, target, stream);
  }
  #else
  ::size_t ByteSizeLong() const final;
  ::uint8_t* PROTOBUF_NONNULL _InternalSerialize(
      ::uint8_t* PROTOBUF_NONNULL target,
      ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const final;
  #endif
  int GetCachedSize() const { return _impl_._cached_size_.Get(); }

  private:
  void SharedCtor(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  static void SharedDtor(MessageLite& self);
  void InternalSwap(InboundClassValue* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.InboundClassValue"; }

 protected:
  explicit InboundClassValue(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  InboundClassValue(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const InboundClassValue& from);
  InboundClassValue(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, InboundClassValue&& from) noexcept
      : InboundClassValue(arena) {
    *this = ::std::move(from);
  }
  const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL GetClassData() const PROTOBUF_FINAL;
  static void* PROTOBUF_NONNULL PlacementNew_(
      const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  static constexpr auto InternalNewImpl_();

 public:
  static constexpr auto InternalGenerateClassData_();

  enum : int {
    kFieldsFieldNumber = 2,
  };
  int fields_size() const;
  private:
  int _internal_fields_size() const;

  public:
  void clear_fields() ;
  ::baml_bridge::cffi::v1::InboundMapEntry* PROTOBUF_NONNULL mutable_fields(int index);
  ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::InboundMapEntry>* PROTOBUF_NONNULL mutable_fields();

  private:
  const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::InboundMapEntry>& _internal_fields() const;
  ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::InboundMapEntry>* PROTOBUF_NONNULL _internal_mutable_fields();
  public:
  const ::baml_bridge::cffi::v1::InboundMapEntry& fields(int index) const;
  ::baml_bridge::cffi::v1::InboundMapEntry* PROTOBUF_NONNULL add_fields();
  const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::InboundMapEntry>& fields() const;
 private:
  class _Internal;
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<0, 1,
                                   1, 0,
                                   2>
      _table_;

  friend class ::google::protobuf::MessageLite;
  friend class ::google::protobuf::Arena;
  template <typename T>
  friend class ::google::protobuf::Arena::InternalHelper;
  using InternalArenaConstructable_ = void;
  using DestructorSkippable_ = void;
  struct Impl_ {
    inline explicit constexpr Impl_(::google::protobuf::internal::ConstantInitialized) noexcept;
    inline explicit Impl_(
        ::google::protobuf::internal::InternalVisibility visibility,
        ::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
    inline explicit Impl_(
        ::google::protobuf::internal::InternalVisibility visibility,
        ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
        const InboundClassValue& from_msg);
    ::google::protobuf::RepeatedPtrField< ::baml_bridge::cffi::v1::InboundMapEntry > fields_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5finbound_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<38> InboundClassValue_class_data_;

class InboundListValue final : public ::google::protobuf::MessageLite
 {
 public:
  inline InboundListValue() : InboundListValue(nullptr) {}
  ~InboundListValue() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(InboundListValue* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(InboundListValue));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR InboundListValue(::google::protobuf::internal::ConstantInitialized);

  inline InboundListValue(const InboundListValue& from) : InboundListValue(nullptr, from) {}
  inline InboundListValue(InboundListValue&& from) noexcept
      : InboundListValue(nullptr, ::std::move(from)) {}
  inline InboundListValue& operator=(const InboundListValue& from) {
    CopyFrom(from);
    return *this;
  }
  inline InboundListValue& operator=(InboundListValue&& from) noexcept {
    if (this == &from) return *this;
    if (::google::protobuf::internal::CanMoveWithInternalSwap(GetArena(), from.GetArena())) {
      InternalSwap(&from);
    } else {
      CopyFrom(from);
    }
    return *this;
  }

  inline const std::string& unknown_fields() const
      ABSL_ATTRIBUTE_LIFETIME_BOUND {
    return _internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString);
  }
  inline std::string* PROTOBUF_NONNULL mutable_unknown_fields()
      ABSL_ATTRIBUTE_LIFETIME_BOUND {
    return _internal_metadata_.mutable_unknown_fields<std::string>();
  }

  static const InboundListValue& default_instance() {
    return *reinterpret_cast<const InboundListValue*>(
        &_InboundListValue_default_instance_);
  }
  static constexpr int kIndexInFileMessages = 1;
  friend void swap(InboundListValue& a, InboundListValue& b) { a.Swap(&b); }
  inline void Swap(InboundListValue* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(InboundListValue* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  InboundListValue* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<InboundListValue>(arena);
  }
  void CopyFrom(const InboundListValue& from);
  void MergeFrom(const InboundListValue& from) { InboundListValue::MergeImpl(*this, from); }

  private:
  static void MergeImpl(::google::protobuf::MessageLite& to_msg,
                        const ::google::protobuf::MessageLite& from_msg);

  public:
  bool IsInitialized() const {
    return true;
  }
  ABSL_ATTRIBUTE_REINITIALIZES void Clear() PROTOBUF_FINAL;
  #if defined(PROTOBUF_CUSTOM_VTABLE)
  private:
  static ::size_t ByteSizeLong(const ::google::protobuf::MessageLite& msg);
  static ::uint8_t* PROTOBUF_NONNULL _InternalSerialize(
      const ::google::protobuf::MessageLite& msg, ::uint8_t* PROTOBUF_NONNULL target,
      ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream);

  public:
  ::size_t ByteSizeLong() const { return ByteSizeLong(*this); }
  ::uint8_t* PROTOBUF_NONNULL _InternalSerialize(
      ::uint8_t* PROTOBUF_NONNULL target,
      ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
    return _InternalSerialize(*this, target, stream);
  }
  #else
  ::size_t ByteSizeLong() const final;
  ::uint8_t* PROTOBUF_NONNULL _InternalSerialize(
      ::uint8_t* PROTOBUF_NONNULL target,
      ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const final;
  #endif
  int GetCachedSize() const { return _impl_._cached_size_.Get(); }

  private:
  void SharedCtor(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  static void SharedDtor(MessageLite& self);
  void InternalSwap(InboundListValue* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.InboundListValue"; }

 protected:
  explicit InboundListValue(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  InboundListValue(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const InboundListValue& from);
  InboundListValue(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, InboundListValue&& from) noexcept
      : InboundListValue(arena) {
    *this = ::std::move(from);
  }
  const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL GetClassData() const PROTOBUF_FINAL;
  static void* PROTOBUF_NONNULL PlacementNew_(
      const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  static constexpr auto InternalNewImpl_();

 public:
  static constexpr auto InternalGenerateClassData_();

  enum : int {
    kValuesFieldNumber = 1,
  };
  int values_size() const;
  private:
  int _internal_values_size() const;

  public:
  void clear_values() ;
  ::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NONNULL mutable_values(int index);
  ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::InboundValue>* PROTOBUF_NONNULL mutable_values();

  private:
  const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::InboundValue>& _internal_values() const;
  ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::InboundValue>* PROTOBUF_NONNULL _internal_mutable_values();
  public:
  const ::baml_bridge::cffi::v1::InboundValue& values(int index) const;
  ::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NONNULL add_values();
  const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::InboundValue>& values() const;
 private:
  class _Internal;
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<0, 1,
                                   1, 0,
                                   2>
      _table_;

  friend class ::google::protobuf::MessageLite;
  friend class ::google::protobuf::Arena;
  template <typename T>
  friend class ::google::protobuf::Arena::InternalHelper;
  using InternalArenaConstructable_ = void;
  using DestructorSkippable_ = void;
  struct Impl_ {
    inline explicit constexpr Impl_(::google::protobuf::internal::ConstantInitialized) noexcept;
    inline explicit Impl_(
        ::google::protobuf::internal::InternalVisibility visibility,
        ::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
    inline explicit Impl_(
        ::google::protobuf::internal::InternalVisibility visibility,
        ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
        const InboundListValue& from_msg);
    ::google::protobuf::RepeatedPtrField< ::baml_bridge::cffi::v1::InboundValue > values_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5finbound_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<37> InboundListValue_class_data_;

class InboundMapEntry final : public ::google::protobuf::MessageLite
 {
 public:
  inline InboundMapEntry() : InboundMapEntry(nullptr) {}
  ~InboundMapEntry() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(InboundMapEntry* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(InboundMapEntry));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR InboundMapEntry(::google::protobuf::internal::ConstantInitialized);

  inline InboundMapEntry(const InboundMapEntry& from) : InboundMapEntry(nullptr, from) {}
  inline InboundMapEntry(InboundMapEntry&& from) noexcept
      : InboundMapEntry(nullptr, ::std::move(from)) {}
  inline InboundMapEntry& operator=(const InboundMapEntry& from) {
    CopyFrom(from);
    return *this;
  }
  inline InboundMapEntry& operator=(InboundMapEntry&& from) noexcept {
    if (this == &from) return *this;
    if (::google::protobuf::internal::CanMoveWithInternalSwap(GetArena(), from.GetArena())) {
      InternalSwap(&from);
    } else {
      CopyFrom(from);
    }
    return *this;
  }

  inline const std::string& unknown_fields() const
      ABSL_ATTRIBUTE_LIFETIME_BOUND {
    return _internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString);
  }
  inline std::string* PROTOBUF_NONNULL mutable_unknown_fields()
      ABSL_ATTRIBUTE_LIFETIME_BOUND {
    return _internal_metadata_.mutable_unknown_fields<std::string>();
  }

  static const InboundMapEntry& default_instance() {
    return *reinterpret_cast<const InboundMapEntry*>(
        &_InboundMapEntry_default_instance_);
  }
  enum KeyCase {
    kStringKey = 1,
    kIntKey = 2,
    kBoolKey = 3,
    kEnumKey = 5,
    KEY_NOT_SET = 0,
  };
  static constexpr int kIndexInFileMessages = 3;
  friend void swap(InboundMapEntry& a, InboundMapEntry& b) { a.Swap(&b); }
  inline void Swap(InboundMapEntry* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(InboundMapEntry* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  InboundMapEntry* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<InboundMapEntry>(arena);
  }
  void CopyFrom(const InboundMapEntry& from);
  void MergeFrom(const InboundMapEntry& from) { InboundMapEntry::MergeImpl(*this, from); }

  private:
  static void MergeImpl(::google::protobuf::MessageLite& to_msg,
                        const ::google::protobuf::MessageLite& from_msg);

  public:
  bool IsInitialized() const {
    return true;
  }
  ABSL_ATTRIBUTE_REINITIALIZES void Clear() PROTOBUF_FINAL;
  #if defined(PROTOBUF_CUSTOM_VTABLE)
  private:
  static ::size_t ByteSizeLong(const ::google::protobuf::MessageLite& msg);
  static ::uint8_t* PROTOBUF_NONNULL _InternalSerialize(
      const ::google::protobuf::MessageLite& msg, ::uint8_t* PROTOBUF_NONNULL target,
      ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream);

  public:
  ::size_t ByteSizeLong() const { return ByteSizeLong(*this); }
  ::uint8_t* PROTOBUF_NONNULL _InternalSerialize(
      ::uint8_t* PROTOBUF_NONNULL target,
      ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
    return _InternalSerialize(*this, target, stream);
  }
  #else
  ::size_t ByteSizeLong() const final;
  ::uint8_t* PROTOBUF_NONNULL _InternalSerialize(
      ::uint8_t* PROTOBUF_NONNULL target,
      ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const final;
  #endif
  int GetCachedSize() const { return _impl_._cached_size_.Get(); }

  private:
  void SharedCtor(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  static void SharedDtor(MessageLite& self);
  void InternalSwap(InboundMapEntry* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.InboundMapEntry"; }

 protected:
  explicit InboundMapEntry(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  InboundMapEntry(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const InboundMapEntry& from);
  InboundMapEntry(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, InboundMapEntry&& from) noexcept
      : InboundMapEntry(arena) {
    *this = ::std::move(from);
  }
  const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL GetClassData() const PROTOBUF_FINAL;
  static void* PROTOBUF_NONNULL PlacementNew_(
      const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  static constexpr auto InternalNewImpl_();

 public:
  static constexpr auto InternalGenerateClassData_();

  enum : int {
    kValueFieldNumber = 6,
    kStringKeyFieldNumber = 1,
    kIntKeyFieldNumber = 2,
    kBoolKeyFieldNumber = 3,
    kEnumKeyFieldNumber = 5,
  };
  bool has_value() const;
  void clear_value() ;
  const ::baml_bridge::cffi::v1::InboundValue& value() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NULLABLE release_value();
  ::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NONNULL mutable_value();
  void set_allocated_value(::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_value(::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NULLABLE unsafe_arena_release_value();

  private:
  const ::baml_bridge::cffi::v1::InboundValue& _internal_value() const;
  ::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NONNULL _internal_mutable_value();

  public:
  bool has_string_key() const;
  void clear_string_key() ;
  const ::std::string& string_key() const;
  template <typename Arg_ = const ::std::string&, typename... Args_>
  void set_string_key(Arg_&& arg, Args_... args);
  ::std::string* PROTOBUF_NONNULL mutable_string_key();
  [[nodiscard]] ::std::string* PROTOBUF_NULLABLE release_string_key();
  void set_allocated_string_key(::std::string* PROTOBUF_NULLABLE value);

  private:
  const ::std::string& _internal_string_key() const;
  PROTOBUF_ALWAYS_INLINE void _internal_set_string_key(const ::std::string& value);
  ::std::string* PROTOBUF_NONNULL _internal_mutable_string_key();

  public:
  bool has_int_key() const;
  void clear_int_key() ;
  ::int64_t int_key() const;
  void set_int_key(::int64_t value);

  private:
  ::int64_t _internal_int_key() const;
  void _internal_set_int_key(::int64_t value);

  public:
  bool has_bool_key() const;
  void clear_bool_key() ;
  bool bool_key() const;
  void set_bool_key(bool value);

  private:
  bool _internal_bool_key() const;
  void _internal_set_bool_key(bool value);

  public:
  bool has_enum_key() const;
  private:
  bool _internal_has_enum_key() const;

  public:
  void clear_enum_key() ;
  const ::baml_bridge::cffi::v1::InboundEnumValue& enum_key() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::InboundEnumValue* PROTOBUF_NULLABLE release_enum_key();
  ::baml_bridge::cffi::v1::InboundEnumValue* PROTOBUF_NONNULL mutable_enum_key();
  void set_allocated_enum_key(::baml_bridge::cffi::v1::InboundEnumValue* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_enum_key(::baml_bridge::cffi::v1::InboundEnumValue* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::InboundEnumValue* PROTOBUF_NULLABLE unsafe_arena_release_enum_key();

  private:
  const ::baml_bridge::cffi::v1::InboundEnumValue& _internal_enum_key() const;
  ::baml_bridge::cffi::v1::InboundEnumValue* PROTOBUF_NONNULL _internal_mutable_enum_key();

  public:
  void clear_key();
  KeyCase key_case() const;
 private:
  class _Internal;
  void set_has_string_key();
  void set_has_int_key();
  void set_has_bool_key();
  void set_has_enum_key();
  inline bool has_key() const;
  inline void clear_has_key();
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<0, 5,
                                   2, 54,
                                   2>
      _table_;

  friend class ::google::protobuf::MessageLite;
  friend class ::google::protobuf::Arena;
  template <typename T>
  friend class ::google::protobuf::Arena::InternalHelper;
  using InternalArenaConstructable_ = void;
  using DestructorSkippable_ = void;
  struct Impl_ {
    inline explicit constexpr Impl_(::google::protobuf::internal::ConstantInitialized) noexcept;
    inline explicit Impl_(
        ::google::protobuf::internal::InternalVisibility visibility,
        ::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
    inline explicit Impl_(
        ::google::protobuf::internal::InternalVisibility visibility,
        ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
        const InboundMapEntry& from_msg);
    ::google::protobuf::internal::HasBits<1> _has_bits_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NULLABLE value_;
    union KeyUnion {
      constexpr KeyUnion() : _constinit_{} {}
      ::google::protobuf::internal::ConstantInitialized _constinit_;
      ::google::protobuf::internal::ArenaStringPtr string_key_;
      ::int64_t int_key_;
      bool bool_key_;
      ::baml_bridge::cffi::v1::InboundEnumValue* PROTOBUF_NULLABLE enum_key_;
    } key_;
    ::uint32_t _oneof_case_[1];
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5finbound_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<36> InboundMapEntry_class_data_;

class InboundMapValue final : public ::google::protobuf::MessageLite
 {
 public:
  inline InboundMapValue() : InboundMapValue(nullptr) {}
  ~InboundMapValue() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(InboundMapValue* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(InboundMapValue));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR InboundMapValue(::google::protobuf::internal::ConstantInitialized);

  inline InboundMapValue(const InboundMapValue& from) : InboundMapValue(nullptr, from) {}
  inline InboundMapValue(InboundMapValue&& from) noexcept
      : InboundMapValue(nullptr, ::std::move(from)) {}
  inline InboundMapValue& operator=(const InboundMapValue& from) {
    CopyFrom(from);
    return *this;
  }
  inline InboundMapValue& operator=(InboundMapValue&& from) noexcept {
    if (this == &from) return *this;
    if (::google::protobuf::internal::CanMoveWithInternalSwap(GetArena(), from.GetArena())) {
      InternalSwap(&from);
    } else {
      CopyFrom(from);
    }
    return *this;
  }

  inline const std::string& unknown_fields() const
      ABSL_ATTRIBUTE_LIFETIME_BOUND {
    return _internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString);
  }
  inline std::string* PROTOBUF_NONNULL mutable_unknown_fields()
      ABSL_ATTRIBUTE_LIFETIME_BOUND {
    return _internal_metadata_.mutable_unknown_fields<std::string>();
  }

  static const InboundMapValue& default_instance() {
    return *reinterpret_cast<const InboundMapValue*>(
        &_InboundMapValue_default_instance_);
  }
  static constexpr int kIndexInFileMessages = 2;
  friend void swap(InboundMapValue& a, InboundMapValue& b) { a.Swap(&b); }
  inline void Swap(InboundMapValue* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(InboundMapValue* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  InboundMapValue* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<InboundMapValue>(arena);
  }
  void CopyFrom(const InboundMapValue& from);
  void MergeFrom(const InboundMapValue& from) { InboundMapValue::MergeImpl(*this, from); }

  private:
  static void MergeImpl(::google::protobuf::MessageLite& to_msg,
                        const ::google::protobuf::MessageLite& from_msg);

  public:
  bool IsInitialized() const {
    return true;
  }
  ABSL_ATTRIBUTE_REINITIALIZES void Clear() PROTOBUF_FINAL;
  #if defined(PROTOBUF_CUSTOM_VTABLE)
  private:
  static ::size_t ByteSizeLong(const ::google::protobuf::MessageLite& msg);
  static ::uint8_t* PROTOBUF_NONNULL _InternalSerialize(
      const ::google::protobuf::MessageLite& msg, ::uint8_t* PROTOBUF_NONNULL target,
      ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream);

  public:
  ::size_t ByteSizeLong() const { return ByteSizeLong(*this); }
  ::uint8_t* PROTOBUF_NONNULL _InternalSerialize(
      ::uint8_t* PROTOBUF_NONNULL target,
      ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
    return _InternalSerialize(*this, target, stream);
  }
  #else
  ::size_t ByteSizeLong() const final;
  ::uint8_t* PROTOBUF_NONNULL _InternalSerialize(
      ::uint8_t* PROTOBUF_NONNULL target,
      ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const final;
  #endif
  int GetCachedSize() const { return _impl_._cached_size_.Get(); }

  private:
  void SharedCtor(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  static void SharedDtor(MessageLite& self);
  void InternalSwap(InboundMapValue* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.InboundMapValue"; }

 protected:
  explicit InboundMapValue(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  InboundMapValue(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const InboundMapValue& from);
  InboundMapValue(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, InboundMapValue&& from) noexcept
      : InboundMapValue(arena) {
    *this = ::std::move(from);
  }
  const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL GetClassData() const PROTOBUF_FINAL;
  static void* PROTOBUF_NONNULL PlacementNew_(
      const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  static constexpr auto InternalNewImpl_();

 public:
  static constexpr auto InternalGenerateClassData_();

  enum : int {
    kEntriesFieldNumber = 1,
  };
  int entries_size() const;
  private:
  int _internal_entries_size() const;

  public:
  void clear_entries() ;
  ::baml_bridge::cffi::v1::InboundMapEntry* PROTOBUF_NONNULL mutable_entries(int index);
  ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::InboundMapEntry>* PROTOBUF_NONNULL mutable_entries();

  private:
  const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::InboundMapEntry>& _internal_entries() const;
  ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::InboundMapEntry>* PROTOBUF_NONNULL _internal_mutable_entries();
  public:
  const ::baml_bridge::cffi::v1::InboundMapEntry& entries(int index) const;
  ::baml_bridge::cffi::v1::InboundMapEntry* PROTOBUF_NONNULL add_entries();
  const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::InboundMapEntry>& entries() const;
 private:
  class _Internal;
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<0, 1,
                                   1, 0,
                                   2>
      _table_;

  friend class ::google::protobuf::MessageLite;
  friend class ::google::protobuf::Arena;
  template <typename T>
  friend class ::google::protobuf::Arena::InternalHelper;
  using InternalArenaConstructable_ = void;
  using DestructorSkippable_ = void;
  struct Impl_ {
    inline explicit constexpr Impl_(::google::protobuf::internal::ConstantInitialized) noexcept;
    inline explicit Impl_(
        ::google::protobuf::internal::InternalVisibility visibility,
        ::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
    inline explicit Impl_(
        ::google::protobuf::internal::InternalVisibility visibility,
        ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
        const InboundMapValue& from_msg);
    ::google::protobuf::RepeatedPtrField< ::baml_bridge::cffi::v1::InboundMapEntry > entries_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5finbound_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<36> InboundMapValue_class_data_;

class InboundValue final : public ::google::protobuf::MessageLite
 {
 public:
  inline InboundValue() : InboundValue(nullptr) {}
  ~InboundValue() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(InboundValue* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(InboundValue));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR InboundValue(::google::protobuf::internal::ConstantInitialized);

  inline InboundValue(const InboundValue& from) : InboundValue(nullptr, from) {}
  inline InboundValue(InboundValue&& from) noexcept
      : InboundValue(nullptr, ::std::move(from)) {}
  inline InboundValue& operator=(const InboundValue& from) {
    CopyFrom(from);
    return *this;
  }
  inline InboundValue& operator=(InboundValue&& from) noexcept {
    if (this == &from) return *this;
    if (::google::protobuf::internal::CanMoveWithInternalSwap(GetArena(), from.GetArena())) {
      InternalSwap(&from);
    } else {
      CopyFrom(from);
    }
    return *this;
  }

  inline const std::string& unknown_fields() const
      ABSL_ATTRIBUTE_LIFETIME_BOUND {
    return _internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString);
  }
  inline std::string* PROTOBUF_NONNULL mutable_unknown_fields()
      ABSL_ATTRIBUTE_LIFETIME_BOUND {
    return _internal_metadata_.mutable_unknown_fields<std::string>();
  }

  static const InboundValue& default_instance() {
    return *reinterpret_cast<const InboundValue*>(
        &_InboundValue_default_instance_);
  }
  enum ValueCase {
    kStringValue = 2,
    kIntValue = 3,
    kFloatValue = 4,
    kBoolValue = 5,
    kListValue = 6,
    kMapValue = 7,
    kClassValue = 8,
    kEnumValue = 9,
    kHandle = 10,
    kUint8ArrayValue = 11,
    kBigintValue = 12,
    kTyValue = 13,
    kMediaValue = 15,
    kPromptAstValue = 16,
    kJsNumberValue = 17,
    VALUE_NOT_SET = 0,
  };
  static constexpr int kIndexInFileMessages = 0;
  friend void swap(InboundValue& a, InboundValue& b) { a.Swap(&b); }
  inline void Swap(InboundValue* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(InboundValue* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  InboundValue* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<InboundValue>(arena);
  }
  void CopyFrom(const InboundValue& from);
  void MergeFrom(const InboundValue& from) { InboundValue::MergeImpl(*this, from); }

  private:
  static void MergeImpl(::google::protobuf::MessageLite& to_msg,
                        const ::google::protobuf::MessageLite& from_msg);

  public:
  bool IsInitialized() const {
    return true;
  }
  ABSL_ATTRIBUTE_REINITIALIZES void Clear() PROTOBUF_FINAL;
  #if defined(PROTOBUF_CUSTOM_VTABLE)
  private:
  static ::size_t ByteSizeLong(const ::google::protobuf::MessageLite& msg);
  static ::uint8_t* PROTOBUF_NONNULL _InternalSerialize(
      const ::google::protobuf::MessageLite& msg, ::uint8_t* PROTOBUF_NONNULL target,
      ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream);

  public:
  ::size_t ByteSizeLong() const { return ByteSizeLong(*this); }
  ::uint8_t* PROTOBUF_NONNULL _InternalSerialize(
      ::uint8_t* PROTOBUF_NONNULL target,
      ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
    return _InternalSerialize(*this, target, stream);
  }
  #else
  ::size_t ByteSizeLong() const final;
  ::uint8_t* PROTOBUF_NONNULL _InternalSerialize(
      ::uint8_t* PROTOBUF_NONNULL target,
      ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const final;
  #endif
  int GetCachedSize() const { return _impl_._cached_size_.Get(); }

  private:
  void SharedCtor(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  static void SharedDtor(MessageLite& self);
  void InternalSwap(InboundValue* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.InboundValue"; }

 protected:
  explicit InboundValue(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  InboundValue(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const InboundValue& from);
  InboundValue(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, InboundValue&& from) noexcept
      : InboundValue(arena) {
    *this = ::std::move(from);
  }
  const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL GetClassData() const PROTOBUF_FINAL;
  static void* PROTOBUF_NONNULL PlacementNew_(
      const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  static constexpr auto InternalNewImpl_();

 public:
  static constexpr auto InternalGenerateClassData_();

  enum : int {
    kValueTypeFieldNumber = 1,
    kStringValueFieldNumber = 2,
    kIntValueFieldNumber = 3,
    kFloatValueFieldNumber = 4,
    kBoolValueFieldNumber = 5,
    kListValueFieldNumber = 6,
    kMapValueFieldNumber = 7,
    kClassValueFieldNumber = 8,
    kEnumValueFieldNumber = 9,
    kHandleFieldNumber = 10,
    kUint8ArrayValueFieldNumber = 11,
    kBigintValueFieldNumber = 12,
    kTyValueFieldNumber = 13,
    kMediaValueFieldNumber = 15,
    kPromptAstValueFieldNumber = 16,
    kJsNumberValueFieldNumber = 17,
  };
  bool has_value_type() const;
  void clear_value_type() ;
  const ::baml_bridge::cffi::v1::BamlTy& value_type() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE release_value_type();
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL mutable_value_type();
  void set_allocated_value_type(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_value_type(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE unsafe_arena_release_value_type();

  private:
  const ::baml_bridge::cffi::v1::BamlTy& _internal_value_type() const;
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL _internal_mutable_value_type();

  public:
  bool has_string_value() const;
  void clear_string_value() ;
  const ::std::string& string_value() const;
  template <typename Arg_ = const ::std::string&, typename... Args_>
  void set_string_value(Arg_&& arg, Args_... args);
  ::std::string* PROTOBUF_NONNULL mutable_string_value();
  [[nodiscard]] ::std::string* PROTOBUF_NULLABLE release_string_value();
  void set_allocated_string_value(::std::string* PROTOBUF_NULLABLE value);

  private:
  const ::std::string& _internal_string_value() const;
  PROTOBUF_ALWAYS_INLINE void _internal_set_string_value(const ::std::string& value);
  ::std::string* PROTOBUF_NONNULL _internal_mutable_string_value();

  public:
  bool has_int_value() const;
  void clear_int_value() ;
  ::int64_t int_value() const;
  void set_int_value(::int64_t value);

  private:
  ::int64_t _internal_int_value() const;
  void _internal_set_int_value(::int64_t value);

  public:
  bool has_float_value() const;
  void clear_float_value() ;
  double float_value() const;
  void set_float_value(double value);

  private:
  double _internal_float_value() const;
  void _internal_set_float_value(double value);

  public:
  bool has_bool_value() const;
  void clear_bool_value() ;
  bool bool_value() const;
  void set_bool_value(bool value);

  private:
  bool _internal_bool_value() const;
  void _internal_set_bool_value(bool value);

  public:
  bool has_list_value() const;
  private:
  bool _internal_has_list_value() const;

  public:
  void clear_list_value() ;
  const ::baml_bridge::cffi::v1::InboundListValue& list_value() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::InboundListValue* PROTOBUF_NULLABLE release_list_value();
  ::baml_bridge::cffi::v1::InboundListValue* PROTOBUF_NONNULL mutable_list_value();
  void set_allocated_list_value(::baml_bridge::cffi::v1::InboundListValue* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_list_value(::baml_bridge::cffi::v1::InboundListValue* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::InboundListValue* PROTOBUF_NULLABLE unsafe_arena_release_list_value();

  private:
  const ::baml_bridge::cffi::v1::InboundListValue& _internal_list_value() const;
  ::baml_bridge::cffi::v1::InboundListValue* PROTOBUF_NONNULL _internal_mutable_list_value();

  public:
  bool has_map_value() const;
  private:
  bool _internal_has_map_value() const;

  public:
  void clear_map_value() ;
  const ::baml_bridge::cffi::v1::InboundMapValue& map_value() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::InboundMapValue* PROTOBUF_NULLABLE release_map_value();
  ::baml_bridge::cffi::v1::InboundMapValue* PROTOBUF_NONNULL mutable_map_value();
  void set_allocated_map_value(::baml_bridge::cffi::v1::InboundMapValue* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_map_value(::baml_bridge::cffi::v1::InboundMapValue* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::InboundMapValue* PROTOBUF_NULLABLE unsafe_arena_release_map_value();

  private:
  const ::baml_bridge::cffi::v1::InboundMapValue& _internal_map_value() const;
  ::baml_bridge::cffi::v1::InboundMapValue* PROTOBUF_NONNULL _internal_mutable_map_value();

  public:
  bool has_class_value() const;
  private:
  bool _internal_has_class_value() const;

  public:
  void clear_class_value() ;
  const ::baml_bridge::cffi::v1::InboundClassValue& class_value() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::InboundClassValue* PROTOBUF_NULLABLE release_class_value();
  ::baml_bridge::cffi::v1::InboundClassValue* PROTOBUF_NONNULL mutable_class_value();
  void set_allocated_class_value(::baml_bridge::cffi::v1::InboundClassValue* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_class_value(::baml_bridge::cffi::v1::InboundClassValue* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::InboundClassValue* PROTOBUF_NULLABLE unsafe_arena_release_class_value();

  private:
  const ::baml_bridge::cffi::v1::InboundClassValue& _internal_class_value() const;
  ::baml_bridge::cffi::v1::InboundClassValue* PROTOBUF_NONNULL _internal_mutable_class_value();

  public:
  bool has_enum_value() const;
  private:
  bool _internal_has_enum_value() const;

  public:
  void clear_enum_value() ;
  const ::baml_bridge::cffi::v1::InboundEnumValue& enum_value() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::InboundEnumValue* PROTOBUF_NULLABLE release_enum_value();
  ::baml_bridge::cffi::v1::InboundEnumValue* PROTOBUF_NONNULL mutable_enum_value();
  void set_allocated_enum_value(::baml_bridge::cffi::v1::InboundEnumValue* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_enum_value(::baml_bridge::cffi::v1::InboundEnumValue* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::InboundEnumValue* PROTOBUF_NULLABLE unsafe_arena_release_enum_value();

  private:
  const ::baml_bridge::cffi::v1::InboundEnumValue& _internal_enum_value() const;
  ::baml_bridge::cffi::v1::InboundEnumValue* PROTOBUF_NONNULL _internal_mutable_enum_value();

  public:
  bool has_handle() const;
  private:
  bool _internal_has_handle() const;

  public:
  void clear_handle() ;
  const ::baml_bridge::cffi::v1::BamlHandle& handle() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlHandle* PROTOBUF_NULLABLE release_handle();
  ::baml_bridge::cffi::v1::BamlHandle* PROTOBUF_NONNULL mutable_handle();
  void set_allocated_handle(::baml_bridge::cffi::v1::BamlHandle* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_handle(::baml_bridge::cffi::v1::BamlHandle* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlHandle* PROTOBUF_NULLABLE unsafe_arena_release_handle();

  private:
  const ::baml_bridge::cffi::v1::BamlHandle& _internal_handle() const;
  ::baml_bridge::cffi::v1::BamlHandle* PROTOBUF_NONNULL _internal_mutable_handle();

  public:
  bool has_uint8array_value() const;
  void clear_uint8array_value() ;
  const ::std::string& uint8array_value() const;
  template <typename Arg_ = const ::std::string&, typename... Args_>
  void set_uint8array_value(Arg_&& arg, Args_... args);
  ::std::string* PROTOBUF_NONNULL mutable_uint8array_value();
  [[nodiscard]] ::std::string* PROTOBUF_NULLABLE release_uint8array_value();
  void set_allocated_uint8array_value(::std::string* PROTOBUF_NULLABLE value);

  private:
  const ::std::string& _internal_uint8array_value() const;
  PROTOBUF_ALWAYS_INLINE void _internal_set_uint8array_value(const ::std::string& value);
  ::std::string* PROTOBUF_NONNULL _internal_mutable_uint8array_value();

  public:
  bool has_bigint_value() const;
  void clear_bigint_value() ;
  const ::std::string& bigint_value() const;
  template <typename Arg_ = const ::std::string&, typename... Args_>
  void set_bigint_value(Arg_&& arg, Args_... args);
  ::std::string* PROTOBUF_NONNULL mutable_bigint_value();
  [[nodiscard]] ::std::string* PROTOBUF_NULLABLE release_bigint_value();
  void set_allocated_bigint_value(::std::string* PROTOBUF_NULLABLE value);

  private:
  const ::std::string& _internal_bigint_value() const;
  PROTOBUF_ALWAYS_INLINE void _internal_set_bigint_value(const ::std::string& value);
  ::std::string* PROTOBUF_NONNULL _internal_mutable_bigint_value();

  public:
  bool has_ty_value() const;
  private:
  bool _internal_has_ty_value() const;

  public:
  void clear_ty_value() ;
  const ::baml_bridge::cffi::v1::BamlTy& ty_value() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE release_ty_value();
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL mutable_ty_value();
  void set_allocated_ty_value(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_ty_value(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE unsafe_arena_release_ty_value();

  private:
  const ::baml_bridge::cffi::v1::BamlTy& _internal_ty_value() const;
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL _internal_mutable_ty_value();

  public:
  bool has_media_value() const;
  private:
  bool _internal_has_media_value() const;

  public:
  void clear_media_value() ;
  const ::baml_bridge::cffi::v1::BamlValueMedia& media_value() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlValueMedia* PROTOBUF_NULLABLE release_media_value();
  ::baml_bridge::cffi::v1::BamlValueMedia* PROTOBUF_NONNULL mutable_media_value();
  void set_allocated_media_value(::baml_bridge::cffi::v1::BamlValueMedia* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_media_value(::baml_bridge::cffi::v1::BamlValueMedia* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlValueMedia* PROTOBUF_NULLABLE unsafe_arena_release_media_value();

  private:
  const ::baml_bridge::cffi::v1::BamlValueMedia& _internal_media_value() const;
  ::baml_bridge::cffi::v1::BamlValueMedia* PROTOBUF_NONNULL _internal_mutable_media_value();

  public:
  bool has_prompt_ast_value() const;
  private:
  bool _internal_has_prompt_ast_value() const;

  public:
  void clear_prompt_ast_value() ;
  const ::baml_bridge::cffi::v1::BamlValuePromptAst& prompt_ast_value() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlValuePromptAst* PROTOBUF_NULLABLE release_prompt_ast_value();
  ::baml_bridge::cffi::v1::BamlValuePromptAst* PROTOBUF_NONNULL mutable_prompt_ast_value();
  void set_allocated_prompt_ast_value(::baml_bridge::cffi::v1::BamlValuePromptAst* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_prompt_ast_value(::baml_bridge::cffi::v1::BamlValuePromptAst* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlValuePromptAst* PROTOBUF_NULLABLE unsafe_arena_release_prompt_ast_value();

  private:
  const ::baml_bridge::cffi::v1::BamlValuePromptAst& _internal_prompt_ast_value() const;
  ::baml_bridge::cffi::v1::BamlValuePromptAst* PROTOBUF_NONNULL _internal_mutable_prompt_ast_value();

  public:
  bool has_js_number_value() const;
  void clear_js_number_value() ;
  double js_number_value() const;
  void set_js_number_value(double value);

  private:
  double _internal_js_number_value() const;
  void _internal_set_js_number_value(double value);

  public:
  void clear_value();
  ValueCase value_case() const;
 private:
  class _Internal;
  void set_has_string_value();
  void set_has_int_value();
  void set_has_float_value();
  void set_has_bool_value();
  void set_has_list_value();
  void set_has_map_value();
  void set_has_class_value();
  void set_has_enum_value();
  void set_has_handle();
  void set_has_uint8array_value();
  void set_has_bigint_value();
  void set_has_ty_value();
  void set_has_media_value();
  void set_has_prompt_ast_value();
  void set_has_js_number_value();
  inline bool has_value() const;
  inline void clear_has_value();
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<0, 16,
                                   9, 81,
                                   2>
      _table_;

  friend class ::google::protobuf::MessageLite;
  friend class ::google::protobuf::Arena;
  template <typename T>
  friend class ::google::protobuf::Arena::InternalHelper;
  using InternalArenaConstructable_ = void;
  using DestructorSkippable_ = void;
  struct Impl_ {
    inline explicit constexpr Impl_(::google::protobuf::internal::ConstantInitialized) noexcept;
    inline explicit Impl_(
        ::google::protobuf::internal::InternalVisibility visibility,
        ::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
    inline explicit Impl_(
        ::google::protobuf::internal::InternalVisibility visibility,
        ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
        const InboundValue& from_msg);
    ::google::protobuf::internal::HasBits<1> _has_bits_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value_type_;
    union ValueUnion {
      constexpr ValueUnion() : _constinit_{} {}
      ::google::protobuf::internal::ConstantInitialized _constinit_;
      ::google::protobuf::internal::ArenaStringPtr string_value_;
      ::int64_t int_value_;
      double float_value_;
      bool bool_value_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE list_value_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE map_value_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE class_value_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE enum_value_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE handle_;
      ::google::protobuf::internal::ArenaStringPtr uint8array_value_;
      ::google::protobuf::internal::ArenaStringPtr bigint_value_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE ty_value_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE media_value_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE prompt_ast_value_;
      double js_number_value_;
    } value_;
    ::uint32_t _oneof_case_[1];
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5finbound_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<33> InboundValue_class_data_;

class InvocationOptions final : public ::google::protobuf::MessageLite
 {
 public:
  inline InvocationOptions() : InvocationOptions(nullptr) {}
  ~InvocationOptions() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(InvocationOptions* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(InvocationOptions));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR InvocationOptions(::google::protobuf::internal::ConstantInitialized);

  inline InvocationOptions(const InvocationOptions& from) : InvocationOptions(nullptr, from) {}
  inline InvocationOptions(InvocationOptions&& from) noexcept
      : InvocationOptions(nullptr, ::std::move(from)) {}
  inline InvocationOptions& operator=(const InvocationOptions& from) {
    CopyFrom(from);
    return *this;
  }
  inline InvocationOptions& operator=(InvocationOptions&& from) noexcept {
    if (this == &from) return *this;
    if (::google::protobuf::internal::CanMoveWithInternalSwap(GetArena(), from.GetArena())) {
      InternalSwap(&from);
    } else {
      CopyFrom(from);
    }
    return *this;
  }

  inline const std::string& unknown_fields() const
      ABSL_ATTRIBUTE_LIFETIME_BOUND {
    return _internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString);
  }
  inline std::string* PROTOBUF_NONNULL mutable_unknown_fields()
      ABSL_ATTRIBUTE_LIFETIME_BOUND {
    return _internal_metadata_.mutable_unknown_fields<std::string>();
  }

  static const InvocationOptions& default_instance() {
    return *reinterpret_cast<const InvocationOptions*>(
        &_InvocationOptions_default_instance_);
  }
  static constexpr int kIndexInFileMessages = 8;
  friend void swap(InvocationOptions& a, InvocationOptions& b) { a.Swap(&b); }
  inline void Swap(InvocationOptions* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(InvocationOptions* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  InvocationOptions* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<InvocationOptions>(arena);
  }
  void CopyFrom(const InvocationOptions& from);
  void MergeFrom(const InvocationOptions& from) { InvocationOptions::MergeImpl(*this, from); }

  private:
  static void MergeImpl(::google::protobuf::MessageLite& to_msg,
                        const ::google::protobuf::MessageLite& from_msg);

  public:
  bool IsInitialized() const {
    return true;
  }
  ABSL_ATTRIBUTE_REINITIALIZES void Clear() PROTOBUF_FINAL;
  #if defined(PROTOBUF_CUSTOM_VTABLE)
  private:
  static ::size_t ByteSizeLong(const ::google::protobuf::MessageLite& msg);
  static ::uint8_t* PROTOBUF_NONNULL _InternalSerialize(
      const ::google::protobuf::MessageLite& msg, ::uint8_t* PROTOBUF_NONNULL target,
      ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream);

  public:
  ::size_t ByteSizeLong() const { return ByteSizeLong(*this); }
  ::uint8_t* PROTOBUF_NONNULL _InternalSerialize(
      ::uint8_t* PROTOBUF_NONNULL target,
      ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
    return _InternalSerialize(*this, target, stream);
  }
  #else
  ::size_t ByteSizeLong() const final;
  ::uint8_t* PROTOBUF_NONNULL _InternalSerialize(
      ::uint8_t* PROTOBUF_NONNULL target,
      ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const final;
  #endif
  int GetCachedSize() const { return _impl_._cached_size_.Get(); }

  private:
  void SharedCtor(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  static void SharedDtor(MessageLite& self);
  void InternalSwap(InvocationOptions* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.InvocationOptions"; }

 protected:
  explicit InvocationOptions(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  InvocationOptions(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const InvocationOptions& from);
  InvocationOptions(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, InvocationOptions&& from) noexcept
      : InvocationOptions(arena) {
    *this = ::std::move(from);
  }
  const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL GetClassData() const PROTOBUF_FINAL;
  static void* PROTOBUF_NONNULL PlacementNew_(
      const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  static constexpr auto InternalNewImpl_();

 public:
  static constexpr auto InternalGenerateClassData_();

  enum : int {
    kTraceFieldNumber = 1,
    kCancelFieldNumber = 2,
    kDeadlineNsFieldNumber = 3,
    kInheritedStateFieldNumber = 4,
    kHostEnvironmentFieldNumber = 5,
  };
  bool has_trace() const;
  void clear_trace() ;
  const ::baml_bridge::cffi::v1::TraceSelection& trace() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::TraceSelection* PROTOBUF_NULLABLE release_trace();
  ::baml_bridge::cffi::v1::TraceSelection* PROTOBUF_NONNULL mutable_trace();
  void set_allocated_trace(::baml_bridge::cffi::v1::TraceSelection* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_trace(::baml_bridge::cffi::v1::TraceSelection* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::TraceSelection* PROTOBUF_NULLABLE unsafe_arena_release_trace();

  private:
  const ::baml_bridge::cffi::v1::TraceSelection& _internal_trace() const;
  ::baml_bridge::cffi::v1::TraceSelection* PROTOBUF_NONNULL _internal_mutable_trace();

  public:
  bool has_cancel() const;
  void clear_cancel() ;
  const ::baml_bridge::cffi::v1::InboundValue& cancel() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NULLABLE release_cancel();
  ::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NONNULL mutable_cancel();
  void set_allocated_cancel(::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_cancel(::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NULLABLE unsafe_arena_release_cancel();

  private:
  const ::baml_bridge::cffi::v1::InboundValue& _internal_cancel() const;
  ::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NONNULL _internal_mutable_cancel();

  public:
  bool has_deadline_ns() const;
  void clear_deadline_ns() ;
  ::uint64_t deadline_ns() const;
  void set_deadline_ns(::uint64_t value);

  private:
  ::uint64_t _internal_deadline_ns() const;
  void _internal_set_deadline_ns(::uint64_t value);

  public:
  void clear_inherited_state() ;
  ::uint64_t inherited_state() const;
  void set_inherited_state(::uint64_t value);

  private:
  ::uint64_t _internal_inherited_state() const;
  void _internal_set_inherited_state(::uint64_t value);

  public:
  void clear_host_environment() ;
  ::uint64_t host_environment() const;
  void set_host_environment(::uint64_t value);

  private:
  ::uint64_t _internal_host_environment() const;
  void _internal_set_host_environment(::uint64_t value);

  public:
 private:
  class _Internal;
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<3, 5,
                                   2, 0,
                                   2>
      _table_;

  friend class ::google::protobuf::MessageLite;
  friend class ::google::protobuf::Arena;
  template <typename T>
  friend class ::google::protobuf::Arena::InternalHelper;
  using InternalArenaConstructable_ = void;
  using DestructorSkippable_ = void;
  struct Impl_ {
    inline explicit constexpr Impl_(::google::protobuf::internal::ConstantInitialized) noexcept;
    inline explicit Impl_(
        ::google::protobuf::internal::InternalVisibility visibility,
        ::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
    inline explicit Impl_(
        ::google::protobuf::internal::InternalVisibility visibility,
        ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
        const InvocationOptions& from_msg);
    ::google::protobuf::internal::HasBits<1> _has_bits_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::baml_bridge::cffi::v1::TraceSelection* PROTOBUF_NULLABLE trace_;
    ::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NULLABLE cancel_;
    ::uint64_t deadline_ns_;
    ::uint64_t inherited_state_;
    ::uint64_t host_environment_;
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5finbound_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<38> InvocationOptions_class_data_;

class HostCallCompletion final : public ::google::protobuf::MessageLite
 {
 public:
  inline HostCallCompletion() : HostCallCompletion(nullptr) {}
  ~HostCallCompletion() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(HostCallCompletion* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(HostCallCompletion));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR HostCallCompletion(::google::protobuf::internal::ConstantInitialized);

  inline HostCallCompletion(const HostCallCompletion& from) : HostCallCompletion(nullptr, from) {}
  inline HostCallCompletion(HostCallCompletion&& from) noexcept
      : HostCallCompletion(nullptr, ::std::move(from)) {}
  inline HostCallCompletion& operator=(const HostCallCompletion& from) {
    CopyFrom(from);
    return *this;
  }
  inline HostCallCompletion& operator=(HostCallCompletion&& from) noexcept {
    if (this == &from) return *this;
    if (::google::protobuf::internal::CanMoveWithInternalSwap(GetArena(), from.GetArena())) {
      InternalSwap(&from);
    } else {
      CopyFrom(from);
    }
    return *this;
  }

  inline const std::string& unknown_fields() const
      ABSL_ATTRIBUTE_LIFETIME_BOUND {
    return _internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString);
  }
  inline std::string* PROTOBUF_NONNULL mutable_unknown_fields()
      ABSL_ATTRIBUTE_LIFETIME_BOUND {
    return _internal_metadata_.mutable_unknown_fields<std::string>();
  }

  static const HostCallCompletion& default_instance() {
    return *reinterpret_cast<const HostCallCompletion*>(
        &_HostCallCompletion_default_instance_);
  }
  enum OutcomeCase {
    kReturned = 1,
    kThrown = 2,
    kRaised = 3,
    kContractViolation = 4,
    kBridgeFailure = 5,
    OUTCOME_NOT_SET = 0,
  };
  static constexpr int kIndexInFileMessages = 14;
  friend void swap(HostCallCompletion& a, HostCallCompletion& b) { a.Swap(&b); }
  inline void Swap(HostCallCompletion* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(HostCallCompletion* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  HostCallCompletion* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<HostCallCompletion>(arena);
  }
  void CopyFrom(const HostCallCompletion& from);
  void MergeFrom(const HostCallCompletion& from) { HostCallCompletion::MergeImpl(*this, from); }

  private:
  static void MergeImpl(::google::protobuf::MessageLite& to_msg,
                        const ::google::protobuf::MessageLite& from_msg);

  public:
  bool IsInitialized() const {
    return true;
  }
  ABSL_ATTRIBUTE_REINITIALIZES void Clear() PROTOBUF_FINAL;
  #if defined(PROTOBUF_CUSTOM_VTABLE)
  private:
  static ::size_t ByteSizeLong(const ::google::protobuf::MessageLite& msg);
  static ::uint8_t* PROTOBUF_NONNULL _InternalSerialize(
      const ::google::protobuf::MessageLite& msg, ::uint8_t* PROTOBUF_NONNULL target,
      ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream);

  public:
  ::size_t ByteSizeLong() const { return ByteSizeLong(*this); }
  ::uint8_t* PROTOBUF_NONNULL _InternalSerialize(
      ::uint8_t* PROTOBUF_NONNULL target,
      ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
    return _InternalSerialize(*this, target, stream);
  }
  #else
  ::size_t ByteSizeLong() const final;
  ::uint8_t* PROTOBUF_NONNULL _InternalSerialize(
      ::uint8_t* PROTOBUF_NONNULL target,
      ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const final;
  #endif
  int GetCachedSize() const { return _impl_._cached_size_.Get(); }

  private:
  void SharedCtor(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  static void SharedDtor(MessageLite& self);
  void InternalSwap(HostCallCompletion* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.HostCallCompletion"; }

 protected:
  explicit HostCallCompletion(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  HostCallCompletion(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const HostCallCompletion& from);
  HostCallCompletion(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, HostCallCompletion&& from) noexcept
      : HostCallCompletion(arena) {
    *this = ::std::move(from);
  }
  const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL GetClassData() const PROTOBUF_FINAL;
  static void* PROTOBUF_NONNULL PlacementNew_(
      const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  static constexpr auto InternalNewImpl_();

 public:
  static constexpr auto InternalGenerateClassData_();

  enum : int {
    kReturnedFieldNumber = 1,
    kThrownFieldNumber = 2,
    kRaisedFieldNumber = 3,
    kContractViolationFieldNumber = 4,
    kBridgeFailureFieldNumber = 5,
  };
  bool has_returned() const;
  private:
  bool _internal_has_returned() const;

  public:
  void clear_returned() ;
  const ::baml_bridge::cffi::v1::InboundValue& returned() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NULLABLE release_returned();
  ::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NONNULL mutable_returned();
  void set_allocated_returned(::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_returned(::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NULLABLE unsafe_arena_release_returned();

  private:
  const ::baml_bridge::cffi::v1::InboundValue& _internal_returned() const;
  ::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NONNULL _internal_mutable_returned();

  public:
  bool has_thrown() const;
  private:
  bool _internal_has_thrown() const;

  public:
  void clear_thrown() ;
  const ::baml_bridge::cffi::v1::InboundValue& thrown() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NULLABLE release_thrown();
  ::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NONNULL mutable_thrown();
  void set_allocated_thrown(::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_thrown(::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NULLABLE unsafe_arena_release_thrown();

  private:
  const ::baml_bridge::cffi::v1::InboundValue& _internal_thrown() const;
  ::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NONNULL _internal_mutable_thrown();

  public:
  bool has_raised() const;
  private:
  bool _internal_has_raised() const;

  public:
  void clear_raised() ;
  const ::baml_bridge::cffi::v1::HostException& raised() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::HostException* PROTOBUF_NULLABLE release_raised();
  ::baml_bridge::cffi::v1::HostException* PROTOBUF_NONNULL mutable_raised();
  void set_allocated_raised(::baml_bridge::cffi::v1::HostException* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_raised(::baml_bridge::cffi::v1::HostException* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::HostException* PROTOBUF_NULLABLE unsafe_arena_release_raised();

  private:
  const ::baml_bridge::cffi::v1::HostException& _internal_raised() const;
  ::baml_bridge::cffi::v1::HostException* PROTOBUF_NONNULL _internal_mutable_raised();

  public:
  bool has_contract_violation() const;
  void clear_contract_violation() ;
  const ::std::string& contract_violation() const;
  template <typename Arg_ = const ::std::string&, typename... Args_>
  void set_contract_violation(Arg_&& arg, Args_... args);
  ::std::string* PROTOBUF_NONNULL mutable_contract_violation();
  [[nodiscard]] ::std::string* PROTOBUF_NULLABLE release_contract_violation();
  void set_allocated_contract_violation(::std::string* PROTOBUF_NULLABLE value);

  private:
  const ::std::string& _internal_contract_violation() const;
  PROTOBUF_ALWAYS_INLINE void _internal_set_contract_violation(const ::std::string& value);
  ::std::string* PROTOBUF_NONNULL _internal_mutable_contract_violation();

  public:
  bool has_bridge_failure() const;
  void clear_bridge_failure() ;
  const ::std::string& bridge_failure() const;
  template <typename Arg_ = const ::std::string&, typename... Args_>
  void set_bridge_failure(Arg_&& arg, Args_... args);
  ::std::string* PROTOBUF_NONNULL mutable_bridge_failure();
  [[nodiscard]] ::std::string* PROTOBUF_NULLABLE release_bridge_failure();
  void set_allocated_bridge_failure(::std::string* PROTOBUF_NULLABLE value);

  private:
  const ::std::string& _internal_bridge_failure() const;
  PROTOBUF_ALWAYS_INLINE void _internal_set_bridge_failure(const ::std::string& value);
  ::std::string* PROTOBUF_NONNULL _internal_mutable_bridge_failure();

  public:
  void clear_outcome();
  OutcomeCase outcome_case() const;
 private:
  class _Internal;
  void set_has_returned();
  void set_has_thrown();
  void set_has_raised();
  void set_has_contract_violation();
  void set_has_bridge_failure();
  inline bool has_outcome() const;
  inline void clear_has_outcome();
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<0, 5,
                                   3, 79,
                                   2>
      _table_;

  friend class ::google::protobuf::MessageLite;
  friend class ::google::protobuf::Arena;
  template <typename T>
  friend class ::google::protobuf::Arena::InternalHelper;
  using InternalArenaConstructable_ = void;
  using DestructorSkippable_ = void;
  struct Impl_ {
    inline explicit constexpr Impl_(::google::protobuf::internal::ConstantInitialized) noexcept;
    inline explicit Impl_(
        ::google::protobuf::internal::InternalVisibility visibility,
        ::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
    inline explicit Impl_(
        ::google::protobuf::internal::InternalVisibility visibility,
        ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
        const HostCallCompletion& from_msg);
    union OutcomeUnion {
      constexpr OutcomeUnion() : _constinit_{} {}
      ::google::protobuf::internal::ConstantInitialized _constinit_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE returned_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE thrown_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE raised_;
      ::google::protobuf::internal::ArenaStringPtr contract_violation_;
      ::google::protobuf::internal::ArenaStringPtr bridge_failure_;
    } outcome_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::uint32_t _oneof_case_[1];
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5finbound_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<39> HostCallCompletion_class_data_;

class CallFunctionArgs final : public ::google::protobuf::MessageLite
 {
 public:
  inline CallFunctionArgs() : CallFunctionArgs(nullptr) {}
  ~CallFunctionArgs() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(CallFunctionArgs* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(CallFunctionArgs));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR CallFunctionArgs(::google::protobuf::internal::ConstantInitialized);

  inline CallFunctionArgs(const CallFunctionArgs& from) : CallFunctionArgs(nullptr, from) {}
  inline CallFunctionArgs(CallFunctionArgs&& from) noexcept
      : CallFunctionArgs(nullptr, ::std::move(from)) {}
  inline CallFunctionArgs& operator=(const CallFunctionArgs& from) {
    CopyFrom(from);
    return *this;
  }
  inline CallFunctionArgs& operator=(CallFunctionArgs&& from) noexcept {
    if (this == &from) return *this;
    if (::google::protobuf::internal::CanMoveWithInternalSwap(GetArena(), from.GetArena())) {
      InternalSwap(&from);
    } else {
      CopyFrom(from);
    }
    return *this;
  }

  inline const std::string& unknown_fields() const
      ABSL_ATTRIBUTE_LIFETIME_BOUND {
    return _internal_metadata_.unknown_fields<std::string>(::google::protobuf::internal::GetEmptyString);
  }
  inline std::string* PROTOBUF_NONNULL mutable_unknown_fields()
      ABSL_ATTRIBUTE_LIFETIME_BOUND {
    return _internal_metadata_.mutable_unknown_fields<std::string>();
  }

  static const CallFunctionArgs& default_instance() {
    return *reinterpret_cast<const CallFunctionArgs*>(
        &_CallFunctionArgs_default_instance_);
  }
  enum CallTargetCase {
    kFunctionName = 4,
    kFunctionHandle = 5,
    CALL_TARGET_NOT_SET = 0,
  };
  static constexpr int kIndexInFileMessages = 7;
  friend void swap(CallFunctionArgs& a, CallFunctionArgs& b) { a.Swap(&b); }
  inline void Swap(CallFunctionArgs* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(CallFunctionArgs* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  CallFunctionArgs* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<CallFunctionArgs>(arena);
  }
  void CopyFrom(const CallFunctionArgs& from);
  void MergeFrom(const CallFunctionArgs& from) { CallFunctionArgs::MergeImpl(*this, from); }

  private:
  static void MergeImpl(::google::protobuf::MessageLite& to_msg,
                        const ::google::protobuf::MessageLite& from_msg);

  public:
  bool IsInitialized() const {
    return true;
  }
  ABSL_ATTRIBUTE_REINITIALIZES void Clear() PROTOBUF_FINAL;
  #if defined(PROTOBUF_CUSTOM_VTABLE)
  private:
  static ::size_t ByteSizeLong(const ::google::protobuf::MessageLite& msg);
  static ::uint8_t* PROTOBUF_NONNULL _InternalSerialize(
      const ::google::protobuf::MessageLite& msg, ::uint8_t* PROTOBUF_NONNULL target,
      ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream);

  public:
  ::size_t ByteSizeLong() const { return ByteSizeLong(*this); }
  ::uint8_t* PROTOBUF_NONNULL _InternalSerialize(
      ::uint8_t* PROTOBUF_NONNULL target,
      ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
    return _InternalSerialize(*this, target, stream);
  }
  #else
  ::size_t ByteSizeLong() const final;
  ::uint8_t* PROTOBUF_NONNULL _InternalSerialize(
      ::uint8_t* PROTOBUF_NONNULL target,
      ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const final;
  #endif
  int GetCachedSize() const { return _impl_._cached_size_.Get(); }

  private:
  void SharedCtor(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  static void SharedDtor(MessageLite& self);
  void InternalSwap(CallFunctionArgs* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.CallFunctionArgs"; }

 protected:
  explicit CallFunctionArgs(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  CallFunctionArgs(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const CallFunctionArgs& from);
  CallFunctionArgs(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, CallFunctionArgs&& from) noexcept
      : CallFunctionArgs(arena) {
    *this = ::std::move(from);
  }
  const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL GetClassData() const PROTOBUF_FINAL;
  static void* PROTOBUF_NONNULL PlacementNew_(
      const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  static constexpr auto InternalNewImpl_();

 public:
  static constexpr auto InternalGenerateClassData_();

  enum : int {
    kKwargsFieldNumber = 1,
    kTypeArgsFieldNumber = 3,
    kInvocationFieldNumber = 6,
    kCallIdFieldNumber = 2,
    kFunctionNameFieldNumber = 4,
    kFunctionHandleFieldNumber = 5,
  };
  int kwargs_size() const;
  private:
  int _internal_kwargs_size() const;

  public:
  void clear_kwargs() ;
  ::baml_bridge::cffi::v1::InboundMapEntry* PROTOBUF_NONNULL mutable_kwargs(int index);
  ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::InboundMapEntry>* PROTOBUF_NONNULL mutable_kwargs();

  private:
  const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::InboundMapEntry>& _internal_kwargs() const;
  ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::InboundMapEntry>* PROTOBUF_NONNULL _internal_mutable_kwargs();
  public:
  const ::baml_bridge::cffi::v1::InboundMapEntry& kwargs(int index) const;
  ::baml_bridge::cffi::v1::InboundMapEntry* PROTOBUF_NONNULL add_kwargs();
  const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::InboundMapEntry>& kwargs() const;
  int type_args_size() const;
  private:
  int _internal_type_args_size() const;

  public:
  void clear_type_args() ;
  ::baml_bridge::cffi::v1::BamlTyArg* PROTOBUF_NONNULL mutable_type_args(int index);
  ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTyArg>* PROTOBUF_NONNULL mutable_type_args();

  private:
  const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTyArg>& _internal_type_args() const;
  ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTyArg>* PROTOBUF_NONNULL _internal_mutable_type_args();
  public:
  const ::baml_bridge::cffi::v1::BamlTyArg& type_args(int index) const;
  ::baml_bridge::cffi::v1::BamlTyArg* PROTOBUF_NONNULL add_type_args();
  const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTyArg>& type_args() const;
  bool has_invocation() const;
  void clear_invocation() ;
  const ::baml_bridge::cffi::v1::InvocationOptions& invocation() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::InvocationOptions* PROTOBUF_NULLABLE release_invocation();
  ::baml_bridge::cffi::v1::InvocationOptions* PROTOBUF_NONNULL mutable_invocation();
  void set_allocated_invocation(::baml_bridge::cffi::v1::InvocationOptions* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_invocation(::baml_bridge::cffi::v1::InvocationOptions* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::InvocationOptions* PROTOBUF_NULLABLE unsafe_arena_release_invocation();

  private:
  const ::baml_bridge::cffi::v1::InvocationOptions& _internal_invocation() const;
  ::baml_bridge::cffi::v1::InvocationOptions* PROTOBUF_NONNULL _internal_mutable_invocation();

  public:
  void clear_call_id() ;
  ::uint64_t call_id() const;
  void set_call_id(::uint64_t value);

  private:
  ::uint64_t _internal_call_id() const;
  void _internal_set_call_id(::uint64_t value);

  public:
  bool has_function_name() const;
  void clear_function_name() ;
  const ::std::string& function_name() const;
  template <typename Arg_ = const ::std::string&, typename... Args_>
  void set_function_name(Arg_&& arg, Args_... args);
  ::std::string* PROTOBUF_NONNULL mutable_function_name();
  [[nodiscard]] ::std::string* PROTOBUF_NULLABLE release_function_name();
  void set_allocated_function_name(::std::string* PROTOBUF_NULLABLE value);

  private:
  const ::std::string& _internal_function_name() const;
  PROTOBUF_ALWAYS_INLINE void _internal_set_function_name(const ::std::string& value);
  ::std::string* PROTOBUF_NONNULL _internal_mutable_function_name();

  public:
  bool has_function_handle() const;
  void clear_function_handle() ;
  ::uint64_t function_handle() const;
  void set_function_handle(::uint64_t value);

  private:
  ::uint64_t _internal_function_handle() const;
  void _internal_set_function_handle(::uint64_t value);

  public:
  void clear_call_target();
  CallTargetCase call_target_case() const;
 private:
  class _Internal;
  void set_has_function_name();
  void set_has_function_handle();
  inline bool has_call_target() const;
  inline void clear_has_call_target();
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<3, 6,
                                   3, 58,
                                   2>
      _table_;

  friend class ::google::protobuf::MessageLite;
  friend class ::google::protobuf::Arena;
  template <typename T>
  friend class ::google::protobuf::Arena::InternalHelper;
  using InternalArenaConstructable_ = void;
  using DestructorSkippable_ = void;
  struct Impl_ {
    inline explicit constexpr Impl_(::google::protobuf::internal::ConstantInitialized) noexcept;
    inline explicit Impl_(
        ::google::protobuf::internal::InternalVisibility visibility,
        ::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
    inline explicit Impl_(
        ::google::protobuf::internal::InternalVisibility visibility,
        ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const Impl_& from,
        const CallFunctionArgs& from_msg);
    ::google::protobuf::internal::HasBits<1> _has_bits_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::google::protobuf::RepeatedPtrField< ::baml_bridge::cffi::v1::InboundMapEntry > kwargs_;
    ::google::protobuf::RepeatedPtrField< ::baml_bridge::cffi::v1::BamlTyArg > type_args_;
    ::baml_bridge::cffi::v1::InvocationOptions* PROTOBUF_NULLABLE invocation_;
    ::uint64_t call_id_;
    union CallTargetUnion {
      constexpr CallTargetUnion() : _constinit_{} {}
      ::google::protobuf::internal::ConstantInitialized _constinit_;
      ::google::protobuf::internal::ArenaStringPtr function_name_;
      ::uint64_t function_handle_;
    } call_target_;
    ::uint32_t _oneof_case_[1];
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5finbound_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<37> CallFunctionArgs_class_data_;

#ifdef __GNUC__
#pragma GCC diagnostic push
#pragma GCC diagnostic ignored "-Wstrict-aliasing"
#endif

inline bool InboundValue::has_value_type() const {
  bool value = (_impl_._has_bits_[0] & 0x00000001u) != 0;
  PROTOBUF_ASSUME(!value || _impl_.value_type_ != nullptr);
  return value;
}
inline const ::baml_bridge::cffi::v1::BamlTy& InboundValue::_internal_value_type() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  const ::baml_bridge::cffi::v1::BamlTy* p = _impl_.value_type_;
  return p != nullptr ? *p : reinterpret_cast<const ::baml_bridge::cffi::v1::BamlTy&>(::baml_bridge::cffi::v1::_BamlTy_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlTy& InboundValue::value_type() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_value_type();
}
inline void InboundValue::unsafe_arena_set_allocated_value_type(
    ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (GetArena() == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.value_type_);
  }
  _impl_.value_type_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(value);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000001u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000001u;
  }
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE InboundValue::release_value_type() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000001u;
  ::baml_bridge::cffi::v1::BamlTy* released = _impl_.value_type_;
  _impl_.value_type_ = nullptr;
  if (::google::protobuf::internal::DebugHardenForceCopyInRelease()) {
    auto* old = reinterpret_cast<::google::protobuf::MessageLite*>(released);
    released = ::google::protobuf::internal::DuplicateIfNonNull(released);
    if (GetArena() == nullptr) {
      delete old;
    }
  } else {
    if (GetArena() != nullptr) {
      released = ::google::protobuf::internal::DuplicateIfNonNull(released);
    }
  }
  return released;
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE InboundValue::unsafe_arena_release_value_type() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000001u;
  ::baml_bridge::cffi::v1::BamlTy* temp = _impl_.value_type_;
  _impl_.value_type_ = nullptr;
  return temp;
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL InboundValue::_internal_mutable_value_type() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.value_type_ == nullptr) {
    auto* p = ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlTy>(GetArena());
    _impl_.value_type_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(p);
  }
  return _impl_.value_type_;
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL InboundValue::mutable_value_type()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  _impl_._has_bits_[0] |= 0x00000001u;
  ::baml_bridge::cffi::v1::BamlTy* _msg = _internal_mutable_value_type();
  return _msg;
}
inline void InboundValue::set_allocated_value_type(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value) {
  ::google::protobuf::Arena* message_arena = GetArena();
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (message_arena == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.value_type_);
  }

  if (value != nullptr) {
    ::google::protobuf::Arena* submessage_arena = reinterpret_cast<::google::protobuf::MessageLite*>(value)->GetArena();
    if (message_arena != submessage_arena) {
      value = ::google::protobuf::internal::GetOwnedMessage(message_arena, value, submessage_arena);
    }
    _impl_._has_bits_[0] |= 0x00000001u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000001u;
  }

  _impl_.value_type_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(value);
}

inline bool InboundValue::has_string_value() const {
  return value_case() == kStringValue;
}
inline void InboundValue::set_has_string_value() {
  _impl_._oneof_case_[0] = kStringValue;
}
inline void InboundValue::clear_string_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() == kStringValue) {
    _impl_.value_.string_value_.Destroy();
    clear_has_value();
  }
}
inline const ::std::string& InboundValue::string_value() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_string_value();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void InboundValue::set_string_value(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() != kStringValue) {
    clear_value();

    set_has_string_value();
    _impl_.value_.string_value_.InitDefault();
  }
  _impl_.value_.string_value_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL InboundValue::mutable_string_value()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_string_value();
  return _s;
}
inline const ::std::string& InboundValue::_internal_string_value() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  if (value_case() != kStringValue) {
    return ::google::protobuf::internal::GetEmptyStringAlreadyInited();
  }
  return _impl_.value_.string_value_.Get();
}
inline void InboundValue::_internal_set_string_value(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() != kStringValue) {
    clear_value();

    set_has_string_value();
    _impl_.value_.string_value_.InitDefault();
  }
  _impl_.value_.string_value_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL InboundValue::_internal_mutable_string_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() != kStringValue) {
    clear_value();

    set_has_string_value();
    _impl_.value_.string_value_.InitDefault();
  }
  return _impl_.value_.string_value_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE InboundValue::release_string_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() != kStringValue) {
    return nullptr;
  }
  clear_has_value();
  return _impl_.value_.string_value_.Release();
}
inline void InboundValue::set_allocated_string_value(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (has_value()) {
    clear_value();
  }
  if (value != nullptr) {
    set_has_string_value();
    _impl_.value_.string_value_.InitAllocated(value, GetArena());
  }
}

inline bool InboundValue::has_int_value() const {
  return value_case() == kIntValue;
}
inline void InboundValue::set_has_int_value() {
  _impl_._oneof_case_[0] = kIntValue;
}
inline void InboundValue::clear_int_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() == kIntValue) {
    _impl_.value_.int_value_ = ::int64_t{0};
    clear_has_value();
  }
}
inline ::int64_t InboundValue::int_value() const {
  return _internal_int_value();
}
inline void InboundValue::set_int_value(::int64_t value) {
  if (value_case() != kIntValue) {
    clear_value();
    set_has_int_value();
  }
  _impl_.value_.int_value_ = value;
}
inline ::int64_t InboundValue::_internal_int_value() const {
  if (value_case() == kIntValue) {
    return _impl_.value_.int_value_;
  }
  return ::int64_t{0};
}

inline bool InboundValue::has_float_value() const {
  return value_case() == kFloatValue;
}
inline void InboundValue::set_has_float_value() {
  _impl_._oneof_case_[0] = kFloatValue;
}
inline void InboundValue::clear_float_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() == kFloatValue) {
    _impl_.value_.float_value_ = 0;
    clear_has_value();
  }
}
inline double InboundValue::float_value() const {
  return _internal_float_value();
}
inline void InboundValue::set_float_value(double value) {
  if (value_case() != kFloatValue) {
    clear_value();
    set_has_float_value();
  }
  _impl_.value_.float_value_ = value;
}
inline double InboundValue::_internal_float_value() const {
  if (value_case() == kFloatValue) {
    return _impl_.value_.float_value_;
  }
  return 0;
}

inline bool InboundValue::has_bool_value() const {
  return value_case() == kBoolValue;
}
inline void InboundValue::set_has_bool_value() {
  _impl_._oneof_case_[0] = kBoolValue;
}
inline void InboundValue::clear_bool_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() == kBoolValue) {
    _impl_.value_.bool_value_ = false;
    clear_has_value();
  }
}
inline bool InboundValue::bool_value() const {
  return _internal_bool_value();
}
inline void InboundValue::set_bool_value(bool value) {
  if (value_case() != kBoolValue) {
    clear_value();
    set_has_bool_value();
  }
  _impl_.value_.bool_value_ = value;
}
inline bool InboundValue::_internal_bool_value() const {
  if (value_case() == kBoolValue) {
    return _impl_.value_.bool_value_;
  }
  return false;
}

inline bool InboundValue::has_list_value() const {
  return value_case() == kListValue;
}
inline bool InboundValue::_internal_has_list_value() const {
  return value_case() == kListValue;
}
inline void InboundValue::set_has_list_value() {
  _impl_._oneof_case_[0] = kListValue;
}
inline void InboundValue::clear_list_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() == kListValue) {
    if (GetArena() == nullptr) {
      delete _impl_.value_.list_value_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.value_.list_value_ != nullptr) {
        _impl_.value_.list_value_->Clear();
      }
    }
    clear_has_value();
  }
}
inline ::baml_bridge::cffi::v1::InboundListValue* PROTOBUF_NULLABLE InboundValue::release_list_value() {
  if (value_case() == kListValue) {
    clear_has_value();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::InboundListValue*>(_impl_.value_.list_value_);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.value_.list_value_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::InboundListValue& InboundValue::_internal_list_value() const {
  return value_case() == kListValue ? *reinterpret_cast<::baml_bridge::cffi::v1::InboundListValue*>(_impl_.value_.list_value_) : reinterpret_cast<::baml_bridge::cffi::v1::InboundListValue&>(::baml_bridge::cffi::v1::_InboundListValue_default_instance_);
}
inline const ::baml_bridge::cffi::v1::InboundListValue& InboundValue::list_value() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_list_value();
}
inline ::baml_bridge::cffi::v1::InboundListValue* PROTOBUF_NULLABLE InboundValue::unsafe_arena_release_list_value() {
  if (value_case() == kListValue) {
    clear_has_value();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::InboundListValue*>(_impl_.value_.list_value_);
    _impl_.value_.list_value_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void InboundValue::unsafe_arena_set_allocated_list_value(
    ::baml_bridge::cffi::v1::InboundListValue* PROTOBUF_NULLABLE value) {
  clear_value();
  if (value) {
    set_has_list_value();
    _impl_.value_.list_value_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::InboundListValue* PROTOBUF_NONNULL InboundValue::_internal_mutable_list_value() {
  if (value_case() != kListValue) {
    clear_value();
    set_has_list_value();
    _impl_.value_.list_value_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::InboundListValue>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::InboundListValue*>(_impl_.value_.list_value_);
}
inline ::baml_bridge::cffi::v1::InboundListValue* PROTOBUF_NONNULL InboundValue::mutable_list_value()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::InboundListValue* _msg = _internal_mutable_list_value();
  return _msg;
}

inline bool InboundValue::has_map_value() const {
  return value_case() == kMapValue;
}
inline bool InboundValue::_internal_has_map_value() const {
  return value_case() == kMapValue;
}
inline void InboundValue::set_has_map_value() {
  _impl_._oneof_case_[0] = kMapValue;
}
inline void InboundValue::clear_map_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() == kMapValue) {
    if (GetArena() == nullptr) {
      delete _impl_.value_.map_value_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.value_.map_value_ != nullptr) {
        _impl_.value_.map_value_->Clear();
      }
    }
    clear_has_value();
  }
}
inline ::baml_bridge::cffi::v1::InboundMapValue* PROTOBUF_NULLABLE InboundValue::release_map_value() {
  if (value_case() == kMapValue) {
    clear_has_value();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::InboundMapValue*>(_impl_.value_.map_value_);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.value_.map_value_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::InboundMapValue& InboundValue::_internal_map_value() const {
  return value_case() == kMapValue ? *reinterpret_cast<::baml_bridge::cffi::v1::InboundMapValue*>(_impl_.value_.map_value_) : reinterpret_cast<::baml_bridge::cffi::v1::InboundMapValue&>(::baml_bridge::cffi::v1::_InboundMapValue_default_instance_);
}
inline const ::baml_bridge::cffi::v1::InboundMapValue& InboundValue::map_value() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_map_value();
}
inline ::baml_bridge::cffi::v1::InboundMapValue* PROTOBUF_NULLABLE InboundValue::unsafe_arena_release_map_value() {
  if (value_case() == kMapValue) {
    clear_has_value();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::InboundMapValue*>(_impl_.value_.map_value_);
    _impl_.value_.map_value_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void InboundValue::unsafe_arena_set_allocated_map_value(
    ::baml_bridge::cffi::v1::InboundMapValue* PROTOBUF_NULLABLE value) {
  clear_value();
  if (value) {
    set_has_map_value();
    _impl_.value_.map_value_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::InboundMapValue* PROTOBUF_NONNULL InboundValue::_internal_mutable_map_value() {
  if (value_case() != kMapValue) {
    clear_value();
    set_has_map_value();
    _impl_.value_.map_value_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::InboundMapValue>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::InboundMapValue*>(_impl_.value_.map_value_);
}
inline ::baml_bridge::cffi::v1::InboundMapValue* PROTOBUF_NONNULL InboundValue::mutable_map_value()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::InboundMapValue* _msg = _internal_mutable_map_value();
  return _msg;
}

inline bool InboundValue::has_class_value() const {
  return value_case() == kClassValue;
}
inline bool InboundValue::_internal_has_class_value() const {
  return value_case() == kClassValue;
}
inline void InboundValue::set_has_class_value() {
  _impl_._oneof_case_[0] = kClassValue;
}
inline void InboundValue::clear_class_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() == kClassValue) {
    if (GetArena() == nullptr) {
      delete _impl_.value_.class_value_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.value_.class_value_ != nullptr) {
        _impl_.value_.class_value_->Clear();
      }
    }
    clear_has_value();
  }
}
inline ::baml_bridge::cffi::v1::InboundClassValue* PROTOBUF_NULLABLE InboundValue::release_class_value() {
  if (value_case() == kClassValue) {
    clear_has_value();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::InboundClassValue*>(_impl_.value_.class_value_);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.value_.class_value_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::InboundClassValue& InboundValue::_internal_class_value() const {
  return value_case() == kClassValue ? *reinterpret_cast<::baml_bridge::cffi::v1::InboundClassValue*>(_impl_.value_.class_value_) : reinterpret_cast<::baml_bridge::cffi::v1::InboundClassValue&>(::baml_bridge::cffi::v1::_InboundClassValue_default_instance_);
}
inline const ::baml_bridge::cffi::v1::InboundClassValue& InboundValue::class_value() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_class_value();
}
inline ::baml_bridge::cffi::v1::InboundClassValue* PROTOBUF_NULLABLE InboundValue::unsafe_arena_release_class_value() {
  if (value_case() == kClassValue) {
    clear_has_value();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::InboundClassValue*>(_impl_.value_.class_value_);
    _impl_.value_.class_value_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void InboundValue::unsafe_arena_set_allocated_class_value(
    ::baml_bridge::cffi::v1::InboundClassValue* PROTOBUF_NULLABLE value) {
  clear_value();
  if (value) {
    set_has_class_value();
    _impl_.value_.class_value_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::InboundClassValue* PROTOBUF_NONNULL InboundValue::_internal_mutable_class_value() {
  if (value_case() != kClassValue) {
    clear_value();
    set_has_class_value();
    _impl_.value_.class_value_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::InboundClassValue>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::InboundClassValue*>(_impl_.value_.class_value_);
}
inline ::baml_bridge::cffi::v1::InboundClassValue* PROTOBUF_NONNULL InboundValue::mutable_class_value()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::InboundClassValue* _msg = _internal_mutable_class_value();
  return _msg;
}

inline bool InboundValue::has_enum_value() const {
  return value_case() == kEnumValue;
}
inline bool InboundValue::_internal_has_enum_value() const {
  return value_case() == kEnumValue;
}
inline void InboundValue::set_has_enum_value() {
  _impl_._oneof_case_[0] = kEnumValue;
}
inline void InboundValue::clear_enum_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() == kEnumValue) {
    if (GetArena() == nullptr) {
      delete _impl_.value_.enum_value_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.value_.enum_value_ != nullptr) {
        _impl_.value_.enum_value_->Clear();
      }
    }
    clear_has_value();
  }
}
inline ::baml_bridge::cffi::v1::InboundEnumValue* PROTOBUF_NULLABLE InboundValue::release_enum_value() {
  if (value_case() == kEnumValue) {
    clear_has_value();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::InboundEnumValue*>(_impl_.value_.enum_value_);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.value_.enum_value_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::InboundEnumValue& InboundValue::_internal_enum_value() const {
  return value_case() == kEnumValue ? *reinterpret_cast<::baml_bridge::cffi::v1::InboundEnumValue*>(_impl_.value_.enum_value_) : reinterpret_cast<::baml_bridge::cffi::v1::InboundEnumValue&>(::baml_bridge::cffi::v1::_InboundEnumValue_default_instance_);
}
inline const ::baml_bridge::cffi::v1::InboundEnumValue& InboundValue::enum_value() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_enum_value();
}
inline ::baml_bridge::cffi::v1::InboundEnumValue* PROTOBUF_NULLABLE InboundValue::unsafe_arena_release_enum_value() {
  if (value_case() == kEnumValue) {
    clear_has_value();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::InboundEnumValue*>(_impl_.value_.enum_value_);
    _impl_.value_.enum_value_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void InboundValue::unsafe_arena_set_allocated_enum_value(
    ::baml_bridge::cffi::v1::InboundEnumValue* PROTOBUF_NULLABLE value) {
  clear_value();
  if (value) {
    set_has_enum_value();
    _impl_.value_.enum_value_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::InboundEnumValue* PROTOBUF_NONNULL InboundValue::_internal_mutable_enum_value() {
  if (value_case() != kEnumValue) {
    clear_value();
    set_has_enum_value();
    _impl_.value_.enum_value_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::InboundEnumValue>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::InboundEnumValue*>(_impl_.value_.enum_value_);
}
inline ::baml_bridge::cffi::v1::InboundEnumValue* PROTOBUF_NONNULL InboundValue::mutable_enum_value()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::InboundEnumValue* _msg = _internal_mutable_enum_value();
  return _msg;
}

inline bool InboundValue::has_handle() const {
  return value_case() == kHandle;
}
inline bool InboundValue::_internal_has_handle() const {
  return value_case() == kHandle;
}
inline void InboundValue::set_has_handle() {
  _impl_._oneof_case_[0] = kHandle;
}
inline ::baml_bridge::cffi::v1::BamlHandle* PROTOBUF_NULLABLE InboundValue::release_handle() {
  if (value_case() == kHandle) {
    clear_has_value();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlHandle*>(_impl_.value_.handle_);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.value_.handle_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::BamlHandle& InboundValue::_internal_handle() const {
  return value_case() == kHandle ? *reinterpret_cast<::baml_bridge::cffi::v1::BamlHandle*>(_impl_.value_.handle_) : reinterpret_cast<::baml_bridge::cffi::v1::BamlHandle&>(::baml_bridge::cffi::v1::_BamlHandle_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlHandle& InboundValue::handle() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_handle();
}
inline ::baml_bridge::cffi::v1::BamlHandle* PROTOBUF_NULLABLE InboundValue::unsafe_arena_release_handle() {
  if (value_case() == kHandle) {
    clear_has_value();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlHandle*>(_impl_.value_.handle_);
    _impl_.value_.handle_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void InboundValue::unsafe_arena_set_allocated_handle(
    ::baml_bridge::cffi::v1::BamlHandle* PROTOBUF_NULLABLE value) {
  clear_value();
  if (value) {
    set_has_handle();
    _impl_.value_.handle_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::BamlHandle* PROTOBUF_NONNULL InboundValue::_internal_mutable_handle() {
  if (value_case() != kHandle) {
    clear_value();
    set_has_handle();
    _impl_.value_.handle_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlHandle>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::BamlHandle*>(_impl_.value_.handle_);
}
inline ::baml_bridge::cffi::v1::BamlHandle* PROTOBUF_NONNULL InboundValue::mutable_handle()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlHandle* _msg = _internal_mutable_handle();
  return _msg;
}

inline bool InboundValue::has_uint8array_value() const {
  return value_case() == kUint8ArrayValue;
}
inline void InboundValue::set_has_uint8array_value() {
  _impl_._oneof_case_[0] = kUint8ArrayValue;
}
inline void InboundValue::clear_uint8array_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() == kUint8ArrayValue) {
    _impl_.value_.uint8array_value_.Destroy();
    clear_has_value();
  }
}
inline const ::std::string& InboundValue::uint8array_value() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_uint8array_value();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void InboundValue::set_uint8array_value(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() != kUint8ArrayValue) {
    clear_value();

    set_has_uint8array_value();
    _impl_.value_.uint8array_value_.InitDefault();
  }
  _impl_.value_.uint8array_value_.SetBytes(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL InboundValue::mutable_uint8array_value()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_uint8array_value();
  return _s;
}
inline const ::std::string& InboundValue::_internal_uint8array_value() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  if (value_case() != kUint8ArrayValue) {
    return ::google::protobuf::internal::GetEmptyStringAlreadyInited();
  }
  return _impl_.value_.uint8array_value_.Get();
}
inline void InboundValue::_internal_set_uint8array_value(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() != kUint8ArrayValue) {
    clear_value();

    set_has_uint8array_value();
    _impl_.value_.uint8array_value_.InitDefault();
  }
  _impl_.value_.uint8array_value_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL InboundValue::_internal_mutable_uint8array_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() != kUint8ArrayValue) {
    clear_value();

    set_has_uint8array_value();
    _impl_.value_.uint8array_value_.InitDefault();
  }
  return _impl_.value_.uint8array_value_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE InboundValue::release_uint8array_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() != kUint8ArrayValue) {
    return nullptr;
  }
  clear_has_value();
  return _impl_.value_.uint8array_value_.Release();
}
inline void InboundValue::set_allocated_uint8array_value(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (has_value()) {
    clear_value();
  }
  if (value != nullptr) {
    set_has_uint8array_value();
    _impl_.value_.uint8array_value_.InitAllocated(value, GetArena());
  }
}

inline bool InboundValue::has_bigint_value() const {
  return value_case() == kBigintValue;
}
inline void InboundValue::set_has_bigint_value() {
  _impl_._oneof_case_[0] = kBigintValue;
}
inline void InboundValue::clear_bigint_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() == kBigintValue) {
    _impl_.value_.bigint_value_.Destroy();
    clear_has_value();
  }
}
inline const ::std::string& InboundValue::bigint_value() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_bigint_value();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void InboundValue::set_bigint_value(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() != kBigintValue) {
    clear_value();

    set_has_bigint_value();
    _impl_.value_.bigint_value_.InitDefault();
  }
  _impl_.value_.bigint_value_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL InboundValue::mutable_bigint_value()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_bigint_value();
  return _s;
}
inline const ::std::string& InboundValue::_internal_bigint_value() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  if (value_case() != kBigintValue) {
    return ::google::protobuf::internal::GetEmptyStringAlreadyInited();
  }
  return _impl_.value_.bigint_value_.Get();
}
inline void InboundValue::_internal_set_bigint_value(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() != kBigintValue) {
    clear_value();

    set_has_bigint_value();
    _impl_.value_.bigint_value_.InitDefault();
  }
  _impl_.value_.bigint_value_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL InboundValue::_internal_mutable_bigint_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() != kBigintValue) {
    clear_value();

    set_has_bigint_value();
    _impl_.value_.bigint_value_.InitDefault();
  }
  return _impl_.value_.bigint_value_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE InboundValue::release_bigint_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() != kBigintValue) {
    return nullptr;
  }
  clear_has_value();
  return _impl_.value_.bigint_value_.Release();
}
inline void InboundValue::set_allocated_bigint_value(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (has_value()) {
    clear_value();
  }
  if (value != nullptr) {
    set_has_bigint_value();
    _impl_.value_.bigint_value_.InitAllocated(value, GetArena());
  }
}

inline bool InboundValue::has_ty_value() const {
  return value_case() == kTyValue;
}
inline bool InboundValue::_internal_has_ty_value() const {
  return value_case() == kTyValue;
}
inline void InboundValue::set_has_ty_value() {
  _impl_._oneof_case_[0] = kTyValue;
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE InboundValue::release_ty_value() {
  if (value_case() == kTyValue) {
    clear_has_value();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(_impl_.value_.ty_value_);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.value_.ty_value_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::BamlTy& InboundValue::_internal_ty_value() const {
  return value_case() == kTyValue ? *reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(_impl_.value_.ty_value_) : reinterpret_cast<::baml_bridge::cffi::v1::BamlTy&>(::baml_bridge::cffi::v1::_BamlTy_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlTy& InboundValue::ty_value() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_ty_value();
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE InboundValue::unsafe_arena_release_ty_value() {
  if (value_case() == kTyValue) {
    clear_has_value();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(_impl_.value_.ty_value_);
    _impl_.value_.ty_value_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void InboundValue::unsafe_arena_set_allocated_ty_value(
    ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value) {
  clear_value();
  if (value) {
    set_has_ty_value();
    _impl_.value_.ty_value_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL InboundValue::_internal_mutable_ty_value() {
  if (value_case() != kTyValue) {
    clear_value();
    set_has_ty_value();
    _impl_.value_.ty_value_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlTy>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(_impl_.value_.ty_value_);
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL InboundValue::mutable_ty_value()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlTy* _msg = _internal_mutable_ty_value();
  return _msg;
}

inline bool InboundValue::has_media_value() const {
  return value_case() == kMediaValue;
}
inline bool InboundValue::_internal_has_media_value() const {
  return value_case() == kMediaValue;
}
inline void InboundValue::set_has_media_value() {
  _impl_._oneof_case_[0] = kMediaValue;
}
inline ::baml_bridge::cffi::v1::BamlValueMedia* PROTOBUF_NULLABLE InboundValue::release_media_value() {
  if (value_case() == kMediaValue) {
    clear_has_value();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlValueMedia*>(_impl_.value_.media_value_);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.value_.media_value_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::BamlValueMedia& InboundValue::_internal_media_value() const {
  return value_case() == kMediaValue ? *reinterpret_cast<::baml_bridge::cffi::v1::BamlValueMedia*>(_impl_.value_.media_value_) : reinterpret_cast<::baml_bridge::cffi::v1::BamlValueMedia&>(::baml_bridge::cffi::v1::_BamlValueMedia_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlValueMedia& InboundValue::media_value() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_media_value();
}
inline ::baml_bridge::cffi::v1::BamlValueMedia* PROTOBUF_NULLABLE InboundValue::unsafe_arena_release_media_value() {
  if (value_case() == kMediaValue) {
    clear_has_value();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlValueMedia*>(_impl_.value_.media_value_);
    _impl_.value_.media_value_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void InboundValue::unsafe_arena_set_allocated_media_value(
    ::baml_bridge::cffi::v1::BamlValueMedia* PROTOBUF_NULLABLE value) {
  clear_value();
  if (value) {
    set_has_media_value();
    _impl_.value_.media_value_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::BamlValueMedia* PROTOBUF_NONNULL InboundValue::_internal_mutable_media_value() {
  if (value_case() != kMediaValue) {
    clear_value();
    set_has_media_value();
    _impl_.value_.media_value_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlValueMedia>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::BamlValueMedia*>(_impl_.value_.media_value_);
}
inline ::baml_bridge::cffi::v1::BamlValueMedia* PROTOBUF_NONNULL InboundValue::mutable_media_value()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlValueMedia* _msg = _internal_mutable_media_value();
  return _msg;
}

inline bool InboundValue::has_prompt_ast_value() const {
  return value_case() == kPromptAstValue;
}
inline bool InboundValue::_internal_has_prompt_ast_value() const {
  return value_case() == kPromptAstValue;
}
inline void InboundValue::set_has_prompt_ast_value() {
  _impl_._oneof_case_[0] = kPromptAstValue;
}
inline ::baml_bridge::cffi::v1::BamlValuePromptAst* PROTOBUF_NULLABLE InboundValue::release_prompt_ast_value() {
  if (value_case() == kPromptAstValue) {
    clear_has_value();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlValuePromptAst*>(_impl_.value_.prompt_ast_value_);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.value_.prompt_ast_value_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::BamlValuePromptAst& InboundValue::_internal_prompt_ast_value() const {
  return value_case() == kPromptAstValue ? *reinterpret_cast<::baml_bridge::cffi::v1::BamlValuePromptAst*>(_impl_.value_.prompt_ast_value_) : reinterpret_cast<::baml_bridge::cffi::v1::BamlValuePromptAst&>(::baml_bridge::cffi::v1::_BamlValuePromptAst_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlValuePromptAst& InboundValue::prompt_ast_value() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_prompt_ast_value();
}
inline ::baml_bridge::cffi::v1::BamlValuePromptAst* PROTOBUF_NULLABLE InboundValue::unsafe_arena_release_prompt_ast_value() {
  if (value_case() == kPromptAstValue) {
    clear_has_value();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlValuePromptAst*>(_impl_.value_.prompt_ast_value_);
    _impl_.value_.prompt_ast_value_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void InboundValue::unsafe_arena_set_allocated_prompt_ast_value(
    ::baml_bridge::cffi::v1::BamlValuePromptAst* PROTOBUF_NULLABLE value) {
  clear_value();
  if (value) {
    set_has_prompt_ast_value();
    _impl_.value_.prompt_ast_value_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::BamlValuePromptAst* PROTOBUF_NONNULL InboundValue::_internal_mutable_prompt_ast_value() {
  if (value_case() != kPromptAstValue) {
    clear_value();
    set_has_prompt_ast_value();
    _impl_.value_.prompt_ast_value_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlValuePromptAst>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::BamlValuePromptAst*>(_impl_.value_.prompt_ast_value_);
}
inline ::baml_bridge::cffi::v1::BamlValuePromptAst* PROTOBUF_NONNULL InboundValue::mutable_prompt_ast_value()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlValuePromptAst* _msg = _internal_mutable_prompt_ast_value();
  return _msg;
}

inline bool InboundValue::has_js_number_value() const {
  return value_case() == kJsNumberValue;
}
inline void InboundValue::set_has_js_number_value() {
  _impl_._oneof_case_[0] = kJsNumberValue;
}
inline void InboundValue::clear_js_number_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() == kJsNumberValue) {
    _impl_.value_.js_number_value_ = 0;
    clear_has_value();
  }
}
inline double InboundValue::js_number_value() const {
  return _internal_js_number_value();
}
inline void InboundValue::set_js_number_value(double value) {
  if (value_case() != kJsNumberValue) {
    clear_value();
    set_has_js_number_value();
  }
  _impl_.value_.js_number_value_ = value;
}
inline double InboundValue::_internal_js_number_value() const {
  if (value_case() == kJsNumberValue) {
    return _impl_.value_.js_number_value_;
  }
  return 0;
}

inline bool InboundValue::has_value() const {
  return value_case() != VALUE_NOT_SET;
}
inline void InboundValue::clear_has_value() {
  _impl_._oneof_case_[0] = VALUE_NOT_SET;
}
inline InboundValue::ValueCase InboundValue::value_case() const {
  return InboundValue::ValueCase(_impl_._oneof_case_[0]);
}

inline int InboundListValue::_internal_values_size() const {
  return _internal_values().size();
}
inline int InboundListValue::values_size() const {
  return _internal_values_size();
}
inline void InboundListValue::clear_values() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.values_.Clear();
}
inline ::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NONNULL InboundListValue::mutable_values(int index)
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_mutable_values()->Mutable(index);
}
inline ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::InboundValue>* PROTOBUF_NONNULL InboundListValue::mutable_values()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  return _internal_mutable_values();
}
inline const ::baml_bridge::cffi::v1::InboundValue& InboundListValue::values(int index) const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_values().Get(index);
}
inline ::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NONNULL InboundListValue::add_values()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::baml_bridge::cffi::v1::InboundValue* _add = _internal_mutable_values()->Add();
  return _add;
}
inline const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::InboundValue>& InboundListValue::values() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_values();
}
inline const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::InboundValue>&
InboundListValue::_internal_values() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.values_;
}
inline ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::InboundValue>* PROTOBUF_NONNULL
InboundListValue::_internal_mutable_values() {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return &_impl_.values_;
}

inline int InboundMapValue::_internal_entries_size() const {
  return _internal_entries().size();
}
inline int InboundMapValue::entries_size() const {
  return _internal_entries_size();
}
inline void InboundMapValue::clear_entries() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.entries_.Clear();
}
inline ::baml_bridge::cffi::v1::InboundMapEntry* PROTOBUF_NONNULL InboundMapValue::mutable_entries(int index)
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_mutable_entries()->Mutable(index);
}
inline ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::InboundMapEntry>* PROTOBUF_NONNULL InboundMapValue::mutable_entries()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  return _internal_mutable_entries();
}
inline const ::baml_bridge::cffi::v1::InboundMapEntry& InboundMapValue::entries(int index) const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_entries().Get(index);
}
inline ::baml_bridge::cffi::v1::InboundMapEntry* PROTOBUF_NONNULL InboundMapValue::add_entries()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::baml_bridge::cffi::v1::InboundMapEntry* _add = _internal_mutable_entries()->Add();
  return _add;
}
inline const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::InboundMapEntry>& InboundMapValue::entries() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_entries();
}
inline const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::InboundMapEntry>&
InboundMapValue::_internal_entries() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.entries_;
}
inline ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::InboundMapEntry>* PROTOBUF_NONNULL
InboundMapValue::_internal_mutable_entries() {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return &_impl_.entries_;
}

inline bool InboundMapEntry::has_string_key() const {
  return key_case() == kStringKey;
}
inline void InboundMapEntry::set_has_string_key() {
  _impl_._oneof_case_[0] = kStringKey;
}
inline void InboundMapEntry::clear_string_key() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (key_case() == kStringKey) {
    _impl_.key_.string_key_.Destroy();
    clear_has_key();
  }
}
inline const ::std::string& InboundMapEntry::string_key() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_string_key();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void InboundMapEntry::set_string_key(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (key_case() != kStringKey) {
    clear_key();

    set_has_string_key();
    _impl_.key_.string_key_.InitDefault();
  }
  _impl_.key_.string_key_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL InboundMapEntry::mutable_string_key()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_string_key();
  return _s;
}
inline const ::std::string& InboundMapEntry::_internal_string_key() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  if (key_case() != kStringKey) {
    return ::google::protobuf::internal::GetEmptyStringAlreadyInited();
  }
  return _impl_.key_.string_key_.Get();
}
inline void InboundMapEntry::_internal_set_string_key(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (key_case() != kStringKey) {
    clear_key();

    set_has_string_key();
    _impl_.key_.string_key_.InitDefault();
  }
  _impl_.key_.string_key_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL InboundMapEntry::_internal_mutable_string_key() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (key_case() != kStringKey) {
    clear_key();

    set_has_string_key();
    _impl_.key_.string_key_.InitDefault();
  }
  return _impl_.key_.string_key_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE InboundMapEntry::release_string_key() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (key_case() != kStringKey) {
    return nullptr;
  }
  clear_has_key();
  return _impl_.key_.string_key_.Release();
}
inline void InboundMapEntry::set_allocated_string_key(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (has_key()) {
    clear_key();
  }
  if (value != nullptr) {
    set_has_string_key();
    _impl_.key_.string_key_.InitAllocated(value, GetArena());
  }
}

inline bool InboundMapEntry::has_int_key() const {
  return key_case() == kIntKey;
}
inline void InboundMapEntry::set_has_int_key() {
  _impl_._oneof_case_[0] = kIntKey;
}
inline void InboundMapEntry::clear_int_key() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (key_case() == kIntKey) {
    _impl_.key_.int_key_ = ::int64_t{0};
    clear_has_key();
  }
}
inline ::int64_t InboundMapEntry::int_key() const {
  return _internal_int_key();
}
inline void InboundMapEntry::set_int_key(::int64_t value) {
  if (key_case() != kIntKey) {
    clear_key();
    set_has_int_key();
  }
  _impl_.key_.int_key_ = value;
}
inline ::int64_t InboundMapEntry::_internal_int_key() const {
  if (key_case() == kIntKey) {
    return _impl_.key_.int_key_;
  }
  return ::int64_t{0};
}

inline bool InboundMapEntry::has_bool_key() const {
  return key_case() == kBoolKey;
}
inline void InboundMapEntry::set_has_bool_key() {
  _impl_._oneof_case_[0] = kBoolKey;
}
inline void InboundMapEntry::clear_bool_key() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (key_case() == kBoolKey) {
    _impl_.key_.bool_key_ = false;
    clear_has_key();
  }
}
inline bool InboundMapEntry::bool_key() const {
  return _internal_bool_key();
}
inline void InboundMapEntry::set_bool_key(bool value) {
  if (key_case() != kBoolKey) {
    clear_key();
    set_has_bool_key();
  }
  _impl_.key_.bool_key_ = value;
}
inline bool InboundMapEntry::_internal_bool_key() const {
  if (key_case() == kBoolKey) {
    return _impl_.key_.bool_key_;
  }
  return false;
}

inline bool InboundMapEntry::has_enum_key() const {
  return key_case() == kEnumKey;
}
inline bool InboundMapEntry::_internal_has_enum_key() const {
  return key_case() == kEnumKey;
}
inline void InboundMapEntry::set_has_enum_key() {
  _impl_._oneof_case_[0] = kEnumKey;
}
inline void InboundMapEntry::clear_enum_key() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (key_case() == kEnumKey) {
    if (GetArena() == nullptr) {
      delete _impl_.key_.enum_key_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.key_.enum_key_ != nullptr) {
        _impl_.key_.enum_key_->Clear();
      }
    }
    clear_has_key();
  }
}
inline ::baml_bridge::cffi::v1::InboundEnumValue* PROTOBUF_NULLABLE InboundMapEntry::release_enum_key() {
  if (key_case() == kEnumKey) {
    clear_has_key();
    auto* temp = _impl_.key_.enum_key_;
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.key_.enum_key_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::InboundEnumValue& InboundMapEntry::_internal_enum_key() const {
  return key_case() == kEnumKey ? *_impl_.key_.enum_key_ : reinterpret_cast<::baml_bridge::cffi::v1::InboundEnumValue&>(::baml_bridge::cffi::v1::_InboundEnumValue_default_instance_);
}
inline const ::baml_bridge::cffi::v1::InboundEnumValue& InboundMapEntry::enum_key() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_enum_key();
}
inline ::baml_bridge::cffi::v1::InboundEnumValue* PROTOBUF_NULLABLE InboundMapEntry::unsafe_arena_release_enum_key() {
  if (key_case() == kEnumKey) {
    clear_has_key();
    auto* temp = _impl_.key_.enum_key_;
    _impl_.key_.enum_key_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void InboundMapEntry::unsafe_arena_set_allocated_enum_key(
    ::baml_bridge::cffi::v1::InboundEnumValue* PROTOBUF_NULLABLE value) {
  clear_key();
  if (value) {
    set_has_enum_key();
    _impl_.key_.enum_key_ = value;
  }
}
inline ::baml_bridge::cffi::v1::InboundEnumValue* PROTOBUF_NONNULL InboundMapEntry::_internal_mutable_enum_key() {
  if (key_case() != kEnumKey) {
    clear_key();
    set_has_enum_key();
    _impl_.key_.enum_key_ =
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::InboundEnumValue>(GetArena());
  }
  return _impl_.key_.enum_key_;
}
inline ::baml_bridge::cffi::v1::InboundEnumValue* PROTOBUF_NONNULL InboundMapEntry::mutable_enum_key()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::InboundEnumValue* _msg = _internal_mutable_enum_key();
  return _msg;
}

inline bool InboundMapEntry::has_value() const {
  bool value = (_impl_._has_bits_[0] & 0x00000001u) != 0;
  PROTOBUF_ASSUME(!value || _impl_.value_ != nullptr);
  return value;
}
inline void InboundMapEntry::clear_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.value_ != nullptr) _impl_.value_->Clear();
  _impl_._has_bits_[0] &= ~0x00000001u;
}
inline const ::baml_bridge::cffi::v1::InboundValue& InboundMapEntry::_internal_value() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  const ::baml_bridge::cffi::v1::InboundValue* p = _impl_.value_;
  return p != nullptr ? *p : reinterpret_cast<const ::baml_bridge::cffi::v1::InboundValue&>(::baml_bridge::cffi::v1::_InboundValue_default_instance_);
}
inline const ::baml_bridge::cffi::v1::InboundValue& InboundMapEntry::value() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_value();
}
inline void InboundMapEntry::unsafe_arena_set_allocated_value(
    ::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (GetArena() == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.value_);
  }
  _impl_.value_ = reinterpret_cast<::baml_bridge::cffi::v1::InboundValue*>(value);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000001u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000001u;
  }
}
inline ::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NULLABLE InboundMapEntry::release_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000001u;
  ::baml_bridge::cffi::v1::InboundValue* released = _impl_.value_;
  _impl_.value_ = nullptr;
  if (::google::protobuf::internal::DebugHardenForceCopyInRelease()) {
    auto* old = reinterpret_cast<::google::protobuf::MessageLite*>(released);
    released = ::google::protobuf::internal::DuplicateIfNonNull(released);
    if (GetArena() == nullptr) {
      delete old;
    }
  } else {
    if (GetArena() != nullptr) {
      released = ::google::protobuf::internal::DuplicateIfNonNull(released);
    }
  }
  return released;
}
inline ::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NULLABLE InboundMapEntry::unsafe_arena_release_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000001u;
  ::baml_bridge::cffi::v1::InboundValue* temp = _impl_.value_;
  _impl_.value_ = nullptr;
  return temp;
}
inline ::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NONNULL InboundMapEntry::_internal_mutable_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.value_ == nullptr) {
    auto* p = ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::InboundValue>(GetArena());
    _impl_.value_ = reinterpret_cast<::baml_bridge::cffi::v1::InboundValue*>(p);
  }
  return _impl_.value_;
}
inline ::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NONNULL InboundMapEntry::mutable_value()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  _impl_._has_bits_[0] |= 0x00000001u;
  ::baml_bridge::cffi::v1::InboundValue* _msg = _internal_mutable_value();
  return _msg;
}
inline void InboundMapEntry::set_allocated_value(::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NULLABLE value) {
  ::google::protobuf::Arena* message_arena = GetArena();
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (message_arena == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.value_);
  }

  if (value != nullptr) {
    ::google::protobuf::Arena* submessage_arena = value->GetArena();
    if (message_arena != submessage_arena) {
      value = ::google::protobuf::internal::GetOwnedMessage(message_arena, value, submessage_arena);
    }
    _impl_._has_bits_[0] |= 0x00000001u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000001u;
  }

  _impl_.value_ = reinterpret_cast<::baml_bridge::cffi::v1::InboundValue*>(value);
}

inline bool InboundMapEntry::has_key() const {
  return key_case() != KEY_NOT_SET;
}
inline void InboundMapEntry::clear_has_key() {
  _impl_._oneof_case_[0] = KEY_NOT_SET;
}
inline InboundMapEntry::KeyCase InboundMapEntry::key_case() const {
  return InboundMapEntry::KeyCase(_impl_._oneof_case_[0]);
}

inline int InboundClassValue::_internal_fields_size() const {
  return _internal_fields().size();
}
inline int InboundClassValue::fields_size() const {
  return _internal_fields_size();
}
inline void InboundClassValue::clear_fields() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.fields_.Clear();
}
inline ::baml_bridge::cffi::v1::InboundMapEntry* PROTOBUF_NONNULL InboundClassValue::mutable_fields(int index)
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_mutable_fields()->Mutable(index);
}
inline ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::InboundMapEntry>* PROTOBUF_NONNULL InboundClassValue::mutable_fields()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  return _internal_mutable_fields();
}
inline const ::baml_bridge::cffi::v1::InboundMapEntry& InboundClassValue::fields(int index) const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_fields().Get(index);
}
inline ::baml_bridge::cffi::v1::InboundMapEntry* PROTOBUF_NONNULL InboundClassValue::add_fields()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::baml_bridge::cffi::v1::InboundMapEntry* _add = _internal_mutable_fields()->Add();
  return _add;
}
inline const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::InboundMapEntry>& InboundClassValue::fields() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_fields();
}
inline const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::InboundMapEntry>&
InboundClassValue::_internal_fields() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.fields_;
}
inline ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::InboundMapEntry>* PROTOBUF_NONNULL
InboundClassValue::_internal_mutable_fields() {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return &_impl_.fields_;
}

inline void InboundEnumValue::clear_name() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.name_.ClearToEmpty();
  _impl_._has_bits_[0] &= ~0x00000001u;
}
inline const ::std::string& InboundEnumValue::name() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_name();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void InboundEnumValue::set_name(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  _impl_.name_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL InboundEnumValue::mutable_name()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_name();
  return _s;
}
inline const ::std::string& InboundEnumValue::_internal_name() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.name_.Get();
}
inline void InboundEnumValue::_internal_set_name(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  _impl_.name_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL InboundEnumValue::_internal_mutable_name() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  return _impl_.name_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE InboundEnumValue::release_name() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if ((_impl_._has_bits_[0] & 0x00000001u) == 0) {
    return nullptr;
  }
  _impl_._has_bits_[0] &= ~0x00000001u;
  auto* released = _impl_.name_.Release();
  if (::google::protobuf::internal::DebugHardenForceCopyDefaultString()) {
    _impl_.name_.Set("", GetArena());
  }
  return released;
}
inline void InboundEnumValue::set_allocated_name(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000001u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000001u;
  }
  _impl_.name_.SetAllocated(value, GetArena());
  if (::google::protobuf::internal::DebugHardenForceCopyDefaultString() && _impl_.name_.IsDefault()) {
    _impl_.name_.Set("", GetArena());
  }
}

inline void InboundEnumValue::clear_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.value_.ClearToEmpty();
  _impl_._has_bits_[0] &= ~0x00000002u;
}
inline const ::std::string& InboundEnumValue::value() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_value();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void InboundEnumValue::set_value(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000002u;
  _impl_.value_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL InboundEnumValue::mutable_value()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_value();
  return _s;
}
inline const ::std::string& InboundEnumValue::_internal_value() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.value_.Get();
}
inline void InboundEnumValue::_internal_set_value(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000002u;
  _impl_.value_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL InboundEnumValue::_internal_mutable_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000002u;
  return _impl_.value_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE InboundEnumValue::release_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if ((_impl_._has_bits_[0] & 0x00000002u) == 0) {
    return nullptr;
  }
  _impl_._has_bits_[0] &= ~0x00000002u;
  auto* released = _impl_.value_.Release();
  if (::google::protobuf::internal::DebugHardenForceCopyDefaultString()) {
    _impl_.value_.Set("", GetArena());
  }
  return released;
}
inline void InboundEnumValue::set_allocated_value(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000002u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000002u;
  }
  _impl_.value_.SetAllocated(value, GetArena());
  if (::google::protobuf::internal::DebugHardenForceCopyDefaultString() && _impl_.value_.IsDefault()) {
    _impl_.value_.Set("", GetArena());
  }
}

inline void BamlTyArg::clear_type_var() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.type_var_.ClearToEmpty();
  _impl_._has_bits_[0] &= ~0x00000001u;
}
inline const ::std::string& BamlTyArg::type_var() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_type_var();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void BamlTyArg::set_type_var(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  _impl_.type_var_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlTyArg::mutable_type_var()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_type_var();
  return _s;
}
inline const ::std::string& BamlTyArg::_internal_type_var() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.type_var_.Get();
}
inline void BamlTyArg::_internal_set_type_var(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  _impl_.type_var_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlTyArg::_internal_mutable_type_var() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  return _impl_.type_var_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE BamlTyArg::release_type_var() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if ((_impl_._has_bits_[0] & 0x00000001u) == 0) {
    return nullptr;
  }
  _impl_._has_bits_[0] &= ~0x00000001u;
  auto* released = _impl_.type_var_.Release();
  if (::google::protobuf::internal::DebugHardenForceCopyDefaultString()) {
    _impl_.type_var_.Set("", GetArena());
  }
  return released;
}
inline void BamlTyArg::set_allocated_type_var(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000001u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000001u;
  }
  _impl_.type_var_.SetAllocated(value, GetArena());
  if (::google::protobuf::internal::DebugHardenForceCopyDefaultString() && _impl_.type_var_.IsDefault()) {
    _impl_.type_var_.Set("", GetArena());
  }
}

inline bool BamlTyArg::has_type_value() const {
  bool value = (_impl_._has_bits_[0] & 0x00000002u) != 0;
  PROTOBUF_ASSUME(!value || _impl_.type_value_ != nullptr);
  return value;
}
inline const ::baml_bridge::cffi::v1::BamlTy& BamlTyArg::_internal_type_value() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  const ::baml_bridge::cffi::v1::BamlTy* p = _impl_.type_value_;
  return p != nullptr ? *p : reinterpret_cast<const ::baml_bridge::cffi::v1::BamlTy&>(::baml_bridge::cffi::v1::_BamlTy_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlTy& BamlTyArg::type_value() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_type_value();
}
inline void BamlTyArg::unsafe_arena_set_allocated_type_value(
    ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (GetArena() == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.type_value_);
  }
  _impl_.type_value_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(value);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000002u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000002u;
  }
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE BamlTyArg::release_type_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000002u;
  ::baml_bridge::cffi::v1::BamlTy* released = _impl_.type_value_;
  _impl_.type_value_ = nullptr;
  if (::google::protobuf::internal::DebugHardenForceCopyInRelease()) {
    auto* old = reinterpret_cast<::google::protobuf::MessageLite*>(released);
    released = ::google::protobuf::internal::DuplicateIfNonNull(released);
    if (GetArena() == nullptr) {
      delete old;
    }
  } else {
    if (GetArena() != nullptr) {
      released = ::google::protobuf::internal::DuplicateIfNonNull(released);
    }
  }
  return released;
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE BamlTyArg::unsafe_arena_release_type_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000002u;
  ::baml_bridge::cffi::v1::BamlTy* temp = _impl_.type_value_;
  _impl_.type_value_ = nullptr;
  return temp;
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlTyArg::_internal_mutable_type_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.type_value_ == nullptr) {
    auto* p = ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlTy>(GetArena());
    _impl_.type_value_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(p);
  }
  return _impl_.type_value_;
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlTyArg::mutable_type_value()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  _impl_._has_bits_[0] |= 0x00000002u;
  ::baml_bridge::cffi::v1::BamlTy* _msg = _internal_mutable_type_value();
  return _msg;
}
inline void BamlTyArg::set_allocated_type_value(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value) {
  ::google::protobuf::Arena* message_arena = GetArena();
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (message_arena == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.type_value_);
  }

  if (value != nullptr) {
    ::google::protobuf::Arena* submessage_arena = reinterpret_cast<::google::protobuf::MessageLite*>(value)->GetArena();
    if (message_arena != submessage_arena) {
      value = ::google::protobuf::internal::GetOwnedMessage(message_arena, value, submessage_arena);
    }
    _impl_._has_bits_[0] |= 0x00000002u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000002u;
  }

  _impl_.type_value_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(value);
}

inline int CallFunctionArgs::_internal_kwargs_size() const {
  return _internal_kwargs().size();
}
inline int CallFunctionArgs::kwargs_size() const {
  return _internal_kwargs_size();
}
inline void CallFunctionArgs::clear_kwargs() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.kwargs_.Clear();
}
inline ::baml_bridge::cffi::v1::InboundMapEntry* PROTOBUF_NONNULL CallFunctionArgs::mutable_kwargs(int index)
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_mutable_kwargs()->Mutable(index);
}
inline ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::InboundMapEntry>* PROTOBUF_NONNULL CallFunctionArgs::mutable_kwargs()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  return _internal_mutable_kwargs();
}
inline const ::baml_bridge::cffi::v1::InboundMapEntry& CallFunctionArgs::kwargs(int index) const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_kwargs().Get(index);
}
inline ::baml_bridge::cffi::v1::InboundMapEntry* PROTOBUF_NONNULL CallFunctionArgs::add_kwargs()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::baml_bridge::cffi::v1::InboundMapEntry* _add = _internal_mutable_kwargs()->Add();
  return _add;
}
inline const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::InboundMapEntry>& CallFunctionArgs::kwargs() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_kwargs();
}
inline const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::InboundMapEntry>&
CallFunctionArgs::_internal_kwargs() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.kwargs_;
}
inline ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::InboundMapEntry>* PROTOBUF_NONNULL
CallFunctionArgs::_internal_mutable_kwargs() {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return &_impl_.kwargs_;
}

inline void CallFunctionArgs::clear_call_id() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.call_id_ = ::uint64_t{0u};
  _impl_._has_bits_[0] &= ~0x00000002u;
}
inline ::uint64_t CallFunctionArgs::call_id() const {
  return _internal_call_id();
}
inline void CallFunctionArgs::set_call_id(::uint64_t value) {
  _internal_set_call_id(value);
  _impl_._has_bits_[0] |= 0x00000002u;
}
inline ::uint64_t CallFunctionArgs::_internal_call_id() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.call_id_;
}
inline void CallFunctionArgs::_internal_set_call_id(::uint64_t value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.call_id_ = value;
}

inline int CallFunctionArgs::_internal_type_args_size() const {
  return _internal_type_args().size();
}
inline int CallFunctionArgs::type_args_size() const {
  return _internal_type_args_size();
}
inline void CallFunctionArgs::clear_type_args() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.type_args_.Clear();
}
inline ::baml_bridge::cffi::v1::BamlTyArg* PROTOBUF_NONNULL CallFunctionArgs::mutable_type_args(int index)
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_mutable_type_args()->Mutable(index);
}
inline ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTyArg>* PROTOBUF_NONNULL CallFunctionArgs::mutable_type_args()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  return _internal_mutable_type_args();
}
inline const ::baml_bridge::cffi::v1::BamlTyArg& CallFunctionArgs::type_args(int index) const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_type_args().Get(index);
}
inline ::baml_bridge::cffi::v1::BamlTyArg* PROTOBUF_NONNULL CallFunctionArgs::add_type_args()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::baml_bridge::cffi::v1::BamlTyArg* _add = _internal_mutable_type_args()->Add();
  return _add;
}
inline const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTyArg>& CallFunctionArgs::type_args() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_type_args();
}
inline const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTyArg>&
CallFunctionArgs::_internal_type_args() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.type_args_;
}
inline ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTyArg>* PROTOBUF_NONNULL
CallFunctionArgs::_internal_mutable_type_args() {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return &_impl_.type_args_;
}

inline bool CallFunctionArgs::has_function_name() const {
  return call_target_case() == kFunctionName;
}
inline void CallFunctionArgs::set_has_function_name() {
  _impl_._oneof_case_[0] = kFunctionName;
}
inline void CallFunctionArgs::clear_function_name() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (call_target_case() == kFunctionName) {
    _impl_.call_target_.function_name_.Destroy();
    clear_has_call_target();
  }
}
inline const ::std::string& CallFunctionArgs::function_name() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_function_name();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void CallFunctionArgs::set_function_name(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (call_target_case() != kFunctionName) {
    clear_call_target();

    set_has_function_name();
    _impl_.call_target_.function_name_.InitDefault();
  }
  _impl_.call_target_.function_name_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL CallFunctionArgs::mutable_function_name()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_function_name();
  return _s;
}
inline const ::std::string& CallFunctionArgs::_internal_function_name() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  if (call_target_case() != kFunctionName) {
    return ::google::protobuf::internal::GetEmptyStringAlreadyInited();
  }
  return _impl_.call_target_.function_name_.Get();
}
inline void CallFunctionArgs::_internal_set_function_name(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (call_target_case() != kFunctionName) {
    clear_call_target();

    set_has_function_name();
    _impl_.call_target_.function_name_.InitDefault();
  }
  _impl_.call_target_.function_name_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL CallFunctionArgs::_internal_mutable_function_name() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (call_target_case() != kFunctionName) {
    clear_call_target();

    set_has_function_name();
    _impl_.call_target_.function_name_.InitDefault();
  }
  return _impl_.call_target_.function_name_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE CallFunctionArgs::release_function_name() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (call_target_case() != kFunctionName) {
    return nullptr;
  }
  clear_has_call_target();
  return _impl_.call_target_.function_name_.Release();
}
inline void CallFunctionArgs::set_allocated_function_name(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (has_call_target()) {
    clear_call_target();
  }
  if (value != nullptr) {
    set_has_function_name();
    _impl_.call_target_.function_name_.InitAllocated(value, GetArena());
  }
}

inline bool CallFunctionArgs::has_function_handle() const {
  return call_target_case() == kFunctionHandle;
}
inline void CallFunctionArgs::set_has_function_handle() {
  _impl_._oneof_case_[0] = kFunctionHandle;
}
inline void CallFunctionArgs::clear_function_handle() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (call_target_case() == kFunctionHandle) {
    _impl_.call_target_.function_handle_ = ::uint64_t{0u};
    clear_has_call_target();
  }
}
inline ::uint64_t CallFunctionArgs::function_handle() const {
  return _internal_function_handle();
}
inline void CallFunctionArgs::set_function_handle(::uint64_t value) {
  if (call_target_case() != kFunctionHandle) {
    clear_call_target();
    set_has_function_handle();
  }
  _impl_.call_target_.function_handle_ = value;
}
inline ::uint64_t CallFunctionArgs::_internal_function_handle() const {
  if (call_target_case() == kFunctionHandle) {
    return _impl_.call_target_.function_handle_;
  }
  return ::uint64_t{0u};
}

inline bool CallFunctionArgs::has_invocation() const {
  bool value = (_impl_._has_bits_[0] & 0x00000001u) != 0;
  PROTOBUF_ASSUME(!value || _impl_.invocation_ != nullptr);
  return value;
}
inline void CallFunctionArgs::clear_invocation() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.invocation_ != nullptr) _impl_.invocation_->Clear();
  _impl_._has_bits_[0] &= ~0x00000001u;
}
inline const ::baml_bridge::cffi::v1::InvocationOptions& CallFunctionArgs::_internal_invocation() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  const ::baml_bridge::cffi::v1::InvocationOptions* p = _impl_.invocation_;
  return p != nullptr ? *p : reinterpret_cast<const ::baml_bridge::cffi::v1::InvocationOptions&>(::baml_bridge::cffi::v1::_InvocationOptions_default_instance_);
}
inline const ::baml_bridge::cffi::v1::InvocationOptions& CallFunctionArgs::invocation() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_invocation();
}
inline void CallFunctionArgs::unsafe_arena_set_allocated_invocation(
    ::baml_bridge::cffi::v1::InvocationOptions* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (GetArena() == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.invocation_);
  }
  _impl_.invocation_ = reinterpret_cast<::baml_bridge::cffi::v1::InvocationOptions*>(value);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000001u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000001u;
  }
}
inline ::baml_bridge::cffi::v1::InvocationOptions* PROTOBUF_NULLABLE CallFunctionArgs::release_invocation() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000001u;
  ::baml_bridge::cffi::v1::InvocationOptions* released = _impl_.invocation_;
  _impl_.invocation_ = nullptr;
  if (::google::protobuf::internal::DebugHardenForceCopyInRelease()) {
    auto* old = reinterpret_cast<::google::protobuf::MessageLite*>(released);
    released = ::google::protobuf::internal::DuplicateIfNonNull(released);
    if (GetArena() == nullptr) {
      delete old;
    }
  } else {
    if (GetArena() != nullptr) {
      released = ::google::protobuf::internal::DuplicateIfNonNull(released);
    }
  }
  return released;
}
inline ::baml_bridge::cffi::v1::InvocationOptions* PROTOBUF_NULLABLE CallFunctionArgs::unsafe_arena_release_invocation() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000001u;
  ::baml_bridge::cffi::v1::InvocationOptions* temp = _impl_.invocation_;
  _impl_.invocation_ = nullptr;
  return temp;
}
inline ::baml_bridge::cffi::v1::InvocationOptions* PROTOBUF_NONNULL CallFunctionArgs::_internal_mutable_invocation() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.invocation_ == nullptr) {
    auto* p = ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::InvocationOptions>(GetArena());
    _impl_.invocation_ = reinterpret_cast<::baml_bridge::cffi::v1::InvocationOptions*>(p);
  }
  return _impl_.invocation_;
}
inline ::baml_bridge::cffi::v1::InvocationOptions* PROTOBUF_NONNULL CallFunctionArgs::mutable_invocation()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  _impl_._has_bits_[0] |= 0x00000001u;
  ::baml_bridge::cffi::v1::InvocationOptions* _msg = _internal_mutable_invocation();
  return _msg;
}
inline void CallFunctionArgs::set_allocated_invocation(::baml_bridge::cffi::v1::InvocationOptions* PROTOBUF_NULLABLE value) {
  ::google::protobuf::Arena* message_arena = GetArena();
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (message_arena == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.invocation_);
  }

  if (value != nullptr) {
    ::google::protobuf::Arena* submessage_arena = value->GetArena();
    if (message_arena != submessage_arena) {
      value = ::google::protobuf::internal::GetOwnedMessage(message_arena, value, submessage_arena);
    }
    _impl_._has_bits_[0] |= 0x00000001u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000001u;
  }

  _impl_.invocation_ = reinterpret_cast<::baml_bridge::cffi::v1::InvocationOptions*>(value);
}

inline bool CallFunctionArgs::has_call_target() const {
  return call_target_case() != CALL_TARGET_NOT_SET;
}
inline void CallFunctionArgs::clear_has_call_target() {
  _impl_._oneof_case_[0] = CALL_TARGET_NOT_SET;
}
inline CallFunctionArgs::CallTargetCase CallFunctionArgs::call_target_case() const {
  return CallFunctionArgs::CallTargetCase(_impl_._oneof_case_[0]);
}

inline bool InvocationOptions::has_trace() const {
  bool value = (_impl_._has_bits_[0] & 0x00000001u) != 0;
  PROTOBUF_ASSUME(!value || _impl_.trace_ != nullptr);
  return value;
}
inline void InvocationOptions::clear_trace() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.trace_ != nullptr) _impl_.trace_->Clear();
  _impl_._has_bits_[0] &= ~0x00000001u;
}
inline const ::baml_bridge::cffi::v1::TraceSelection& InvocationOptions::_internal_trace() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  const ::baml_bridge::cffi::v1::TraceSelection* p = _impl_.trace_;
  return p != nullptr ? *p : reinterpret_cast<const ::baml_bridge::cffi::v1::TraceSelection&>(::baml_bridge::cffi::v1::_TraceSelection_default_instance_);
}
inline const ::baml_bridge::cffi::v1::TraceSelection& InvocationOptions::trace() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_trace();
}
inline void InvocationOptions::unsafe_arena_set_allocated_trace(
    ::baml_bridge::cffi::v1::TraceSelection* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (GetArena() == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.trace_);
  }
  _impl_.trace_ = reinterpret_cast<::baml_bridge::cffi::v1::TraceSelection*>(value);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000001u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000001u;
  }
}
inline ::baml_bridge::cffi::v1::TraceSelection* PROTOBUF_NULLABLE InvocationOptions::release_trace() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000001u;
  ::baml_bridge::cffi::v1::TraceSelection* released = _impl_.trace_;
  _impl_.trace_ = nullptr;
  if (::google::protobuf::internal::DebugHardenForceCopyInRelease()) {
    auto* old = reinterpret_cast<::google::protobuf::MessageLite*>(released);
    released = ::google::protobuf::internal::DuplicateIfNonNull(released);
    if (GetArena() == nullptr) {
      delete old;
    }
  } else {
    if (GetArena() != nullptr) {
      released = ::google::protobuf::internal::DuplicateIfNonNull(released);
    }
  }
  return released;
}
inline ::baml_bridge::cffi::v1::TraceSelection* PROTOBUF_NULLABLE InvocationOptions::unsafe_arena_release_trace() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000001u;
  ::baml_bridge::cffi::v1::TraceSelection* temp = _impl_.trace_;
  _impl_.trace_ = nullptr;
  return temp;
}
inline ::baml_bridge::cffi::v1::TraceSelection* PROTOBUF_NONNULL InvocationOptions::_internal_mutable_trace() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.trace_ == nullptr) {
    auto* p = ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::TraceSelection>(GetArena());
    _impl_.trace_ = reinterpret_cast<::baml_bridge::cffi::v1::TraceSelection*>(p);
  }
  return _impl_.trace_;
}
inline ::baml_bridge::cffi::v1::TraceSelection* PROTOBUF_NONNULL InvocationOptions::mutable_trace()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  _impl_._has_bits_[0] |= 0x00000001u;
  ::baml_bridge::cffi::v1::TraceSelection* _msg = _internal_mutable_trace();
  return _msg;
}
inline void InvocationOptions::set_allocated_trace(::baml_bridge::cffi::v1::TraceSelection* PROTOBUF_NULLABLE value) {
  ::google::protobuf::Arena* message_arena = GetArena();
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (message_arena == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.trace_);
  }

  if (value != nullptr) {
    ::google::protobuf::Arena* submessage_arena = value->GetArena();
    if (message_arena != submessage_arena) {
      value = ::google::protobuf::internal::GetOwnedMessage(message_arena, value, submessage_arena);
    }
    _impl_._has_bits_[0] |= 0x00000001u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000001u;
  }

  _impl_.trace_ = reinterpret_cast<::baml_bridge::cffi::v1::TraceSelection*>(value);
}

inline bool InvocationOptions::has_cancel() const {
  bool value = (_impl_._has_bits_[0] & 0x00000002u) != 0;
  PROTOBUF_ASSUME(!value || _impl_.cancel_ != nullptr);
  return value;
}
inline void InvocationOptions::clear_cancel() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.cancel_ != nullptr) _impl_.cancel_->Clear();
  _impl_._has_bits_[0] &= ~0x00000002u;
}
inline const ::baml_bridge::cffi::v1::InboundValue& InvocationOptions::_internal_cancel() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  const ::baml_bridge::cffi::v1::InboundValue* p = _impl_.cancel_;
  return p != nullptr ? *p : reinterpret_cast<const ::baml_bridge::cffi::v1::InboundValue&>(::baml_bridge::cffi::v1::_InboundValue_default_instance_);
}
inline const ::baml_bridge::cffi::v1::InboundValue& InvocationOptions::cancel() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_cancel();
}
inline void InvocationOptions::unsafe_arena_set_allocated_cancel(
    ::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (GetArena() == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.cancel_);
  }
  _impl_.cancel_ = reinterpret_cast<::baml_bridge::cffi::v1::InboundValue*>(value);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000002u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000002u;
  }
}
inline ::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NULLABLE InvocationOptions::release_cancel() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000002u;
  ::baml_bridge::cffi::v1::InboundValue* released = _impl_.cancel_;
  _impl_.cancel_ = nullptr;
  if (::google::protobuf::internal::DebugHardenForceCopyInRelease()) {
    auto* old = reinterpret_cast<::google::protobuf::MessageLite*>(released);
    released = ::google::protobuf::internal::DuplicateIfNonNull(released);
    if (GetArena() == nullptr) {
      delete old;
    }
  } else {
    if (GetArena() != nullptr) {
      released = ::google::protobuf::internal::DuplicateIfNonNull(released);
    }
  }
  return released;
}
inline ::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NULLABLE InvocationOptions::unsafe_arena_release_cancel() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000002u;
  ::baml_bridge::cffi::v1::InboundValue* temp = _impl_.cancel_;
  _impl_.cancel_ = nullptr;
  return temp;
}
inline ::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NONNULL InvocationOptions::_internal_mutable_cancel() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.cancel_ == nullptr) {
    auto* p = ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::InboundValue>(GetArena());
    _impl_.cancel_ = reinterpret_cast<::baml_bridge::cffi::v1::InboundValue*>(p);
  }
  return _impl_.cancel_;
}
inline ::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NONNULL InvocationOptions::mutable_cancel()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  _impl_._has_bits_[0] |= 0x00000002u;
  ::baml_bridge::cffi::v1::InboundValue* _msg = _internal_mutable_cancel();
  return _msg;
}
inline void InvocationOptions::set_allocated_cancel(::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NULLABLE value) {
  ::google::protobuf::Arena* message_arena = GetArena();
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (message_arena == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.cancel_);
  }

  if (value != nullptr) {
    ::google::protobuf::Arena* submessage_arena = value->GetArena();
    if (message_arena != submessage_arena) {
      value = ::google::protobuf::internal::GetOwnedMessage(message_arena, value, submessage_arena);
    }
    _impl_._has_bits_[0] |= 0x00000002u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000002u;
  }

  _impl_.cancel_ = reinterpret_cast<::baml_bridge::cffi::v1::InboundValue*>(value);
}

inline bool InvocationOptions::has_deadline_ns() const {
  bool value = (_impl_._has_bits_[0] & 0x00000004u) != 0;
  return value;
}
inline void InvocationOptions::clear_deadline_ns() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.deadline_ns_ = ::uint64_t{0u};
  _impl_._has_bits_[0] &= ~0x00000004u;
}
inline ::uint64_t InvocationOptions::deadline_ns() const {
  return _internal_deadline_ns();
}
inline void InvocationOptions::set_deadline_ns(::uint64_t value) {
  _internal_set_deadline_ns(value);
  _impl_._has_bits_[0] |= 0x00000004u;
}
inline ::uint64_t InvocationOptions::_internal_deadline_ns() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.deadline_ns_;
}
inline void InvocationOptions::_internal_set_deadline_ns(::uint64_t value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.deadline_ns_ = value;
}

inline void InvocationOptions::clear_inherited_state() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.inherited_state_ = ::uint64_t{0u};
  _impl_._has_bits_[0] &= ~0x00000008u;
}
inline ::uint64_t InvocationOptions::inherited_state() const {
  return _internal_inherited_state();
}
inline void InvocationOptions::set_inherited_state(::uint64_t value) {
  _internal_set_inherited_state(value);
  _impl_._has_bits_[0] |= 0x00000008u;
}
inline ::uint64_t InvocationOptions::_internal_inherited_state() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.inherited_state_;
}
inline void InvocationOptions::_internal_set_inherited_state(::uint64_t value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.inherited_state_ = value;
}

inline void InvocationOptions::clear_host_environment() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.host_environment_ = ::uint64_t{0u};
  _impl_._has_bits_[0] &= ~0x00000010u;
}
inline ::uint64_t InvocationOptions::host_environment() const {
  return _internal_host_environment();
}
inline void InvocationOptions::set_host_environment(::uint64_t value) {
  _internal_set_host_environment(value);
  _impl_._has_bits_[0] |= 0x00000010u;
}
inline ::uint64_t InvocationOptions::_internal_host_environment() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.host_environment_;
}
inline void InvocationOptions::_internal_set_host_environment(::uint64_t value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.host_environment_ = value;
}

inline bool TraceSelection::has_options() const {
  return selection_case() == kOptions;
}
inline bool TraceSelection::_internal_has_options() const {
  return selection_case() == kOptions;
}
inline void TraceSelection::set_has_options() {
  _impl_._oneof_case_[0] = kOptions;
}
inline void TraceSelection::clear_options() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (selection_case() == kOptions) {
    if (GetArena() == nullptr) {
      delete _impl_.selection_.options_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.selection_.options_ != nullptr) {
        _impl_.selection_.options_->Clear();
      }
    }
    clear_has_selection();
  }
}
inline ::baml_bridge::cffi::v1::TraceOptions* PROTOBUF_NULLABLE TraceSelection::release_options() {
  if (selection_case() == kOptions) {
    clear_has_selection();
    auto* temp = _impl_.selection_.options_;
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.selection_.options_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::TraceOptions& TraceSelection::_internal_options() const {
  return selection_case() == kOptions ? *_impl_.selection_.options_ : reinterpret_cast<::baml_bridge::cffi::v1::TraceOptions&>(::baml_bridge::cffi::v1::_TraceOptions_default_instance_);
}
inline const ::baml_bridge::cffi::v1::TraceOptions& TraceSelection::options() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_options();
}
inline ::baml_bridge::cffi::v1::TraceOptions* PROTOBUF_NULLABLE TraceSelection::unsafe_arena_release_options() {
  if (selection_case() == kOptions) {
    clear_has_selection();
    auto* temp = _impl_.selection_.options_;
    _impl_.selection_.options_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void TraceSelection::unsafe_arena_set_allocated_options(
    ::baml_bridge::cffi::v1::TraceOptions* PROTOBUF_NULLABLE value) {
  clear_selection();
  if (value) {
    set_has_options();
    _impl_.selection_.options_ = value;
  }
}
inline ::baml_bridge::cffi::v1::TraceOptions* PROTOBUF_NONNULL TraceSelection::_internal_mutable_options() {
  if (selection_case() != kOptions) {
    clear_selection();
    set_has_options();
    _impl_.selection_.options_ =
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::TraceOptions>(GetArena());
  }
  return _impl_.selection_.options_;
}
inline ::baml_bridge::cffi::v1::TraceOptions* PROTOBUF_NONNULL TraceSelection::mutable_options()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::TraceOptions* _msg = _internal_mutable_options();
  return _msg;
}

inline bool TraceSelection::has_reservation() const {
  return selection_case() == kReservation;
}
inline void TraceSelection::set_has_reservation() {
  _impl_._oneof_case_[0] = kReservation;
}
inline void TraceSelection::clear_reservation() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (selection_case() == kReservation) {
    _impl_.selection_.reservation_ = ::uint64_t{0u};
    clear_has_selection();
  }
}
inline ::uint64_t TraceSelection::reservation() const {
  return _internal_reservation();
}
inline void TraceSelection::set_reservation(::uint64_t value) {
  if (selection_case() != kReservation) {
    clear_selection();
    set_has_reservation();
  }
  _impl_.selection_.reservation_ = value;
}
inline ::uint64_t TraceSelection::_internal_reservation() const {
  if (selection_case() == kReservation) {
    return _impl_.selection_.reservation_;
  }
  return ::uint64_t{0u};
}

inline bool TraceSelection::has_selection() const {
  return selection_case() != SELECTION_NOT_SET;
}
inline void TraceSelection::clear_has_selection() {
  _impl_._oneof_case_[0] = SELECTION_NOT_SET;
}
inline TraceSelection::SelectionCase TraceSelection::selection_case() const {
  return TraceSelection::SelectionCase(_impl_._oneof_case_[0]);
}

inline bool TraceOptions::has_mode() const {
  bool value = (_impl_._has_bits_[0] & 0x00000002u) != 0;
  return value;
}
inline void TraceOptions::clear_mode() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.mode_ = 0;
  _impl_._has_bits_[0] &= ~0x00000002u;
}
inline ::baml_bridge::cffi::v1::TraceMode TraceOptions::mode() const {
  return _internal_mode();
}
inline void TraceOptions::set_mode(::baml_bridge::cffi::v1::TraceMode value) {
  _internal_set_mode(value);
  _impl_._has_bits_[0] |= 0x00000002u;
}
inline ::baml_bridge::cffi::v1::TraceMode TraceOptions::_internal_mode() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return static_cast<::baml_bridge::cffi::v1::TraceMode>(_impl_.mode_);
}
inline void TraceOptions::_internal_set_mode(::baml_bridge::cffi::v1::TraceMode value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.mode_ = value;
}

inline bool TraceOptions::has_inputs() const {
  bool value = (_impl_._has_bits_[0] & 0x00000004u) != 0;
  return value;
}
inline void TraceOptions::clear_inputs() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.inputs_ = false;
  _impl_._has_bits_[0] &= ~0x00000004u;
}
inline bool TraceOptions::inputs() const {
  return _internal_inputs();
}
inline void TraceOptions::set_inputs(bool value) {
  _internal_set_inputs(value);
  _impl_._has_bits_[0] |= 0x00000004u;
}
inline bool TraceOptions::_internal_inputs() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.inputs_;
}
inline void TraceOptions::_internal_set_inputs(bool value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.inputs_ = value;
}

inline bool TraceOptions::has_output() const {
  bool value = (_impl_._has_bits_[0] & 0x00000008u) != 0;
  return value;
}
inline void TraceOptions::clear_output() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.output_ = false;
  _impl_._has_bits_[0] &= ~0x00000008u;
}
inline bool TraceOptions::output() const {
  return _internal_output();
}
inline void TraceOptions::set_output(bool value) {
  _internal_set_output(value);
  _impl_._has_bits_[0] |= 0x00000008u;
}
inline bool TraceOptions::_internal_output() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.output_;
}
inline void TraceOptions::_internal_set_output(bool value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.output_ = value;
}

inline bool TraceOptions::has_error() const {
  bool value = (_impl_._has_bits_[0] & 0x00000010u) != 0;
  return value;
}
inline void TraceOptions::clear_error() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.error_ = false;
  _impl_._has_bits_[0] &= ~0x00000010u;
}
inline bool TraceOptions::error() const {
  return _internal_error();
}
inline void TraceOptions::set_error(bool value) {
  _internal_set_error(value);
  _impl_._has_bits_[0] |= 0x00000010u;
}
inline bool TraceOptions::_internal_error() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.error_;
}
inline void TraceOptions::_internal_set_error(bool value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.error_ = value;
}

inline bool TraceOptions::has_distinct_id() const {
  bool value = (_impl_._has_bits_[0] & 0x00000001u) != 0;
  return value;
}
inline void TraceOptions::clear_distinct_id() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.distinct_id_.ClearToEmpty();
  _impl_._has_bits_[0] &= ~0x00000001u;
}
inline const ::std::string& TraceOptions::distinct_id() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_distinct_id();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void TraceOptions::set_distinct_id(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  _impl_.distinct_id_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL TraceOptions::mutable_distinct_id()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_distinct_id();
  return _s;
}
inline const ::std::string& TraceOptions::_internal_distinct_id() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.distinct_id_.Get();
}
inline void TraceOptions::_internal_set_distinct_id(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  _impl_.distinct_id_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL TraceOptions::_internal_mutable_distinct_id() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  return _impl_.distinct_id_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE TraceOptions::release_distinct_id() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if ((_impl_._has_bits_[0] & 0x00000001u) == 0) {
    return nullptr;
  }
  _impl_._has_bits_[0] &= ~0x00000001u;
  auto* released = _impl_.distinct_id_.Release();
  if (::google::protobuf::internal::DebugHardenForceCopyDefaultString()) {
    _impl_.distinct_id_.Set("", GetArena());
  }
  return released;
}
inline void TraceOptions::set_allocated_distinct_id(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000001u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000001u;
  }
  _impl_.distinct_id_.SetAllocated(value, GetArena());
  if (::google::protobuf::internal::DebugHardenForceCopyDefaultString() && _impl_.distinct_id_.IsDefault()) {
    _impl_.distinct_id_.Set("", GetArena());
  }
}

inline int TraceOptions::_internal_metadata_size() const {
  return _internal_metadata().size();
}
inline int TraceOptions::metadata_size() const {
  return _internal_metadata_size();
}
inline void TraceOptions::clear_metadata() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.metadata_.Clear();
}
inline const ::google::protobuf::Map<std::string, ::baml_bridge::cffi::v1::TraceMetadataValue>& TraceOptions::_internal_metadata() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.metadata_.GetMap();
}
inline const ::google::protobuf::Map<std::string, ::baml_bridge::cffi::v1::TraceMetadataValue>& TraceOptions::metadata() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_metadata();
}
inline ::google::protobuf::Map<std::string, ::baml_bridge::cffi::v1::TraceMetadataValue>* PROTOBUF_NONNULL TraceOptions::_internal_mutable_metadata() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  return _impl_.metadata_.MutableMap();
}
inline ::google::protobuf::Map<std::string, ::baml_bridge::cffi::v1::TraceMetadataValue>* PROTOBUF_NONNULL TraceOptions::mutable_metadata()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_mutable_metadata();
}

inline bool TraceMetadataValue::has_string_value() const {
  return value_case() == kStringValue;
}
inline void TraceMetadataValue::set_has_string_value() {
  _impl_._oneof_case_[0] = kStringValue;
}
inline void TraceMetadataValue::clear_string_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() == kStringValue) {
    _impl_.value_.string_value_.Destroy();
    clear_has_value();
  }
}
inline const ::std::string& TraceMetadataValue::string_value() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_string_value();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void TraceMetadataValue::set_string_value(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() != kStringValue) {
    clear_value();

    set_has_string_value();
    _impl_.value_.string_value_.InitDefault();
  }
  _impl_.value_.string_value_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL TraceMetadataValue::mutable_string_value()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_string_value();
  return _s;
}
inline const ::std::string& TraceMetadataValue::_internal_string_value() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  if (value_case() != kStringValue) {
    return ::google::protobuf::internal::GetEmptyStringAlreadyInited();
  }
  return _impl_.value_.string_value_.Get();
}
inline void TraceMetadataValue::_internal_set_string_value(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() != kStringValue) {
    clear_value();

    set_has_string_value();
    _impl_.value_.string_value_.InitDefault();
  }
  _impl_.value_.string_value_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL TraceMetadataValue::_internal_mutable_string_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() != kStringValue) {
    clear_value();

    set_has_string_value();
    _impl_.value_.string_value_.InitDefault();
  }
  return _impl_.value_.string_value_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE TraceMetadataValue::release_string_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() != kStringValue) {
    return nullptr;
  }
  clear_has_value();
  return _impl_.value_.string_value_.Release();
}
inline void TraceMetadataValue::set_allocated_string_value(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (has_value()) {
    clear_value();
  }
  if (value != nullptr) {
    set_has_string_value();
    _impl_.value_.string_value_.InitAllocated(value, GetArena());
  }
}

inline bool TraceMetadataValue::has_int_value() const {
  return value_case() == kIntValue;
}
inline void TraceMetadataValue::set_has_int_value() {
  _impl_._oneof_case_[0] = kIntValue;
}
inline void TraceMetadataValue::clear_int_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() == kIntValue) {
    _impl_.value_.int_value_ = ::int64_t{0};
    clear_has_value();
  }
}
inline ::int64_t TraceMetadataValue::int_value() const {
  return _internal_int_value();
}
inline void TraceMetadataValue::set_int_value(::int64_t value) {
  if (value_case() != kIntValue) {
    clear_value();
    set_has_int_value();
  }
  _impl_.value_.int_value_ = value;
}
inline ::int64_t TraceMetadataValue::_internal_int_value() const {
  if (value_case() == kIntValue) {
    return _impl_.value_.int_value_;
  }
  return ::int64_t{0};
}

inline bool TraceMetadataValue::has_float_value() const {
  return value_case() == kFloatValue;
}
inline void TraceMetadataValue::set_has_float_value() {
  _impl_._oneof_case_[0] = kFloatValue;
}
inline void TraceMetadataValue::clear_float_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() == kFloatValue) {
    _impl_.value_.float_value_ = 0;
    clear_has_value();
  }
}
inline double TraceMetadataValue::float_value() const {
  return _internal_float_value();
}
inline void TraceMetadataValue::set_float_value(double value) {
  if (value_case() != kFloatValue) {
    clear_value();
    set_has_float_value();
  }
  _impl_.value_.float_value_ = value;
}
inline double TraceMetadataValue::_internal_float_value() const {
  if (value_case() == kFloatValue) {
    return _impl_.value_.float_value_;
  }
  return 0;
}

inline bool TraceMetadataValue::has_bool_value() const {
  return value_case() == kBoolValue;
}
inline void TraceMetadataValue::set_has_bool_value() {
  _impl_._oneof_case_[0] = kBoolValue;
}
inline void TraceMetadataValue::clear_bool_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() == kBoolValue) {
    _impl_.value_.bool_value_ = false;
    clear_has_value();
  }
}
inline bool TraceMetadataValue::bool_value() const {
  return _internal_bool_value();
}
inline void TraceMetadataValue::set_bool_value(bool value) {
  if (value_case() != kBoolValue) {
    clear_value();
    set_has_bool_value();
  }
  _impl_.value_.bool_value_ = value;
}
inline bool TraceMetadataValue::_internal_bool_value() const {
  if (value_case() == kBoolValue) {
    return _impl_.value_.bool_value_;
  }
  return false;
}

inline bool TraceMetadataValue::has_remove() const {
  return value_case() == kRemove;
}
inline void TraceMetadataValue::set_has_remove() {
  _impl_._oneof_case_[0] = kRemove;
}
inline void TraceMetadataValue::clear_remove() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() == kRemove) {
    _impl_.value_.remove_ = false;
    clear_has_value();
  }
}
inline bool TraceMetadataValue::remove() const {
  return _internal_remove();
}
inline void TraceMetadataValue::set_remove(bool value) {
  if (value_case() != kRemove) {
    clear_value();
    set_has_remove();
  }
  _impl_.value_.remove_ = value;
}
inline bool TraceMetadataValue::_internal_remove() const {
  if (value_case() == kRemove) {
    return _impl_.value_.remove_;
  }
  return false;
}

inline bool TraceMetadataValue::has_value() const {
  return value_case() != VALUE_NOT_SET;
}
inline void TraceMetadataValue::clear_has_value() {
  _impl_._oneof_case_[0] = VALUE_NOT_SET;
}
inline TraceMetadataValue::ValueCase TraceMetadataValue::value_case() const {
  return TraceMetadataValue::ValueCase(_impl_._oneof_case_[0]);
}

inline bool CallAck::has_error() const {
  return response_case() == kError;
}
inline void CallAck::set_has_error() {
  _impl_._oneof_case_[0] = kError;
}
inline void CallAck::clear_error() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (response_case() == kError) {
    _impl_.response_.error_.Destroy();
    clear_has_response();
  }
}
inline const ::std::string& CallAck::error() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_error();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void CallAck::set_error(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (response_case() != kError) {
    clear_response();

    set_has_error();
    _impl_.response_.error_.InitDefault();
  }
  _impl_.response_.error_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL CallAck::mutable_error()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_error();
  return _s;
}
inline const ::std::string& CallAck::_internal_error() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  if (response_case() != kError) {
    return ::google::protobuf::internal::GetEmptyStringAlreadyInited();
  }
  return _impl_.response_.error_.Get();
}
inline void CallAck::_internal_set_error(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (response_case() != kError) {
    clear_response();

    set_has_error();
    _impl_.response_.error_.InitDefault();
  }
  _impl_.response_.error_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL CallAck::_internal_mutable_error() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (response_case() != kError) {
    clear_response();

    set_has_error();
    _impl_.response_.error_.InitDefault();
  }
  return _impl_.response_.error_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE CallAck::release_error() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (response_case() != kError) {
    return nullptr;
  }
  clear_has_response();
  return _impl_.response_.error_.Release();
}
inline void CallAck::set_allocated_error(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (has_response()) {
    clear_response();
  }
  if (value != nullptr) {
    set_has_error();
    _impl_.response_.error_.InitAllocated(value, GetArena());
  }
}

inline bool CallAck::has_response() const {
  return response_case() != RESPONSE_NOT_SET;
}
inline void CallAck::clear_has_response() {
  _impl_._oneof_case_[0] = RESPONSE_NOT_SET;
}
inline CallAck::ResponseCase CallAck::response_case() const {
  return CallAck::ResponseCase(_impl_._oneof_case_[0]);
}

inline bool HostCallCompletion::has_returned() const {
  return outcome_case() == kReturned;
}
inline bool HostCallCompletion::_internal_has_returned() const {
  return outcome_case() == kReturned;
}
inline void HostCallCompletion::set_has_returned() {
  _impl_._oneof_case_[0] = kReturned;
}
inline void HostCallCompletion::clear_returned() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (outcome_case() == kReturned) {
    if (GetArena() == nullptr) {
      delete _impl_.outcome_.returned_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.outcome_.returned_ != nullptr) {
        _impl_.outcome_.returned_->Clear();
      }
    }
    clear_has_outcome();
  }
}
inline ::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NULLABLE HostCallCompletion::release_returned() {
  if (outcome_case() == kReturned) {
    clear_has_outcome();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::InboundValue*>(_impl_.outcome_.returned_);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.outcome_.returned_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::InboundValue& HostCallCompletion::_internal_returned() const {
  return outcome_case() == kReturned ? *reinterpret_cast<::baml_bridge::cffi::v1::InboundValue*>(_impl_.outcome_.returned_) : reinterpret_cast<::baml_bridge::cffi::v1::InboundValue&>(::baml_bridge::cffi::v1::_InboundValue_default_instance_);
}
inline const ::baml_bridge::cffi::v1::InboundValue& HostCallCompletion::returned() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_returned();
}
inline ::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NULLABLE HostCallCompletion::unsafe_arena_release_returned() {
  if (outcome_case() == kReturned) {
    clear_has_outcome();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::InboundValue*>(_impl_.outcome_.returned_);
    _impl_.outcome_.returned_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void HostCallCompletion::unsafe_arena_set_allocated_returned(
    ::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NULLABLE value) {
  clear_outcome();
  if (value) {
    set_has_returned();
    _impl_.outcome_.returned_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NONNULL HostCallCompletion::_internal_mutable_returned() {
  if (outcome_case() != kReturned) {
    clear_outcome();
    set_has_returned();
    _impl_.outcome_.returned_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::InboundValue>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::InboundValue*>(_impl_.outcome_.returned_);
}
inline ::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NONNULL HostCallCompletion::mutable_returned()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::InboundValue* _msg = _internal_mutable_returned();
  return _msg;
}

inline bool HostCallCompletion::has_thrown() const {
  return outcome_case() == kThrown;
}
inline bool HostCallCompletion::_internal_has_thrown() const {
  return outcome_case() == kThrown;
}
inline void HostCallCompletion::set_has_thrown() {
  _impl_._oneof_case_[0] = kThrown;
}
inline void HostCallCompletion::clear_thrown() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (outcome_case() == kThrown) {
    if (GetArena() == nullptr) {
      delete _impl_.outcome_.thrown_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.outcome_.thrown_ != nullptr) {
        _impl_.outcome_.thrown_->Clear();
      }
    }
    clear_has_outcome();
  }
}
inline ::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NULLABLE HostCallCompletion::release_thrown() {
  if (outcome_case() == kThrown) {
    clear_has_outcome();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::InboundValue*>(_impl_.outcome_.thrown_);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.outcome_.thrown_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::InboundValue& HostCallCompletion::_internal_thrown() const {
  return outcome_case() == kThrown ? *reinterpret_cast<::baml_bridge::cffi::v1::InboundValue*>(_impl_.outcome_.thrown_) : reinterpret_cast<::baml_bridge::cffi::v1::InboundValue&>(::baml_bridge::cffi::v1::_InboundValue_default_instance_);
}
inline const ::baml_bridge::cffi::v1::InboundValue& HostCallCompletion::thrown() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_thrown();
}
inline ::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NULLABLE HostCallCompletion::unsafe_arena_release_thrown() {
  if (outcome_case() == kThrown) {
    clear_has_outcome();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::InboundValue*>(_impl_.outcome_.thrown_);
    _impl_.outcome_.thrown_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void HostCallCompletion::unsafe_arena_set_allocated_thrown(
    ::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NULLABLE value) {
  clear_outcome();
  if (value) {
    set_has_thrown();
    _impl_.outcome_.thrown_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NONNULL HostCallCompletion::_internal_mutable_thrown() {
  if (outcome_case() != kThrown) {
    clear_outcome();
    set_has_thrown();
    _impl_.outcome_.thrown_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::InboundValue>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::InboundValue*>(_impl_.outcome_.thrown_);
}
inline ::baml_bridge::cffi::v1::InboundValue* PROTOBUF_NONNULL HostCallCompletion::mutable_thrown()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::InboundValue* _msg = _internal_mutable_thrown();
  return _msg;
}

inline bool HostCallCompletion::has_raised() const {
  return outcome_case() == kRaised;
}
inline bool HostCallCompletion::_internal_has_raised() const {
  return outcome_case() == kRaised;
}
inline void HostCallCompletion::set_has_raised() {
  _impl_._oneof_case_[0] = kRaised;
}
inline void HostCallCompletion::clear_raised() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (outcome_case() == kRaised) {
    if (GetArena() == nullptr) {
      delete _impl_.outcome_.raised_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.outcome_.raised_ != nullptr) {
        _impl_.outcome_.raised_->Clear();
      }
    }
    clear_has_outcome();
  }
}
inline ::baml_bridge::cffi::v1::HostException* PROTOBUF_NULLABLE HostCallCompletion::release_raised() {
  if (outcome_case() == kRaised) {
    clear_has_outcome();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::HostException*>(_impl_.outcome_.raised_);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.outcome_.raised_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::HostException& HostCallCompletion::_internal_raised() const {
  return outcome_case() == kRaised ? *reinterpret_cast<::baml_bridge::cffi::v1::HostException*>(_impl_.outcome_.raised_) : reinterpret_cast<::baml_bridge::cffi::v1::HostException&>(::baml_bridge::cffi::v1::_HostException_default_instance_);
}
inline const ::baml_bridge::cffi::v1::HostException& HostCallCompletion::raised() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_raised();
}
inline ::baml_bridge::cffi::v1::HostException* PROTOBUF_NULLABLE HostCallCompletion::unsafe_arena_release_raised() {
  if (outcome_case() == kRaised) {
    clear_has_outcome();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::HostException*>(_impl_.outcome_.raised_);
    _impl_.outcome_.raised_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void HostCallCompletion::unsafe_arena_set_allocated_raised(
    ::baml_bridge::cffi::v1::HostException* PROTOBUF_NULLABLE value) {
  clear_outcome();
  if (value) {
    set_has_raised();
    _impl_.outcome_.raised_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::HostException* PROTOBUF_NONNULL HostCallCompletion::_internal_mutable_raised() {
  if (outcome_case() != kRaised) {
    clear_outcome();
    set_has_raised();
    _impl_.outcome_.raised_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::HostException>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::HostException*>(_impl_.outcome_.raised_);
}
inline ::baml_bridge::cffi::v1::HostException* PROTOBUF_NONNULL HostCallCompletion::mutable_raised()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::HostException* _msg = _internal_mutable_raised();
  return _msg;
}

inline bool HostCallCompletion::has_contract_violation() const {
  return outcome_case() == kContractViolation;
}
inline void HostCallCompletion::set_has_contract_violation() {
  _impl_._oneof_case_[0] = kContractViolation;
}
inline void HostCallCompletion::clear_contract_violation() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (outcome_case() == kContractViolation) {
    _impl_.outcome_.contract_violation_.Destroy();
    clear_has_outcome();
  }
}
inline const ::std::string& HostCallCompletion::contract_violation() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_contract_violation();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void HostCallCompletion::set_contract_violation(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (outcome_case() != kContractViolation) {
    clear_outcome();

    set_has_contract_violation();
    _impl_.outcome_.contract_violation_.InitDefault();
  }
  _impl_.outcome_.contract_violation_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL HostCallCompletion::mutable_contract_violation()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_contract_violation();
  return _s;
}
inline const ::std::string& HostCallCompletion::_internal_contract_violation() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  if (outcome_case() != kContractViolation) {
    return ::google::protobuf::internal::GetEmptyStringAlreadyInited();
  }
  return _impl_.outcome_.contract_violation_.Get();
}
inline void HostCallCompletion::_internal_set_contract_violation(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (outcome_case() != kContractViolation) {
    clear_outcome();

    set_has_contract_violation();
    _impl_.outcome_.contract_violation_.InitDefault();
  }
  _impl_.outcome_.contract_violation_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL HostCallCompletion::_internal_mutable_contract_violation() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (outcome_case() != kContractViolation) {
    clear_outcome();

    set_has_contract_violation();
    _impl_.outcome_.contract_violation_.InitDefault();
  }
  return _impl_.outcome_.contract_violation_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE HostCallCompletion::release_contract_violation() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (outcome_case() != kContractViolation) {
    return nullptr;
  }
  clear_has_outcome();
  return _impl_.outcome_.contract_violation_.Release();
}
inline void HostCallCompletion::set_allocated_contract_violation(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (has_outcome()) {
    clear_outcome();
  }
  if (value != nullptr) {
    set_has_contract_violation();
    _impl_.outcome_.contract_violation_.InitAllocated(value, GetArena());
  }
}

inline bool HostCallCompletion::has_bridge_failure() const {
  return outcome_case() == kBridgeFailure;
}
inline void HostCallCompletion::set_has_bridge_failure() {
  _impl_._oneof_case_[0] = kBridgeFailure;
}
inline void HostCallCompletion::clear_bridge_failure() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (outcome_case() == kBridgeFailure) {
    _impl_.outcome_.bridge_failure_.Destroy();
    clear_has_outcome();
  }
}
inline const ::std::string& HostCallCompletion::bridge_failure() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_bridge_failure();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void HostCallCompletion::set_bridge_failure(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (outcome_case() != kBridgeFailure) {
    clear_outcome();

    set_has_bridge_failure();
    _impl_.outcome_.bridge_failure_.InitDefault();
  }
  _impl_.outcome_.bridge_failure_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL HostCallCompletion::mutable_bridge_failure()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_bridge_failure();
  return _s;
}
inline const ::std::string& HostCallCompletion::_internal_bridge_failure() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  if (outcome_case() != kBridgeFailure) {
    return ::google::protobuf::internal::GetEmptyStringAlreadyInited();
  }
  return _impl_.outcome_.bridge_failure_.Get();
}
inline void HostCallCompletion::_internal_set_bridge_failure(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (outcome_case() != kBridgeFailure) {
    clear_outcome();

    set_has_bridge_failure();
    _impl_.outcome_.bridge_failure_.InitDefault();
  }
  _impl_.outcome_.bridge_failure_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL HostCallCompletion::_internal_mutable_bridge_failure() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (outcome_case() != kBridgeFailure) {
    clear_outcome();

    set_has_bridge_failure();
    _impl_.outcome_.bridge_failure_.InitDefault();
  }
  return _impl_.outcome_.bridge_failure_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE HostCallCompletion::release_bridge_failure() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (outcome_case() != kBridgeFailure) {
    return nullptr;
  }
  clear_has_outcome();
  return _impl_.outcome_.bridge_failure_.Release();
}
inline void HostCallCompletion::set_allocated_bridge_failure(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (has_outcome()) {
    clear_outcome();
  }
  if (value != nullptr) {
    set_has_bridge_failure();
    _impl_.outcome_.bridge_failure_.InitAllocated(value, GetArena());
  }
}

inline bool HostCallCompletion::has_outcome() const {
  return outcome_case() != OUTCOME_NOT_SET;
}
inline void HostCallCompletion::clear_has_outcome() {
  _impl_._oneof_case_[0] = OUTCOME_NOT_SET;
}
inline HostCallCompletion::OutcomeCase HostCallCompletion::outcome_case() const {
  return HostCallCompletion::OutcomeCase(_impl_._oneof_case_[0]);
}

inline void HostException::clear_message() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.message_.ClearToEmpty();
  _impl_._has_bits_[0] &= ~0x00000001u;
}
inline const ::std::string& HostException::message() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_message();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void HostException::set_message(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  _impl_.message_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL HostException::mutable_message()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_message();
  return _s;
}
inline const ::std::string& HostException::_internal_message() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.message_.Get();
}
inline void HostException::_internal_set_message(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  _impl_.message_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL HostException::_internal_mutable_message() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  return _impl_.message_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE HostException::release_message() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if ((_impl_._has_bits_[0] & 0x00000001u) == 0) {
    return nullptr;
  }
  _impl_._has_bits_[0] &= ~0x00000001u;
  auto* released = _impl_.message_.Release();
  if (::google::protobuf::internal::DebugHardenForceCopyDefaultString()) {
    _impl_.message_.Set("", GetArena());
  }
  return released;
}
inline void HostException::set_allocated_message(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000001u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000001u;
  }
  _impl_.message_.SetAllocated(value, GetArena());
  if (::google::protobuf::internal::DebugHardenForceCopyDefaultString() && _impl_.message_.IsDefault()) {
    _impl_.message_.Set("", GetArena());
  }
}

inline void HostException::clear_class_name() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.class_name_.ClearToEmpty();
  _impl_._has_bits_[0] &= ~0x00000002u;
}
inline const ::std::string& HostException::class_name() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_class_name();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void HostException::set_class_name(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000002u;
  _impl_.class_name_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL HostException::mutable_class_name()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_class_name();
  return _s;
}
inline const ::std::string& HostException::_internal_class_name() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.class_name_.Get();
}
inline void HostException::_internal_set_class_name(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000002u;
  _impl_.class_name_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL HostException::_internal_mutable_class_name() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000002u;
  return _impl_.class_name_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE HostException::release_class_name() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if ((_impl_._has_bits_[0] & 0x00000002u) == 0) {
    return nullptr;
  }
  _impl_._has_bits_[0] &= ~0x00000002u;
  auto* released = _impl_.class_name_.Release();
  if (::google::protobuf::internal::DebugHardenForceCopyDefaultString()) {
    _impl_.class_name_.Set("", GetArena());
  }
  return released;
}
inline void HostException::set_allocated_class_name(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000002u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000002u;
  }
  _impl_.class_name_.SetAllocated(value, GetArena());
  if (::google::protobuf::internal::DebugHardenForceCopyDefaultString() && _impl_.class_name_.IsDefault()) {
    _impl_.class_name_.Set("", GetArena());
  }
}

inline void HostException::clear_language() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.language_.ClearToEmpty();
  _impl_._has_bits_[0] &= ~0x00000004u;
}
inline const ::std::string& HostException::language() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_language();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void HostException::set_language(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000004u;
  _impl_.language_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL HostException::mutable_language()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_language();
  return _s;
}
inline const ::std::string& HostException::_internal_language() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.language_.Get();
}
inline void HostException::_internal_set_language(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000004u;
  _impl_.language_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL HostException::_internal_mutable_language() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000004u;
  return _impl_.language_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE HostException::release_language() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if ((_impl_._has_bits_[0] & 0x00000004u) == 0) {
    return nullptr;
  }
  _impl_._has_bits_[0] &= ~0x00000004u;
  auto* released = _impl_.language_.Release();
  if (::google::protobuf::internal::DebugHardenForceCopyDefaultString()) {
    _impl_.language_.Set("", GetArena());
  }
  return released;
}
inline void HostException::set_allocated_language(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000004u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000004u;
  }
  _impl_.language_.SetAllocated(value, GetArena());
  if (::google::protobuf::internal::DebugHardenForceCopyDefaultString() && _impl_.language_.IsDefault()) {
    _impl_.language_.Set("", GetArena());
  }
}

inline bool HostException::has_traceback() const {
  bool value = (_impl_._has_bits_[0] & 0x00000008u) != 0;
  return value;
}
inline void HostException::clear_traceback() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.traceback_.ClearToEmpty();
  _impl_._has_bits_[0] &= ~0x00000008u;
}
inline const ::std::string& HostException::traceback() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_traceback();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void HostException::set_traceback(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000008u;
  _impl_.traceback_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL HostException::mutable_traceback()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_traceback();
  return _s;
}
inline const ::std::string& HostException::_internal_traceback() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.traceback_.Get();
}
inline void HostException::_internal_set_traceback(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000008u;
  _impl_.traceback_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL HostException::_internal_mutable_traceback() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000008u;
  return _impl_.traceback_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE HostException::release_traceback() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if ((_impl_._has_bits_[0] & 0x00000008u) == 0) {
    return nullptr;
  }
  _impl_._has_bits_[0] &= ~0x00000008u;
  auto* released = _impl_.traceback_.Release();
  if (::google::protobuf::internal::DebugHardenForceCopyDefaultString()) {
    _impl_.traceback_.Set("", GetArena());
  }
  return released;
}
inline void HostException::set_allocated_traceback(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000008u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000008u;
  }
  _impl_.traceback_.SetAllocated(value, GetArena());
  if (::google::protobuf::internal::DebugHardenForceCopyDefaultString() && _impl_.traceback_.IsDefault()) {
    _impl_.traceback_.Set("", GetArena());
  }
}

inline void HostException::clear_handle() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.handle_ = ::uint64_t{0u};
  _impl_._has_bits_[0] &= ~0x00000010u;
}
inline ::uint64_t HostException::handle() const {
  return _internal_handle();
}
inline void HostException::set_handle(::uint64_t value) {
  _internal_set_handle(value);
  _impl_._has_bits_[0] |= 0x00000010u;
}
inline ::uint64_t HostException::_internal_handle() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.handle_;
}
inline void HostException::_internal_set_handle(::uint64_t value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.handle_ = value;
}

#ifdef __GNUC__
#pragma GCC diagnostic pop
#endif

}
}
}


namespace google {
namespace protobuf {

template <>
struct is_proto_enum<::baml_bridge::cffi::v1::TraceMode> : std::true_type {};

}
}

#include "google/protobuf/port_undef.inc"

#endif
