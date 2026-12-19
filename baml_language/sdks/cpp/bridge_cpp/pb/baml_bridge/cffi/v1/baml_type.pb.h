#ifndef baml_5fbridge_2fcffi_2fv1_2fbaml_5ftype_2eproto_2epb_2eh
#define baml_5fbridge_2fcffi_2fv1_2fbaml_5ftype_2eproto_2epb_2eh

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
#include "google/protobuf/generated_enum_util.h"

#include "google/protobuf/port_def.inc"

#define PROTOBUF_INTERNAL_EXPORT_baml_5fbridge_2fcffi_2fv1_2fbaml_5ftype_2eproto

namespace google {
namespace protobuf {
namespace internal {
template <typename T>
::absl::string_view GetAnyMessageName();
}
}
}

struct TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5ftype_2eproto {
  static const ::uint32_t offsets[];
};
namespace baml_bridge {
namespace cffi {
namespace v1 {
enum BamlTyFunctionParamMode : int;
extern const uint32_t BamlTyFunctionParamMode_internal_data_[];
enum BamlTyMediaKind : int;
extern const uint32_t BamlTyMediaKind_internal_data_[];
enum BamlTyPrimitiveKind : int;
extern const uint32_t BamlTyPrimitiveKind_internal_data_[];
class BamlTy;
struct BamlTyDefaultTypeInternal;
extern BamlTyDefaultTypeInternal _BamlTy_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<27> BamlTy_class_data_;
class BamlTyAssociatedBinding;
struct BamlTyAssociatedBindingDefaultTypeInternal;
extern BamlTyAssociatedBindingDefaultTypeInternal _BamlTyAssociatedBinding_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<44> BamlTyAssociatedBinding_class_data_;
class BamlTyAssociatedTypeProjection;
struct BamlTyAssociatedTypeProjectionDefaultTypeInternal;
extern BamlTyAssociatedTypeProjectionDefaultTypeInternal _BamlTyAssociatedTypeProjection_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<51> BamlTyAssociatedTypeProjection_class_data_;
class BamlTyClass;
struct BamlTyClassDefaultTypeInternal;
extern BamlTyClassDefaultTypeInternal _BamlTyClass_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<32> BamlTyClass_class_data_;
class BamlTyEnum;
struct BamlTyEnumDefaultTypeInternal;
extern BamlTyEnumDefaultTypeInternal _BamlTyEnum_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<31> BamlTyEnum_class_data_;
class BamlTyEnumVariant;
struct BamlTyEnumVariantDefaultTypeInternal;
extern BamlTyEnumVariantDefaultTypeInternal _BamlTyEnumVariant_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<38> BamlTyEnumVariant_class_data_;
class BamlTyFunction;
struct BamlTyFunctionDefaultTypeInternal;
extern BamlTyFunctionDefaultTypeInternal _BamlTyFunction_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<35> BamlTyFunction_class_data_;
class BamlTyFunctionParam;
struct BamlTyFunctionParamDefaultTypeInternal;
extern BamlTyFunctionParamDefaultTypeInternal _BamlTyFunctionParam_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<40> BamlTyFunctionParam_class_data_;
class BamlTyFuture;
struct BamlTyFutureDefaultTypeInternal;
extern BamlTyFutureDefaultTypeInternal _BamlTyFuture_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<33> BamlTyFuture_class_data_;
class BamlTyInterface;
struct BamlTyInterfaceDefaultTypeInternal;
extern BamlTyInterfaceDefaultTypeInternal _BamlTyInterface_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<36> BamlTyInterface_class_data_;
class BamlTyList;
struct BamlTyListDefaultTypeInternal;
extern BamlTyListDefaultTypeInternal _BamlTyList_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<31> BamlTyList_class_data_;
class BamlTyLiteral;
struct BamlTyLiteralDefaultTypeInternal;
extern BamlTyLiteralDefaultTypeInternal _BamlTyLiteral_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<34> BamlTyLiteral_class_data_;
class BamlTyMap;
struct BamlTyMapDefaultTypeInternal;
extern BamlTyMapDefaultTypeInternal _BamlTyMap_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<30> BamlTyMap_class_data_;
class BamlTyMedia;
struct BamlTyMediaDefaultTypeInternal;
extern BamlTyMediaDefaultTypeInternal _BamlTyMedia_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<32> BamlTyMedia_class_data_;
class BamlTyMetaType;
struct BamlTyMetaTypeDefaultTypeInternal;
extern BamlTyMetaTypeDefaultTypeInternal _BamlTyMetaType_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<35> BamlTyMetaType_class_data_;
class BamlTyNever;
struct BamlTyNeverDefaultTypeInternal;
extern BamlTyNeverDefaultTypeInternal _BamlTyNever_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<32> BamlTyNever_class_data_;
class BamlTyOptional;
struct BamlTyOptionalDefaultTypeInternal;
extern BamlTyOptionalDefaultTypeInternal _BamlTyOptional_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<35> BamlTyOptional_class_data_;
class BamlTyPrimitive;
struct BamlTyPrimitiveDefaultTypeInternal;
extern BamlTyPrimitiveDefaultTypeInternal _BamlTyPrimitive_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<36> BamlTyPrimitive_class_data_;
class BamlTyPromptAst;
struct BamlTyPromptAstDefaultTypeInternal;
extern BamlTyPromptAstDefaultTypeInternal _BamlTyPromptAst_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<36> BamlTyPromptAst_class_data_;
class BamlTyResource;
struct BamlTyResourceDefaultTypeInternal;
extern BamlTyResourceDefaultTypeInternal _BamlTyResource_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<35> BamlTyResource_class_data_;
class BamlTyTuple;
struct BamlTyTupleDefaultTypeInternal;
extern BamlTyTupleDefaultTypeInternal _BamlTyTuple_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<32> BamlTyTuple_class_data_;
class BamlTyTypeAlias;
struct BamlTyTypeAliasDefaultTypeInternal;
extern BamlTyTypeAliasDefaultTypeInternal _BamlTyTypeAlias_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<36> BamlTyTypeAlias_class_data_;
class BamlTyTypeVar;
struct BamlTyTypeVarDefaultTypeInternal;
extern BamlTyTypeVarDefaultTypeInternal _BamlTyTypeVar_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<34> BamlTyTypeVar_class_data_;
class BamlTyUnion;
struct BamlTyUnionDefaultTypeInternal;
extern BamlTyUnionDefaultTypeInternal _BamlTyUnion_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<32> BamlTyUnion_class_data_;
class BamlTyUnknown;
struct BamlTyUnknownDefaultTypeInternal;
extern BamlTyUnknownDefaultTypeInternal _BamlTyUnknown_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<34> BamlTyUnknown_class_data_;
}
}
}
namespace google {
namespace protobuf {
template <>
internal::EnumTraitsT<::baml_bridge::cffi::v1::BamlTyFunctionParamMode_internal_data_>
    internal::EnumTraitsImpl::value<::baml_bridge::cffi::v1::BamlTyFunctionParamMode>;
template <>
internal::EnumTraitsT<::baml_bridge::cffi::v1::BamlTyMediaKind_internal_data_>
    internal::EnumTraitsImpl::value<::baml_bridge::cffi::v1::BamlTyMediaKind>;
template <>
internal::EnumTraitsT<::baml_bridge::cffi::v1::BamlTyPrimitiveKind_internal_data_>
    internal::EnumTraitsImpl::value<::baml_bridge::cffi::v1::BamlTyPrimitiveKind>;
}
}

namespace baml_bridge {
namespace cffi {
namespace v1 {
enum BamlTyPrimitiveKind : int {
  BAML_TY_PRIMITIVE_UNSPECIFIED = 0,
  BAML_TY_PRIMITIVE_STRING = 1,
  BAML_TY_PRIMITIVE_INT = 2,
  BAML_TY_PRIMITIVE_FLOAT = 3,
  BAML_TY_PRIMITIVE_BOOL = 4,
  BAML_TY_PRIMITIVE_NULL = 5,
  BAML_TY_PRIMITIVE_BYTES = 6,
  BAML_TY_PRIMITIVE_BIGINT = 7,
  BamlTyPrimitiveKind_INT_MIN_SENTINEL_DO_NOT_USE_ =
      ::std::numeric_limits<::int32_t>::min(),
  BamlTyPrimitiveKind_INT_MAX_SENTINEL_DO_NOT_USE_ =
      ::std::numeric_limits<::int32_t>::max(),
};

extern const uint32_t BamlTyPrimitiveKind_internal_data_[];
inline constexpr BamlTyPrimitiveKind BamlTyPrimitiveKind_MIN =
    static_cast<BamlTyPrimitiveKind>(0);
inline constexpr BamlTyPrimitiveKind BamlTyPrimitiveKind_MAX =
    static_cast<BamlTyPrimitiveKind>(7);
inline bool BamlTyPrimitiveKind_IsValid(int value) {
  return 0 <= value && value <= 7;
}
inline constexpr int BamlTyPrimitiveKind_ARRAYSIZE = 7 + 1;
const ::std::string& BamlTyPrimitiveKind_Name(BamlTyPrimitiveKind value);
template <typename T>
const ::std::string& BamlTyPrimitiveKind_Name(T value) {
  static_assert(::std::is_same<T, BamlTyPrimitiveKind>::value ||
                    ::std::is_integral<T>::value,
                "Incorrect type passed to BamlTyPrimitiveKind_Name().");
  return BamlTyPrimitiveKind_Name(static_cast<BamlTyPrimitiveKind>(value));
}
bool BamlTyPrimitiveKind_Parse(
    ::absl::string_view name, BamlTyPrimitiveKind* PROTOBUF_NONNULL value);
enum BamlTyMediaKind : int {
  BAML_TY_MEDIA_KIND_UNSPECIFIED = 0,
  BAML_TY_MEDIA_KIND_IMAGE = 1,
  BAML_TY_MEDIA_KIND_AUDIO = 2,
  BAML_TY_MEDIA_KIND_VIDEO = 3,
  BAML_TY_MEDIA_KIND_PDF = 4,
  BAML_TY_MEDIA_KIND_GENERIC = 5,
  BamlTyMediaKind_INT_MIN_SENTINEL_DO_NOT_USE_ =
      ::std::numeric_limits<::int32_t>::min(),
  BamlTyMediaKind_INT_MAX_SENTINEL_DO_NOT_USE_ =
      ::std::numeric_limits<::int32_t>::max(),
};

extern const uint32_t BamlTyMediaKind_internal_data_[];
inline constexpr BamlTyMediaKind BamlTyMediaKind_MIN =
    static_cast<BamlTyMediaKind>(0);
inline constexpr BamlTyMediaKind BamlTyMediaKind_MAX =
    static_cast<BamlTyMediaKind>(5);
inline bool BamlTyMediaKind_IsValid(int value) {
  return 0 <= value && value <= 5;
}
inline constexpr int BamlTyMediaKind_ARRAYSIZE = 5 + 1;
const ::std::string& BamlTyMediaKind_Name(BamlTyMediaKind value);
template <typename T>
const ::std::string& BamlTyMediaKind_Name(T value) {
  static_assert(::std::is_same<T, BamlTyMediaKind>::value ||
                    ::std::is_integral<T>::value,
                "Incorrect type passed to BamlTyMediaKind_Name().");
  return BamlTyMediaKind_Name(static_cast<BamlTyMediaKind>(value));
}
bool BamlTyMediaKind_Parse(
    ::absl::string_view name, BamlTyMediaKind* PROTOBUF_NONNULL value);
enum BamlTyFunctionParamMode : int {
  BAML_TY_FUNCTION_PARAM_MODE_UNSPECIFIED = 0,
  BAML_TY_FUNCTION_PARAM_MODE_REQUIRED = 1,
  BAML_TY_FUNCTION_PARAM_MODE_OPTIONAL = 2,
  BamlTyFunctionParamMode_INT_MIN_SENTINEL_DO_NOT_USE_ =
      ::std::numeric_limits<::int32_t>::min(),
  BamlTyFunctionParamMode_INT_MAX_SENTINEL_DO_NOT_USE_ =
      ::std::numeric_limits<::int32_t>::max(),
};

extern const uint32_t BamlTyFunctionParamMode_internal_data_[];
inline constexpr BamlTyFunctionParamMode BamlTyFunctionParamMode_MIN =
    static_cast<BamlTyFunctionParamMode>(0);
inline constexpr BamlTyFunctionParamMode BamlTyFunctionParamMode_MAX =
    static_cast<BamlTyFunctionParamMode>(2);
inline bool BamlTyFunctionParamMode_IsValid(int value) {
  return 0 <= value && value <= 2;
}
inline constexpr int BamlTyFunctionParamMode_ARRAYSIZE = 2 + 1;
const ::std::string& BamlTyFunctionParamMode_Name(BamlTyFunctionParamMode value);
template <typename T>
const ::std::string& BamlTyFunctionParamMode_Name(T value) {
  static_assert(::std::is_same<T, BamlTyFunctionParamMode>::value ||
                    ::std::is_integral<T>::value,
                "Incorrect type passed to BamlTyFunctionParamMode_Name().");
  return BamlTyFunctionParamMode_Name(static_cast<BamlTyFunctionParamMode>(value));
}
bool BamlTyFunctionParamMode_Parse(
    ::absl::string_view name, BamlTyFunctionParamMode* PROTOBUF_NONNULL value);

class BamlTyUnknown final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlTyUnknown() : BamlTyUnknown(nullptr) {}
  ~BamlTyUnknown() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlTyUnknown* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlTyUnknown));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlTyUnknown(::google::protobuf::internal::ConstantInitialized);

  inline BamlTyUnknown(const BamlTyUnknown& from) : BamlTyUnknown(nullptr, from) {}
  inline BamlTyUnknown(BamlTyUnknown&& from) noexcept
      : BamlTyUnknown(nullptr, ::std::move(from)) {}
  inline BamlTyUnknown& operator=(const BamlTyUnknown& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlTyUnknown& operator=(BamlTyUnknown&& from) noexcept {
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

  static const BamlTyUnknown& default_instance() {
    return *reinterpret_cast<const BamlTyUnknown*>(
        &_BamlTyUnknown_default_instance_);
  }
  static constexpr int kIndexInFileMessages = 10;
  friend void swap(BamlTyUnknown& a, BamlTyUnknown& b) { a.Swap(&b); }
  inline void Swap(BamlTyUnknown* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlTyUnknown* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlTyUnknown* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlTyUnknown>(arena);
  }
  void CopyFrom(const BamlTyUnknown& from);
  void MergeFrom(const BamlTyUnknown& from) { BamlTyUnknown::MergeImpl(*this, from); }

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
  void InternalSwap(BamlTyUnknown* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlTyUnknown"; }

 protected:
  explicit BamlTyUnknown(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlTyUnknown(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlTyUnknown& from);
  BamlTyUnknown(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlTyUnknown&& from) noexcept
      : BamlTyUnknown(arena) {
    *this = ::std::move(from);
  }
  const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL GetClassData() const PROTOBUF_FINAL;
  static void* PROTOBUF_NONNULL PlacementNew_(
      const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  static constexpr auto InternalNewImpl_();

 public:
  static constexpr auto InternalGenerateClassData_();

 private:
  class _Internal;
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<0, 0,
                                   0, 0,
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
        const BamlTyUnknown& from_msg);
    ::google::protobuf::internal::CachedSize _cached_size_;
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5ftype_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<34> BamlTyUnknown_class_data_;

class BamlTyTypeVar final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlTyTypeVar() : BamlTyTypeVar(nullptr) {}
  ~BamlTyTypeVar() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlTyTypeVar* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlTyTypeVar));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlTyTypeVar(::google::protobuf::internal::ConstantInitialized);

  inline BamlTyTypeVar(const BamlTyTypeVar& from) : BamlTyTypeVar(nullptr, from) {}
  inline BamlTyTypeVar(BamlTyTypeVar&& from) noexcept
      : BamlTyTypeVar(nullptr, ::std::move(from)) {}
  inline BamlTyTypeVar& operator=(const BamlTyTypeVar& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlTyTypeVar& operator=(BamlTyTypeVar&& from) noexcept {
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

  static const BamlTyTypeVar& default_instance() {
    return *reinterpret_cast<const BamlTyTypeVar*>(
        &_BamlTyTypeVar_default_instance_);
  }
  static constexpr int kIndexInFileMessages = 22;
  friend void swap(BamlTyTypeVar& a, BamlTyTypeVar& b) { a.Swap(&b); }
  inline void Swap(BamlTyTypeVar* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlTyTypeVar* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlTyTypeVar* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlTyTypeVar>(arena);
  }
  void CopyFrom(const BamlTyTypeVar& from);
  void MergeFrom(const BamlTyTypeVar& from) { BamlTyTypeVar::MergeImpl(*this, from); }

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
  void InternalSwap(BamlTyTypeVar* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlTyTypeVar"; }

 protected:
  explicit BamlTyTypeVar(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlTyTypeVar(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlTyTypeVar& from);
  BamlTyTypeVar(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlTyTypeVar&& from) noexcept
      : BamlTyTypeVar(arena) {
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
    kIndexFieldNumber = 2,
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
  void clear_index() ;
  ::uint32_t index() const;
  void set_index(::uint32_t value);

  private:
  ::uint32_t _internal_index() const;
  void _internal_set_index(::uint32_t value);

  public:
 private:
  class _Internal;
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<1, 2,
                                   0, 46,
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
        const BamlTyTypeVar& from_msg);
    ::google::protobuf::internal::HasBits<1> _has_bits_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::google::protobuf::internal::ArenaStringPtr name_;
    ::uint32_t index_;
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5ftype_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<34> BamlTyTypeVar_class_data_;

class BamlTyResource final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlTyResource() : BamlTyResource(nullptr) {}
  ~BamlTyResource() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlTyResource* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlTyResource));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlTyResource(::google::protobuf::internal::ConstantInitialized);

  inline BamlTyResource(const BamlTyResource& from) : BamlTyResource(nullptr, from) {}
  inline BamlTyResource(BamlTyResource&& from) noexcept
      : BamlTyResource(nullptr, ::std::move(from)) {}
  inline BamlTyResource& operator=(const BamlTyResource& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlTyResource& operator=(BamlTyResource&& from) noexcept {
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

  static const BamlTyResource& default_instance() {
    return *reinterpret_cast<const BamlTyResource*>(
        &_BamlTyResource_default_instance_);
  }
  static constexpr int kIndexInFileMessages = 20;
  friend void swap(BamlTyResource& a, BamlTyResource& b) { a.Swap(&b); }
  inline void Swap(BamlTyResource* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlTyResource* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlTyResource* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlTyResource>(arena);
  }
  void CopyFrom(const BamlTyResource& from);
  void MergeFrom(const BamlTyResource& from) { BamlTyResource::MergeImpl(*this, from); }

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
  void InternalSwap(BamlTyResource* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlTyResource"; }

 protected:
  explicit BamlTyResource(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlTyResource(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlTyResource& from);
  BamlTyResource(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlTyResource&& from) noexcept
      : BamlTyResource(arena) {
    *this = ::std::move(from);
  }
  const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL GetClassData() const PROTOBUF_FINAL;
  static void* PROTOBUF_NONNULL PlacementNew_(
      const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  static constexpr auto InternalNewImpl_();

 public:
  static constexpr auto InternalGenerateClassData_();

 private:
  class _Internal;
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<0, 0,
                                   0, 0,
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
        const BamlTyResource& from_msg);
    ::google::protobuf::internal::CachedSize _cached_size_;
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5ftype_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<35> BamlTyResource_class_data_;

class BamlTyPromptAst final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlTyPromptAst() : BamlTyPromptAst(nullptr) {}
  ~BamlTyPromptAst() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlTyPromptAst* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlTyPromptAst));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlTyPromptAst(::google::protobuf::internal::ConstantInitialized);

  inline BamlTyPromptAst(const BamlTyPromptAst& from) : BamlTyPromptAst(nullptr, from) {}
  inline BamlTyPromptAst(BamlTyPromptAst&& from) noexcept
      : BamlTyPromptAst(nullptr, ::std::move(from)) {}
  inline BamlTyPromptAst& operator=(const BamlTyPromptAst& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlTyPromptAst& operator=(BamlTyPromptAst&& from) noexcept {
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

  static const BamlTyPromptAst& default_instance() {
    return *reinterpret_cast<const BamlTyPromptAst*>(
        &_BamlTyPromptAst_default_instance_);
  }
  static constexpr int kIndexInFileMessages = 21;
  friend void swap(BamlTyPromptAst& a, BamlTyPromptAst& b) { a.Swap(&b); }
  inline void Swap(BamlTyPromptAst* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlTyPromptAst* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlTyPromptAst* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlTyPromptAst>(arena);
  }
  void CopyFrom(const BamlTyPromptAst& from);
  void MergeFrom(const BamlTyPromptAst& from) { BamlTyPromptAst::MergeImpl(*this, from); }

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
  void InternalSwap(BamlTyPromptAst* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlTyPromptAst"; }

 protected:
  explicit BamlTyPromptAst(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlTyPromptAst(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlTyPromptAst& from);
  BamlTyPromptAst(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlTyPromptAst&& from) noexcept
      : BamlTyPromptAst(arena) {
    *this = ::std::move(from);
  }
  const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL GetClassData() const PROTOBUF_FINAL;
  static void* PROTOBUF_NONNULL PlacementNew_(
      const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  static constexpr auto InternalNewImpl_();

 public:
  static constexpr auto InternalGenerateClassData_();

 private:
  class _Internal;
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<0, 0,
                                   0, 0,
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
        const BamlTyPromptAst& from_msg);
    ::google::protobuf::internal::CachedSize _cached_size_;
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5ftype_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<36> BamlTyPromptAst_class_data_;

class BamlTyPrimitive final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlTyPrimitive() : BamlTyPrimitive(nullptr) {}
  ~BamlTyPrimitive() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlTyPrimitive* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlTyPrimitive));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlTyPrimitive(::google::protobuf::internal::ConstantInitialized);

  inline BamlTyPrimitive(const BamlTyPrimitive& from) : BamlTyPrimitive(nullptr, from) {}
  inline BamlTyPrimitive(BamlTyPrimitive&& from) noexcept
      : BamlTyPrimitive(nullptr, ::std::move(from)) {}
  inline BamlTyPrimitive& operator=(const BamlTyPrimitive& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlTyPrimitive& operator=(BamlTyPrimitive&& from) noexcept {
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

  static const BamlTyPrimitive& default_instance() {
    return *reinterpret_cast<const BamlTyPrimitive*>(
        &_BamlTyPrimitive_default_instance_);
  }
  static constexpr int kIndexInFileMessages = 1;
  friend void swap(BamlTyPrimitive& a, BamlTyPrimitive& b) { a.Swap(&b); }
  inline void Swap(BamlTyPrimitive* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlTyPrimitive* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlTyPrimitive* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlTyPrimitive>(arena);
  }
  void CopyFrom(const BamlTyPrimitive& from);
  void MergeFrom(const BamlTyPrimitive& from) { BamlTyPrimitive::MergeImpl(*this, from); }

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
  void InternalSwap(BamlTyPrimitive* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlTyPrimitive"; }

 protected:
  explicit BamlTyPrimitive(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlTyPrimitive(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlTyPrimitive& from);
  BamlTyPrimitive(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlTyPrimitive&& from) noexcept
      : BamlTyPrimitive(arena) {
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
    kKindFieldNumber = 1,
  };
  void clear_kind() ;
  ::baml_bridge::cffi::v1::BamlTyPrimitiveKind kind() const;
  void set_kind(::baml_bridge::cffi::v1::BamlTyPrimitiveKind value);

  private:
  ::baml_bridge::cffi::v1::BamlTyPrimitiveKind _internal_kind() const;
  void _internal_set_kind(::baml_bridge::cffi::v1::BamlTyPrimitiveKind value);

  public:
 private:
  class _Internal;
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<0, 1,
                                   0, 0,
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
        const BamlTyPrimitive& from_msg);
    ::google::protobuf::internal::HasBits<1> _has_bits_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    int kind_;
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5ftype_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<36> BamlTyPrimitive_class_data_;

class BamlTyNever final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlTyNever() : BamlTyNever(nullptr) {}
  ~BamlTyNever() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlTyNever* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlTyNever));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlTyNever(::google::protobuf::internal::ConstantInitialized);

  inline BamlTyNever(const BamlTyNever& from) : BamlTyNever(nullptr, from) {}
  inline BamlTyNever(BamlTyNever&& from) noexcept
      : BamlTyNever(nullptr, ::std::move(from)) {}
  inline BamlTyNever& operator=(const BamlTyNever& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlTyNever& operator=(BamlTyNever&& from) noexcept {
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

  static const BamlTyNever& default_instance() {
    return *reinterpret_cast<const BamlTyNever*>(
        &_BamlTyNever_default_instance_);
  }
  static constexpr int kIndexInFileMessages = 24;
  friend void swap(BamlTyNever& a, BamlTyNever& b) { a.Swap(&b); }
  inline void Swap(BamlTyNever* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlTyNever* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlTyNever* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlTyNever>(arena);
  }
  void CopyFrom(const BamlTyNever& from);
  void MergeFrom(const BamlTyNever& from) { BamlTyNever::MergeImpl(*this, from); }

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
  void InternalSwap(BamlTyNever* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlTyNever"; }

 protected:
  explicit BamlTyNever(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlTyNever(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlTyNever& from);
  BamlTyNever(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlTyNever&& from) noexcept
      : BamlTyNever(arena) {
    *this = ::std::move(from);
  }
  const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL GetClassData() const PROTOBUF_FINAL;
  static void* PROTOBUF_NONNULL PlacementNew_(
      const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  static constexpr auto InternalNewImpl_();

 public:
  static constexpr auto InternalGenerateClassData_();

 private:
  class _Internal;
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<0, 0,
                                   0, 0,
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
        const BamlTyNever& from_msg);
    ::google::protobuf::internal::CachedSize _cached_size_;
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5ftype_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<32> BamlTyNever_class_data_;

class BamlTyMetaType final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlTyMetaType() : BamlTyMetaType(nullptr) {}
  ~BamlTyMetaType() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlTyMetaType* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlTyMetaType));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlTyMetaType(::google::protobuf::internal::ConstantInitialized);

  inline BamlTyMetaType(const BamlTyMetaType& from) : BamlTyMetaType(nullptr, from) {}
  inline BamlTyMetaType(BamlTyMetaType&& from) noexcept
      : BamlTyMetaType(nullptr, ::std::move(from)) {}
  inline BamlTyMetaType& operator=(const BamlTyMetaType& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlTyMetaType& operator=(BamlTyMetaType&& from) noexcept {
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

  static const BamlTyMetaType& default_instance() {
    return *reinterpret_cast<const BamlTyMetaType*>(
        &_BamlTyMetaType_default_instance_);
  }
  static constexpr int kIndexInFileMessages = 19;
  friend void swap(BamlTyMetaType& a, BamlTyMetaType& b) { a.Swap(&b); }
  inline void Swap(BamlTyMetaType* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlTyMetaType* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlTyMetaType* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlTyMetaType>(arena);
  }
  void CopyFrom(const BamlTyMetaType& from);
  void MergeFrom(const BamlTyMetaType& from) { BamlTyMetaType::MergeImpl(*this, from); }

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
  void InternalSwap(BamlTyMetaType* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlTyMetaType"; }

 protected:
  explicit BamlTyMetaType(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlTyMetaType(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlTyMetaType& from);
  BamlTyMetaType(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlTyMetaType&& from) noexcept
      : BamlTyMetaType(arena) {
    *this = ::std::move(from);
  }
  const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL GetClassData() const PROTOBUF_FINAL;
  static void* PROTOBUF_NONNULL PlacementNew_(
      const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  static constexpr auto InternalNewImpl_();

 public:
  static constexpr auto InternalGenerateClassData_();

 private:
  class _Internal;
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<0, 0,
                                   0, 0,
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
        const BamlTyMetaType& from_msg);
    ::google::protobuf::internal::CachedSize _cached_size_;
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5ftype_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<35> BamlTyMetaType_class_data_;

class BamlTyMedia final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlTyMedia() : BamlTyMedia(nullptr) {}
  ~BamlTyMedia() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlTyMedia* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlTyMedia));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlTyMedia(::google::protobuf::internal::ConstantInitialized);

  inline BamlTyMedia(const BamlTyMedia& from) : BamlTyMedia(nullptr, from) {}
  inline BamlTyMedia(BamlTyMedia&& from) noexcept
      : BamlTyMedia(nullptr, ::std::move(from)) {}
  inline BamlTyMedia& operator=(const BamlTyMedia& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlTyMedia& operator=(BamlTyMedia&& from) noexcept {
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

  static const BamlTyMedia& default_instance() {
    return *reinterpret_cast<const BamlTyMedia*>(
        &_BamlTyMedia_default_instance_);
  }
  static constexpr int kIndexInFileMessages = 12;
  friend void swap(BamlTyMedia& a, BamlTyMedia& b) { a.Swap(&b); }
  inline void Swap(BamlTyMedia* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlTyMedia* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlTyMedia* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlTyMedia>(arena);
  }
  void CopyFrom(const BamlTyMedia& from);
  void MergeFrom(const BamlTyMedia& from) { BamlTyMedia::MergeImpl(*this, from); }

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
  void InternalSwap(BamlTyMedia* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlTyMedia"; }

 protected:
  explicit BamlTyMedia(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlTyMedia(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlTyMedia& from);
  BamlTyMedia(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlTyMedia&& from) noexcept
      : BamlTyMedia(arena) {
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
    kKindFieldNumber = 1,
  };
  void clear_kind() ;
  ::baml_bridge::cffi::v1::BamlTyMediaKind kind() const;
  void set_kind(::baml_bridge::cffi::v1::BamlTyMediaKind value);

  private:
  ::baml_bridge::cffi::v1::BamlTyMediaKind _internal_kind() const;
  void _internal_set_kind(::baml_bridge::cffi::v1::BamlTyMediaKind value);

  public:
 private:
  class _Internal;
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<0, 1,
                                   0, 0,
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
        const BamlTyMedia& from_msg);
    ::google::protobuf::internal::HasBits<1> _has_bits_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    int kind_;
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5ftype_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<32> BamlTyMedia_class_data_;

class BamlTyLiteral final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlTyLiteral() : BamlTyLiteral(nullptr) {}
  ~BamlTyLiteral() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlTyLiteral* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlTyLiteral));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlTyLiteral(::google::protobuf::internal::ConstantInitialized);

  inline BamlTyLiteral(const BamlTyLiteral& from) : BamlTyLiteral(nullptr, from) {}
  inline BamlTyLiteral(BamlTyLiteral&& from) noexcept
      : BamlTyLiteral(nullptr, ::std::move(from)) {}
  inline BamlTyLiteral& operator=(const BamlTyLiteral& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlTyLiteral& operator=(BamlTyLiteral&& from) noexcept {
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

  static const BamlTyLiteral& default_instance() {
    return *reinterpret_cast<const BamlTyLiteral*>(
        &_BamlTyLiteral_default_instance_);
  }
  enum LiteralCase {
    kStringValue = 1,
    kIntValue = 2,
    kBoolValue = 3,
    kBigintValue = 4,
    kFloatValue = 5,
    LITERAL_NOT_SET = 0,
  };
  static constexpr int kIndexInFileMessages = 11;
  friend void swap(BamlTyLiteral& a, BamlTyLiteral& b) { a.Swap(&b); }
  inline void Swap(BamlTyLiteral* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlTyLiteral* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlTyLiteral* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlTyLiteral>(arena);
  }
  void CopyFrom(const BamlTyLiteral& from);
  void MergeFrom(const BamlTyLiteral& from) { BamlTyLiteral::MergeImpl(*this, from); }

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
  void InternalSwap(BamlTyLiteral* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlTyLiteral"; }

 protected:
  explicit BamlTyLiteral(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlTyLiteral(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlTyLiteral& from);
  BamlTyLiteral(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlTyLiteral&& from) noexcept
      : BamlTyLiteral(arena) {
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
    kBoolValueFieldNumber = 3,
    kBigintValueFieldNumber = 4,
    kFloatValueFieldNumber = 5,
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
  bool has_bool_value() const;
  void clear_bool_value() ;
  bool bool_value() const;
  void set_bool_value(bool value);

  private:
  bool _internal_bool_value() const;
  void _internal_set_bool_value(bool value);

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
  bool has_float_value() const;
  void clear_float_value() ;
  const ::std::string& float_value() const;
  template <typename Arg_ = const ::std::string&, typename... Args_>
  void set_float_value(Arg_&& arg, Args_... args);
  ::std::string* PROTOBUF_NONNULL mutable_float_value();
  [[nodiscard]] ::std::string* PROTOBUF_NULLABLE release_float_value();
  void set_allocated_float_value(::std::string* PROTOBUF_NULLABLE value);

  private:
  const ::std::string& _internal_float_value() const;
  PROTOBUF_ALWAYS_INLINE void _internal_set_float_value(const ::std::string& value);
  ::std::string* PROTOBUF_NONNULL _internal_mutable_float_value();

  public:
  void clear_literal();
  LiteralCase literal_case() const;
 private:
  class _Internal;
  void set_has_string_value();
  void set_has_int_value();
  void set_has_bool_value();
  void set_has_bigint_value();
  void set_has_float_value();
  inline bool has_literal() const;
  inline void clear_has_literal();
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<0, 5,
                                   0, 77,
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
        const BamlTyLiteral& from_msg);
    union LiteralUnion {
      constexpr LiteralUnion() : _constinit_{} {}
      ::google::protobuf::internal::ConstantInitialized _constinit_;
      ::google::protobuf::internal::ArenaStringPtr string_value_;
      ::int64_t int_value_;
      bool bool_value_;
      ::google::protobuf::internal::ArenaStringPtr bigint_value_;
      ::google::protobuf::internal::ArenaStringPtr float_value_;
    } literal_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::uint32_t _oneof_case_[1];
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5ftype_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<34> BamlTyLiteral_class_data_;

class BamlTyEnumVariant final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlTyEnumVariant() : BamlTyEnumVariant(nullptr) {}
  ~BamlTyEnumVariant() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlTyEnumVariant* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlTyEnumVariant));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlTyEnumVariant(::google::protobuf::internal::ConstantInitialized);

  inline BamlTyEnumVariant(const BamlTyEnumVariant& from) : BamlTyEnumVariant(nullptr, from) {}
  inline BamlTyEnumVariant(BamlTyEnumVariant&& from) noexcept
      : BamlTyEnumVariant(nullptr, ::std::move(from)) {}
  inline BamlTyEnumVariant& operator=(const BamlTyEnumVariant& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlTyEnumVariant& operator=(BamlTyEnumVariant&& from) noexcept {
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

  static const BamlTyEnumVariant& default_instance() {
    return *reinterpret_cast<const BamlTyEnumVariant*>(
        &_BamlTyEnumVariant_default_instance_);
  }
  enum HeadCase {
    kName = 1,
    kLive = 3,
    kAnonymousLabel = 4,
    HEAD_NOT_SET = 0,
  };
  static constexpr int kIndexInFileMessages = 15;
  friend void swap(BamlTyEnumVariant& a, BamlTyEnumVariant& b) { a.Swap(&b); }
  inline void Swap(BamlTyEnumVariant* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlTyEnumVariant* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlTyEnumVariant* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlTyEnumVariant>(arena);
  }
  void CopyFrom(const BamlTyEnumVariant& from);
  void MergeFrom(const BamlTyEnumVariant& from) { BamlTyEnumVariant::MergeImpl(*this, from); }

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
  void InternalSwap(BamlTyEnumVariant* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlTyEnumVariant"; }

 protected:
  explicit BamlTyEnumVariant(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlTyEnumVariant(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlTyEnumVariant& from);
  BamlTyEnumVariant(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlTyEnumVariant&& from) noexcept
      : BamlTyEnumVariant(arena) {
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
    kVariantFieldNumber = 2,
    kNameFieldNumber = 1,
    kLiveFieldNumber = 3,
    kAnonymousLabelFieldNumber = 4,
  };
  void clear_variant() ;
  const ::std::string& variant() const;
  template <typename Arg_ = const ::std::string&, typename... Args_>
  void set_variant(Arg_&& arg, Args_... args);
  ::std::string* PROTOBUF_NONNULL mutable_variant();
  [[nodiscard]] ::std::string* PROTOBUF_NULLABLE release_variant();
  void set_allocated_variant(::std::string* PROTOBUF_NULLABLE value);

  private:
  const ::std::string& _internal_variant() const;
  PROTOBUF_ALWAYS_INLINE void _internal_set_variant(const ::std::string& value);
  ::std::string* PROTOBUF_NONNULL _internal_mutable_variant();

  public:
  bool has_name() const;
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
  bool has_live() const;
  void clear_live() ;
  ::uint64_t live() const;
  void set_live(::uint64_t value);

  private:
  ::uint64_t _internal_live() const;
  void _internal_set_live(::uint64_t value);

  public:
  bool has_anonymous_label() const;
  void clear_anonymous_label() ;
  const ::std::string& anonymous_label() const;
  template <typename Arg_ = const ::std::string&, typename... Args_>
  void set_anonymous_label(Arg_&& arg, Args_... args);
  ::std::string* PROTOBUF_NONNULL mutable_anonymous_label();
  [[nodiscard]] ::std::string* PROTOBUF_NULLABLE release_anonymous_label();
  void set_allocated_anonymous_label(::std::string* PROTOBUF_NULLABLE value);

  private:
  const ::std::string& _internal_anonymous_label() const;
  PROTOBUF_ALWAYS_INLINE void _internal_set_anonymous_label(const ::std::string& value);
  ::std::string* PROTOBUF_NONNULL _internal_mutable_anonymous_label();

  public:
  void clear_head();
  HeadCase head_case() const;
 private:
  class _Internal;
  void set_has_name();
  void set_has_live();
  void set_has_anonymous_label();
  inline bool has_head() const;
  inline void clear_has_head();
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<0, 4,
                                   0, 72,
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
        const BamlTyEnumVariant& from_msg);
    ::google::protobuf::internal::HasBits<1> _has_bits_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::google::protobuf::internal::ArenaStringPtr variant_;
    union HeadUnion {
      constexpr HeadUnion() : _constinit_{} {}
      ::google::protobuf::internal::ConstantInitialized _constinit_;
      ::google::protobuf::internal::ArenaStringPtr name_;
      ::uint64_t live_;
      ::google::protobuf::internal::ArenaStringPtr anonymous_label_;
    } head_;
    ::uint32_t _oneof_case_[1];
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5ftype_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<38> BamlTyEnumVariant_class_data_;

class BamlTyEnum final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlTyEnum() : BamlTyEnum(nullptr) {}
  ~BamlTyEnum() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlTyEnum* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlTyEnum));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlTyEnum(::google::protobuf::internal::ConstantInitialized);

  inline BamlTyEnum(const BamlTyEnum& from) : BamlTyEnum(nullptr, from) {}
  inline BamlTyEnum(BamlTyEnum&& from) noexcept
      : BamlTyEnum(nullptr, ::std::move(from)) {}
  inline BamlTyEnum& operator=(const BamlTyEnum& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlTyEnum& operator=(BamlTyEnum&& from) noexcept {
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

  static const BamlTyEnum& default_instance() {
    return *reinterpret_cast<const BamlTyEnum*>(
        &_BamlTyEnum_default_instance_);
  }
  enum HeadCase {
    kName = 1,
    kLive = 2,
    kAnonymousLabel = 3,
    HEAD_NOT_SET = 0,
  };
  static constexpr int kIndexInFileMessages = 4;
  friend void swap(BamlTyEnum& a, BamlTyEnum& b) { a.Swap(&b); }
  inline void Swap(BamlTyEnum* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlTyEnum* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlTyEnum* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlTyEnum>(arena);
  }
  void CopyFrom(const BamlTyEnum& from);
  void MergeFrom(const BamlTyEnum& from) { BamlTyEnum::MergeImpl(*this, from); }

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
  void InternalSwap(BamlTyEnum* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlTyEnum"; }

 protected:
  explicit BamlTyEnum(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlTyEnum(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlTyEnum& from);
  BamlTyEnum(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlTyEnum&& from) noexcept
      : BamlTyEnum(arena) {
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
    kLiveFieldNumber = 2,
    kAnonymousLabelFieldNumber = 3,
  };
  bool has_name() const;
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
  bool has_live() const;
  void clear_live() ;
  ::uint64_t live() const;
  void set_live(::uint64_t value);

  private:
  ::uint64_t _internal_live() const;
  void _internal_set_live(::uint64_t value);

  public:
  bool has_anonymous_label() const;
  void clear_anonymous_label() ;
  const ::std::string& anonymous_label() const;
  template <typename Arg_ = const ::std::string&, typename... Args_>
  void set_anonymous_label(Arg_&& arg, Args_... args);
  ::std::string* PROTOBUF_NONNULL mutable_anonymous_label();
  [[nodiscard]] ::std::string* PROTOBUF_NULLABLE release_anonymous_label();
  void set_allocated_anonymous_label(::std::string* PROTOBUF_NULLABLE value);

  private:
  const ::std::string& _internal_anonymous_label() const;
  PROTOBUF_ALWAYS_INLINE void _internal_set_anonymous_label(const ::std::string& value);
  ::std::string* PROTOBUF_NONNULL _internal_mutable_anonymous_label();

  public:
  void clear_head();
  HeadCase head_case() const;
 private:
  class _Internal;
  void set_has_name();
  void set_has_live();
  void set_has_anonymous_label();
  inline bool has_head() const;
  inline void clear_has_head();
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<0, 3,
                                   0, 58,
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
        const BamlTyEnum& from_msg);
    union HeadUnion {
      constexpr HeadUnion() : _constinit_{} {}
      ::google::protobuf::internal::ConstantInitialized _constinit_;
      ::google::protobuf::internal::ArenaStringPtr name_;
      ::uint64_t live_;
      ::google::protobuf::internal::ArenaStringPtr anonymous_label_;
    } head_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::uint32_t _oneof_case_[1];
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5ftype_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<31> BamlTyEnum_class_data_;

class BamlTy final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlTy() : BamlTy(nullptr) {}
  ~BamlTy() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlTy* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlTy));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlTy(::google::protobuf::internal::ConstantInitialized);

  inline BamlTy(const BamlTy& from) : BamlTy(nullptr, from) {}
  inline BamlTy(BamlTy&& from) noexcept
      : BamlTy(nullptr, ::std::move(from)) {}
  inline BamlTy& operator=(const BamlTy& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlTy& operator=(BamlTy&& from) noexcept {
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

  static const BamlTy& default_instance() {
    return *reinterpret_cast<const BamlTy*>(
        &_BamlTy_default_instance_);
  }
  enum TyCase {
    kPrimitive = 1,
    kClassTy = 2,
    kEnum = 3,
    kList = 4,
    kMap = 5,
    kOptional = 6,
    kUnion = 7,
    kLiteral = 8,
    kTypeAlias = 9,
    kUnknown = 10,
    kMedia = 11,
    kInterface = 12,
    kEnumVariant = 13,
    kFunction = 14,
    kFuture = 15,
    kMetaType = 17,
    kResource = 18,
    kPromptAst = 19,
    kTypeVar = 22,
    kAssociatedTypeProjection = 23,
    kNever = 24,
    kTuple = 25,
    TY_NOT_SET = 0,
  };
  static constexpr int kIndexInFileMessages = 0;
  friend void swap(BamlTy& a, BamlTy& b) { a.Swap(&b); }
  inline void Swap(BamlTy* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlTy* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlTy* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlTy>(arena);
  }
  void CopyFrom(const BamlTy& from);
  void MergeFrom(const BamlTy& from) { BamlTy::MergeImpl(*this, from); }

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
  void InternalSwap(BamlTy* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlTy"; }

 protected:
  explicit BamlTy(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlTy(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlTy& from);
  BamlTy(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlTy&& from) noexcept
      : BamlTy(arena) {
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
    kPrimitiveFieldNumber = 1,
    kClassTyFieldNumber = 2,
    kEnumFieldNumber = 3,
    kListFieldNumber = 4,
    kMapFieldNumber = 5,
    kOptionalFieldNumber = 6,
    kUnionFieldNumber = 7,
    kLiteralFieldNumber = 8,
    kTypeAliasFieldNumber = 9,
    kUnknownFieldNumber = 10,
    kMediaFieldNumber = 11,
    kInterfaceFieldNumber = 12,
    kEnumVariantFieldNumber = 13,
    kFunctionFieldNumber = 14,
    kFutureFieldNumber = 15,
    kMetaTypeFieldNumber = 17,
    kResourceFieldNumber = 18,
    kPromptAstFieldNumber = 19,
    kTypeVarFieldNumber = 22,
    kAssociatedTypeProjectionFieldNumber = 23,
    kNeverFieldNumber = 24,
    kTupleFieldNumber = 25,
  };
  bool has_primitive() const;
  private:
  bool _internal_has_primitive() const;

  public:
  void clear_primitive() ;
  const ::baml_bridge::cffi::v1::BamlTyPrimitive& primitive() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlTyPrimitive* PROTOBUF_NULLABLE release_primitive();
  ::baml_bridge::cffi::v1::BamlTyPrimitive* PROTOBUF_NONNULL mutable_primitive();
  void set_allocated_primitive(::baml_bridge::cffi::v1::BamlTyPrimitive* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_primitive(::baml_bridge::cffi::v1::BamlTyPrimitive* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlTyPrimitive* PROTOBUF_NULLABLE unsafe_arena_release_primitive();

  private:
  const ::baml_bridge::cffi::v1::BamlTyPrimitive& _internal_primitive() const;
  ::baml_bridge::cffi::v1::BamlTyPrimitive* PROTOBUF_NONNULL _internal_mutable_primitive();

  public:
  bool has_class_ty() const;
  private:
  bool _internal_has_class_ty() const;

  public:
  void clear_class_ty() ;
  const ::baml_bridge::cffi::v1::BamlTyClass& class_ty() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlTyClass* PROTOBUF_NULLABLE release_class_ty();
  ::baml_bridge::cffi::v1::BamlTyClass* PROTOBUF_NONNULL mutable_class_ty();
  void set_allocated_class_ty(::baml_bridge::cffi::v1::BamlTyClass* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_class_ty(::baml_bridge::cffi::v1::BamlTyClass* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlTyClass* PROTOBUF_NULLABLE unsafe_arena_release_class_ty();

  private:
  const ::baml_bridge::cffi::v1::BamlTyClass& _internal_class_ty() const;
  ::baml_bridge::cffi::v1::BamlTyClass* PROTOBUF_NONNULL _internal_mutable_class_ty();

  public:
  bool has_enum_() const;
  private:
  bool _internal_has_enum_() const;

  public:
  void clear_enum_() ;
  const ::baml_bridge::cffi::v1::BamlTyEnum& enum_() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlTyEnum* PROTOBUF_NULLABLE release_enum_();
  ::baml_bridge::cffi::v1::BamlTyEnum* PROTOBUF_NONNULL mutable_enum_();
  void set_allocated_enum_(::baml_bridge::cffi::v1::BamlTyEnum* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_enum_(::baml_bridge::cffi::v1::BamlTyEnum* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlTyEnum* PROTOBUF_NULLABLE unsafe_arena_release_enum_();

  private:
  const ::baml_bridge::cffi::v1::BamlTyEnum& _internal_enum_() const;
  ::baml_bridge::cffi::v1::BamlTyEnum* PROTOBUF_NONNULL _internal_mutable_enum_();

  public:
  bool has_list() const;
  private:
  bool _internal_has_list() const;

  public:
  void clear_list() ;
  const ::baml_bridge::cffi::v1::BamlTyList& list() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlTyList* PROTOBUF_NULLABLE release_list();
  ::baml_bridge::cffi::v1::BamlTyList* PROTOBUF_NONNULL mutable_list();
  void set_allocated_list(::baml_bridge::cffi::v1::BamlTyList* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_list(::baml_bridge::cffi::v1::BamlTyList* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlTyList* PROTOBUF_NULLABLE unsafe_arena_release_list();

  private:
  const ::baml_bridge::cffi::v1::BamlTyList& _internal_list() const;
  ::baml_bridge::cffi::v1::BamlTyList* PROTOBUF_NONNULL _internal_mutable_list();

  public:
  bool has_map() const;
  private:
  bool _internal_has_map() const;

  public:
  void clear_map() ;
  const ::baml_bridge::cffi::v1::BamlTyMap& map() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlTyMap* PROTOBUF_NULLABLE release_map();
  ::baml_bridge::cffi::v1::BamlTyMap* PROTOBUF_NONNULL mutable_map();
  void set_allocated_map(::baml_bridge::cffi::v1::BamlTyMap* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_map(::baml_bridge::cffi::v1::BamlTyMap* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlTyMap* PROTOBUF_NULLABLE unsafe_arena_release_map();

  private:
  const ::baml_bridge::cffi::v1::BamlTyMap& _internal_map() const;
  ::baml_bridge::cffi::v1::BamlTyMap* PROTOBUF_NONNULL _internal_mutable_map();

  public:
  bool has_optional() const;
  private:
  bool _internal_has_optional() const;

  public:
  void clear_optional() ;
  const ::baml_bridge::cffi::v1::BamlTyOptional& optional() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlTyOptional* PROTOBUF_NULLABLE release_optional();
  ::baml_bridge::cffi::v1::BamlTyOptional* PROTOBUF_NONNULL mutable_optional();
  void set_allocated_optional(::baml_bridge::cffi::v1::BamlTyOptional* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_optional(::baml_bridge::cffi::v1::BamlTyOptional* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlTyOptional* PROTOBUF_NULLABLE unsafe_arena_release_optional();

  private:
  const ::baml_bridge::cffi::v1::BamlTyOptional& _internal_optional() const;
  ::baml_bridge::cffi::v1::BamlTyOptional* PROTOBUF_NONNULL _internal_mutable_optional();

  public:
  bool has_union_() const;
  private:
  bool _internal_has_union_() const;

  public:
  void clear_union_() ;
  const ::baml_bridge::cffi::v1::BamlTyUnion& union_() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlTyUnion* PROTOBUF_NULLABLE release_union_();
  ::baml_bridge::cffi::v1::BamlTyUnion* PROTOBUF_NONNULL mutable_union_();
  void set_allocated_union_(::baml_bridge::cffi::v1::BamlTyUnion* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_union_(::baml_bridge::cffi::v1::BamlTyUnion* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlTyUnion* PROTOBUF_NULLABLE unsafe_arena_release_union_();

  private:
  const ::baml_bridge::cffi::v1::BamlTyUnion& _internal_union_() const;
  ::baml_bridge::cffi::v1::BamlTyUnion* PROTOBUF_NONNULL _internal_mutable_union_();

  public:
  bool has_literal() const;
  private:
  bool _internal_has_literal() const;

  public:
  void clear_literal() ;
  const ::baml_bridge::cffi::v1::BamlTyLiteral& literal() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlTyLiteral* PROTOBUF_NULLABLE release_literal();
  ::baml_bridge::cffi::v1::BamlTyLiteral* PROTOBUF_NONNULL mutable_literal();
  void set_allocated_literal(::baml_bridge::cffi::v1::BamlTyLiteral* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_literal(::baml_bridge::cffi::v1::BamlTyLiteral* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlTyLiteral* PROTOBUF_NULLABLE unsafe_arena_release_literal();

  private:
  const ::baml_bridge::cffi::v1::BamlTyLiteral& _internal_literal() const;
  ::baml_bridge::cffi::v1::BamlTyLiteral* PROTOBUF_NONNULL _internal_mutable_literal();

  public:
  bool has_type_alias() const;
  private:
  bool _internal_has_type_alias() const;

  public:
  void clear_type_alias() ;
  const ::baml_bridge::cffi::v1::BamlTyTypeAlias& type_alias() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlTyTypeAlias* PROTOBUF_NULLABLE release_type_alias();
  ::baml_bridge::cffi::v1::BamlTyTypeAlias* PROTOBUF_NONNULL mutable_type_alias();
  void set_allocated_type_alias(::baml_bridge::cffi::v1::BamlTyTypeAlias* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_type_alias(::baml_bridge::cffi::v1::BamlTyTypeAlias* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlTyTypeAlias* PROTOBUF_NULLABLE unsafe_arena_release_type_alias();

  private:
  const ::baml_bridge::cffi::v1::BamlTyTypeAlias& _internal_type_alias() const;
  ::baml_bridge::cffi::v1::BamlTyTypeAlias* PROTOBUF_NONNULL _internal_mutable_type_alias();

  public:
  bool has_unknown() const;
  private:
  bool _internal_has_unknown() const;

  public:
  void clear_unknown() ;
  const ::baml_bridge::cffi::v1::BamlTyUnknown& unknown() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlTyUnknown* PROTOBUF_NULLABLE release_unknown();
  ::baml_bridge::cffi::v1::BamlTyUnknown* PROTOBUF_NONNULL mutable_unknown();
  void set_allocated_unknown(::baml_bridge::cffi::v1::BamlTyUnknown* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_unknown(::baml_bridge::cffi::v1::BamlTyUnknown* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlTyUnknown* PROTOBUF_NULLABLE unsafe_arena_release_unknown();

  private:
  const ::baml_bridge::cffi::v1::BamlTyUnknown& _internal_unknown() const;
  ::baml_bridge::cffi::v1::BamlTyUnknown* PROTOBUF_NONNULL _internal_mutable_unknown();

  public:
  bool has_media() const;
  private:
  bool _internal_has_media() const;

  public:
  void clear_media() ;
  const ::baml_bridge::cffi::v1::BamlTyMedia& media() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlTyMedia* PROTOBUF_NULLABLE release_media();
  ::baml_bridge::cffi::v1::BamlTyMedia* PROTOBUF_NONNULL mutable_media();
  void set_allocated_media(::baml_bridge::cffi::v1::BamlTyMedia* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_media(::baml_bridge::cffi::v1::BamlTyMedia* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlTyMedia* PROTOBUF_NULLABLE unsafe_arena_release_media();

  private:
  const ::baml_bridge::cffi::v1::BamlTyMedia& _internal_media() const;
  ::baml_bridge::cffi::v1::BamlTyMedia* PROTOBUF_NONNULL _internal_mutable_media();

  public:
  bool has_interface() const;
  private:
  bool _internal_has_interface() const;

  public:
  void clear_interface() ;
  const ::baml_bridge::cffi::v1::BamlTyInterface& interface() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlTyInterface* PROTOBUF_NULLABLE release_interface();
  ::baml_bridge::cffi::v1::BamlTyInterface* PROTOBUF_NONNULL mutable_interface();
  void set_allocated_interface(::baml_bridge::cffi::v1::BamlTyInterface* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_interface(::baml_bridge::cffi::v1::BamlTyInterface* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlTyInterface* PROTOBUF_NULLABLE unsafe_arena_release_interface();

  private:
  const ::baml_bridge::cffi::v1::BamlTyInterface& _internal_interface() const;
  ::baml_bridge::cffi::v1::BamlTyInterface* PROTOBUF_NONNULL _internal_mutable_interface();

  public:
  bool has_enum_variant() const;
  private:
  bool _internal_has_enum_variant() const;

  public:
  void clear_enum_variant() ;
  const ::baml_bridge::cffi::v1::BamlTyEnumVariant& enum_variant() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlTyEnumVariant* PROTOBUF_NULLABLE release_enum_variant();
  ::baml_bridge::cffi::v1::BamlTyEnumVariant* PROTOBUF_NONNULL mutable_enum_variant();
  void set_allocated_enum_variant(::baml_bridge::cffi::v1::BamlTyEnumVariant* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_enum_variant(::baml_bridge::cffi::v1::BamlTyEnumVariant* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlTyEnumVariant* PROTOBUF_NULLABLE unsafe_arena_release_enum_variant();

  private:
  const ::baml_bridge::cffi::v1::BamlTyEnumVariant& _internal_enum_variant() const;
  ::baml_bridge::cffi::v1::BamlTyEnumVariant* PROTOBUF_NONNULL _internal_mutable_enum_variant();

  public:
  bool has_function() const;
  private:
  bool _internal_has_function() const;

  public:
  void clear_function() ;
  const ::baml_bridge::cffi::v1::BamlTyFunction& function() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlTyFunction* PROTOBUF_NULLABLE release_function();
  ::baml_bridge::cffi::v1::BamlTyFunction* PROTOBUF_NONNULL mutable_function();
  void set_allocated_function(::baml_bridge::cffi::v1::BamlTyFunction* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_function(::baml_bridge::cffi::v1::BamlTyFunction* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlTyFunction* PROTOBUF_NULLABLE unsafe_arena_release_function();

  private:
  const ::baml_bridge::cffi::v1::BamlTyFunction& _internal_function() const;
  ::baml_bridge::cffi::v1::BamlTyFunction* PROTOBUF_NONNULL _internal_mutable_function();

  public:
  bool has_future() const;
  private:
  bool _internal_has_future() const;

  public:
  void clear_future() ;
  const ::baml_bridge::cffi::v1::BamlTyFuture& future() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlTyFuture* PROTOBUF_NULLABLE release_future();
  ::baml_bridge::cffi::v1::BamlTyFuture* PROTOBUF_NONNULL mutable_future();
  void set_allocated_future(::baml_bridge::cffi::v1::BamlTyFuture* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_future(::baml_bridge::cffi::v1::BamlTyFuture* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlTyFuture* PROTOBUF_NULLABLE unsafe_arena_release_future();

  private:
  const ::baml_bridge::cffi::v1::BamlTyFuture& _internal_future() const;
  ::baml_bridge::cffi::v1::BamlTyFuture* PROTOBUF_NONNULL _internal_mutable_future();

  public:
  bool has_meta_type() const;
  private:
  bool _internal_has_meta_type() const;

  public:
  void clear_meta_type() ;
  const ::baml_bridge::cffi::v1::BamlTyMetaType& meta_type() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlTyMetaType* PROTOBUF_NULLABLE release_meta_type();
  ::baml_bridge::cffi::v1::BamlTyMetaType* PROTOBUF_NONNULL mutable_meta_type();
  void set_allocated_meta_type(::baml_bridge::cffi::v1::BamlTyMetaType* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_meta_type(::baml_bridge::cffi::v1::BamlTyMetaType* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlTyMetaType* PROTOBUF_NULLABLE unsafe_arena_release_meta_type();

  private:
  const ::baml_bridge::cffi::v1::BamlTyMetaType& _internal_meta_type() const;
  ::baml_bridge::cffi::v1::BamlTyMetaType* PROTOBUF_NONNULL _internal_mutable_meta_type();

  public:
  bool has_resource() const;
  private:
  bool _internal_has_resource() const;

  public:
  void clear_resource() ;
  const ::baml_bridge::cffi::v1::BamlTyResource& resource() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlTyResource* PROTOBUF_NULLABLE release_resource();
  ::baml_bridge::cffi::v1::BamlTyResource* PROTOBUF_NONNULL mutable_resource();
  void set_allocated_resource(::baml_bridge::cffi::v1::BamlTyResource* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_resource(::baml_bridge::cffi::v1::BamlTyResource* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlTyResource* PROTOBUF_NULLABLE unsafe_arena_release_resource();

  private:
  const ::baml_bridge::cffi::v1::BamlTyResource& _internal_resource() const;
  ::baml_bridge::cffi::v1::BamlTyResource* PROTOBUF_NONNULL _internal_mutable_resource();

  public:
  bool has_prompt_ast() const;
  private:
  bool _internal_has_prompt_ast() const;

  public:
  void clear_prompt_ast() ;
  const ::baml_bridge::cffi::v1::BamlTyPromptAst& prompt_ast() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlTyPromptAst* PROTOBUF_NULLABLE release_prompt_ast();
  ::baml_bridge::cffi::v1::BamlTyPromptAst* PROTOBUF_NONNULL mutable_prompt_ast();
  void set_allocated_prompt_ast(::baml_bridge::cffi::v1::BamlTyPromptAst* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_prompt_ast(::baml_bridge::cffi::v1::BamlTyPromptAst* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlTyPromptAst* PROTOBUF_NULLABLE unsafe_arena_release_prompt_ast();

  private:
  const ::baml_bridge::cffi::v1::BamlTyPromptAst& _internal_prompt_ast() const;
  ::baml_bridge::cffi::v1::BamlTyPromptAst* PROTOBUF_NONNULL _internal_mutable_prompt_ast();

  public:
  bool has_type_var() const;
  private:
  bool _internal_has_type_var() const;

  public:
  void clear_type_var() ;
  const ::baml_bridge::cffi::v1::BamlTyTypeVar& type_var() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlTyTypeVar* PROTOBUF_NULLABLE release_type_var();
  ::baml_bridge::cffi::v1::BamlTyTypeVar* PROTOBUF_NONNULL mutable_type_var();
  void set_allocated_type_var(::baml_bridge::cffi::v1::BamlTyTypeVar* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_type_var(::baml_bridge::cffi::v1::BamlTyTypeVar* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlTyTypeVar* PROTOBUF_NULLABLE unsafe_arena_release_type_var();

  private:
  const ::baml_bridge::cffi::v1::BamlTyTypeVar& _internal_type_var() const;
  ::baml_bridge::cffi::v1::BamlTyTypeVar* PROTOBUF_NONNULL _internal_mutable_type_var();

  public:
  bool has_associated_type_projection() const;
  private:
  bool _internal_has_associated_type_projection() const;

  public:
  void clear_associated_type_projection() ;
  const ::baml_bridge::cffi::v1::BamlTyAssociatedTypeProjection& associated_type_projection() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlTyAssociatedTypeProjection* PROTOBUF_NULLABLE release_associated_type_projection();
  ::baml_bridge::cffi::v1::BamlTyAssociatedTypeProjection* PROTOBUF_NONNULL mutable_associated_type_projection();
  void set_allocated_associated_type_projection(::baml_bridge::cffi::v1::BamlTyAssociatedTypeProjection* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_associated_type_projection(::baml_bridge::cffi::v1::BamlTyAssociatedTypeProjection* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlTyAssociatedTypeProjection* PROTOBUF_NULLABLE unsafe_arena_release_associated_type_projection();

  private:
  const ::baml_bridge::cffi::v1::BamlTyAssociatedTypeProjection& _internal_associated_type_projection() const;
  ::baml_bridge::cffi::v1::BamlTyAssociatedTypeProjection* PROTOBUF_NONNULL _internal_mutable_associated_type_projection();

  public:
  bool has_never() const;
  private:
  bool _internal_has_never() const;

  public:
  void clear_never() ;
  const ::baml_bridge::cffi::v1::BamlTyNever& never() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlTyNever* PROTOBUF_NULLABLE release_never();
  ::baml_bridge::cffi::v1::BamlTyNever* PROTOBUF_NONNULL mutable_never();
  void set_allocated_never(::baml_bridge::cffi::v1::BamlTyNever* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_never(::baml_bridge::cffi::v1::BamlTyNever* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlTyNever* PROTOBUF_NULLABLE unsafe_arena_release_never();

  private:
  const ::baml_bridge::cffi::v1::BamlTyNever& _internal_never() const;
  ::baml_bridge::cffi::v1::BamlTyNever* PROTOBUF_NONNULL _internal_mutable_never();

  public:
  bool has_tuple() const;
  private:
  bool _internal_has_tuple() const;

  public:
  void clear_tuple() ;
  const ::baml_bridge::cffi::v1::BamlTyTuple& tuple() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlTyTuple* PROTOBUF_NULLABLE release_tuple();
  ::baml_bridge::cffi::v1::BamlTyTuple* PROTOBUF_NONNULL mutable_tuple();
  void set_allocated_tuple(::baml_bridge::cffi::v1::BamlTyTuple* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_tuple(::baml_bridge::cffi::v1::BamlTyTuple* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlTyTuple* PROTOBUF_NULLABLE unsafe_arena_release_tuple();

  private:
  const ::baml_bridge::cffi::v1::BamlTyTuple& _internal_tuple() const;
  ::baml_bridge::cffi::v1::BamlTyTuple* PROTOBUF_NONNULL _internal_mutable_tuple();

  public:
  void clear_ty();
  TyCase ty_case() const;
 private:
  class _Internal;
  void set_has_primitive();
  void set_has_class_ty();
  void set_has_enum_();
  void set_has_list();
  void set_has_map();
  void set_has_optional();
  void set_has_union_();
  void set_has_literal();
  void set_has_type_alias();
  void set_has_unknown();
  void set_has_media();
  void set_has_interface();
  void set_has_enum_variant();
  void set_has_function();
  void set_has_future();
  void set_has_meta_type();
  void set_has_resource();
  void set_has_prompt_ast();
  void set_has_type_var();
  void set_has_associated_type_projection();
  void set_has_never();
  void set_has_tuple();
  inline bool has_ty() const;
  inline void clear_has_ty();
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<0, 22,
                                   22, 0,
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
        const BamlTy& from_msg);
    union TyUnion {
      constexpr TyUnion() : _constinit_{} {}
      ::google::protobuf::internal::ConstantInitialized _constinit_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE primitive_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE class_ty_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE enum__;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE list_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE map_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE optional_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE union__;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE literal_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE type_alias_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE unknown_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE media_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE interface_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE enum_variant_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE function_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE future_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE meta_type_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE resource_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE prompt_ast_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE type_var_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE associated_type_projection_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE never_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE tuple_;
    } ty_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::uint32_t _oneof_case_[1];
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5ftype_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<27> BamlTy_class_data_;

class BamlTyAssociatedBinding final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlTyAssociatedBinding() : BamlTyAssociatedBinding(nullptr) {}
  ~BamlTyAssociatedBinding() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlTyAssociatedBinding* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlTyAssociatedBinding));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlTyAssociatedBinding(::google::protobuf::internal::ConstantInitialized);

  inline BamlTyAssociatedBinding(const BamlTyAssociatedBinding& from) : BamlTyAssociatedBinding(nullptr, from) {}
  inline BamlTyAssociatedBinding(BamlTyAssociatedBinding&& from) noexcept
      : BamlTyAssociatedBinding(nullptr, ::std::move(from)) {}
  inline BamlTyAssociatedBinding& operator=(const BamlTyAssociatedBinding& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlTyAssociatedBinding& operator=(BamlTyAssociatedBinding&& from) noexcept {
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

  static const BamlTyAssociatedBinding& default_instance() {
    return *reinterpret_cast<const BamlTyAssociatedBinding*>(
        &_BamlTyAssociatedBinding_default_instance_);
  }
  static constexpr int kIndexInFileMessages = 14;
  friend void swap(BamlTyAssociatedBinding& a, BamlTyAssociatedBinding& b) { a.Swap(&b); }
  inline void Swap(BamlTyAssociatedBinding* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlTyAssociatedBinding* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlTyAssociatedBinding* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlTyAssociatedBinding>(arena);
  }
  void CopyFrom(const BamlTyAssociatedBinding& from);
  void MergeFrom(const BamlTyAssociatedBinding& from) { BamlTyAssociatedBinding::MergeImpl(*this, from); }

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
  void InternalSwap(BamlTyAssociatedBinding* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlTyAssociatedBinding"; }

 protected:
  explicit BamlTyAssociatedBinding(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlTyAssociatedBinding(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlTyAssociatedBinding& from);
  BamlTyAssociatedBinding(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlTyAssociatedBinding&& from) noexcept
      : BamlTyAssociatedBinding(arena) {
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
    kTyFieldNumber = 2,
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
  bool has_ty() const;
  void clear_ty() ;
  const ::baml_bridge::cffi::v1::BamlTy& ty() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE release_ty();
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL mutable_ty();
  void set_allocated_ty(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_ty(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE unsafe_arena_release_ty();

  private:
  const ::baml_bridge::cffi::v1::BamlTy& _internal_ty() const;
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL _internal_mutable_ty();

  public:
 private:
  class _Internal;
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<1, 2,
                                   1, 56,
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
        const BamlTyAssociatedBinding& from_msg);
    ::google::protobuf::internal::HasBits<1> _has_bits_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::google::protobuf::internal::ArenaStringPtr name_;
    ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE ty_;
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5ftype_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<44> BamlTyAssociatedBinding_class_data_;

class BamlTyAssociatedTypeProjection final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlTyAssociatedTypeProjection() : BamlTyAssociatedTypeProjection(nullptr) {}
  ~BamlTyAssociatedTypeProjection() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlTyAssociatedTypeProjection* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlTyAssociatedTypeProjection));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlTyAssociatedTypeProjection(::google::protobuf::internal::ConstantInitialized);

  inline BamlTyAssociatedTypeProjection(const BamlTyAssociatedTypeProjection& from) : BamlTyAssociatedTypeProjection(nullptr, from) {}
  inline BamlTyAssociatedTypeProjection(BamlTyAssociatedTypeProjection&& from) noexcept
      : BamlTyAssociatedTypeProjection(nullptr, ::std::move(from)) {}
  inline BamlTyAssociatedTypeProjection& operator=(const BamlTyAssociatedTypeProjection& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlTyAssociatedTypeProjection& operator=(BamlTyAssociatedTypeProjection&& from) noexcept {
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

  static const BamlTyAssociatedTypeProjection& default_instance() {
    return *reinterpret_cast<const BamlTyAssociatedTypeProjection*>(
        &_BamlTyAssociatedTypeProjection_default_instance_);
  }
  static constexpr int kIndexInFileMessages = 23;
  friend void swap(BamlTyAssociatedTypeProjection& a, BamlTyAssociatedTypeProjection& b) { a.Swap(&b); }
  inline void Swap(BamlTyAssociatedTypeProjection* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlTyAssociatedTypeProjection* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlTyAssociatedTypeProjection* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlTyAssociatedTypeProjection>(arena);
  }
  void CopyFrom(const BamlTyAssociatedTypeProjection& from);
  void MergeFrom(const BamlTyAssociatedTypeProjection& from) { BamlTyAssociatedTypeProjection::MergeImpl(*this, from); }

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
  void InternalSwap(BamlTyAssociatedTypeProjection* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlTyAssociatedTypeProjection"; }

 protected:
  explicit BamlTyAssociatedTypeProjection(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlTyAssociatedTypeProjection(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlTyAssociatedTypeProjection& from);
  BamlTyAssociatedTypeProjection(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlTyAssociatedTypeProjection&& from) noexcept
      : BamlTyAssociatedTypeProjection(arena) {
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
    kMemberFieldNumber = 3,
    kBaseFieldNumber = 1,
    kInterfaceFieldNumber = 2,
  };
  void clear_member() ;
  const ::std::string& member() const;
  template <typename Arg_ = const ::std::string&, typename... Args_>
  void set_member(Arg_&& arg, Args_... args);
  ::std::string* PROTOBUF_NONNULL mutable_member();
  [[nodiscard]] ::std::string* PROTOBUF_NULLABLE release_member();
  void set_allocated_member(::std::string* PROTOBUF_NULLABLE value);

  private:
  const ::std::string& _internal_member() const;
  PROTOBUF_ALWAYS_INLINE void _internal_set_member(const ::std::string& value);
  ::std::string* PROTOBUF_NONNULL _internal_mutable_member();

  public:
  bool has_base() const;
  void clear_base() ;
  const ::baml_bridge::cffi::v1::BamlTy& base() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE release_base();
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL mutable_base();
  void set_allocated_base(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_base(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE unsafe_arena_release_base();

  private:
  const ::baml_bridge::cffi::v1::BamlTy& _internal_base() const;
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL _internal_mutable_base();

  public:
  bool has_interface() const;
  void clear_interface() ;
  const ::baml_bridge::cffi::v1::BamlTy& interface() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE release_interface();
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL mutable_interface();
  void set_allocated_interface(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_interface(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE unsafe_arena_release_interface();

  private:
  const ::baml_bridge::cffi::v1::BamlTy& _internal_interface() const;
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL _internal_mutable_interface();

  public:
 private:
  class _Internal;
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<2, 3,
                                   2, 65,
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
        const BamlTyAssociatedTypeProjection& from_msg);
    ::google::protobuf::internal::HasBits<1> _has_bits_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::google::protobuf::internal::ArenaStringPtr member_;
    ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE base_;
    ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE interface_;
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5ftype_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<51> BamlTyAssociatedTypeProjection_class_data_;

class BamlTyClass final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlTyClass() : BamlTyClass(nullptr) {}
  ~BamlTyClass() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlTyClass* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlTyClass));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlTyClass(::google::protobuf::internal::ConstantInitialized);

  inline BamlTyClass(const BamlTyClass& from) : BamlTyClass(nullptr, from) {}
  inline BamlTyClass(BamlTyClass&& from) noexcept
      : BamlTyClass(nullptr, ::std::move(from)) {}
  inline BamlTyClass& operator=(const BamlTyClass& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlTyClass& operator=(BamlTyClass&& from) noexcept {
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

  static const BamlTyClass& default_instance() {
    return *reinterpret_cast<const BamlTyClass*>(
        &_BamlTyClass_default_instance_);
  }
  enum HeadCase {
    kName = 1,
    kLive = 3,
    kAnonymousLabel = 4,
    HEAD_NOT_SET = 0,
  };
  static constexpr int kIndexInFileMessages = 2;
  friend void swap(BamlTyClass& a, BamlTyClass& b) { a.Swap(&b); }
  inline void Swap(BamlTyClass* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlTyClass* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlTyClass* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlTyClass>(arena);
  }
  void CopyFrom(const BamlTyClass& from);
  void MergeFrom(const BamlTyClass& from) { BamlTyClass::MergeImpl(*this, from); }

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
  void InternalSwap(BamlTyClass* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlTyClass"; }

 protected:
  explicit BamlTyClass(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlTyClass(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlTyClass& from);
  BamlTyClass(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlTyClass&& from) noexcept
      : BamlTyClass(arena) {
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
    kTypeArgsFieldNumber = 2,
    kNameFieldNumber = 1,
    kLiveFieldNumber = 3,
    kAnonymousLabelFieldNumber = 4,
  };
  int type_args_size() const;
  private:
  int _internal_type_args_size() const;

  public:
  void clear_type_args() ;
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL mutable_type_args(int index);
  ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTy>* PROTOBUF_NONNULL mutable_type_args();

  private:
  const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTy>& _internal_type_args() const;
  ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTy>* PROTOBUF_NONNULL _internal_mutable_type_args();
  public:
  const ::baml_bridge::cffi::v1::BamlTy& type_args(int index) const;
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL add_type_args();
  const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTy>& type_args() const;
  bool has_name() const;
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
  bool has_live() const;
  void clear_live() ;
  ::uint64_t live() const;
  void set_live(::uint64_t value);

  private:
  ::uint64_t _internal_live() const;
  void _internal_set_live(::uint64_t value);

  public:
  bool has_anonymous_label() const;
  void clear_anonymous_label() ;
  const ::std::string& anonymous_label() const;
  template <typename Arg_ = const ::std::string&, typename... Args_>
  void set_anonymous_label(Arg_&& arg, Args_... args);
  ::std::string* PROTOBUF_NONNULL mutable_anonymous_label();
  [[nodiscard]] ::std::string* PROTOBUF_NULLABLE release_anonymous_label();
  void set_allocated_anonymous_label(::std::string* PROTOBUF_NULLABLE value);

  private:
  const ::std::string& _internal_anonymous_label() const;
  PROTOBUF_ALWAYS_INLINE void _internal_set_anonymous_label(const ::std::string& value);
  ::std::string* PROTOBUF_NONNULL _internal_mutable_anonymous_label();

  public:
  void clear_head();
  HeadCase head_case() const;
 private:
  class _Internal;
  void set_has_name();
  void set_has_live();
  void set_has_anonymous_label();
  inline bool has_head() const;
  inline void clear_has_head();
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<0, 4,
                                   1, 59,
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
        const BamlTyClass& from_msg);
    ::google::protobuf::RepeatedPtrField< ::baml_bridge::cffi::v1::BamlTy > type_args_;
    union HeadUnion {
      constexpr HeadUnion() : _constinit_{} {}
      ::google::protobuf::internal::ConstantInitialized _constinit_;
      ::google::protobuf::internal::ArenaStringPtr name_;
      ::uint64_t live_;
      ::google::protobuf::internal::ArenaStringPtr anonymous_label_;
    } head_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::uint32_t _oneof_case_[1];
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5ftype_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<32> BamlTyClass_class_data_;

class BamlTyFunction final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlTyFunction() : BamlTyFunction(nullptr) {}
  ~BamlTyFunction() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlTyFunction* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlTyFunction));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlTyFunction(::google::protobuf::internal::ConstantInitialized);

  inline BamlTyFunction(const BamlTyFunction& from) : BamlTyFunction(nullptr, from) {}
  inline BamlTyFunction(BamlTyFunction&& from) noexcept
      : BamlTyFunction(nullptr, ::std::move(from)) {}
  inline BamlTyFunction& operator=(const BamlTyFunction& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlTyFunction& operator=(BamlTyFunction&& from) noexcept {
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

  static const BamlTyFunction& default_instance() {
    return *reinterpret_cast<const BamlTyFunction*>(
        &_BamlTyFunction_default_instance_);
  }
  static constexpr int kIndexInFileMessages = 17;
  friend void swap(BamlTyFunction& a, BamlTyFunction& b) { a.Swap(&b); }
  inline void Swap(BamlTyFunction* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlTyFunction* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlTyFunction* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlTyFunction>(arena);
  }
  void CopyFrom(const BamlTyFunction& from);
  void MergeFrom(const BamlTyFunction& from) { BamlTyFunction::MergeImpl(*this, from); }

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
  void InternalSwap(BamlTyFunction* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlTyFunction"; }

 protected:
  explicit BamlTyFunction(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlTyFunction(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlTyFunction& from);
  BamlTyFunction(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlTyFunction&& from) noexcept
      : BamlTyFunction(arena) {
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
    kGenericParamsFieldNumber = 1,
    kParamsFieldNumber = 3,
    kRetFieldNumber = 4,
    kThrowsFieldNumber = 5,
  };
  int generic_params_size() const;
  private:
  int _internal_generic_params_size() const;

  public:
  void clear_generic_params() ;
  const ::std::string& generic_params(int index) const;
  ::std::string* PROTOBUF_NONNULL mutable_generic_params(int index);
  template <typename Arg_ = const ::std::string&, typename... Args_>
  void set_generic_params(int index, Arg_&& value, Args_... args);
  ::std::string* PROTOBUF_NONNULL add_generic_params();
  template <typename Arg_ = const ::std::string&, typename... Args_>
  void add_generic_params(Arg_&& value, Args_... args);
  const ::google::protobuf::RepeatedPtrField<::std::string>& generic_params() const;
  ::google::protobuf::RepeatedPtrField<::std::string>* PROTOBUF_NONNULL mutable_generic_params();

  private:
  const ::google::protobuf::RepeatedPtrField<::std::string>& _internal_generic_params() const;
  ::google::protobuf::RepeatedPtrField<::std::string>* PROTOBUF_NONNULL _internal_mutable_generic_params();

  public:
  int params_size() const;
  private:
  int _internal_params_size() const;

  public:
  void clear_params() ;
  ::baml_bridge::cffi::v1::BamlTyFunctionParam* PROTOBUF_NONNULL mutable_params(int index);
  ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTyFunctionParam>* PROTOBUF_NONNULL mutable_params();

  private:
  const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTyFunctionParam>& _internal_params() const;
  ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTyFunctionParam>* PROTOBUF_NONNULL _internal_mutable_params();
  public:
  const ::baml_bridge::cffi::v1::BamlTyFunctionParam& params(int index) const;
  ::baml_bridge::cffi::v1::BamlTyFunctionParam* PROTOBUF_NONNULL add_params();
  const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTyFunctionParam>& params() const;
  bool has_ret() const;
  void clear_ret() ;
  const ::baml_bridge::cffi::v1::BamlTy& ret() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE release_ret();
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL mutable_ret();
  void set_allocated_ret(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_ret(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE unsafe_arena_release_ret();

  private:
  const ::baml_bridge::cffi::v1::BamlTy& _internal_ret() const;
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL _internal_mutable_ret();

  public:
  bool has_throws() const;
  void clear_throws() ;
  const ::baml_bridge::cffi::v1::BamlTy& throws() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE release_throws();
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL mutable_throws();
  void set_allocated_throws(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_throws(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE unsafe_arena_release_throws();

  private:
  const ::baml_bridge::cffi::v1::BamlTy& _internal_throws() const;
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL _internal_mutable_throws();

  public:
 private:
  class _Internal;
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<3, 4,
                                   3, 57,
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
        const BamlTyFunction& from_msg);
    ::google::protobuf::internal::HasBits<1> _has_bits_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::google::protobuf::RepeatedPtrField<::std::string> generic_params_;
    ::google::protobuf::RepeatedPtrField< ::baml_bridge::cffi::v1::BamlTyFunctionParam > params_;
    ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE ret_;
    ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE throws_;
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5ftype_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<35> BamlTyFunction_class_data_;

class BamlTyFunctionParam final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlTyFunctionParam() : BamlTyFunctionParam(nullptr) {}
  ~BamlTyFunctionParam() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlTyFunctionParam* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlTyFunctionParam));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlTyFunctionParam(::google::protobuf::internal::ConstantInitialized);

  inline BamlTyFunctionParam(const BamlTyFunctionParam& from) : BamlTyFunctionParam(nullptr, from) {}
  inline BamlTyFunctionParam(BamlTyFunctionParam&& from) noexcept
      : BamlTyFunctionParam(nullptr, ::std::move(from)) {}
  inline BamlTyFunctionParam& operator=(const BamlTyFunctionParam& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlTyFunctionParam& operator=(BamlTyFunctionParam&& from) noexcept {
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

  static const BamlTyFunctionParam& default_instance() {
    return *reinterpret_cast<const BamlTyFunctionParam*>(
        &_BamlTyFunctionParam_default_instance_);
  }
  static constexpr int kIndexInFileMessages = 16;
  friend void swap(BamlTyFunctionParam& a, BamlTyFunctionParam& b) { a.Swap(&b); }
  inline void Swap(BamlTyFunctionParam* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlTyFunctionParam* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlTyFunctionParam* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlTyFunctionParam>(arena);
  }
  void CopyFrom(const BamlTyFunctionParam& from);
  void MergeFrom(const BamlTyFunctionParam& from) { BamlTyFunctionParam::MergeImpl(*this, from); }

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
  void InternalSwap(BamlTyFunctionParam* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlTyFunctionParam"; }

 protected:
  explicit BamlTyFunctionParam(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlTyFunctionParam(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlTyFunctionParam& from);
  BamlTyFunctionParam(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlTyFunctionParam&& from) noexcept
      : BamlTyFunctionParam(arena) {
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
    kTyFieldNumber = 2,
    kModeFieldNumber = 3,
  };
  bool has_name() const;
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
  bool has_ty() const;
  void clear_ty() ;
  const ::baml_bridge::cffi::v1::BamlTy& ty() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE release_ty();
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL mutable_ty();
  void set_allocated_ty(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_ty(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE unsafe_arena_release_ty();

  private:
  const ::baml_bridge::cffi::v1::BamlTy& _internal_ty() const;
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL _internal_mutable_ty();

  public:
  void clear_mode() ;
  ::baml_bridge::cffi::v1::BamlTyFunctionParamMode mode() const;
  void set_mode(::baml_bridge::cffi::v1::BamlTyFunctionParamMode value);

  private:
  ::baml_bridge::cffi::v1::BamlTyFunctionParamMode _internal_mode() const;
  void _internal_set_mode(::baml_bridge::cffi::v1::BamlTyFunctionParamMode value);

  public:
 private:
  class _Internal;
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<2, 3,
                                   1, 52,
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
        const BamlTyFunctionParam& from_msg);
    ::google::protobuf::internal::HasBits<1> _has_bits_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::google::protobuf::internal::ArenaStringPtr name_;
    ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE ty_;
    int mode_;
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5ftype_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<40> BamlTyFunctionParam_class_data_;

class BamlTyFuture final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlTyFuture() : BamlTyFuture(nullptr) {}
  ~BamlTyFuture() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlTyFuture* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlTyFuture));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlTyFuture(::google::protobuf::internal::ConstantInitialized);

  inline BamlTyFuture(const BamlTyFuture& from) : BamlTyFuture(nullptr, from) {}
  inline BamlTyFuture(BamlTyFuture&& from) noexcept
      : BamlTyFuture(nullptr, ::std::move(from)) {}
  inline BamlTyFuture& operator=(const BamlTyFuture& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlTyFuture& operator=(BamlTyFuture&& from) noexcept {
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

  static const BamlTyFuture& default_instance() {
    return *reinterpret_cast<const BamlTyFuture*>(
        &_BamlTyFuture_default_instance_);
  }
  static constexpr int kIndexInFileMessages = 18;
  friend void swap(BamlTyFuture& a, BamlTyFuture& b) { a.Swap(&b); }
  inline void Swap(BamlTyFuture* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlTyFuture* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlTyFuture* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlTyFuture>(arena);
  }
  void CopyFrom(const BamlTyFuture& from);
  void MergeFrom(const BamlTyFuture& from) { BamlTyFuture::MergeImpl(*this, from); }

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
  void InternalSwap(BamlTyFuture* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlTyFuture"; }

 protected:
  explicit BamlTyFuture(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlTyFuture(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlTyFuture& from);
  BamlTyFuture(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlTyFuture&& from) noexcept
      : BamlTyFuture(arena) {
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
    kValueFieldNumber = 1,
    kErrorFieldNumber = 2,
  };
  bool has_value() const;
  void clear_value() ;
  const ::baml_bridge::cffi::v1::BamlTy& value() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE release_value();
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL mutable_value();
  void set_allocated_value(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_value(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE unsafe_arena_release_value();

  private:
  const ::baml_bridge::cffi::v1::BamlTy& _internal_value() const;
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL _internal_mutable_value();

  public:
  bool has_error() const;
  void clear_error() ;
  const ::baml_bridge::cffi::v1::BamlTy& error() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE release_error();
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL mutable_error();
  void set_allocated_error(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_error(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE unsafe_arena_release_error();

  private:
  const ::baml_bridge::cffi::v1::BamlTy& _internal_error() const;
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL _internal_mutable_error();

  public:
 private:
  class _Internal;
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<1, 2,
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
        const BamlTyFuture& from_msg);
    ::google::protobuf::internal::HasBits<1> _has_bits_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value_;
    ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE error_;
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5ftype_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<33> BamlTyFuture_class_data_;

class BamlTyInterface final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlTyInterface() : BamlTyInterface(nullptr) {}
  ~BamlTyInterface() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlTyInterface* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlTyInterface));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlTyInterface(::google::protobuf::internal::ConstantInitialized);

  inline BamlTyInterface(const BamlTyInterface& from) : BamlTyInterface(nullptr, from) {}
  inline BamlTyInterface(BamlTyInterface&& from) noexcept
      : BamlTyInterface(nullptr, ::std::move(from)) {}
  inline BamlTyInterface& operator=(const BamlTyInterface& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlTyInterface& operator=(BamlTyInterface&& from) noexcept {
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

  static const BamlTyInterface& default_instance() {
    return *reinterpret_cast<const BamlTyInterface*>(
        &_BamlTyInterface_default_instance_);
  }
  enum HeadCase {
    kName = 1,
    kLive = 4,
    kAnonymousLabel = 5,
    HEAD_NOT_SET = 0,
  };
  static constexpr int kIndexInFileMessages = 13;
  friend void swap(BamlTyInterface& a, BamlTyInterface& b) { a.Swap(&b); }
  inline void Swap(BamlTyInterface* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlTyInterface* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlTyInterface* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlTyInterface>(arena);
  }
  void CopyFrom(const BamlTyInterface& from);
  void MergeFrom(const BamlTyInterface& from) { BamlTyInterface::MergeImpl(*this, from); }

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
  void InternalSwap(BamlTyInterface* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlTyInterface"; }

 protected:
  explicit BamlTyInterface(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlTyInterface(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlTyInterface& from);
  BamlTyInterface(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlTyInterface&& from) noexcept
      : BamlTyInterface(arena) {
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
    kTypeArgsFieldNumber = 2,
    kBindingsFieldNumber = 3,
    kNameFieldNumber = 1,
    kLiveFieldNumber = 4,
    kAnonymousLabelFieldNumber = 5,
  };
  int type_args_size() const;
  private:
  int _internal_type_args_size() const;

  public:
  void clear_type_args() ;
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL mutable_type_args(int index);
  ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTy>* PROTOBUF_NONNULL mutable_type_args();

  private:
  const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTy>& _internal_type_args() const;
  ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTy>* PROTOBUF_NONNULL _internal_mutable_type_args();
  public:
  const ::baml_bridge::cffi::v1::BamlTy& type_args(int index) const;
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL add_type_args();
  const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTy>& type_args() const;
  int bindings_size() const;
  private:
  int _internal_bindings_size() const;

  public:
  void clear_bindings() ;
  ::baml_bridge::cffi::v1::BamlTyAssociatedBinding* PROTOBUF_NONNULL mutable_bindings(int index);
  ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTyAssociatedBinding>* PROTOBUF_NONNULL mutable_bindings();

  private:
  const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTyAssociatedBinding>& _internal_bindings() const;
  ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTyAssociatedBinding>* PROTOBUF_NONNULL _internal_mutable_bindings();
  public:
  const ::baml_bridge::cffi::v1::BamlTyAssociatedBinding& bindings(int index) const;
  ::baml_bridge::cffi::v1::BamlTyAssociatedBinding* PROTOBUF_NONNULL add_bindings();
  const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTyAssociatedBinding>& bindings() const;
  bool has_name() const;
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
  bool has_live() const;
  void clear_live() ;
  ::uint64_t live() const;
  void set_live(::uint64_t value);

  private:
  ::uint64_t _internal_live() const;
  void _internal_set_live(::uint64_t value);

  public:
  bool has_anonymous_label() const;
  void clear_anonymous_label() ;
  const ::std::string& anonymous_label() const;
  template <typename Arg_ = const ::std::string&, typename... Args_>
  void set_anonymous_label(Arg_&& arg, Args_... args);
  ::std::string* PROTOBUF_NONNULL mutable_anonymous_label();
  [[nodiscard]] ::std::string* PROTOBUF_NULLABLE release_anonymous_label();
  void set_allocated_anonymous_label(::std::string* PROTOBUF_NULLABLE value);

  private:
  const ::std::string& _internal_anonymous_label() const;
  PROTOBUF_ALWAYS_INLINE void _internal_set_anonymous_label(const ::std::string& value);
  ::std::string* PROTOBUF_NONNULL _internal_mutable_anonymous_label();

  public:
  void clear_head();
  HeadCase head_case() const;
 private:
  class _Internal;
  void set_has_name();
  void set_has_live();
  void set_has_anonymous_label();
  inline bool has_head() const;
  inline void clear_has_head();
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<1, 5,
                                   2, 63,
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
        const BamlTyInterface& from_msg);
    ::google::protobuf::RepeatedPtrField< ::baml_bridge::cffi::v1::BamlTy > type_args_;
    ::google::protobuf::RepeatedPtrField< ::baml_bridge::cffi::v1::BamlTyAssociatedBinding > bindings_;
    union HeadUnion {
      constexpr HeadUnion() : _constinit_{} {}
      ::google::protobuf::internal::ConstantInitialized _constinit_;
      ::google::protobuf::internal::ArenaStringPtr name_;
      ::uint64_t live_;
      ::google::protobuf::internal::ArenaStringPtr anonymous_label_;
    } head_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::uint32_t _oneof_case_[1];
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5ftype_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<36> BamlTyInterface_class_data_;

class BamlTyList final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlTyList() : BamlTyList(nullptr) {}
  ~BamlTyList() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlTyList* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlTyList));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlTyList(::google::protobuf::internal::ConstantInitialized);

  inline BamlTyList(const BamlTyList& from) : BamlTyList(nullptr, from) {}
  inline BamlTyList(BamlTyList&& from) noexcept
      : BamlTyList(nullptr, ::std::move(from)) {}
  inline BamlTyList& operator=(const BamlTyList& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlTyList& operator=(BamlTyList&& from) noexcept {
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

  static const BamlTyList& default_instance() {
    return *reinterpret_cast<const BamlTyList*>(
        &_BamlTyList_default_instance_);
  }
  static constexpr int kIndexInFileMessages = 5;
  friend void swap(BamlTyList& a, BamlTyList& b) { a.Swap(&b); }
  inline void Swap(BamlTyList* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlTyList* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlTyList* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlTyList>(arena);
  }
  void CopyFrom(const BamlTyList& from);
  void MergeFrom(const BamlTyList& from) { BamlTyList::MergeImpl(*this, from); }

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
  void InternalSwap(BamlTyList* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlTyList"; }

 protected:
  explicit BamlTyList(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlTyList(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlTyList& from);
  BamlTyList(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlTyList&& from) noexcept
      : BamlTyList(arena) {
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
    kItemFieldNumber = 1,
  };
  bool has_item() const;
  void clear_item() ;
  const ::baml_bridge::cffi::v1::BamlTy& item() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE release_item();
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL mutable_item();
  void set_allocated_item(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_item(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE unsafe_arena_release_item();

  private:
  const ::baml_bridge::cffi::v1::BamlTy& _internal_item() const;
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL _internal_mutable_item();

  public:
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
        const BamlTyList& from_msg);
    ::google::protobuf::internal::HasBits<1> _has_bits_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE item_;
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5ftype_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<31> BamlTyList_class_data_;

class BamlTyMap final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlTyMap() : BamlTyMap(nullptr) {}
  ~BamlTyMap() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlTyMap* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlTyMap));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlTyMap(::google::protobuf::internal::ConstantInitialized);

  inline BamlTyMap(const BamlTyMap& from) : BamlTyMap(nullptr, from) {}
  inline BamlTyMap(BamlTyMap&& from) noexcept
      : BamlTyMap(nullptr, ::std::move(from)) {}
  inline BamlTyMap& operator=(const BamlTyMap& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlTyMap& operator=(BamlTyMap&& from) noexcept {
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

  static const BamlTyMap& default_instance() {
    return *reinterpret_cast<const BamlTyMap*>(
        &_BamlTyMap_default_instance_);
  }
  static constexpr int kIndexInFileMessages = 6;
  friend void swap(BamlTyMap& a, BamlTyMap& b) { a.Swap(&b); }
  inline void Swap(BamlTyMap* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlTyMap* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlTyMap* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlTyMap>(arena);
  }
  void CopyFrom(const BamlTyMap& from);
  void MergeFrom(const BamlTyMap& from) { BamlTyMap::MergeImpl(*this, from); }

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
  void InternalSwap(BamlTyMap* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlTyMap"; }

 protected:
  explicit BamlTyMap(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlTyMap(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlTyMap& from);
  BamlTyMap(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlTyMap&& from) noexcept
      : BamlTyMap(arena) {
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
    kKeyFieldNumber = 1,
    kValueFieldNumber = 2,
  };
  bool has_key() const;
  void clear_key() ;
  const ::baml_bridge::cffi::v1::BamlTy& key() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE release_key();
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL mutable_key();
  void set_allocated_key(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_key(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE unsafe_arena_release_key();

  private:
  const ::baml_bridge::cffi::v1::BamlTy& _internal_key() const;
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL _internal_mutable_key();

  public:
  bool has_value() const;
  void clear_value() ;
  const ::baml_bridge::cffi::v1::BamlTy& value() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE release_value();
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL mutable_value();
  void set_allocated_value(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_value(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE unsafe_arena_release_value();

  private:
  const ::baml_bridge::cffi::v1::BamlTy& _internal_value() const;
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL _internal_mutable_value();

  public:
 private:
  class _Internal;
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<1, 2,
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
        const BamlTyMap& from_msg);
    ::google::protobuf::internal::HasBits<1> _has_bits_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE key_;
    ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value_;
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5ftype_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<30> BamlTyMap_class_data_;

class BamlTyOptional final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlTyOptional() : BamlTyOptional(nullptr) {}
  ~BamlTyOptional() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlTyOptional* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlTyOptional));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlTyOptional(::google::protobuf::internal::ConstantInitialized);

  inline BamlTyOptional(const BamlTyOptional& from) : BamlTyOptional(nullptr, from) {}
  inline BamlTyOptional(BamlTyOptional&& from) noexcept
      : BamlTyOptional(nullptr, ::std::move(from)) {}
  inline BamlTyOptional& operator=(const BamlTyOptional& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlTyOptional& operator=(BamlTyOptional&& from) noexcept {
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

  static const BamlTyOptional& default_instance() {
    return *reinterpret_cast<const BamlTyOptional*>(
        &_BamlTyOptional_default_instance_);
  }
  static constexpr int kIndexInFileMessages = 7;
  friend void swap(BamlTyOptional& a, BamlTyOptional& b) { a.Swap(&b); }
  inline void Swap(BamlTyOptional* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlTyOptional* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlTyOptional* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlTyOptional>(arena);
  }
  void CopyFrom(const BamlTyOptional& from);
  void MergeFrom(const BamlTyOptional& from) { BamlTyOptional::MergeImpl(*this, from); }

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
  void InternalSwap(BamlTyOptional* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlTyOptional"; }

 protected:
  explicit BamlTyOptional(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlTyOptional(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlTyOptional& from);
  BamlTyOptional(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlTyOptional&& from) noexcept
      : BamlTyOptional(arena) {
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
    kInnerFieldNumber = 1,
  };
  bool has_inner() const;
  void clear_inner() ;
  const ::baml_bridge::cffi::v1::BamlTy& inner() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE release_inner();
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL mutable_inner();
  void set_allocated_inner(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_inner(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE unsafe_arena_release_inner();

  private:
  const ::baml_bridge::cffi::v1::BamlTy& _internal_inner() const;
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL _internal_mutable_inner();

  public:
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
        const BamlTyOptional& from_msg);
    ::google::protobuf::internal::HasBits<1> _has_bits_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE inner_;
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5ftype_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<35> BamlTyOptional_class_data_;

class BamlTyTuple final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlTyTuple() : BamlTyTuple(nullptr) {}
  ~BamlTyTuple() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlTyTuple* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlTyTuple));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlTyTuple(::google::protobuf::internal::ConstantInitialized);

  inline BamlTyTuple(const BamlTyTuple& from) : BamlTyTuple(nullptr, from) {}
  inline BamlTyTuple(BamlTyTuple&& from) noexcept
      : BamlTyTuple(nullptr, ::std::move(from)) {}
  inline BamlTyTuple& operator=(const BamlTyTuple& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlTyTuple& operator=(BamlTyTuple&& from) noexcept {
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

  static const BamlTyTuple& default_instance() {
    return *reinterpret_cast<const BamlTyTuple*>(
        &_BamlTyTuple_default_instance_);
  }
  static constexpr int kIndexInFileMessages = 9;
  friend void swap(BamlTyTuple& a, BamlTyTuple& b) { a.Swap(&b); }
  inline void Swap(BamlTyTuple* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlTyTuple* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlTyTuple* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlTyTuple>(arena);
  }
  void CopyFrom(const BamlTyTuple& from);
  void MergeFrom(const BamlTyTuple& from) { BamlTyTuple::MergeImpl(*this, from); }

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
  void InternalSwap(BamlTyTuple* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlTyTuple"; }

 protected:
  explicit BamlTyTuple(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlTyTuple(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlTyTuple& from);
  BamlTyTuple(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlTyTuple&& from) noexcept
      : BamlTyTuple(arena) {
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
    kItemsFieldNumber = 1,
  };
  int items_size() const;
  private:
  int _internal_items_size() const;

  public:
  void clear_items() ;
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL mutable_items(int index);
  ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTy>* PROTOBUF_NONNULL mutable_items();

  private:
  const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTy>& _internal_items() const;
  ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTy>* PROTOBUF_NONNULL _internal_mutable_items();
  public:
  const ::baml_bridge::cffi::v1::BamlTy& items(int index) const;
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL add_items();
  const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTy>& items() const;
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
        const BamlTyTuple& from_msg);
    ::google::protobuf::RepeatedPtrField< ::baml_bridge::cffi::v1::BamlTy > items_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5ftype_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<32> BamlTyTuple_class_data_;

class BamlTyTypeAlias final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlTyTypeAlias() : BamlTyTypeAlias(nullptr) {}
  ~BamlTyTypeAlias() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlTyTypeAlias* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlTyTypeAlias));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlTyTypeAlias(::google::protobuf::internal::ConstantInitialized);

  inline BamlTyTypeAlias(const BamlTyTypeAlias& from) : BamlTyTypeAlias(nullptr, from) {}
  inline BamlTyTypeAlias(BamlTyTypeAlias&& from) noexcept
      : BamlTyTypeAlias(nullptr, ::std::move(from)) {}
  inline BamlTyTypeAlias& operator=(const BamlTyTypeAlias& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlTyTypeAlias& operator=(BamlTyTypeAlias&& from) noexcept {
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

  static const BamlTyTypeAlias& default_instance() {
    return *reinterpret_cast<const BamlTyTypeAlias*>(
        &_BamlTyTypeAlias_default_instance_);
  }
  enum HeadCase {
    kName = 1,
    kLive = 3,
    kAnonymousLabel = 4,
    HEAD_NOT_SET = 0,
  };
  static constexpr int kIndexInFileMessages = 3;
  friend void swap(BamlTyTypeAlias& a, BamlTyTypeAlias& b) { a.Swap(&b); }
  inline void Swap(BamlTyTypeAlias* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlTyTypeAlias* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlTyTypeAlias* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlTyTypeAlias>(arena);
  }
  void CopyFrom(const BamlTyTypeAlias& from);
  void MergeFrom(const BamlTyTypeAlias& from) { BamlTyTypeAlias::MergeImpl(*this, from); }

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
  void InternalSwap(BamlTyTypeAlias* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlTyTypeAlias"; }

 protected:
  explicit BamlTyTypeAlias(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlTyTypeAlias(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlTyTypeAlias& from);
  BamlTyTypeAlias(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlTyTypeAlias&& from) noexcept
      : BamlTyTypeAlias(arena) {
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
    kTypeArgsFieldNumber = 2,
    kNameFieldNumber = 1,
    kLiveFieldNumber = 3,
    kAnonymousLabelFieldNumber = 4,
  };
  int type_args_size() const;
  private:
  int _internal_type_args_size() const;

  public:
  void clear_type_args() ;
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL mutable_type_args(int index);
  ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTy>* PROTOBUF_NONNULL mutable_type_args();

  private:
  const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTy>& _internal_type_args() const;
  ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTy>* PROTOBUF_NONNULL _internal_mutable_type_args();
  public:
  const ::baml_bridge::cffi::v1::BamlTy& type_args(int index) const;
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL add_type_args();
  const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTy>& type_args() const;
  bool has_name() const;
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
  bool has_live() const;
  void clear_live() ;
  ::uint64_t live() const;
  void set_live(::uint64_t value);

  private:
  ::uint64_t _internal_live() const;
  void _internal_set_live(::uint64_t value);

  public:
  bool has_anonymous_label() const;
  void clear_anonymous_label() ;
  const ::std::string& anonymous_label() const;
  template <typename Arg_ = const ::std::string&, typename... Args_>
  void set_anonymous_label(Arg_&& arg, Args_... args);
  ::std::string* PROTOBUF_NONNULL mutable_anonymous_label();
  [[nodiscard]] ::std::string* PROTOBUF_NULLABLE release_anonymous_label();
  void set_allocated_anonymous_label(::std::string* PROTOBUF_NULLABLE value);

  private:
  const ::std::string& _internal_anonymous_label() const;
  PROTOBUF_ALWAYS_INLINE void _internal_set_anonymous_label(const ::std::string& value);
  ::std::string* PROTOBUF_NONNULL _internal_mutable_anonymous_label();

  public:
  void clear_head();
  HeadCase head_case() const;
 private:
  class _Internal;
  void set_has_name();
  void set_has_live();
  void set_has_anonymous_label();
  inline bool has_head() const;
  inline void clear_has_head();
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<0, 4,
                                   1, 63,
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
        const BamlTyTypeAlias& from_msg);
    ::google::protobuf::RepeatedPtrField< ::baml_bridge::cffi::v1::BamlTy > type_args_;
    union HeadUnion {
      constexpr HeadUnion() : _constinit_{} {}
      ::google::protobuf::internal::ConstantInitialized _constinit_;
      ::google::protobuf::internal::ArenaStringPtr name_;
      ::uint64_t live_;
      ::google::protobuf::internal::ArenaStringPtr anonymous_label_;
    } head_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::uint32_t _oneof_case_[1];
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5ftype_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<36> BamlTyTypeAlias_class_data_;

class BamlTyUnion final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlTyUnion() : BamlTyUnion(nullptr) {}
  ~BamlTyUnion() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlTyUnion* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlTyUnion));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlTyUnion(::google::protobuf::internal::ConstantInitialized);

  inline BamlTyUnion(const BamlTyUnion& from) : BamlTyUnion(nullptr, from) {}
  inline BamlTyUnion(BamlTyUnion&& from) noexcept
      : BamlTyUnion(nullptr, ::std::move(from)) {}
  inline BamlTyUnion& operator=(const BamlTyUnion& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlTyUnion& operator=(BamlTyUnion&& from) noexcept {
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

  static const BamlTyUnion& default_instance() {
    return *reinterpret_cast<const BamlTyUnion*>(
        &_BamlTyUnion_default_instance_);
  }
  static constexpr int kIndexInFileMessages = 8;
  friend void swap(BamlTyUnion& a, BamlTyUnion& b) { a.Swap(&b); }
  inline void Swap(BamlTyUnion* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlTyUnion* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlTyUnion* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlTyUnion>(arena);
  }
  void CopyFrom(const BamlTyUnion& from);
  void MergeFrom(const BamlTyUnion& from) { BamlTyUnion::MergeImpl(*this, from); }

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
  void InternalSwap(BamlTyUnion* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlTyUnion"; }

 protected:
  explicit BamlTyUnion(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlTyUnion(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlTyUnion& from);
  BamlTyUnion(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlTyUnion&& from) noexcept
      : BamlTyUnion(arena) {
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
  };
  int options_size() const;
  private:
  int _internal_options_size() const;

  public:
  void clear_options() ;
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL mutable_options(int index);
  ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTy>* PROTOBUF_NONNULL mutable_options();

  private:
  const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTy>& _internal_options() const;
  ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTy>* PROTOBUF_NONNULL _internal_mutable_options();
  public:
  const ::baml_bridge::cffi::v1::BamlTy& options(int index) const;
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL add_options();
  const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTy>& options() const;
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
        const BamlTyUnion& from_msg);
    ::google::protobuf::RepeatedPtrField< ::baml_bridge::cffi::v1::BamlTy > options_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5ftype_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<32> BamlTyUnion_class_data_;

#ifdef __GNUC__
#pragma GCC diagnostic push
#pragma GCC diagnostic ignored "-Wstrict-aliasing"
#endif

inline bool BamlTy::has_primitive() const {
  return ty_case() == kPrimitive;
}
inline bool BamlTy::_internal_has_primitive() const {
  return ty_case() == kPrimitive;
}
inline void BamlTy::set_has_primitive() {
  _impl_._oneof_case_[0] = kPrimitive;
}
inline void BamlTy::clear_primitive() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (ty_case() == kPrimitive) {
    if (GetArena() == nullptr) {
      delete _impl_.ty_.primitive_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.ty_.primitive_ != nullptr) {
        _impl_.ty_.primitive_->Clear();
      }
    }
    clear_has_ty();
  }
}
inline ::baml_bridge::cffi::v1::BamlTyPrimitive* PROTOBUF_NULLABLE BamlTy::release_primitive() {
  if (ty_case() == kPrimitive) {
    clear_has_ty();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTyPrimitive*>(_impl_.ty_.primitive_);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.ty_.primitive_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::BamlTyPrimitive& BamlTy::_internal_primitive() const {
  return ty_case() == kPrimitive ? *reinterpret_cast<::baml_bridge::cffi::v1::BamlTyPrimitive*>(_impl_.ty_.primitive_) : reinterpret_cast<::baml_bridge::cffi::v1::BamlTyPrimitive&>(::baml_bridge::cffi::v1::_BamlTyPrimitive_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlTyPrimitive& BamlTy::primitive() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_primitive();
}
inline ::baml_bridge::cffi::v1::BamlTyPrimitive* PROTOBUF_NULLABLE BamlTy::unsafe_arena_release_primitive() {
  if (ty_case() == kPrimitive) {
    clear_has_ty();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTyPrimitive*>(_impl_.ty_.primitive_);
    _impl_.ty_.primitive_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void BamlTy::unsafe_arena_set_allocated_primitive(
    ::baml_bridge::cffi::v1::BamlTyPrimitive* PROTOBUF_NULLABLE value) {
  clear_ty();
  if (value) {
    set_has_primitive();
    _impl_.ty_.primitive_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::BamlTyPrimitive* PROTOBUF_NONNULL BamlTy::_internal_mutable_primitive() {
  if (ty_case() != kPrimitive) {
    clear_ty();
    set_has_primitive();
    _impl_.ty_.primitive_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlTyPrimitive>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::BamlTyPrimitive*>(_impl_.ty_.primitive_);
}
inline ::baml_bridge::cffi::v1::BamlTyPrimitive* PROTOBUF_NONNULL BamlTy::mutable_primitive()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlTyPrimitive* _msg = _internal_mutable_primitive();
  return _msg;
}

inline bool BamlTy::has_class_ty() const {
  return ty_case() == kClassTy;
}
inline bool BamlTy::_internal_has_class_ty() const {
  return ty_case() == kClassTy;
}
inline void BamlTy::set_has_class_ty() {
  _impl_._oneof_case_[0] = kClassTy;
}
inline void BamlTy::clear_class_ty() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (ty_case() == kClassTy) {
    if (GetArena() == nullptr) {
      delete _impl_.ty_.class_ty_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.ty_.class_ty_ != nullptr) {
        _impl_.ty_.class_ty_->Clear();
      }
    }
    clear_has_ty();
  }
}
inline ::baml_bridge::cffi::v1::BamlTyClass* PROTOBUF_NULLABLE BamlTy::release_class_ty() {
  if (ty_case() == kClassTy) {
    clear_has_ty();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTyClass*>(_impl_.ty_.class_ty_);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.ty_.class_ty_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::BamlTyClass& BamlTy::_internal_class_ty() const {
  return ty_case() == kClassTy ? *reinterpret_cast<::baml_bridge::cffi::v1::BamlTyClass*>(_impl_.ty_.class_ty_) : reinterpret_cast<::baml_bridge::cffi::v1::BamlTyClass&>(::baml_bridge::cffi::v1::_BamlTyClass_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlTyClass& BamlTy::class_ty() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_class_ty();
}
inline ::baml_bridge::cffi::v1::BamlTyClass* PROTOBUF_NULLABLE BamlTy::unsafe_arena_release_class_ty() {
  if (ty_case() == kClassTy) {
    clear_has_ty();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTyClass*>(_impl_.ty_.class_ty_);
    _impl_.ty_.class_ty_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void BamlTy::unsafe_arena_set_allocated_class_ty(
    ::baml_bridge::cffi::v1::BamlTyClass* PROTOBUF_NULLABLE value) {
  clear_ty();
  if (value) {
    set_has_class_ty();
    _impl_.ty_.class_ty_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::BamlTyClass* PROTOBUF_NONNULL BamlTy::_internal_mutable_class_ty() {
  if (ty_case() != kClassTy) {
    clear_ty();
    set_has_class_ty();
    _impl_.ty_.class_ty_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlTyClass>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::BamlTyClass*>(_impl_.ty_.class_ty_);
}
inline ::baml_bridge::cffi::v1::BamlTyClass* PROTOBUF_NONNULL BamlTy::mutable_class_ty()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlTyClass* _msg = _internal_mutable_class_ty();
  return _msg;
}

inline bool BamlTy::has_enum_() const {
  return ty_case() == kEnum;
}
inline bool BamlTy::_internal_has_enum_() const {
  return ty_case() == kEnum;
}
inline void BamlTy::set_has_enum_() {
  _impl_._oneof_case_[0] = kEnum;
}
inline void BamlTy::clear_enum_() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (ty_case() == kEnum) {
    if (GetArena() == nullptr) {
      delete _impl_.ty_.enum__;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.ty_.enum__ != nullptr) {
        _impl_.ty_.enum__->Clear();
      }
    }
    clear_has_ty();
  }
}
inline ::baml_bridge::cffi::v1::BamlTyEnum* PROTOBUF_NULLABLE BamlTy::release_enum_() {
  if (ty_case() == kEnum) {
    clear_has_ty();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTyEnum*>(_impl_.ty_.enum__);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.ty_.enum__ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::BamlTyEnum& BamlTy::_internal_enum_() const {
  return ty_case() == kEnum ? *reinterpret_cast<::baml_bridge::cffi::v1::BamlTyEnum*>(_impl_.ty_.enum__) : reinterpret_cast<::baml_bridge::cffi::v1::BamlTyEnum&>(::baml_bridge::cffi::v1::_BamlTyEnum_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlTyEnum& BamlTy::enum_() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_enum_();
}
inline ::baml_bridge::cffi::v1::BamlTyEnum* PROTOBUF_NULLABLE BamlTy::unsafe_arena_release_enum_() {
  if (ty_case() == kEnum) {
    clear_has_ty();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTyEnum*>(_impl_.ty_.enum__);
    _impl_.ty_.enum__ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void BamlTy::unsafe_arena_set_allocated_enum_(
    ::baml_bridge::cffi::v1::BamlTyEnum* PROTOBUF_NULLABLE value) {
  clear_ty();
  if (value) {
    set_has_enum_();
    _impl_.ty_.enum__ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::BamlTyEnum* PROTOBUF_NONNULL BamlTy::_internal_mutable_enum_() {
  if (ty_case() != kEnum) {
    clear_ty();
    set_has_enum_();
    _impl_.ty_.enum__ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlTyEnum>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::BamlTyEnum*>(_impl_.ty_.enum__);
}
inline ::baml_bridge::cffi::v1::BamlTyEnum* PROTOBUF_NONNULL BamlTy::mutable_enum_()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlTyEnum* _msg = _internal_mutable_enum_();
  return _msg;
}

inline bool BamlTy::has_list() const {
  return ty_case() == kList;
}
inline bool BamlTy::_internal_has_list() const {
  return ty_case() == kList;
}
inline void BamlTy::set_has_list() {
  _impl_._oneof_case_[0] = kList;
}
inline void BamlTy::clear_list() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (ty_case() == kList) {
    if (GetArena() == nullptr) {
      delete _impl_.ty_.list_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.ty_.list_ != nullptr) {
        _impl_.ty_.list_->Clear();
      }
    }
    clear_has_ty();
  }
}
inline ::baml_bridge::cffi::v1::BamlTyList* PROTOBUF_NULLABLE BamlTy::release_list() {
  if (ty_case() == kList) {
    clear_has_ty();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTyList*>(_impl_.ty_.list_);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.ty_.list_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::BamlTyList& BamlTy::_internal_list() const {
  return ty_case() == kList ? *reinterpret_cast<::baml_bridge::cffi::v1::BamlTyList*>(_impl_.ty_.list_) : reinterpret_cast<::baml_bridge::cffi::v1::BamlTyList&>(::baml_bridge::cffi::v1::_BamlTyList_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlTyList& BamlTy::list() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_list();
}
inline ::baml_bridge::cffi::v1::BamlTyList* PROTOBUF_NULLABLE BamlTy::unsafe_arena_release_list() {
  if (ty_case() == kList) {
    clear_has_ty();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTyList*>(_impl_.ty_.list_);
    _impl_.ty_.list_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void BamlTy::unsafe_arena_set_allocated_list(
    ::baml_bridge::cffi::v1::BamlTyList* PROTOBUF_NULLABLE value) {
  clear_ty();
  if (value) {
    set_has_list();
    _impl_.ty_.list_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::BamlTyList* PROTOBUF_NONNULL BamlTy::_internal_mutable_list() {
  if (ty_case() != kList) {
    clear_ty();
    set_has_list();
    _impl_.ty_.list_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlTyList>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::BamlTyList*>(_impl_.ty_.list_);
}
inline ::baml_bridge::cffi::v1::BamlTyList* PROTOBUF_NONNULL BamlTy::mutable_list()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlTyList* _msg = _internal_mutable_list();
  return _msg;
}

inline bool BamlTy::has_map() const {
  return ty_case() == kMap;
}
inline bool BamlTy::_internal_has_map() const {
  return ty_case() == kMap;
}
inline void BamlTy::set_has_map() {
  _impl_._oneof_case_[0] = kMap;
}
inline void BamlTy::clear_map() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (ty_case() == kMap) {
    if (GetArena() == nullptr) {
      delete _impl_.ty_.map_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.ty_.map_ != nullptr) {
        _impl_.ty_.map_->Clear();
      }
    }
    clear_has_ty();
  }
}
inline ::baml_bridge::cffi::v1::BamlTyMap* PROTOBUF_NULLABLE BamlTy::release_map() {
  if (ty_case() == kMap) {
    clear_has_ty();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTyMap*>(_impl_.ty_.map_);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.ty_.map_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::BamlTyMap& BamlTy::_internal_map() const {
  return ty_case() == kMap ? *reinterpret_cast<::baml_bridge::cffi::v1::BamlTyMap*>(_impl_.ty_.map_) : reinterpret_cast<::baml_bridge::cffi::v1::BamlTyMap&>(::baml_bridge::cffi::v1::_BamlTyMap_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlTyMap& BamlTy::map() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_map();
}
inline ::baml_bridge::cffi::v1::BamlTyMap* PROTOBUF_NULLABLE BamlTy::unsafe_arena_release_map() {
  if (ty_case() == kMap) {
    clear_has_ty();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTyMap*>(_impl_.ty_.map_);
    _impl_.ty_.map_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void BamlTy::unsafe_arena_set_allocated_map(
    ::baml_bridge::cffi::v1::BamlTyMap* PROTOBUF_NULLABLE value) {
  clear_ty();
  if (value) {
    set_has_map();
    _impl_.ty_.map_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::BamlTyMap* PROTOBUF_NONNULL BamlTy::_internal_mutable_map() {
  if (ty_case() != kMap) {
    clear_ty();
    set_has_map();
    _impl_.ty_.map_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlTyMap>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::BamlTyMap*>(_impl_.ty_.map_);
}
inline ::baml_bridge::cffi::v1::BamlTyMap* PROTOBUF_NONNULL BamlTy::mutable_map()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlTyMap* _msg = _internal_mutable_map();
  return _msg;
}

inline bool BamlTy::has_optional() const {
  return ty_case() == kOptional;
}
inline bool BamlTy::_internal_has_optional() const {
  return ty_case() == kOptional;
}
inline void BamlTy::set_has_optional() {
  _impl_._oneof_case_[0] = kOptional;
}
inline void BamlTy::clear_optional() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (ty_case() == kOptional) {
    if (GetArena() == nullptr) {
      delete _impl_.ty_.optional_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.ty_.optional_ != nullptr) {
        _impl_.ty_.optional_->Clear();
      }
    }
    clear_has_ty();
  }
}
inline ::baml_bridge::cffi::v1::BamlTyOptional* PROTOBUF_NULLABLE BamlTy::release_optional() {
  if (ty_case() == kOptional) {
    clear_has_ty();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTyOptional*>(_impl_.ty_.optional_);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.ty_.optional_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::BamlTyOptional& BamlTy::_internal_optional() const {
  return ty_case() == kOptional ? *reinterpret_cast<::baml_bridge::cffi::v1::BamlTyOptional*>(_impl_.ty_.optional_) : reinterpret_cast<::baml_bridge::cffi::v1::BamlTyOptional&>(::baml_bridge::cffi::v1::_BamlTyOptional_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlTyOptional& BamlTy::optional() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_optional();
}
inline ::baml_bridge::cffi::v1::BamlTyOptional* PROTOBUF_NULLABLE BamlTy::unsafe_arena_release_optional() {
  if (ty_case() == kOptional) {
    clear_has_ty();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTyOptional*>(_impl_.ty_.optional_);
    _impl_.ty_.optional_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void BamlTy::unsafe_arena_set_allocated_optional(
    ::baml_bridge::cffi::v1::BamlTyOptional* PROTOBUF_NULLABLE value) {
  clear_ty();
  if (value) {
    set_has_optional();
    _impl_.ty_.optional_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::BamlTyOptional* PROTOBUF_NONNULL BamlTy::_internal_mutable_optional() {
  if (ty_case() != kOptional) {
    clear_ty();
    set_has_optional();
    _impl_.ty_.optional_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlTyOptional>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::BamlTyOptional*>(_impl_.ty_.optional_);
}
inline ::baml_bridge::cffi::v1::BamlTyOptional* PROTOBUF_NONNULL BamlTy::mutable_optional()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlTyOptional* _msg = _internal_mutable_optional();
  return _msg;
}

inline bool BamlTy::has_union_() const {
  return ty_case() == kUnion;
}
inline bool BamlTy::_internal_has_union_() const {
  return ty_case() == kUnion;
}
inline void BamlTy::set_has_union_() {
  _impl_._oneof_case_[0] = kUnion;
}
inline void BamlTy::clear_union_() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (ty_case() == kUnion) {
    if (GetArena() == nullptr) {
      delete _impl_.ty_.union__;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.ty_.union__ != nullptr) {
        _impl_.ty_.union__->Clear();
      }
    }
    clear_has_ty();
  }
}
inline ::baml_bridge::cffi::v1::BamlTyUnion* PROTOBUF_NULLABLE BamlTy::release_union_() {
  if (ty_case() == kUnion) {
    clear_has_ty();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTyUnion*>(_impl_.ty_.union__);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.ty_.union__ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::BamlTyUnion& BamlTy::_internal_union_() const {
  return ty_case() == kUnion ? *reinterpret_cast<::baml_bridge::cffi::v1::BamlTyUnion*>(_impl_.ty_.union__) : reinterpret_cast<::baml_bridge::cffi::v1::BamlTyUnion&>(::baml_bridge::cffi::v1::_BamlTyUnion_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlTyUnion& BamlTy::union_() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_union_();
}
inline ::baml_bridge::cffi::v1::BamlTyUnion* PROTOBUF_NULLABLE BamlTy::unsafe_arena_release_union_() {
  if (ty_case() == kUnion) {
    clear_has_ty();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTyUnion*>(_impl_.ty_.union__);
    _impl_.ty_.union__ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void BamlTy::unsafe_arena_set_allocated_union_(
    ::baml_bridge::cffi::v1::BamlTyUnion* PROTOBUF_NULLABLE value) {
  clear_ty();
  if (value) {
    set_has_union_();
    _impl_.ty_.union__ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::BamlTyUnion* PROTOBUF_NONNULL BamlTy::_internal_mutable_union_() {
  if (ty_case() != kUnion) {
    clear_ty();
    set_has_union_();
    _impl_.ty_.union__ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlTyUnion>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::BamlTyUnion*>(_impl_.ty_.union__);
}
inline ::baml_bridge::cffi::v1::BamlTyUnion* PROTOBUF_NONNULL BamlTy::mutable_union_()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlTyUnion* _msg = _internal_mutable_union_();
  return _msg;
}

inline bool BamlTy::has_literal() const {
  return ty_case() == kLiteral;
}
inline bool BamlTy::_internal_has_literal() const {
  return ty_case() == kLiteral;
}
inline void BamlTy::set_has_literal() {
  _impl_._oneof_case_[0] = kLiteral;
}
inline void BamlTy::clear_literal() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (ty_case() == kLiteral) {
    if (GetArena() == nullptr) {
      delete _impl_.ty_.literal_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.ty_.literal_ != nullptr) {
        _impl_.ty_.literal_->Clear();
      }
    }
    clear_has_ty();
  }
}
inline ::baml_bridge::cffi::v1::BamlTyLiteral* PROTOBUF_NULLABLE BamlTy::release_literal() {
  if (ty_case() == kLiteral) {
    clear_has_ty();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTyLiteral*>(_impl_.ty_.literal_);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.ty_.literal_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::BamlTyLiteral& BamlTy::_internal_literal() const {
  return ty_case() == kLiteral ? *reinterpret_cast<::baml_bridge::cffi::v1::BamlTyLiteral*>(_impl_.ty_.literal_) : reinterpret_cast<::baml_bridge::cffi::v1::BamlTyLiteral&>(::baml_bridge::cffi::v1::_BamlTyLiteral_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlTyLiteral& BamlTy::literal() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_literal();
}
inline ::baml_bridge::cffi::v1::BamlTyLiteral* PROTOBUF_NULLABLE BamlTy::unsafe_arena_release_literal() {
  if (ty_case() == kLiteral) {
    clear_has_ty();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTyLiteral*>(_impl_.ty_.literal_);
    _impl_.ty_.literal_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void BamlTy::unsafe_arena_set_allocated_literal(
    ::baml_bridge::cffi::v1::BamlTyLiteral* PROTOBUF_NULLABLE value) {
  clear_ty();
  if (value) {
    set_has_literal();
    _impl_.ty_.literal_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::BamlTyLiteral* PROTOBUF_NONNULL BamlTy::_internal_mutable_literal() {
  if (ty_case() != kLiteral) {
    clear_ty();
    set_has_literal();
    _impl_.ty_.literal_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlTyLiteral>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::BamlTyLiteral*>(_impl_.ty_.literal_);
}
inline ::baml_bridge::cffi::v1::BamlTyLiteral* PROTOBUF_NONNULL BamlTy::mutable_literal()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlTyLiteral* _msg = _internal_mutable_literal();
  return _msg;
}

inline bool BamlTy::has_type_alias() const {
  return ty_case() == kTypeAlias;
}
inline bool BamlTy::_internal_has_type_alias() const {
  return ty_case() == kTypeAlias;
}
inline void BamlTy::set_has_type_alias() {
  _impl_._oneof_case_[0] = kTypeAlias;
}
inline void BamlTy::clear_type_alias() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (ty_case() == kTypeAlias) {
    if (GetArena() == nullptr) {
      delete _impl_.ty_.type_alias_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.ty_.type_alias_ != nullptr) {
        _impl_.ty_.type_alias_->Clear();
      }
    }
    clear_has_ty();
  }
}
inline ::baml_bridge::cffi::v1::BamlTyTypeAlias* PROTOBUF_NULLABLE BamlTy::release_type_alias() {
  if (ty_case() == kTypeAlias) {
    clear_has_ty();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTyTypeAlias*>(_impl_.ty_.type_alias_);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.ty_.type_alias_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::BamlTyTypeAlias& BamlTy::_internal_type_alias() const {
  return ty_case() == kTypeAlias ? *reinterpret_cast<::baml_bridge::cffi::v1::BamlTyTypeAlias*>(_impl_.ty_.type_alias_) : reinterpret_cast<::baml_bridge::cffi::v1::BamlTyTypeAlias&>(::baml_bridge::cffi::v1::_BamlTyTypeAlias_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlTyTypeAlias& BamlTy::type_alias() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_type_alias();
}
inline ::baml_bridge::cffi::v1::BamlTyTypeAlias* PROTOBUF_NULLABLE BamlTy::unsafe_arena_release_type_alias() {
  if (ty_case() == kTypeAlias) {
    clear_has_ty();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTyTypeAlias*>(_impl_.ty_.type_alias_);
    _impl_.ty_.type_alias_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void BamlTy::unsafe_arena_set_allocated_type_alias(
    ::baml_bridge::cffi::v1::BamlTyTypeAlias* PROTOBUF_NULLABLE value) {
  clear_ty();
  if (value) {
    set_has_type_alias();
    _impl_.ty_.type_alias_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::BamlTyTypeAlias* PROTOBUF_NONNULL BamlTy::_internal_mutable_type_alias() {
  if (ty_case() != kTypeAlias) {
    clear_ty();
    set_has_type_alias();
    _impl_.ty_.type_alias_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlTyTypeAlias>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::BamlTyTypeAlias*>(_impl_.ty_.type_alias_);
}
inline ::baml_bridge::cffi::v1::BamlTyTypeAlias* PROTOBUF_NONNULL BamlTy::mutable_type_alias()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlTyTypeAlias* _msg = _internal_mutable_type_alias();
  return _msg;
}

inline bool BamlTy::has_unknown() const {
  return ty_case() == kUnknown;
}
inline bool BamlTy::_internal_has_unknown() const {
  return ty_case() == kUnknown;
}
inline void BamlTy::set_has_unknown() {
  _impl_._oneof_case_[0] = kUnknown;
}
inline void BamlTy::clear_unknown() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (ty_case() == kUnknown) {
    if (GetArena() == nullptr) {
      delete _impl_.ty_.unknown_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.ty_.unknown_ != nullptr) {
        _impl_.ty_.unknown_->Clear();
      }
    }
    clear_has_ty();
  }
}
inline ::baml_bridge::cffi::v1::BamlTyUnknown* PROTOBUF_NULLABLE BamlTy::release_unknown() {
  if (ty_case() == kUnknown) {
    clear_has_ty();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTyUnknown*>(_impl_.ty_.unknown_);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.ty_.unknown_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::BamlTyUnknown& BamlTy::_internal_unknown() const {
  return ty_case() == kUnknown ? *reinterpret_cast<::baml_bridge::cffi::v1::BamlTyUnknown*>(_impl_.ty_.unknown_) : reinterpret_cast<::baml_bridge::cffi::v1::BamlTyUnknown&>(::baml_bridge::cffi::v1::_BamlTyUnknown_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlTyUnknown& BamlTy::unknown() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_unknown();
}
inline ::baml_bridge::cffi::v1::BamlTyUnknown* PROTOBUF_NULLABLE BamlTy::unsafe_arena_release_unknown() {
  if (ty_case() == kUnknown) {
    clear_has_ty();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTyUnknown*>(_impl_.ty_.unknown_);
    _impl_.ty_.unknown_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void BamlTy::unsafe_arena_set_allocated_unknown(
    ::baml_bridge::cffi::v1::BamlTyUnknown* PROTOBUF_NULLABLE value) {
  clear_ty();
  if (value) {
    set_has_unknown();
    _impl_.ty_.unknown_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::BamlTyUnknown* PROTOBUF_NONNULL BamlTy::_internal_mutable_unknown() {
  if (ty_case() != kUnknown) {
    clear_ty();
    set_has_unknown();
    _impl_.ty_.unknown_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlTyUnknown>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::BamlTyUnknown*>(_impl_.ty_.unknown_);
}
inline ::baml_bridge::cffi::v1::BamlTyUnknown* PROTOBUF_NONNULL BamlTy::mutable_unknown()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlTyUnknown* _msg = _internal_mutable_unknown();
  return _msg;
}

inline bool BamlTy::has_media() const {
  return ty_case() == kMedia;
}
inline bool BamlTy::_internal_has_media() const {
  return ty_case() == kMedia;
}
inline void BamlTy::set_has_media() {
  _impl_._oneof_case_[0] = kMedia;
}
inline void BamlTy::clear_media() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (ty_case() == kMedia) {
    if (GetArena() == nullptr) {
      delete _impl_.ty_.media_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.ty_.media_ != nullptr) {
        _impl_.ty_.media_->Clear();
      }
    }
    clear_has_ty();
  }
}
inline ::baml_bridge::cffi::v1::BamlTyMedia* PROTOBUF_NULLABLE BamlTy::release_media() {
  if (ty_case() == kMedia) {
    clear_has_ty();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTyMedia*>(_impl_.ty_.media_);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.ty_.media_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::BamlTyMedia& BamlTy::_internal_media() const {
  return ty_case() == kMedia ? *reinterpret_cast<::baml_bridge::cffi::v1::BamlTyMedia*>(_impl_.ty_.media_) : reinterpret_cast<::baml_bridge::cffi::v1::BamlTyMedia&>(::baml_bridge::cffi::v1::_BamlTyMedia_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlTyMedia& BamlTy::media() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_media();
}
inline ::baml_bridge::cffi::v1::BamlTyMedia* PROTOBUF_NULLABLE BamlTy::unsafe_arena_release_media() {
  if (ty_case() == kMedia) {
    clear_has_ty();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTyMedia*>(_impl_.ty_.media_);
    _impl_.ty_.media_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void BamlTy::unsafe_arena_set_allocated_media(
    ::baml_bridge::cffi::v1::BamlTyMedia* PROTOBUF_NULLABLE value) {
  clear_ty();
  if (value) {
    set_has_media();
    _impl_.ty_.media_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::BamlTyMedia* PROTOBUF_NONNULL BamlTy::_internal_mutable_media() {
  if (ty_case() != kMedia) {
    clear_ty();
    set_has_media();
    _impl_.ty_.media_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlTyMedia>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::BamlTyMedia*>(_impl_.ty_.media_);
}
inline ::baml_bridge::cffi::v1::BamlTyMedia* PROTOBUF_NONNULL BamlTy::mutable_media()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlTyMedia* _msg = _internal_mutable_media();
  return _msg;
}

inline bool BamlTy::has_interface() const {
  return ty_case() == kInterface;
}
inline bool BamlTy::_internal_has_interface() const {
  return ty_case() == kInterface;
}
inline void BamlTy::set_has_interface() {
  _impl_._oneof_case_[0] = kInterface;
}
inline void BamlTy::clear_interface() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (ty_case() == kInterface) {
    if (GetArena() == nullptr) {
      delete _impl_.ty_.interface_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.ty_.interface_ != nullptr) {
        _impl_.ty_.interface_->Clear();
      }
    }
    clear_has_ty();
  }
}
inline ::baml_bridge::cffi::v1::BamlTyInterface* PROTOBUF_NULLABLE BamlTy::release_interface() {
  if (ty_case() == kInterface) {
    clear_has_ty();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTyInterface*>(_impl_.ty_.interface_);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.ty_.interface_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::BamlTyInterface& BamlTy::_internal_interface() const {
  return ty_case() == kInterface ? *reinterpret_cast<::baml_bridge::cffi::v1::BamlTyInterface*>(_impl_.ty_.interface_) : reinterpret_cast<::baml_bridge::cffi::v1::BamlTyInterface&>(::baml_bridge::cffi::v1::_BamlTyInterface_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlTyInterface& BamlTy::interface() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_interface();
}
inline ::baml_bridge::cffi::v1::BamlTyInterface* PROTOBUF_NULLABLE BamlTy::unsafe_arena_release_interface() {
  if (ty_case() == kInterface) {
    clear_has_ty();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTyInterface*>(_impl_.ty_.interface_);
    _impl_.ty_.interface_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void BamlTy::unsafe_arena_set_allocated_interface(
    ::baml_bridge::cffi::v1::BamlTyInterface* PROTOBUF_NULLABLE value) {
  clear_ty();
  if (value) {
    set_has_interface();
    _impl_.ty_.interface_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::BamlTyInterface* PROTOBUF_NONNULL BamlTy::_internal_mutable_interface() {
  if (ty_case() != kInterface) {
    clear_ty();
    set_has_interface();
    _impl_.ty_.interface_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlTyInterface>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::BamlTyInterface*>(_impl_.ty_.interface_);
}
inline ::baml_bridge::cffi::v1::BamlTyInterface* PROTOBUF_NONNULL BamlTy::mutable_interface()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlTyInterface* _msg = _internal_mutable_interface();
  return _msg;
}

inline bool BamlTy::has_enum_variant() const {
  return ty_case() == kEnumVariant;
}
inline bool BamlTy::_internal_has_enum_variant() const {
  return ty_case() == kEnumVariant;
}
inline void BamlTy::set_has_enum_variant() {
  _impl_._oneof_case_[0] = kEnumVariant;
}
inline void BamlTy::clear_enum_variant() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (ty_case() == kEnumVariant) {
    if (GetArena() == nullptr) {
      delete _impl_.ty_.enum_variant_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.ty_.enum_variant_ != nullptr) {
        _impl_.ty_.enum_variant_->Clear();
      }
    }
    clear_has_ty();
  }
}
inline ::baml_bridge::cffi::v1::BamlTyEnumVariant* PROTOBUF_NULLABLE BamlTy::release_enum_variant() {
  if (ty_case() == kEnumVariant) {
    clear_has_ty();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTyEnumVariant*>(_impl_.ty_.enum_variant_);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.ty_.enum_variant_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::BamlTyEnumVariant& BamlTy::_internal_enum_variant() const {
  return ty_case() == kEnumVariant ? *reinterpret_cast<::baml_bridge::cffi::v1::BamlTyEnumVariant*>(_impl_.ty_.enum_variant_) : reinterpret_cast<::baml_bridge::cffi::v1::BamlTyEnumVariant&>(::baml_bridge::cffi::v1::_BamlTyEnumVariant_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlTyEnumVariant& BamlTy::enum_variant() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_enum_variant();
}
inline ::baml_bridge::cffi::v1::BamlTyEnumVariant* PROTOBUF_NULLABLE BamlTy::unsafe_arena_release_enum_variant() {
  if (ty_case() == kEnumVariant) {
    clear_has_ty();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTyEnumVariant*>(_impl_.ty_.enum_variant_);
    _impl_.ty_.enum_variant_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void BamlTy::unsafe_arena_set_allocated_enum_variant(
    ::baml_bridge::cffi::v1::BamlTyEnumVariant* PROTOBUF_NULLABLE value) {
  clear_ty();
  if (value) {
    set_has_enum_variant();
    _impl_.ty_.enum_variant_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::BamlTyEnumVariant* PROTOBUF_NONNULL BamlTy::_internal_mutable_enum_variant() {
  if (ty_case() != kEnumVariant) {
    clear_ty();
    set_has_enum_variant();
    _impl_.ty_.enum_variant_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlTyEnumVariant>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::BamlTyEnumVariant*>(_impl_.ty_.enum_variant_);
}
inline ::baml_bridge::cffi::v1::BamlTyEnumVariant* PROTOBUF_NONNULL BamlTy::mutable_enum_variant()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlTyEnumVariant* _msg = _internal_mutable_enum_variant();
  return _msg;
}

inline bool BamlTy::has_function() const {
  return ty_case() == kFunction;
}
inline bool BamlTy::_internal_has_function() const {
  return ty_case() == kFunction;
}
inline void BamlTy::set_has_function() {
  _impl_._oneof_case_[0] = kFunction;
}
inline void BamlTy::clear_function() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (ty_case() == kFunction) {
    if (GetArena() == nullptr) {
      delete _impl_.ty_.function_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.ty_.function_ != nullptr) {
        _impl_.ty_.function_->Clear();
      }
    }
    clear_has_ty();
  }
}
inline ::baml_bridge::cffi::v1::BamlTyFunction* PROTOBUF_NULLABLE BamlTy::release_function() {
  if (ty_case() == kFunction) {
    clear_has_ty();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTyFunction*>(_impl_.ty_.function_);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.ty_.function_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::BamlTyFunction& BamlTy::_internal_function() const {
  return ty_case() == kFunction ? *reinterpret_cast<::baml_bridge::cffi::v1::BamlTyFunction*>(_impl_.ty_.function_) : reinterpret_cast<::baml_bridge::cffi::v1::BamlTyFunction&>(::baml_bridge::cffi::v1::_BamlTyFunction_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlTyFunction& BamlTy::function() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_function();
}
inline ::baml_bridge::cffi::v1::BamlTyFunction* PROTOBUF_NULLABLE BamlTy::unsafe_arena_release_function() {
  if (ty_case() == kFunction) {
    clear_has_ty();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTyFunction*>(_impl_.ty_.function_);
    _impl_.ty_.function_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void BamlTy::unsafe_arena_set_allocated_function(
    ::baml_bridge::cffi::v1::BamlTyFunction* PROTOBUF_NULLABLE value) {
  clear_ty();
  if (value) {
    set_has_function();
    _impl_.ty_.function_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::BamlTyFunction* PROTOBUF_NONNULL BamlTy::_internal_mutable_function() {
  if (ty_case() != kFunction) {
    clear_ty();
    set_has_function();
    _impl_.ty_.function_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlTyFunction>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::BamlTyFunction*>(_impl_.ty_.function_);
}
inline ::baml_bridge::cffi::v1::BamlTyFunction* PROTOBUF_NONNULL BamlTy::mutable_function()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlTyFunction* _msg = _internal_mutable_function();
  return _msg;
}

inline bool BamlTy::has_future() const {
  return ty_case() == kFuture;
}
inline bool BamlTy::_internal_has_future() const {
  return ty_case() == kFuture;
}
inline void BamlTy::set_has_future() {
  _impl_._oneof_case_[0] = kFuture;
}
inline void BamlTy::clear_future() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (ty_case() == kFuture) {
    if (GetArena() == nullptr) {
      delete _impl_.ty_.future_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.ty_.future_ != nullptr) {
        _impl_.ty_.future_->Clear();
      }
    }
    clear_has_ty();
  }
}
inline ::baml_bridge::cffi::v1::BamlTyFuture* PROTOBUF_NULLABLE BamlTy::release_future() {
  if (ty_case() == kFuture) {
    clear_has_ty();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTyFuture*>(_impl_.ty_.future_);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.ty_.future_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::BamlTyFuture& BamlTy::_internal_future() const {
  return ty_case() == kFuture ? *reinterpret_cast<::baml_bridge::cffi::v1::BamlTyFuture*>(_impl_.ty_.future_) : reinterpret_cast<::baml_bridge::cffi::v1::BamlTyFuture&>(::baml_bridge::cffi::v1::_BamlTyFuture_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlTyFuture& BamlTy::future() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_future();
}
inline ::baml_bridge::cffi::v1::BamlTyFuture* PROTOBUF_NULLABLE BamlTy::unsafe_arena_release_future() {
  if (ty_case() == kFuture) {
    clear_has_ty();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTyFuture*>(_impl_.ty_.future_);
    _impl_.ty_.future_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void BamlTy::unsafe_arena_set_allocated_future(
    ::baml_bridge::cffi::v1::BamlTyFuture* PROTOBUF_NULLABLE value) {
  clear_ty();
  if (value) {
    set_has_future();
    _impl_.ty_.future_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::BamlTyFuture* PROTOBUF_NONNULL BamlTy::_internal_mutable_future() {
  if (ty_case() != kFuture) {
    clear_ty();
    set_has_future();
    _impl_.ty_.future_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlTyFuture>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::BamlTyFuture*>(_impl_.ty_.future_);
}
inline ::baml_bridge::cffi::v1::BamlTyFuture* PROTOBUF_NONNULL BamlTy::mutable_future()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlTyFuture* _msg = _internal_mutable_future();
  return _msg;
}

inline bool BamlTy::has_meta_type() const {
  return ty_case() == kMetaType;
}
inline bool BamlTy::_internal_has_meta_type() const {
  return ty_case() == kMetaType;
}
inline void BamlTy::set_has_meta_type() {
  _impl_._oneof_case_[0] = kMetaType;
}
inline void BamlTy::clear_meta_type() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (ty_case() == kMetaType) {
    if (GetArena() == nullptr) {
      delete _impl_.ty_.meta_type_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.ty_.meta_type_ != nullptr) {
        _impl_.ty_.meta_type_->Clear();
      }
    }
    clear_has_ty();
  }
}
inline ::baml_bridge::cffi::v1::BamlTyMetaType* PROTOBUF_NULLABLE BamlTy::release_meta_type() {
  if (ty_case() == kMetaType) {
    clear_has_ty();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTyMetaType*>(_impl_.ty_.meta_type_);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.ty_.meta_type_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::BamlTyMetaType& BamlTy::_internal_meta_type() const {
  return ty_case() == kMetaType ? *reinterpret_cast<::baml_bridge::cffi::v1::BamlTyMetaType*>(_impl_.ty_.meta_type_) : reinterpret_cast<::baml_bridge::cffi::v1::BamlTyMetaType&>(::baml_bridge::cffi::v1::_BamlTyMetaType_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlTyMetaType& BamlTy::meta_type() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_meta_type();
}
inline ::baml_bridge::cffi::v1::BamlTyMetaType* PROTOBUF_NULLABLE BamlTy::unsafe_arena_release_meta_type() {
  if (ty_case() == kMetaType) {
    clear_has_ty();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTyMetaType*>(_impl_.ty_.meta_type_);
    _impl_.ty_.meta_type_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void BamlTy::unsafe_arena_set_allocated_meta_type(
    ::baml_bridge::cffi::v1::BamlTyMetaType* PROTOBUF_NULLABLE value) {
  clear_ty();
  if (value) {
    set_has_meta_type();
    _impl_.ty_.meta_type_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::BamlTyMetaType* PROTOBUF_NONNULL BamlTy::_internal_mutable_meta_type() {
  if (ty_case() != kMetaType) {
    clear_ty();
    set_has_meta_type();
    _impl_.ty_.meta_type_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlTyMetaType>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::BamlTyMetaType*>(_impl_.ty_.meta_type_);
}
inline ::baml_bridge::cffi::v1::BamlTyMetaType* PROTOBUF_NONNULL BamlTy::mutable_meta_type()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlTyMetaType* _msg = _internal_mutable_meta_type();
  return _msg;
}

inline bool BamlTy::has_resource() const {
  return ty_case() == kResource;
}
inline bool BamlTy::_internal_has_resource() const {
  return ty_case() == kResource;
}
inline void BamlTy::set_has_resource() {
  _impl_._oneof_case_[0] = kResource;
}
inline void BamlTy::clear_resource() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (ty_case() == kResource) {
    if (GetArena() == nullptr) {
      delete _impl_.ty_.resource_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.ty_.resource_ != nullptr) {
        _impl_.ty_.resource_->Clear();
      }
    }
    clear_has_ty();
  }
}
inline ::baml_bridge::cffi::v1::BamlTyResource* PROTOBUF_NULLABLE BamlTy::release_resource() {
  if (ty_case() == kResource) {
    clear_has_ty();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTyResource*>(_impl_.ty_.resource_);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.ty_.resource_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::BamlTyResource& BamlTy::_internal_resource() const {
  return ty_case() == kResource ? *reinterpret_cast<::baml_bridge::cffi::v1::BamlTyResource*>(_impl_.ty_.resource_) : reinterpret_cast<::baml_bridge::cffi::v1::BamlTyResource&>(::baml_bridge::cffi::v1::_BamlTyResource_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlTyResource& BamlTy::resource() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_resource();
}
inline ::baml_bridge::cffi::v1::BamlTyResource* PROTOBUF_NULLABLE BamlTy::unsafe_arena_release_resource() {
  if (ty_case() == kResource) {
    clear_has_ty();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTyResource*>(_impl_.ty_.resource_);
    _impl_.ty_.resource_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void BamlTy::unsafe_arena_set_allocated_resource(
    ::baml_bridge::cffi::v1::BamlTyResource* PROTOBUF_NULLABLE value) {
  clear_ty();
  if (value) {
    set_has_resource();
    _impl_.ty_.resource_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::BamlTyResource* PROTOBUF_NONNULL BamlTy::_internal_mutable_resource() {
  if (ty_case() != kResource) {
    clear_ty();
    set_has_resource();
    _impl_.ty_.resource_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlTyResource>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::BamlTyResource*>(_impl_.ty_.resource_);
}
inline ::baml_bridge::cffi::v1::BamlTyResource* PROTOBUF_NONNULL BamlTy::mutable_resource()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlTyResource* _msg = _internal_mutable_resource();
  return _msg;
}

inline bool BamlTy::has_prompt_ast() const {
  return ty_case() == kPromptAst;
}
inline bool BamlTy::_internal_has_prompt_ast() const {
  return ty_case() == kPromptAst;
}
inline void BamlTy::set_has_prompt_ast() {
  _impl_._oneof_case_[0] = kPromptAst;
}
inline void BamlTy::clear_prompt_ast() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (ty_case() == kPromptAst) {
    if (GetArena() == nullptr) {
      delete _impl_.ty_.prompt_ast_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.ty_.prompt_ast_ != nullptr) {
        _impl_.ty_.prompt_ast_->Clear();
      }
    }
    clear_has_ty();
  }
}
inline ::baml_bridge::cffi::v1::BamlTyPromptAst* PROTOBUF_NULLABLE BamlTy::release_prompt_ast() {
  if (ty_case() == kPromptAst) {
    clear_has_ty();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTyPromptAst*>(_impl_.ty_.prompt_ast_);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.ty_.prompt_ast_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::BamlTyPromptAst& BamlTy::_internal_prompt_ast() const {
  return ty_case() == kPromptAst ? *reinterpret_cast<::baml_bridge::cffi::v1::BamlTyPromptAst*>(_impl_.ty_.prompt_ast_) : reinterpret_cast<::baml_bridge::cffi::v1::BamlTyPromptAst&>(::baml_bridge::cffi::v1::_BamlTyPromptAst_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlTyPromptAst& BamlTy::prompt_ast() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_prompt_ast();
}
inline ::baml_bridge::cffi::v1::BamlTyPromptAst* PROTOBUF_NULLABLE BamlTy::unsafe_arena_release_prompt_ast() {
  if (ty_case() == kPromptAst) {
    clear_has_ty();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTyPromptAst*>(_impl_.ty_.prompt_ast_);
    _impl_.ty_.prompt_ast_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void BamlTy::unsafe_arena_set_allocated_prompt_ast(
    ::baml_bridge::cffi::v1::BamlTyPromptAst* PROTOBUF_NULLABLE value) {
  clear_ty();
  if (value) {
    set_has_prompt_ast();
    _impl_.ty_.prompt_ast_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::BamlTyPromptAst* PROTOBUF_NONNULL BamlTy::_internal_mutable_prompt_ast() {
  if (ty_case() != kPromptAst) {
    clear_ty();
    set_has_prompt_ast();
    _impl_.ty_.prompt_ast_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlTyPromptAst>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::BamlTyPromptAst*>(_impl_.ty_.prompt_ast_);
}
inline ::baml_bridge::cffi::v1::BamlTyPromptAst* PROTOBUF_NONNULL BamlTy::mutable_prompt_ast()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlTyPromptAst* _msg = _internal_mutable_prompt_ast();
  return _msg;
}

inline bool BamlTy::has_type_var() const {
  return ty_case() == kTypeVar;
}
inline bool BamlTy::_internal_has_type_var() const {
  return ty_case() == kTypeVar;
}
inline void BamlTy::set_has_type_var() {
  _impl_._oneof_case_[0] = kTypeVar;
}
inline void BamlTy::clear_type_var() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (ty_case() == kTypeVar) {
    if (GetArena() == nullptr) {
      delete _impl_.ty_.type_var_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.ty_.type_var_ != nullptr) {
        _impl_.ty_.type_var_->Clear();
      }
    }
    clear_has_ty();
  }
}
inline ::baml_bridge::cffi::v1::BamlTyTypeVar* PROTOBUF_NULLABLE BamlTy::release_type_var() {
  if (ty_case() == kTypeVar) {
    clear_has_ty();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTyTypeVar*>(_impl_.ty_.type_var_);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.ty_.type_var_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::BamlTyTypeVar& BamlTy::_internal_type_var() const {
  return ty_case() == kTypeVar ? *reinterpret_cast<::baml_bridge::cffi::v1::BamlTyTypeVar*>(_impl_.ty_.type_var_) : reinterpret_cast<::baml_bridge::cffi::v1::BamlTyTypeVar&>(::baml_bridge::cffi::v1::_BamlTyTypeVar_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlTyTypeVar& BamlTy::type_var() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_type_var();
}
inline ::baml_bridge::cffi::v1::BamlTyTypeVar* PROTOBUF_NULLABLE BamlTy::unsafe_arena_release_type_var() {
  if (ty_case() == kTypeVar) {
    clear_has_ty();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTyTypeVar*>(_impl_.ty_.type_var_);
    _impl_.ty_.type_var_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void BamlTy::unsafe_arena_set_allocated_type_var(
    ::baml_bridge::cffi::v1::BamlTyTypeVar* PROTOBUF_NULLABLE value) {
  clear_ty();
  if (value) {
    set_has_type_var();
    _impl_.ty_.type_var_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::BamlTyTypeVar* PROTOBUF_NONNULL BamlTy::_internal_mutable_type_var() {
  if (ty_case() != kTypeVar) {
    clear_ty();
    set_has_type_var();
    _impl_.ty_.type_var_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlTyTypeVar>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::BamlTyTypeVar*>(_impl_.ty_.type_var_);
}
inline ::baml_bridge::cffi::v1::BamlTyTypeVar* PROTOBUF_NONNULL BamlTy::mutable_type_var()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlTyTypeVar* _msg = _internal_mutable_type_var();
  return _msg;
}

inline bool BamlTy::has_associated_type_projection() const {
  return ty_case() == kAssociatedTypeProjection;
}
inline bool BamlTy::_internal_has_associated_type_projection() const {
  return ty_case() == kAssociatedTypeProjection;
}
inline void BamlTy::set_has_associated_type_projection() {
  _impl_._oneof_case_[0] = kAssociatedTypeProjection;
}
inline void BamlTy::clear_associated_type_projection() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (ty_case() == kAssociatedTypeProjection) {
    if (GetArena() == nullptr) {
      delete _impl_.ty_.associated_type_projection_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.ty_.associated_type_projection_ != nullptr) {
        _impl_.ty_.associated_type_projection_->Clear();
      }
    }
    clear_has_ty();
  }
}
inline ::baml_bridge::cffi::v1::BamlTyAssociatedTypeProjection* PROTOBUF_NULLABLE BamlTy::release_associated_type_projection() {
  if (ty_case() == kAssociatedTypeProjection) {
    clear_has_ty();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTyAssociatedTypeProjection*>(_impl_.ty_.associated_type_projection_);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.ty_.associated_type_projection_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::BamlTyAssociatedTypeProjection& BamlTy::_internal_associated_type_projection() const {
  return ty_case() == kAssociatedTypeProjection ? *reinterpret_cast<::baml_bridge::cffi::v1::BamlTyAssociatedTypeProjection*>(_impl_.ty_.associated_type_projection_) : reinterpret_cast<::baml_bridge::cffi::v1::BamlTyAssociatedTypeProjection&>(::baml_bridge::cffi::v1::_BamlTyAssociatedTypeProjection_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlTyAssociatedTypeProjection& BamlTy::associated_type_projection() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_associated_type_projection();
}
inline ::baml_bridge::cffi::v1::BamlTyAssociatedTypeProjection* PROTOBUF_NULLABLE BamlTy::unsafe_arena_release_associated_type_projection() {
  if (ty_case() == kAssociatedTypeProjection) {
    clear_has_ty();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTyAssociatedTypeProjection*>(_impl_.ty_.associated_type_projection_);
    _impl_.ty_.associated_type_projection_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void BamlTy::unsafe_arena_set_allocated_associated_type_projection(
    ::baml_bridge::cffi::v1::BamlTyAssociatedTypeProjection* PROTOBUF_NULLABLE value) {
  clear_ty();
  if (value) {
    set_has_associated_type_projection();
    _impl_.ty_.associated_type_projection_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::BamlTyAssociatedTypeProjection* PROTOBUF_NONNULL BamlTy::_internal_mutable_associated_type_projection() {
  if (ty_case() != kAssociatedTypeProjection) {
    clear_ty();
    set_has_associated_type_projection();
    _impl_.ty_.associated_type_projection_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlTyAssociatedTypeProjection>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::BamlTyAssociatedTypeProjection*>(_impl_.ty_.associated_type_projection_);
}
inline ::baml_bridge::cffi::v1::BamlTyAssociatedTypeProjection* PROTOBUF_NONNULL BamlTy::mutable_associated_type_projection()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlTyAssociatedTypeProjection* _msg = _internal_mutable_associated_type_projection();
  return _msg;
}

inline bool BamlTy::has_never() const {
  return ty_case() == kNever;
}
inline bool BamlTy::_internal_has_never() const {
  return ty_case() == kNever;
}
inline void BamlTy::set_has_never() {
  _impl_._oneof_case_[0] = kNever;
}
inline void BamlTy::clear_never() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (ty_case() == kNever) {
    if (GetArena() == nullptr) {
      delete _impl_.ty_.never_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.ty_.never_ != nullptr) {
        _impl_.ty_.never_->Clear();
      }
    }
    clear_has_ty();
  }
}
inline ::baml_bridge::cffi::v1::BamlTyNever* PROTOBUF_NULLABLE BamlTy::release_never() {
  if (ty_case() == kNever) {
    clear_has_ty();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTyNever*>(_impl_.ty_.never_);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.ty_.never_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::BamlTyNever& BamlTy::_internal_never() const {
  return ty_case() == kNever ? *reinterpret_cast<::baml_bridge::cffi::v1::BamlTyNever*>(_impl_.ty_.never_) : reinterpret_cast<::baml_bridge::cffi::v1::BamlTyNever&>(::baml_bridge::cffi::v1::_BamlTyNever_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlTyNever& BamlTy::never() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_never();
}
inline ::baml_bridge::cffi::v1::BamlTyNever* PROTOBUF_NULLABLE BamlTy::unsafe_arena_release_never() {
  if (ty_case() == kNever) {
    clear_has_ty();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTyNever*>(_impl_.ty_.never_);
    _impl_.ty_.never_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void BamlTy::unsafe_arena_set_allocated_never(
    ::baml_bridge::cffi::v1::BamlTyNever* PROTOBUF_NULLABLE value) {
  clear_ty();
  if (value) {
    set_has_never();
    _impl_.ty_.never_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::BamlTyNever* PROTOBUF_NONNULL BamlTy::_internal_mutable_never() {
  if (ty_case() != kNever) {
    clear_ty();
    set_has_never();
    _impl_.ty_.never_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlTyNever>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::BamlTyNever*>(_impl_.ty_.never_);
}
inline ::baml_bridge::cffi::v1::BamlTyNever* PROTOBUF_NONNULL BamlTy::mutable_never()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlTyNever* _msg = _internal_mutable_never();
  return _msg;
}

inline bool BamlTy::has_tuple() const {
  return ty_case() == kTuple;
}
inline bool BamlTy::_internal_has_tuple() const {
  return ty_case() == kTuple;
}
inline void BamlTy::set_has_tuple() {
  _impl_._oneof_case_[0] = kTuple;
}
inline void BamlTy::clear_tuple() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (ty_case() == kTuple) {
    if (GetArena() == nullptr) {
      delete _impl_.ty_.tuple_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.ty_.tuple_ != nullptr) {
        _impl_.ty_.tuple_->Clear();
      }
    }
    clear_has_ty();
  }
}
inline ::baml_bridge::cffi::v1::BamlTyTuple* PROTOBUF_NULLABLE BamlTy::release_tuple() {
  if (ty_case() == kTuple) {
    clear_has_ty();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTyTuple*>(_impl_.ty_.tuple_);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.ty_.tuple_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::BamlTyTuple& BamlTy::_internal_tuple() const {
  return ty_case() == kTuple ? *reinterpret_cast<::baml_bridge::cffi::v1::BamlTyTuple*>(_impl_.ty_.tuple_) : reinterpret_cast<::baml_bridge::cffi::v1::BamlTyTuple&>(::baml_bridge::cffi::v1::_BamlTyTuple_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlTyTuple& BamlTy::tuple() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_tuple();
}
inline ::baml_bridge::cffi::v1::BamlTyTuple* PROTOBUF_NULLABLE BamlTy::unsafe_arena_release_tuple() {
  if (ty_case() == kTuple) {
    clear_has_ty();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTyTuple*>(_impl_.ty_.tuple_);
    _impl_.ty_.tuple_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void BamlTy::unsafe_arena_set_allocated_tuple(
    ::baml_bridge::cffi::v1::BamlTyTuple* PROTOBUF_NULLABLE value) {
  clear_ty();
  if (value) {
    set_has_tuple();
    _impl_.ty_.tuple_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::BamlTyTuple* PROTOBUF_NONNULL BamlTy::_internal_mutable_tuple() {
  if (ty_case() != kTuple) {
    clear_ty();
    set_has_tuple();
    _impl_.ty_.tuple_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlTyTuple>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::BamlTyTuple*>(_impl_.ty_.tuple_);
}
inline ::baml_bridge::cffi::v1::BamlTyTuple* PROTOBUF_NONNULL BamlTy::mutable_tuple()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlTyTuple* _msg = _internal_mutable_tuple();
  return _msg;
}

inline bool BamlTy::has_ty() const {
  return ty_case() != TY_NOT_SET;
}
inline void BamlTy::clear_has_ty() {
  _impl_._oneof_case_[0] = TY_NOT_SET;
}
inline BamlTy::TyCase BamlTy::ty_case() const {
  return BamlTy::TyCase(_impl_._oneof_case_[0]);
}

inline void BamlTyPrimitive::clear_kind() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.kind_ = 0;
  _impl_._has_bits_[0] &= ~0x00000001u;
}
inline ::baml_bridge::cffi::v1::BamlTyPrimitiveKind BamlTyPrimitive::kind() const {
  return _internal_kind();
}
inline void BamlTyPrimitive::set_kind(::baml_bridge::cffi::v1::BamlTyPrimitiveKind value) {
  _internal_set_kind(value);
  _impl_._has_bits_[0] |= 0x00000001u;
}
inline ::baml_bridge::cffi::v1::BamlTyPrimitiveKind BamlTyPrimitive::_internal_kind() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return static_cast<::baml_bridge::cffi::v1::BamlTyPrimitiveKind>(_impl_.kind_);
}
inline void BamlTyPrimitive::_internal_set_kind(::baml_bridge::cffi::v1::BamlTyPrimitiveKind value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.kind_ = value;
}

inline bool BamlTyClass::has_name() const {
  return head_case() == kName;
}
inline void BamlTyClass::set_has_name() {
  _impl_._oneof_case_[0] = kName;
}
inline void BamlTyClass::clear_name() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() == kName) {
    _impl_.head_.name_.Destroy();
    clear_has_head();
  }
}
inline const ::std::string& BamlTyClass::name() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_name();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void BamlTyClass::set_name(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() != kName) {
    clear_head();

    set_has_name();
    _impl_.head_.name_.InitDefault();
  }
  _impl_.head_.name_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlTyClass::mutable_name()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_name();
  return _s;
}
inline const ::std::string& BamlTyClass::_internal_name() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  if (head_case() != kName) {
    return ::google::protobuf::internal::GetEmptyStringAlreadyInited();
  }
  return _impl_.head_.name_.Get();
}
inline void BamlTyClass::_internal_set_name(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() != kName) {
    clear_head();

    set_has_name();
    _impl_.head_.name_.InitDefault();
  }
  _impl_.head_.name_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlTyClass::_internal_mutable_name() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() != kName) {
    clear_head();

    set_has_name();
    _impl_.head_.name_.InitDefault();
  }
  return _impl_.head_.name_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE BamlTyClass::release_name() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() != kName) {
    return nullptr;
  }
  clear_has_head();
  return _impl_.head_.name_.Release();
}
inline void BamlTyClass::set_allocated_name(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (has_head()) {
    clear_head();
  }
  if (value != nullptr) {
    set_has_name();
    _impl_.head_.name_.InitAllocated(value, GetArena());
  }
}

inline bool BamlTyClass::has_live() const {
  return head_case() == kLive;
}
inline void BamlTyClass::set_has_live() {
  _impl_._oneof_case_[0] = kLive;
}
inline void BamlTyClass::clear_live() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() == kLive) {
    _impl_.head_.live_ = ::uint64_t{0u};
    clear_has_head();
  }
}
inline ::uint64_t BamlTyClass::live() const {
  return _internal_live();
}
inline void BamlTyClass::set_live(::uint64_t value) {
  if (head_case() != kLive) {
    clear_head();
    set_has_live();
  }
  _impl_.head_.live_ = value;
}
inline ::uint64_t BamlTyClass::_internal_live() const {
  if (head_case() == kLive) {
    return _impl_.head_.live_;
  }
  return ::uint64_t{0u};
}

inline bool BamlTyClass::has_anonymous_label() const {
  return head_case() == kAnonymousLabel;
}
inline void BamlTyClass::set_has_anonymous_label() {
  _impl_._oneof_case_[0] = kAnonymousLabel;
}
inline void BamlTyClass::clear_anonymous_label() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() == kAnonymousLabel) {
    _impl_.head_.anonymous_label_.Destroy();
    clear_has_head();
  }
}
inline const ::std::string& BamlTyClass::anonymous_label() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_anonymous_label();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void BamlTyClass::set_anonymous_label(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() != kAnonymousLabel) {
    clear_head();

    set_has_anonymous_label();
    _impl_.head_.anonymous_label_.InitDefault();
  }
  _impl_.head_.anonymous_label_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlTyClass::mutable_anonymous_label()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_anonymous_label();
  return _s;
}
inline const ::std::string& BamlTyClass::_internal_anonymous_label() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  if (head_case() != kAnonymousLabel) {
    return ::google::protobuf::internal::GetEmptyStringAlreadyInited();
  }
  return _impl_.head_.anonymous_label_.Get();
}
inline void BamlTyClass::_internal_set_anonymous_label(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() != kAnonymousLabel) {
    clear_head();

    set_has_anonymous_label();
    _impl_.head_.anonymous_label_.InitDefault();
  }
  _impl_.head_.anonymous_label_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlTyClass::_internal_mutable_anonymous_label() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() != kAnonymousLabel) {
    clear_head();

    set_has_anonymous_label();
    _impl_.head_.anonymous_label_.InitDefault();
  }
  return _impl_.head_.anonymous_label_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE BamlTyClass::release_anonymous_label() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() != kAnonymousLabel) {
    return nullptr;
  }
  clear_has_head();
  return _impl_.head_.anonymous_label_.Release();
}
inline void BamlTyClass::set_allocated_anonymous_label(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (has_head()) {
    clear_head();
  }
  if (value != nullptr) {
    set_has_anonymous_label();
    _impl_.head_.anonymous_label_.InitAllocated(value, GetArena());
  }
}

inline int BamlTyClass::_internal_type_args_size() const {
  return _internal_type_args().size();
}
inline int BamlTyClass::type_args_size() const {
  return _internal_type_args_size();
}
inline void BamlTyClass::clear_type_args() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.type_args_.Clear();
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlTyClass::mutable_type_args(int index)
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_mutable_type_args()->Mutable(index);
}
inline ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTy>* PROTOBUF_NONNULL BamlTyClass::mutable_type_args()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  return _internal_mutable_type_args();
}
inline const ::baml_bridge::cffi::v1::BamlTy& BamlTyClass::type_args(int index) const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_type_args().Get(index);
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlTyClass::add_type_args()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::baml_bridge::cffi::v1::BamlTy* _add = _internal_mutable_type_args()->Add();
  return _add;
}
inline const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTy>& BamlTyClass::type_args() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_type_args();
}
inline const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTy>&
BamlTyClass::_internal_type_args() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.type_args_;
}
inline ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTy>* PROTOBUF_NONNULL
BamlTyClass::_internal_mutable_type_args() {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return &_impl_.type_args_;
}

inline bool BamlTyClass::has_head() const {
  return head_case() != HEAD_NOT_SET;
}
inline void BamlTyClass::clear_has_head() {
  _impl_._oneof_case_[0] = HEAD_NOT_SET;
}
inline BamlTyClass::HeadCase BamlTyClass::head_case() const {
  return BamlTyClass::HeadCase(_impl_._oneof_case_[0]);
}

inline bool BamlTyTypeAlias::has_name() const {
  return head_case() == kName;
}
inline void BamlTyTypeAlias::set_has_name() {
  _impl_._oneof_case_[0] = kName;
}
inline void BamlTyTypeAlias::clear_name() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() == kName) {
    _impl_.head_.name_.Destroy();
    clear_has_head();
  }
}
inline const ::std::string& BamlTyTypeAlias::name() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_name();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void BamlTyTypeAlias::set_name(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() != kName) {
    clear_head();

    set_has_name();
    _impl_.head_.name_.InitDefault();
  }
  _impl_.head_.name_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlTyTypeAlias::mutable_name()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_name();
  return _s;
}
inline const ::std::string& BamlTyTypeAlias::_internal_name() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  if (head_case() != kName) {
    return ::google::protobuf::internal::GetEmptyStringAlreadyInited();
  }
  return _impl_.head_.name_.Get();
}
inline void BamlTyTypeAlias::_internal_set_name(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() != kName) {
    clear_head();

    set_has_name();
    _impl_.head_.name_.InitDefault();
  }
  _impl_.head_.name_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlTyTypeAlias::_internal_mutable_name() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() != kName) {
    clear_head();

    set_has_name();
    _impl_.head_.name_.InitDefault();
  }
  return _impl_.head_.name_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE BamlTyTypeAlias::release_name() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() != kName) {
    return nullptr;
  }
  clear_has_head();
  return _impl_.head_.name_.Release();
}
inline void BamlTyTypeAlias::set_allocated_name(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (has_head()) {
    clear_head();
  }
  if (value != nullptr) {
    set_has_name();
    _impl_.head_.name_.InitAllocated(value, GetArena());
  }
}

inline bool BamlTyTypeAlias::has_live() const {
  return head_case() == kLive;
}
inline void BamlTyTypeAlias::set_has_live() {
  _impl_._oneof_case_[0] = kLive;
}
inline void BamlTyTypeAlias::clear_live() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() == kLive) {
    _impl_.head_.live_ = ::uint64_t{0u};
    clear_has_head();
  }
}
inline ::uint64_t BamlTyTypeAlias::live() const {
  return _internal_live();
}
inline void BamlTyTypeAlias::set_live(::uint64_t value) {
  if (head_case() != kLive) {
    clear_head();
    set_has_live();
  }
  _impl_.head_.live_ = value;
}
inline ::uint64_t BamlTyTypeAlias::_internal_live() const {
  if (head_case() == kLive) {
    return _impl_.head_.live_;
  }
  return ::uint64_t{0u};
}

inline bool BamlTyTypeAlias::has_anonymous_label() const {
  return head_case() == kAnonymousLabel;
}
inline void BamlTyTypeAlias::set_has_anonymous_label() {
  _impl_._oneof_case_[0] = kAnonymousLabel;
}
inline void BamlTyTypeAlias::clear_anonymous_label() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() == kAnonymousLabel) {
    _impl_.head_.anonymous_label_.Destroy();
    clear_has_head();
  }
}
inline const ::std::string& BamlTyTypeAlias::anonymous_label() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_anonymous_label();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void BamlTyTypeAlias::set_anonymous_label(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() != kAnonymousLabel) {
    clear_head();

    set_has_anonymous_label();
    _impl_.head_.anonymous_label_.InitDefault();
  }
  _impl_.head_.anonymous_label_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlTyTypeAlias::mutable_anonymous_label()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_anonymous_label();
  return _s;
}
inline const ::std::string& BamlTyTypeAlias::_internal_anonymous_label() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  if (head_case() != kAnonymousLabel) {
    return ::google::protobuf::internal::GetEmptyStringAlreadyInited();
  }
  return _impl_.head_.anonymous_label_.Get();
}
inline void BamlTyTypeAlias::_internal_set_anonymous_label(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() != kAnonymousLabel) {
    clear_head();

    set_has_anonymous_label();
    _impl_.head_.anonymous_label_.InitDefault();
  }
  _impl_.head_.anonymous_label_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlTyTypeAlias::_internal_mutable_anonymous_label() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() != kAnonymousLabel) {
    clear_head();

    set_has_anonymous_label();
    _impl_.head_.anonymous_label_.InitDefault();
  }
  return _impl_.head_.anonymous_label_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE BamlTyTypeAlias::release_anonymous_label() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() != kAnonymousLabel) {
    return nullptr;
  }
  clear_has_head();
  return _impl_.head_.anonymous_label_.Release();
}
inline void BamlTyTypeAlias::set_allocated_anonymous_label(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (has_head()) {
    clear_head();
  }
  if (value != nullptr) {
    set_has_anonymous_label();
    _impl_.head_.anonymous_label_.InitAllocated(value, GetArena());
  }
}

inline int BamlTyTypeAlias::_internal_type_args_size() const {
  return _internal_type_args().size();
}
inline int BamlTyTypeAlias::type_args_size() const {
  return _internal_type_args_size();
}
inline void BamlTyTypeAlias::clear_type_args() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.type_args_.Clear();
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlTyTypeAlias::mutable_type_args(int index)
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_mutable_type_args()->Mutable(index);
}
inline ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTy>* PROTOBUF_NONNULL BamlTyTypeAlias::mutable_type_args()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  return _internal_mutable_type_args();
}
inline const ::baml_bridge::cffi::v1::BamlTy& BamlTyTypeAlias::type_args(int index) const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_type_args().Get(index);
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlTyTypeAlias::add_type_args()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::baml_bridge::cffi::v1::BamlTy* _add = _internal_mutable_type_args()->Add();
  return _add;
}
inline const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTy>& BamlTyTypeAlias::type_args() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_type_args();
}
inline const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTy>&
BamlTyTypeAlias::_internal_type_args() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.type_args_;
}
inline ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTy>* PROTOBUF_NONNULL
BamlTyTypeAlias::_internal_mutable_type_args() {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return &_impl_.type_args_;
}

inline bool BamlTyTypeAlias::has_head() const {
  return head_case() != HEAD_NOT_SET;
}
inline void BamlTyTypeAlias::clear_has_head() {
  _impl_._oneof_case_[0] = HEAD_NOT_SET;
}
inline BamlTyTypeAlias::HeadCase BamlTyTypeAlias::head_case() const {
  return BamlTyTypeAlias::HeadCase(_impl_._oneof_case_[0]);
}

inline bool BamlTyEnum::has_name() const {
  return head_case() == kName;
}
inline void BamlTyEnum::set_has_name() {
  _impl_._oneof_case_[0] = kName;
}
inline void BamlTyEnum::clear_name() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() == kName) {
    _impl_.head_.name_.Destroy();
    clear_has_head();
  }
}
inline const ::std::string& BamlTyEnum::name() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_name();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void BamlTyEnum::set_name(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() != kName) {
    clear_head();

    set_has_name();
    _impl_.head_.name_.InitDefault();
  }
  _impl_.head_.name_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlTyEnum::mutable_name()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_name();
  return _s;
}
inline const ::std::string& BamlTyEnum::_internal_name() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  if (head_case() != kName) {
    return ::google::protobuf::internal::GetEmptyStringAlreadyInited();
  }
  return _impl_.head_.name_.Get();
}
inline void BamlTyEnum::_internal_set_name(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() != kName) {
    clear_head();

    set_has_name();
    _impl_.head_.name_.InitDefault();
  }
  _impl_.head_.name_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlTyEnum::_internal_mutable_name() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() != kName) {
    clear_head();

    set_has_name();
    _impl_.head_.name_.InitDefault();
  }
  return _impl_.head_.name_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE BamlTyEnum::release_name() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() != kName) {
    return nullptr;
  }
  clear_has_head();
  return _impl_.head_.name_.Release();
}
inline void BamlTyEnum::set_allocated_name(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (has_head()) {
    clear_head();
  }
  if (value != nullptr) {
    set_has_name();
    _impl_.head_.name_.InitAllocated(value, GetArena());
  }
}

inline bool BamlTyEnum::has_live() const {
  return head_case() == kLive;
}
inline void BamlTyEnum::set_has_live() {
  _impl_._oneof_case_[0] = kLive;
}
inline void BamlTyEnum::clear_live() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() == kLive) {
    _impl_.head_.live_ = ::uint64_t{0u};
    clear_has_head();
  }
}
inline ::uint64_t BamlTyEnum::live() const {
  return _internal_live();
}
inline void BamlTyEnum::set_live(::uint64_t value) {
  if (head_case() != kLive) {
    clear_head();
    set_has_live();
  }
  _impl_.head_.live_ = value;
}
inline ::uint64_t BamlTyEnum::_internal_live() const {
  if (head_case() == kLive) {
    return _impl_.head_.live_;
  }
  return ::uint64_t{0u};
}

inline bool BamlTyEnum::has_anonymous_label() const {
  return head_case() == kAnonymousLabel;
}
inline void BamlTyEnum::set_has_anonymous_label() {
  _impl_._oneof_case_[0] = kAnonymousLabel;
}
inline void BamlTyEnum::clear_anonymous_label() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() == kAnonymousLabel) {
    _impl_.head_.anonymous_label_.Destroy();
    clear_has_head();
  }
}
inline const ::std::string& BamlTyEnum::anonymous_label() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_anonymous_label();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void BamlTyEnum::set_anonymous_label(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() != kAnonymousLabel) {
    clear_head();

    set_has_anonymous_label();
    _impl_.head_.anonymous_label_.InitDefault();
  }
  _impl_.head_.anonymous_label_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlTyEnum::mutable_anonymous_label()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_anonymous_label();
  return _s;
}
inline const ::std::string& BamlTyEnum::_internal_anonymous_label() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  if (head_case() != kAnonymousLabel) {
    return ::google::protobuf::internal::GetEmptyStringAlreadyInited();
  }
  return _impl_.head_.anonymous_label_.Get();
}
inline void BamlTyEnum::_internal_set_anonymous_label(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() != kAnonymousLabel) {
    clear_head();

    set_has_anonymous_label();
    _impl_.head_.anonymous_label_.InitDefault();
  }
  _impl_.head_.anonymous_label_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlTyEnum::_internal_mutable_anonymous_label() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() != kAnonymousLabel) {
    clear_head();

    set_has_anonymous_label();
    _impl_.head_.anonymous_label_.InitDefault();
  }
  return _impl_.head_.anonymous_label_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE BamlTyEnum::release_anonymous_label() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() != kAnonymousLabel) {
    return nullptr;
  }
  clear_has_head();
  return _impl_.head_.anonymous_label_.Release();
}
inline void BamlTyEnum::set_allocated_anonymous_label(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (has_head()) {
    clear_head();
  }
  if (value != nullptr) {
    set_has_anonymous_label();
    _impl_.head_.anonymous_label_.InitAllocated(value, GetArena());
  }
}

inline bool BamlTyEnum::has_head() const {
  return head_case() != HEAD_NOT_SET;
}
inline void BamlTyEnum::clear_has_head() {
  _impl_._oneof_case_[0] = HEAD_NOT_SET;
}
inline BamlTyEnum::HeadCase BamlTyEnum::head_case() const {
  return BamlTyEnum::HeadCase(_impl_._oneof_case_[0]);
}

inline bool BamlTyList::has_item() const {
  bool value = (_impl_._has_bits_[0] & 0x00000001u) != 0;
  PROTOBUF_ASSUME(!value || _impl_.item_ != nullptr);
  return value;
}
inline void BamlTyList::clear_item() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.item_ != nullptr) _impl_.item_->Clear();
  _impl_._has_bits_[0] &= ~0x00000001u;
}
inline const ::baml_bridge::cffi::v1::BamlTy& BamlTyList::_internal_item() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  const ::baml_bridge::cffi::v1::BamlTy* p = _impl_.item_;
  return p != nullptr ? *p : reinterpret_cast<const ::baml_bridge::cffi::v1::BamlTy&>(::baml_bridge::cffi::v1::_BamlTy_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlTy& BamlTyList::item() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_item();
}
inline void BamlTyList::unsafe_arena_set_allocated_item(
    ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (GetArena() == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.item_);
  }
  _impl_.item_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(value);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000001u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000001u;
  }
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE BamlTyList::release_item() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000001u;
  ::baml_bridge::cffi::v1::BamlTy* released = _impl_.item_;
  _impl_.item_ = nullptr;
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
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE BamlTyList::unsafe_arena_release_item() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000001u;
  ::baml_bridge::cffi::v1::BamlTy* temp = _impl_.item_;
  _impl_.item_ = nullptr;
  return temp;
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlTyList::_internal_mutable_item() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.item_ == nullptr) {
    auto* p = ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlTy>(GetArena());
    _impl_.item_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(p);
  }
  return _impl_.item_;
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlTyList::mutable_item()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  _impl_._has_bits_[0] |= 0x00000001u;
  ::baml_bridge::cffi::v1::BamlTy* _msg = _internal_mutable_item();
  return _msg;
}
inline void BamlTyList::set_allocated_item(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value) {
  ::google::protobuf::Arena* message_arena = GetArena();
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (message_arena == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.item_);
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

  _impl_.item_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(value);
}

inline bool BamlTyMap::has_key() const {
  bool value = (_impl_._has_bits_[0] & 0x00000001u) != 0;
  PROTOBUF_ASSUME(!value || _impl_.key_ != nullptr);
  return value;
}
inline void BamlTyMap::clear_key() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.key_ != nullptr) _impl_.key_->Clear();
  _impl_._has_bits_[0] &= ~0x00000001u;
}
inline const ::baml_bridge::cffi::v1::BamlTy& BamlTyMap::_internal_key() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  const ::baml_bridge::cffi::v1::BamlTy* p = _impl_.key_;
  return p != nullptr ? *p : reinterpret_cast<const ::baml_bridge::cffi::v1::BamlTy&>(::baml_bridge::cffi::v1::_BamlTy_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlTy& BamlTyMap::key() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_key();
}
inline void BamlTyMap::unsafe_arena_set_allocated_key(
    ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (GetArena() == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.key_);
  }
  _impl_.key_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(value);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000001u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000001u;
  }
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE BamlTyMap::release_key() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000001u;
  ::baml_bridge::cffi::v1::BamlTy* released = _impl_.key_;
  _impl_.key_ = nullptr;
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
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE BamlTyMap::unsafe_arena_release_key() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000001u;
  ::baml_bridge::cffi::v1::BamlTy* temp = _impl_.key_;
  _impl_.key_ = nullptr;
  return temp;
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlTyMap::_internal_mutable_key() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.key_ == nullptr) {
    auto* p = ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlTy>(GetArena());
    _impl_.key_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(p);
  }
  return _impl_.key_;
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlTyMap::mutable_key()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  _impl_._has_bits_[0] |= 0x00000001u;
  ::baml_bridge::cffi::v1::BamlTy* _msg = _internal_mutable_key();
  return _msg;
}
inline void BamlTyMap::set_allocated_key(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value) {
  ::google::protobuf::Arena* message_arena = GetArena();
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (message_arena == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.key_);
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

  _impl_.key_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(value);
}

inline bool BamlTyMap::has_value() const {
  bool value = (_impl_._has_bits_[0] & 0x00000002u) != 0;
  PROTOBUF_ASSUME(!value || _impl_.value_ != nullptr);
  return value;
}
inline void BamlTyMap::clear_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.value_ != nullptr) _impl_.value_->Clear();
  _impl_._has_bits_[0] &= ~0x00000002u;
}
inline const ::baml_bridge::cffi::v1::BamlTy& BamlTyMap::_internal_value() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  const ::baml_bridge::cffi::v1::BamlTy* p = _impl_.value_;
  return p != nullptr ? *p : reinterpret_cast<const ::baml_bridge::cffi::v1::BamlTy&>(::baml_bridge::cffi::v1::_BamlTy_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlTy& BamlTyMap::value() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_value();
}
inline void BamlTyMap::unsafe_arena_set_allocated_value(
    ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (GetArena() == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.value_);
  }
  _impl_.value_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(value);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000002u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000002u;
  }
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE BamlTyMap::release_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000002u;
  ::baml_bridge::cffi::v1::BamlTy* released = _impl_.value_;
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
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE BamlTyMap::unsafe_arena_release_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000002u;
  ::baml_bridge::cffi::v1::BamlTy* temp = _impl_.value_;
  _impl_.value_ = nullptr;
  return temp;
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlTyMap::_internal_mutable_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.value_ == nullptr) {
    auto* p = ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlTy>(GetArena());
    _impl_.value_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(p);
  }
  return _impl_.value_;
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlTyMap::mutable_value()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  _impl_._has_bits_[0] |= 0x00000002u;
  ::baml_bridge::cffi::v1::BamlTy* _msg = _internal_mutable_value();
  return _msg;
}
inline void BamlTyMap::set_allocated_value(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value) {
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
    _impl_._has_bits_[0] |= 0x00000002u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000002u;
  }

  _impl_.value_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(value);
}

inline bool BamlTyOptional::has_inner() const {
  bool value = (_impl_._has_bits_[0] & 0x00000001u) != 0;
  PROTOBUF_ASSUME(!value || _impl_.inner_ != nullptr);
  return value;
}
inline void BamlTyOptional::clear_inner() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.inner_ != nullptr) _impl_.inner_->Clear();
  _impl_._has_bits_[0] &= ~0x00000001u;
}
inline const ::baml_bridge::cffi::v1::BamlTy& BamlTyOptional::_internal_inner() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  const ::baml_bridge::cffi::v1::BamlTy* p = _impl_.inner_;
  return p != nullptr ? *p : reinterpret_cast<const ::baml_bridge::cffi::v1::BamlTy&>(::baml_bridge::cffi::v1::_BamlTy_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlTy& BamlTyOptional::inner() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_inner();
}
inline void BamlTyOptional::unsafe_arena_set_allocated_inner(
    ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (GetArena() == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.inner_);
  }
  _impl_.inner_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(value);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000001u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000001u;
  }
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE BamlTyOptional::release_inner() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000001u;
  ::baml_bridge::cffi::v1::BamlTy* released = _impl_.inner_;
  _impl_.inner_ = nullptr;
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
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE BamlTyOptional::unsafe_arena_release_inner() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000001u;
  ::baml_bridge::cffi::v1::BamlTy* temp = _impl_.inner_;
  _impl_.inner_ = nullptr;
  return temp;
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlTyOptional::_internal_mutable_inner() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.inner_ == nullptr) {
    auto* p = ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlTy>(GetArena());
    _impl_.inner_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(p);
  }
  return _impl_.inner_;
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlTyOptional::mutable_inner()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  _impl_._has_bits_[0] |= 0x00000001u;
  ::baml_bridge::cffi::v1::BamlTy* _msg = _internal_mutable_inner();
  return _msg;
}
inline void BamlTyOptional::set_allocated_inner(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value) {
  ::google::protobuf::Arena* message_arena = GetArena();
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (message_arena == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.inner_);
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

  _impl_.inner_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(value);
}

inline int BamlTyUnion::_internal_options_size() const {
  return _internal_options().size();
}
inline int BamlTyUnion::options_size() const {
  return _internal_options_size();
}
inline void BamlTyUnion::clear_options() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.options_.Clear();
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlTyUnion::mutable_options(int index)
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_mutable_options()->Mutable(index);
}
inline ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTy>* PROTOBUF_NONNULL BamlTyUnion::mutable_options()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  return _internal_mutable_options();
}
inline const ::baml_bridge::cffi::v1::BamlTy& BamlTyUnion::options(int index) const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_options().Get(index);
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlTyUnion::add_options()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::baml_bridge::cffi::v1::BamlTy* _add = _internal_mutable_options()->Add();
  return _add;
}
inline const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTy>& BamlTyUnion::options() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_options();
}
inline const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTy>&
BamlTyUnion::_internal_options() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.options_;
}
inline ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTy>* PROTOBUF_NONNULL
BamlTyUnion::_internal_mutable_options() {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return &_impl_.options_;
}

inline int BamlTyTuple::_internal_items_size() const {
  return _internal_items().size();
}
inline int BamlTyTuple::items_size() const {
  return _internal_items_size();
}
inline void BamlTyTuple::clear_items() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.items_.Clear();
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlTyTuple::mutable_items(int index)
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_mutable_items()->Mutable(index);
}
inline ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTy>* PROTOBUF_NONNULL BamlTyTuple::mutable_items()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  return _internal_mutable_items();
}
inline const ::baml_bridge::cffi::v1::BamlTy& BamlTyTuple::items(int index) const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_items().Get(index);
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlTyTuple::add_items()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::baml_bridge::cffi::v1::BamlTy* _add = _internal_mutable_items()->Add();
  return _add;
}
inline const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTy>& BamlTyTuple::items() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_items();
}
inline const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTy>&
BamlTyTuple::_internal_items() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.items_;
}
inline ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTy>* PROTOBUF_NONNULL
BamlTyTuple::_internal_mutable_items() {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return &_impl_.items_;
}

inline bool BamlTyLiteral::has_string_value() const {
  return literal_case() == kStringValue;
}
inline void BamlTyLiteral::set_has_string_value() {
  _impl_._oneof_case_[0] = kStringValue;
}
inline void BamlTyLiteral::clear_string_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (literal_case() == kStringValue) {
    _impl_.literal_.string_value_.Destroy();
    clear_has_literal();
  }
}
inline const ::std::string& BamlTyLiteral::string_value() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_string_value();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void BamlTyLiteral::set_string_value(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (literal_case() != kStringValue) {
    clear_literal();

    set_has_string_value();
    _impl_.literal_.string_value_.InitDefault();
  }
  _impl_.literal_.string_value_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlTyLiteral::mutable_string_value()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_string_value();
  return _s;
}
inline const ::std::string& BamlTyLiteral::_internal_string_value() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  if (literal_case() != kStringValue) {
    return ::google::protobuf::internal::GetEmptyStringAlreadyInited();
  }
  return _impl_.literal_.string_value_.Get();
}
inline void BamlTyLiteral::_internal_set_string_value(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (literal_case() != kStringValue) {
    clear_literal();

    set_has_string_value();
    _impl_.literal_.string_value_.InitDefault();
  }
  _impl_.literal_.string_value_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlTyLiteral::_internal_mutable_string_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (literal_case() != kStringValue) {
    clear_literal();

    set_has_string_value();
    _impl_.literal_.string_value_.InitDefault();
  }
  return _impl_.literal_.string_value_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE BamlTyLiteral::release_string_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (literal_case() != kStringValue) {
    return nullptr;
  }
  clear_has_literal();
  return _impl_.literal_.string_value_.Release();
}
inline void BamlTyLiteral::set_allocated_string_value(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (has_literal()) {
    clear_literal();
  }
  if (value != nullptr) {
    set_has_string_value();
    _impl_.literal_.string_value_.InitAllocated(value, GetArena());
  }
}

inline bool BamlTyLiteral::has_int_value() const {
  return literal_case() == kIntValue;
}
inline void BamlTyLiteral::set_has_int_value() {
  _impl_._oneof_case_[0] = kIntValue;
}
inline void BamlTyLiteral::clear_int_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (literal_case() == kIntValue) {
    _impl_.literal_.int_value_ = ::int64_t{0};
    clear_has_literal();
  }
}
inline ::int64_t BamlTyLiteral::int_value() const {
  return _internal_int_value();
}
inline void BamlTyLiteral::set_int_value(::int64_t value) {
  if (literal_case() != kIntValue) {
    clear_literal();
    set_has_int_value();
  }
  _impl_.literal_.int_value_ = value;
}
inline ::int64_t BamlTyLiteral::_internal_int_value() const {
  if (literal_case() == kIntValue) {
    return _impl_.literal_.int_value_;
  }
  return ::int64_t{0};
}

inline bool BamlTyLiteral::has_bool_value() const {
  return literal_case() == kBoolValue;
}
inline void BamlTyLiteral::set_has_bool_value() {
  _impl_._oneof_case_[0] = kBoolValue;
}
inline void BamlTyLiteral::clear_bool_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (literal_case() == kBoolValue) {
    _impl_.literal_.bool_value_ = false;
    clear_has_literal();
  }
}
inline bool BamlTyLiteral::bool_value() const {
  return _internal_bool_value();
}
inline void BamlTyLiteral::set_bool_value(bool value) {
  if (literal_case() != kBoolValue) {
    clear_literal();
    set_has_bool_value();
  }
  _impl_.literal_.bool_value_ = value;
}
inline bool BamlTyLiteral::_internal_bool_value() const {
  if (literal_case() == kBoolValue) {
    return _impl_.literal_.bool_value_;
  }
  return false;
}

inline bool BamlTyLiteral::has_bigint_value() const {
  return literal_case() == kBigintValue;
}
inline void BamlTyLiteral::set_has_bigint_value() {
  _impl_._oneof_case_[0] = kBigintValue;
}
inline void BamlTyLiteral::clear_bigint_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (literal_case() == kBigintValue) {
    _impl_.literal_.bigint_value_.Destroy();
    clear_has_literal();
  }
}
inline const ::std::string& BamlTyLiteral::bigint_value() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_bigint_value();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void BamlTyLiteral::set_bigint_value(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (literal_case() != kBigintValue) {
    clear_literal();

    set_has_bigint_value();
    _impl_.literal_.bigint_value_.InitDefault();
  }
  _impl_.literal_.bigint_value_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlTyLiteral::mutable_bigint_value()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_bigint_value();
  return _s;
}
inline const ::std::string& BamlTyLiteral::_internal_bigint_value() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  if (literal_case() != kBigintValue) {
    return ::google::protobuf::internal::GetEmptyStringAlreadyInited();
  }
  return _impl_.literal_.bigint_value_.Get();
}
inline void BamlTyLiteral::_internal_set_bigint_value(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (literal_case() != kBigintValue) {
    clear_literal();

    set_has_bigint_value();
    _impl_.literal_.bigint_value_.InitDefault();
  }
  _impl_.literal_.bigint_value_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlTyLiteral::_internal_mutable_bigint_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (literal_case() != kBigintValue) {
    clear_literal();

    set_has_bigint_value();
    _impl_.literal_.bigint_value_.InitDefault();
  }
  return _impl_.literal_.bigint_value_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE BamlTyLiteral::release_bigint_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (literal_case() != kBigintValue) {
    return nullptr;
  }
  clear_has_literal();
  return _impl_.literal_.bigint_value_.Release();
}
inline void BamlTyLiteral::set_allocated_bigint_value(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (has_literal()) {
    clear_literal();
  }
  if (value != nullptr) {
    set_has_bigint_value();
    _impl_.literal_.bigint_value_.InitAllocated(value, GetArena());
  }
}

inline bool BamlTyLiteral::has_float_value() const {
  return literal_case() == kFloatValue;
}
inline void BamlTyLiteral::set_has_float_value() {
  _impl_._oneof_case_[0] = kFloatValue;
}
inline void BamlTyLiteral::clear_float_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (literal_case() == kFloatValue) {
    _impl_.literal_.float_value_.Destroy();
    clear_has_literal();
  }
}
inline const ::std::string& BamlTyLiteral::float_value() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_float_value();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void BamlTyLiteral::set_float_value(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (literal_case() != kFloatValue) {
    clear_literal();

    set_has_float_value();
    _impl_.literal_.float_value_.InitDefault();
  }
  _impl_.literal_.float_value_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlTyLiteral::mutable_float_value()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_float_value();
  return _s;
}
inline const ::std::string& BamlTyLiteral::_internal_float_value() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  if (literal_case() != kFloatValue) {
    return ::google::protobuf::internal::GetEmptyStringAlreadyInited();
  }
  return _impl_.literal_.float_value_.Get();
}
inline void BamlTyLiteral::_internal_set_float_value(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (literal_case() != kFloatValue) {
    clear_literal();

    set_has_float_value();
    _impl_.literal_.float_value_.InitDefault();
  }
  _impl_.literal_.float_value_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlTyLiteral::_internal_mutable_float_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (literal_case() != kFloatValue) {
    clear_literal();

    set_has_float_value();
    _impl_.literal_.float_value_.InitDefault();
  }
  return _impl_.literal_.float_value_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE BamlTyLiteral::release_float_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (literal_case() != kFloatValue) {
    return nullptr;
  }
  clear_has_literal();
  return _impl_.literal_.float_value_.Release();
}
inline void BamlTyLiteral::set_allocated_float_value(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (has_literal()) {
    clear_literal();
  }
  if (value != nullptr) {
    set_has_float_value();
    _impl_.literal_.float_value_.InitAllocated(value, GetArena());
  }
}

inline bool BamlTyLiteral::has_literal() const {
  return literal_case() != LITERAL_NOT_SET;
}
inline void BamlTyLiteral::clear_has_literal() {
  _impl_._oneof_case_[0] = LITERAL_NOT_SET;
}
inline BamlTyLiteral::LiteralCase BamlTyLiteral::literal_case() const {
  return BamlTyLiteral::LiteralCase(_impl_._oneof_case_[0]);
}

inline void BamlTyMedia::clear_kind() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.kind_ = 0;
  _impl_._has_bits_[0] &= ~0x00000001u;
}
inline ::baml_bridge::cffi::v1::BamlTyMediaKind BamlTyMedia::kind() const {
  return _internal_kind();
}
inline void BamlTyMedia::set_kind(::baml_bridge::cffi::v1::BamlTyMediaKind value) {
  _internal_set_kind(value);
  _impl_._has_bits_[0] |= 0x00000001u;
}
inline ::baml_bridge::cffi::v1::BamlTyMediaKind BamlTyMedia::_internal_kind() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return static_cast<::baml_bridge::cffi::v1::BamlTyMediaKind>(_impl_.kind_);
}
inline void BamlTyMedia::_internal_set_kind(::baml_bridge::cffi::v1::BamlTyMediaKind value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.kind_ = value;
}

inline bool BamlTyInterface::has_name() const {
  return head_case() == kName;
}
inline void BamlTyInterface::set_has_name() {
  _impl_._oneof_case_[0] = kName;
}
inline void BamlTyInterface::clear_name() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() == kName) {
    _impl_.head_.name_.Destroy();
    clear_has_head();
  }
}
inline const ::std::string& BamlTyInterface::name() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_name();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void BamlTyInterface::set_name(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() != kName) {
    clear_head();

    set_has_name();
    _impl_.head_.name_.InitDefault();
  }
  _impl_.head_.name_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlTyInterface::mutable_name()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_name();
  return _s;
}
inline const ::std::string& BamlTyInterface::_internal_name() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  if (head_case() != kName) {
    return ::google::protobuf::internal::GetEmptyStringAlreadyInited();
  }
  return _impl_.head_.name_.Get();
}
inline void BamlTyInterface::_internal_set_name(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() != kName) {
    clear_head();

    set_has_name();
    _impl_.head_.name_.InitDefault();
  }
  _impl_.head_.name_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlTyInterface::_internal_mutable_name() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() != kName) {
    clear_head();

    set_has_name();
    _impl_.head_.name_.InitDefault();
  }
  return _impl_.head_.name_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE BamlTyInterface::release_name() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() != kName) {
    return nullptr;
  }
  clear_has_head();
  return _impl_.head_.name_.Release();
}
inline void BamlTyInterface::set_allocated_name(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (has_head()) {
    clear_head();
  }
  if (value != nullptr) {
    set_has_name();
    _impl_.head_.name_.InitAllocated(value, GetArena());
  }
}

inline bool BamlTyInterface::has_live() const {
  return head_case() == kLive;
}
inline void BamlTyInterface::set_has_live() {
  _impl_._oneof_case_[0] = kLive;
}
inline void BamlTyInterface::clear_live() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() == kLive) {
    _impl_.head_.live_ = ::uint64_t{0u};
    clear_has_head();
  }
}
inline ::uint64_t BamlTyInterface::live() const {
  return _internal_live();
}
inline void BamlTyInterface::set_live(::uint64_t value) {
  if (head_case() != kLive) {
    clear_head();
    set_has_live();
  }
  _impl_.head_.live_ = value;
}
inline ::uint64_t BamlTyInterface::_internal_live() const {
  if (head_case() == kLive) {
    return _impl_.head_.live_;
  }
  return ::uint64_t{0u};
}

inline bool BamlTyInterface::has_anonymous_label() const {
  return head_case() == kAnonymousLabel;
}
inline void BamlTyInterface::set_has_anonymous_label() {
  _impl_._oneof_case_[0] = kAnonymousLabel;
}
inline void BamlTyInterface::clear_anonymous_label() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() == kAnonymousLabel) {
    _impl_.head_.anonymous_label_.Destroy();
    clear_has_head();
  }
}
inline const ::std::string& BamlTyInterface::anonymous_label() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_anonymous_label();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void BamlTyInterface::set_anonymous_label(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() != kAnonymousLabel) {
    clear_head();

    set_has_anonymous_label();
    _impl_.head_.anonymous_label_.InitDefault();
  }
  _impl_.head_.anonymous_label_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlTyInterface::mutable_anonymous_label()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_anonymous_label();
  return _s;
}
inline const ::std::string& BamlTyInterface::_internal_anonymous_label() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  if (head_case() != kAnonymousLabel) {
    return ::google::protobuf::internal::GetEmptyStringAlreadyInited();
  }
  return _impl_.head_.anonymous_label_.Get();
}
inline void BamlTyInterface::_internal_set_anonymous_label(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() != kAnonymousLabel) {
    clear_head();

    set_has_anonymous_label();
    _impl_.head_.anonymous_label_.InitDefault();
  }
  _impl_.head_.anonymous_label_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlTyInterface::_internal_mutable_anonymous_label() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() != kAnonymousLabel) {
    clear_head();

    set_has_anonymous_label();
    _impl_.head_.anonymous_label_.InitDefault();
  }
  return _impl_.head_.anonymous_label_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE BamlTyInterface::release_anonymous_label() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() != kAnonymousLabel) {
    return nullptr;
  }
  clear_has_head();
  return _impl_.head_.anonymous_label_.Release();
}
inline void BamlTyInterface::set_allocated_anonymous_label(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (has_head()) {
    clear_head();
  }
  if (value != nullptr) {
    set_has_anonymous_label();
    _impl_.head_.anonymous_label_.InitAllocated(value, GetArena());
  }
}

inline int BamlTyInterface::_internal_type_args_size() const {
  return _internal_type_args().size();
}
inline int BamlTyInterface::type_args_size() const {
  return _internal_type_args_size();
}
inline void BamlTyInterface::clear_type_args() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.type_args_.Clear();
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlTyInterface::mutable_type_args(int index)
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_mutable_type_args()->Mutable(index);
}
inline ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTy>* PROTOBUF_NONNULL BamlTyInterface::mutable_type_args()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  return _internal_mutable_type_args();
}
inline const ::baml_bridge::cffi::v1::BamlTy& BamlTyInterface::type_args(int index) const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_type_args().Get(index);
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlTyInterface::add_type_args()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::baml_bridge::cffi::v1::BamlTy* _add = _internal_mutable_type_args()->Add();
  return _add;
}
inline const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTy>& BamlTyInterface::type_args() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_type_args();
}
inline const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTy>&
BamlTyInterface::_internal_type_args() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.type_args_;
}
inline ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTy>* PROTOBUF_NONNULL
BamlTyInterface::_internal_mutable_type_args() {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return &_impl_.type_args_;
}

inline int BamlTyInterface::_internal_bindings_size() const {
  return _internal_bindings().size();
}
inline int BamlTyInterface::bindings_size() const {
  return _internal_bindings_size();
}
inline void BamlTyInterface::clear_bindings() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.bindings_.Clear();
}
inline ::baml_bridge::cffi::v1::BamlTyAssociatedBinding* PROTOBUF_NONNULL BamlTyInterface::mutable_bindings(int index)
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_mutable_bindings()->Mutable(index);
}
inline ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTyAssociatedBinding>* PROTOBUF_NONNULL BamlTyInterface::mutable_bindings()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  return _internal_mutable_bindings();
}
inline const ::baml_bridge::cffi::v1::BamlTyAssociatedBinding& BamlTyInterface::bindings(int index) const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_bindings().Get(index);
}
inline ::baml_bridge::cffi::v1::BamlTyAssociatedBinding* PROTOBUF_NONNULL BamlTyInterface::add_bindings()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::baml_bridge::cffi::v1::BamlTyAssociatedBinding* _add = _internal_mutable_bindings()->Add();
  return _add;
}
inline const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTyAssociatedBinding>& BamlTyInterface::bindings() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_bindings();
}
inline const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTyAssociatedBinding>&
BamlTyInterface::_internal_bindings() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.bindings_;
}
inline ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTyAssociatedBinding>* PROTOBUF_NONNULL
BamlTyInterface::_internal_mutable_bindings() {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return &_impl_.bindings_;
}

inline bool BamlTyInterface::has_head() const {
  return head_case() != HEAD_NOT_SET;
}
inline void BamlTyInterface::clear_has_head() {
  _impl_._oneof_case_[0] = HEAD_NOT_SET;
}
inline BamlTyInterface::HeadCase BamlTyInterface::head_case() const {
  return BamlTyInterface::HeadCase(_impl_._oneof_case_[0]);
}

inline void BamlTyAssociatedBinding::clear_name() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.name_.ClearToEmpty();
  _impl_._has_bits_[0] &= ~0x00000001u;
}
inline const ::std::string& BamlTyAssociatedBinding::name() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_name();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void BamlTyAssociatedBinding::set_name(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  _impl_.name_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlTyAssociatedBinding::mutable_name()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_name();
  return _s;
}
inline const ::std::string& BamlTyAssociatedBinding::_internal_name() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.name_.Get();
}
inline void BamlTyAssociatedBinding::_internal_set_name(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  _impl_.name_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlTyAssociatedBinding::_internal_mutable_name() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  return _impl_.name_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE BamlTyAssociatedBinding::release_name() {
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
inline void BamlTyAssociatedBinding::set_allocated_name(::std::string* PROTOBUF_NULLABLE value) {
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

inline bool BamlTyAssociatedBinding::has_ty() const {
  bool value = (_impl_._has_bits_[0] & 0x00000002u) != 0;
  PROTOBUF_ASSUME(!value || _impl_.ty_ != nullptr);
  return value;
}
inline void BamlTyAssociatedBinding::clear_ty() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.ty_ != nullptr) _impl_.ty_->Clear();
  _impl_._has_bits_[0] &= ~0x00000002u;
}
inline const ::baml_bridge::cffi::v1::BamlTy& BamlTyAssociatedBinding::_internal_ty() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  const ::baml_bridge::cffi::v1::BamlTy* p = _impl_.ty_;
  return p != nullptr ? *p : reinterpret_cast<const ::baml_bridge::cffi::v1::BamlTy&>(::baml_bridge::cffi::v1::_BamlTy_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlTy& BamlTyAssociatedBinding::ty() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_ty();
}
inline void BamlTyAssociatedBinding::unsafe_arena_set_allocated_ty(
    ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (GetArena() == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.ty_);
  }
  _impl_.ty_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(value);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000002u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000002u;
  }
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE BamlTyAssociatedBinding::release_ty() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000002u;
  ::baml_bridge::cffi::v1::BamlTy* released = _impl_.ty_;
  _impl_.ty_ = nullptr;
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
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE BamlTyAssociatedBinding::unsafe_arena_release_ty() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000002u;
  ::baml_bridge::cffi::v1::BamlTy* temp = _impl_.ty_;
  _impl_.ty_ = nullptr;
  return temp;
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlTyAssociatedBinding::_internal_mutable_ty() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.ty_ == nullptr) {
    auto* p = ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlTy>(GetArena());
    _impl_.ty_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(p);
  }
  return _impl_.ty_;
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlTyAssociatedBinding::mutable_ty()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  _impl_._has_bits_[0] |= 0x00000002u;
  ::baml_bridge::cffi::v1::BamlTy* _msg = _internal_mutable_ty();
  return _msg;
}
inline void BamlTyAssociatedBinding::set_allocated_ty(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value) {
  ::google::protobuf::Arena* message_arena = GetArena();
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (message_arena == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.ty_);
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

  _impl_.ty_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(value);
}

inline bool BamlTyEnumVariant::has_name() const {
  return head_case() == kName;
}
inline void BamlTyEnumVariant::set_has_name() {
  _impl_._oneof_case_[0] = kName;
}
inline void BamlTyEnumVariant::clear_name() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() == kName) {
    _impl_.head_.name_.Destroy();
    clear_has_head();
  }
}
inline const ::std::string& BamlTyEnumVariant::name() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_name();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void BamlTyEnumVariant::set_name(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() != kName) {
    clear_head();

    set_has_name();
    _impl_.head_.name_.InitDefault();
  }
  _impl_.head_.name_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlTyEnumVariant::mutable_name()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_name();
  return _s;
}
inline const ::std::string& BamlTyEnumVariant::_internal_name() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  if (head_case() != kName) {
    return ::google::protobuf::internal::GetEmptyStringAlreadyInited();
  }
  return _impl_.head_.name_.Get();
}
inline void BamlTyEnumVariant::_internal_set_name(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() != kName) {
    clear_head();

    set_has_name();
    _impl_.head_.name_.InitDefault();
  }
  _impl_.head_.name_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlTyEnumVariant::_internal_mutable_name() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() != kName) {
    clear_head();

    set_has_name();
    _impl_.head_.name_.InitDefault();
  }
  return _impl_.head_.name_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE BamlTyEnumVariant::release_name() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() != kName) {
    return nullptr;
  }
  clear_has_head();
  return _impl_.head_.name_.Release();
}
inline void BamlTyEnumVariant::set_allocated_name(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (has_head()) {
    clear_head();
  }
  if (value != nullptr) {
    set_has_name();
    _impl_.head_.name_.InitAllocated(value, GetArena());
  }
}

inline bool BamlTyEnumVariant::has_live() const {
  return head_case() == kLive;
}
inline void BamlTyEnumVariant::set_has_live() {
  _impl_._oneof_case_[0] = kLive;
}
inline void BamlTyEnumVariant::clear_live() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() == kLive) {
    _impl_.head_.live_ = ::uint64_t{0u};
    clear_has_head();
  }
}
inline ::uint64_t BamlTyEnumVariant::live() const {
  return _internal_live();
}
inline void BamlTyEnumVariant::set_live(::uint64_t value) {
  if (head_case() != kLive) {
    clear_head();
    set_has_live();
  }
  _impl_.head_.live_ = value;
}
inline ::uint64_t BamlTyEnumVariant::_internal_live() const {
  if (head_case() == kLive) {
    return _impl_.head_.live_;
  }
  return ::uint64_t{0u};
}

inline bool BamlTyEnumVariant::has_anonymous_label() const {
  return head_case() == kAnonymousLabel;
}
inline void BamlTyEnumVariant::set_has_anonymous_label() {
  _impl_._oneof_case_[0] = kAnonymousLabel;
}
inline void BamlTyEnumVariant::clear_anonymous_label() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() == kAnonymousLabel) {
    _impl_.head_.anonymous_label_.Destroy();
    clear_has_head();
  }
}
inline const ::std::string& BamlTyEnumVariant::anonymous_label() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_anonymous_label();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void BamlTyEnumVariant::set_anonymous_label(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() != kAnonymousLabel) {
    clear_head();

    set_has_anonymous_label();
    _impl_.head_.anonymous_label_.InitDefault();
  }
  _impl_.head_.anonymous_label_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlTyEnumVariant::mutable_anonymous_label()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_anonymous_label();
  return _s;
}
inline const ::std::string& BamlTyEnumVariant::_internal_anonymous_label() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  if (head_case() != kAnonymousLabel) {
    return ::google::protobuf::internal::GetEmptyStringAlreadyInited();
  }
  return _impl_.head_.anonymous_label_.Get();
}
inline void BamlTyEnumVariant::_internal_set_anonymous_label(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() != kAnonymousLabel) {
    clear_head();

    set_has_anonymous_label();
    _impl_.head_.anonymous_label_.InitDefault();
  }
  _impl_.head_.anonymous_label_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlTyEnumVariant::_internal_mutable_anonymous_label() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() != kAnonymousLabel) {
    clear_head();

    set_has_anonymous_label();
    _impl_.head_.anonymous_label_.InitDefault();
  }
  return _impl_.head_.anonymous_label_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE BamlTyEnumVariant::release_anonymous_label() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (head_case() != kAnonymousLabel) {
    return nullptr;
  }
  clear_has_head();
  return _impl_.head_.anonymous_label_.Release();
}
inline void BamlTyEnumVariant::set_allocated_anonymous_label(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (has_head()) {
    clear_head();
  }
  if (value != nullptr) {
    set_has_anonymous_label();
    _impl_.head_.anonymous_label_.InitAllocated(value, GetArena());
  }
}

inline void BamlTyEnumVariant::clear_variant() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.variant_.ClearToEmpty();
  _impl_._has_bits_[0] &= ~0x00000001u;
}
inline const ::std::string& BamlTyEnumVariant::variant() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_variant();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void BamlTyEnumVariant::set_variant(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  _impl_.variant_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlTyEnumVariant::mutable_variant()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_variant();
  return _s;
}
inline const ::std::string& BamlTyEnumVariant::_internal_variant() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.variant_.Get();
}
inline void BamlTyEnumVariant::_internal_set_variant(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  _impl_.variant_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlTyEnumVariant::_internal_mutable_variant() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  return _impl_.variant_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE BamlTyEnumVariant::release_variant() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if ((_impl_._has_bits_[0] & 0x00000001u) == 0) {
    return nullptr;
  }
  _impl_._has_bits_[0] &= ~0x00000001u;
  auto* released = _impl_.variant_.Release();
  if (::google::protobuf::internal::DebugHardenForceCopyDefaultString()) {
    _impl_.variant_.Set("", GetArena());
  }
  return released;
}
inline void BamlTyEnumVariant::set_allocated_variant(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000001u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000001u;
  }
  _impl_.variant_.SetAllocated(value, GetArena());
  if (::google::protobuf::internal::DebugHardenForceCopyDefaultString() && _impl_.variant_.IsDefault()) {
    _impl_.variant_.Set("", GetArena());
  }
}

inline bool BamlTyEnumVariant::has_head() const {
  return head_case() != HEAD_NOT_SET;
}
inline void BamlTyEnumVariant::clear_has_head() {
  _impl_._oneof_case_[0] = HEAD_NOT_SET;
}
inline BamlTyEnumVariant::HeadCase BamlTyEnumVariant::head_case() const {
  return BamlTyEnumVariant::HeadCase(_impl_._oneof_case_[0]);
}

inline bool BamlTyFunctionParam::has_name() const {
  bool value = (_impl_._has_bits_[0] & 0x00000001u) != 0;
  return value;
}
inline void BamlTyFunctionParam::clear_name() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.name_.ClearToEmpty();
  _impl_._has_bits_[0] &= ~0x00000001u;
}
inline const ::std::string& BamlTyFunctionParam::name() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_name();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void BamlTyFunctionParam::set_name(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  _impl_.name_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlTyFunctionParam::mutable_name()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_name();
  return _s;
}
inline const ::std::string& BamlTyFunctionParam::_internal_name() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.name_.Get();
}
inline void BamlTyFunctionParam::_internal_set_name(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  _impl_.name_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlTyFunctionParam::_internal_mutable_name() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  return _impl_.name_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE BamlTyFunctionParam::release_name() {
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
inline void BamlTyFunctionParam::set_allocated_name(::std::string* PROTOBUF_NULLABLE value) {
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

inline bool BamlTyFunctionParam::has_ty() const {
  bool value = (_impl_._has_bits_[0] & 0x00000002u) != 0;
  PROTOBUF_ASSUME(!value || _impl_.ty_ != nullptr);
  return value;
}
inline void BamlTyFunctionParam::clear_ty() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.ty_ != nullptr) _impl_.ty_->Clear();
  _impl_._has_bits_[0] &= ~0x00000002u;
}
inline const ::baml_bridge::cffi::v1::BamlTy& BamlTyFunctionParam::_internal_ty() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  const ::baml_bridge::cffi::v1::BamlTy* p = _impl_.ty_;
  return p != nullptr ? *p : reinterpret_cast<const ::baml_bridge::cffi::v1::BamlTy&>(::baml_bridge::cffi::v1::_BamlTy_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlTy& BamlTyFunctionParam::ty() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_ty();
}
inline void BamlTyFunctionParam::unsafe_arena_set_allocated_ty(
    ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (GetArena() == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.ty_);
  }
  _impl_.ty_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(value);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000002u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000002u;
  }
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE BamlTyFunctionParam::release_ty() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000002u;
  ::baml_bridge::cffi::v1::BamlTy* released = _impl_.ty_;
  _impl_.ty_ = nullptr;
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
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE BamlTyFunctionParam::unsafe_arena_release_ty() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000002u;
  ::baml_bridge::cffi::v1::BamlTy* temp = _impl_.ty_;
  _impl_.ty_ = nullptr;
  return temp;
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlTyFunctionParam::_internal_mutable_ty() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.ty_ == nullptr) {
    auto* p = ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlTy>(GetArena());
    _impl_.ty_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(p);
  }
  return _impl_.ty_;
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlTyFunctionParam::mutable_ty()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  _impl_._has_bits_[0] |= 0x00000002u;
  ::baml_bridge::cffi::v1::BamlTy* _msg = _internal_mutable_ty();
  return _msg;
}
inline void BamlTyFunctionParam::set_allocated_ty(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value) {
  ::google::protobuf::Arena* message_arena = GetArena();
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (message_arena == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.ty_);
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

  _impl_.ty_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(value);
}

inline void BamlTyFunctionParam::clear_mode() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.mode_ = 0;
  _impl_._has_bits_[0] &= ~0x00000004u;
}
inline ::baml_bridge::cffi::v1::BamlTyFunctionParamMode BamlTyFunctionParam::mode() const {
  return _internal_mode();
}
inline void BamlTyFunctionParam::set_mode(::baml_bridge::cffi::v1::BamlTyFunctionParamMode value) {
  _internal_set_mode(value);
  _impl_._has_bits_[0] |= 0x00000004u;
}
inline ::baml_bridge::cffi::v1::BamlTyFunctionParamMode BamlTyFunctionParam::_internal_mode() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return static_cast<::baml_bridge::cffi::v1::BamlTyFunctionParamMode>(_impl_.mode_);
}
inline void BamlTyFunctionParam::_internal_set_mode(::baml_bridge::cffi::v1::BamlTyFunctionParamMode value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.mode_ = value;
}

inline int BamlTyFunction::_internal_generic_params_size() const {
  return _internal_generic_params().size();
}
inline int BamlTyFunction::generic_params_size() const {
  return _internal_generic_params_size();
}
inline void BamlTyFunction::clear_generic_params() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.generic_params_.Clear();
}
inline ::std::string* PROTOBUF_NONNULL BamlTyFunction::add_generic_params()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::std::string* _s = _internal_mutable_generic_params()->Add();
  return _s;
}
inline const ::std::string& BamlTyFunction::generic_params(int index) const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_generic_params().Get(index);
}
inline ::std::string* PROTOBUF_NONNULL BamlTyFunction::mutable_generic_params(int index)
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_mutable_generic_params()->Mutable(index);
}
template <typename Arg_, typename... Args_>
inline void BamlTyFunction::set_generic_params(int index, Arg_&& value, Args_... args) {
  ::google::protobuf::internal::AssignToString(*_internal_mutable_generic_params()->Mutable(index), ::std::forward<Arg_>(value),
                        args... );
}
template <typename Arg_, typename... Args_>
inline void BamlTyFunction::add_generic_params(Arg_&& value, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::google::protobuf::internal::AddToRepeatedPtrField(*_internal_mutable_generic_params(),
                               ::std::forward<Arg_>(value),
                               args... );
}
inline const ::google::protobuf::RepeatedPtrField<::std::string>& BamlTyFunction::generic_params()
    const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_generic_params();
}
inline ::google::protobuf::RepeatedPtrField<::std::string>* PROTOBUF_NONNULL
BamlTyFunction::mutable_generic_params() ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  return _internal_mutable_generic_params();
}
inline const ::google::protobuf::RepeatedPtrField<::std::string>&
BamlTyFunction::_internal_generic_params() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.generic_params_;
}
inline ::google::protobuf::RepeatedPtrField<::std::string>* PROTOBUF_NONNULL
BamlTyFunction::_internal_mutable_generic_params() {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return &_impl_.generic_params_;
}

inline int BamlTyFunction::_internal_params_size() const {
  return _internal_params().size();
}
inline int BamlTyFunction::params_size() const {
  return _internal_params_size();
}
inline void BamlTyFunction::clear_params() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.params_.Clear();
}
inline ::baml_bridge::cffi::v1::BamlTyFunctionParam* PROTOBUF_NONNULL BamlTyFunction::mutable_params(int index)
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_mutable_params()->Mutable(index);
}
inline ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTyFunctionParam>* PROTOBUF_NONNULL BamlTyFunction::mutable_params()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  return _internal_mutable_params();
}
inline const ::baml_bridge::cffi::v1::BamlTyFunctionParam& BamlTyFunction::params(int index) const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_params().Get(index);
}
inline ::baml_bridge::cffi::v1::BamlTyFunctionParam* PROTOBUF_NONNULL BamlTyFunction::add_params()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::baml_bridge::cffi::v1::BamlTyFunctionParam* _add = _internal_mutable_params()->Add();
  return _add;
}
inline const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTyFunctionParam>& BamlTyFunction::params() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_params();
}
inline const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTyFunctionParam>&
BamlTyFunction::_internal_params() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.params_;
}
inline ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTyFunctionParam>* PROTOBUF_NONNULL
BamlTyFunction::_internal_mutable_params() {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return &_impl_.params_;
}

inline bool BamlTyFunction::has_ret() const {
  bool value = (_impl_._has_bits_[0] & 0x00000001u) != 0;
  PROTOBUF_ASSUME(!value || _impl_.ret_ != nullptr);
  return value;
}
inline void BamlTyFunction::clear_ret() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.ret_ != nullptr) _impl_.ret_->Clear();
  _impl_._has_bits_[0] &= ~0x00000001u;
}
inline const ::baml_bridge::cffi::v1::BamlTy& BamlTyFunction::_internal_ret() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  const ::baml_bridge::cffi::v1::BamlTy* p = _impl_.ret_;
  return p != nullptr ? *p : reinterpret_cast<const ::baml_bridge::cffi::v1::BamlTy&>(::baml_bridge::cffi::v1::_BamlTy_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlTy& BamlTyFunction::ret() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_ret();
}
inline void BamlTyFunction::unsafe_arena_set_allocated_ret(
    ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (GetArena() == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.ret_);
  }
  _impl_.ret_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(value);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000001u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000001u;
  }
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE BamlTyFunction::release_ret() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000001u;
  ::baml_bridge::cffi::v1::BamlTy* released = _impl_.ret_;
  _impl_.ret_ = nullptr;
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
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE BamlTyFunction::unsafe_arena_release_ret() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000001u;
  ::baml_bridge::cffi::v1::BamlTy* temp = _impl_.ret_;
  _impl_.ret_ = nullptr;
  return temp;
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlTyFunction::_internal_mutable_ret() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.ret_ == nullptr) {
    auto* p = ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlTy>(GetArena());
    _impl_.ret_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(p);
  }
  return _impl_.ret_;
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlTyFunction::mutable_ret()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  _impl_._has_bits_[0] |= 0x00000001u;
  ::baml_bridge::cffi::v1::BamlTy* _msg = _internal_mutable_ret();
  return _msg;
}
inline void BamlTyFunction::set_allocated_ret(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value) {
  ::google::protobuf::Arena* message_arena = GetArena();
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (message_arena == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.ret_);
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

  _impl_.ret_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(value);
}

inline bool BamlTyFunction::has_throws() const {
  bool value = (_impl_._has_bits_[0] & 0x00000002u) != 0;
  PROTOBUF_ASSUME(!value || _impl_.throws_ != nullptr);
  return value;
}
inline void BamlTyFunction::clear_throws() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.throws_ != nullptr) _impl_.throws_->Clear();
  _impl_._has_bits_[0] &= ~0x00000002u;
}
inline const ::baml_bridge::cffi::v1::BamlTy& BamlTyFunction::_internal_throws() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  const ::baml_bridge::cffi::v1::BamlTy* p = _impl_.throws_;
  return p != nullptr ? *p : reinterpret_cast<const ::baml_bridge::cffi::v1::BamlTy&>(::baml_bridge::cffi::v1::_BamlTy_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlTy& BamlTyFunction::throws() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_throws();
}
inline void BamlTyFunction::unsafe_arena_set_allocated_throws(
    ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (GetArena() == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.throws_);
  }
  _impl_.throws_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(value);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000002u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000002u;
  }
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE BamlTyFunction::release_throws() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000002u;
  ::baml_bridge::cffi::v1::BamlTy* released = _impl_.throws_;
  _impl_.throws_ = nullptr;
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
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE BamlTyFunction::unsafe_arena_release_throws() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000002u;
  ::baml_bridge::cffi::v1::BamlTy* temp = _impl_.throws_;
  _impl_.throws_ = nullptr;
  return temp;
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlTyFunction::_internal_mutable_throws() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.throws_ == nullptr) {
    auto* p = ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlTy>(GetArena());
    _impl_.throws_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(p);
  }
  return _impl_.throws_;
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlTyFunction::mutable_throws()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  _impl_._has_bits_[0] |= 0x00000002u;
  ::baml_bridge::cffi::v1::BamlTy* _msg = _internal_mutable_throws();
  return _msg;
}
inline void BamlTyFunction::set_allocated_throws(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value) {
  ::google::protobuf::Arena* message_arena = GetArena();
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (message_arena == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.throws_);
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

  _impl_.throws_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(value);
}

inline bool BamlTyFuture::has_value() const {
  bool value = (_impl_._has_bits_[0] & 0x00000001u) != 0;
  PROTOBUF_ASSUME(!value || _impl_.value_ != nullptr);
  return value;
}
inline void BamlTyFuture::clear_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.value_ != nullptr) _impl_.value_->Clear();
  _impl_._has_bits_[0] &= ~0x00000001u;
}
inline const ::baml_bridge::cffi::v1::BamlTy& BamlTyFuture::_internal_value() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  const ::baml_bridge::cffi::v1::BamlTy* p = _impl_.value_;
  return p != nullptr ? *p : reinterpret_cast<const ::baml_bridge::cffi::v1::BamlTy&>(::baml_bridge::cffi::v1::_BamlTy_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlTy& BamlTyFuture::value() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_value();
}
inline void BamlTyFuture::unsafe_arena_set_allocated_value(
    ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (GetArena() == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.value_);
  }
  _impl_.value_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(value);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000001u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000001u;
  }
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE BamlTyFuture::release_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000001u;
  ::baml_bridge::cffi::v1::BamlTy* released = _impl_.value_;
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
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE BamlTyFuture::unsafe_arena_release_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000001u;
  ::baml_bridge::cffi::v1::BamlTy* temp = _impl_.value_;
  _impl_.value_ = nullptr;
  return temp;
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlTyFuture::_internal_mutable_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.value_ == nullptr) {
    auto* p = ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlTy>(GetArena());
    _impl_.value_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(p);
  }
  return _impl_.value_;
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlTyFuture::mutable_value()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  _impl_._has_bits_[0] |= 0x00000001u;
  ::baml_bridge::cffi::v1::BamlTy* _msg = _internal_mutable_value();
  return _msg;
}
inline void BamlTyFuture::set_allocated_value(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value) {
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

  _impl_.value_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(value);
}

inline bool BamlTyFuture::has_error() const {
  bool value = (_impl_._has_bits_[0] & 0x00000002u) != 0;
  PROTOBUF_ASSUME(!value || _impl_.error_ != nullptr);
  return value;
}
inline void BamlTyFuture::clear_error() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.error_ != nullptr) _impl_.error_->Clear();
  _impl_._has_bits_[0] &= ~0x00000002u;
}
inline const ::baml_bridge::cffi::v1::BamlTy& BamlTyFuture::_internal_error() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  const ::baml_bridge::cffi::v1::BamlTy* p = _impl_.error_;
  return p != nullptr ? *p : reinterpret_cast<const ::baml_bridge::cffi::v1::BamlTy&>(::baml_bridge::cffi::v1::_BamlTy_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlTy& BamlTyFuture::error() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_error();
}
inline void BamlTyFuture::unsafe_arena_set_allocated_error(
    ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (GetArena() == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.error_);
  }
  _impl_.error_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(value);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000002u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000002u;
  }
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE BamlTyFuture::release_error() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000002u;
  ::baml_bridge::cffi::v1::BamlTy* released = _impl_.error_;
  _impl_.error_ = nullptr;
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
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE BamlTyFuture::unsafe_arena_release_error() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000002u;
  ::baml_bridge::cffi::v1::BamlTy* temp = _impl_.error_;
  _impl_.error_ = nullptr;
  return temp;
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlTyFuture::_internal_mutable_error() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.error_ == nullptr) {
    auto* p = ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlTy>(GetArena());
    _impl_.error_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(p);
  }
  return _impl_.error_;
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlTyFuture::mutable_error()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  _impl_._has_bits_[0] |= 0x00000002u;
  ::baml_bridge::cffi::v1::BamlTy* _msg = _internal_mutable_error();
  return _msg;
}
inline void BamlTyFuture::set_allocated_error(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value) {
  ::google::protobuf::Arena* message_arena = GetArena();
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (message_arena == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.error_);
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

  _impl_.error_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(value);
}

inline void BamlTyTypeVar::clear_name() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.name_.ClearToEmpty();
  _impl_._has_bits_[0] &= ~0x00000001u;
}
inline const ::std::string& BamlTyTypeVar::name() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_name();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void BamlTyTypeVar::set_name(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  _impl_.name_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlTyTypeVar::mutable_name()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_name();
  return _s;
}
inline const ::std::string& BamlTyTypeVar::_internal_name() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.name_.Get();
}
inline void BamlTyTypeVar::_internal_set_name(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  _impl_.name_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlTyTypeVar::_internal_mutable_name() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  return _impl_.name_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE BamlTyTypeVar::release_name() {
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
inline void BamlTyTypeVar::set_allocated_name(::std::string* PROTOBUF_NULLABLE value) {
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

inline void BamlTyTypeVar::clear_index() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.index_ = 0u;
  _impl_._has_bits_[0] &= ~0x00000002u;
}
inline ::uint32_t BamlTyTypeVar::index() const {
  return _internal_index();
}
inline void BamlTyTypeVar::set_index(::uint32_t value) {
  _internal_set_index(value);
  _impl_._has_bits_[0] |= 0x00000002u;
}
inline ::uint32_t BamlTyTypeVar::_internal_index() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.index_;
}
inline void BamlTyTypeVar::_internal_set_index(::uint32_t value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.index_ = value;
}

inline bool BamlTyAssociatedTypeProjection::has_base() const {
  bool value = (_impl_._has_bits_[0] & 0x00000002u) != 0;
  PROTOBUF_ASSUME(!value || _impl_.base_ != nullptr);
  return value;
}
inline void BamlTyAssociatedTypeProjection::clear_base() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.base_ != nullptr) _impl_.base_->Clear();
  _impl_._has_bits_[0] &= ~0x00000002u;
}
inline const ::baml_bridge::cffi::v1::BamlTy& BamlTyAssociatedTypeProjection::_internal_base() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  const ::baml_bridge::cffi::v1::BamlTy* p = _impl_.base_;
  return p != nullptr ? *p : reinterpret_cast<const ::baml_bridge::cffi::v1::BamlTy&>(::baml_bridge::cffi::v1::_BamlTy_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlTy& BamlTyAssociatedTypeProjection::base() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_base();
}
inline void BamlTyAssociatedTypeProjection::unsafe_arena_set_allocated_base(
    ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (GetArena() == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.base_);
  }
  _impl_.base_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(value);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000002u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000002u;
  }
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE BamlTyAssociatedTypeProjection::release_base() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000002u;
  ::baml_bridge::cffi::v1::BamlTy* released = _impl_.base_;
  _impl_.base_ = nullptr;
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
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE BamlTyAssociatedTypeProjection::unsafe_arena_release_base() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000002u;
  ::baml_bridge::cffi::v1::BamlTy* temp = _impl_.base_;
  _impl_.base_ = nullptr;
  return temp;
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlTyAssociatedTypeProjection::_internal_mutable_base() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.base_ == nullptr) {
    auto* p = ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlTy>(GetArena());
    _impl_.base_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(p);
  }
  return _impl_.base_;
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlTyAssociatedTypeProjection::mutable_base()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  _impl_._has_bits_[0] |= 0x00000002u;
  ::baml_bridge::cffi::v1::BamlTy* _msg = _internal_mutable_base();
  return _msg;
}
inline void BamlTyAssociatedTypeProjection::set_allocated_base(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value) {
  ::google::protobuf::Arena* message_arena = GetArena();
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (message_arena == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.base_);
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

  _impl_.base_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(value);
}

inline bool BamlTyAssociatedTypeProjection::has_interface() const {
  bool value = (_impl_._has_bits_[0] & 0x00000004u) != 0;
  PROTOBUF_ASSUME(!value || _impl_.interface_ != nullptr);
  return value;
}
inline void BamlTyAssociatedTypeProjection::clear_interface() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.interface_ != nullptr) _impl_.interface_->Clear();
  _impl_._has_bits_[0] &= ~0x00000004u;
}
inline const ::baml_bridge::cffi::v1::BamlTy& BamlTyAssociatedTypeProjection::_internal_interface() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  const ::baml_bridge::cffi::v1::BamlTy* p = _impl_.interface_;
  return p != nullptr ? *p : reinterpret_cast<const ::baml_bridge::cffi::v1::BamlTy&>(::baml_bridge::cffi::v1::_BamlTy_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlTy& BamlTyAssociatedTypeProjection::interface() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_interface();
}
inline void BamlTyAssociatedTypeProjection::unsafe_arena_set_allocated_interface(
    ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (GetArena() == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.interface_);
  }
  _impl_.interface_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(value);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000004u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000004u;
  }
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE BamlTyAssociatedTypeProjection::release_interface() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000004u;
  ::baml_bridge::cffi::v1::BamlTy* released = _impl_.interface_;
  _impl_.interface_ = nullptr;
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
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE BamlTyAssociatedTypeProjection::unsafe_arena_release_interface() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000004u;
  ::baml_bridge::cffi::v1::BamlTy* temp = _impl_.interface_;
  _impl_.interface_ = nullptr;
  return temp;
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlTyAssociatedTypeProjection::_internal_mutable_interface() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.interface_ == nullptr) {
    auto* p = ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlTy>(GetArena());
    _impl_.interface_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(p);
  }
  return _impl_.interface_;
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlTyAssociatedTypeProjection::mutable_interface()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  _impl_._has_bits_[0] |= 0x00000004u;
  ::baml_bridge::cffi::v1::BamlTy* _msg = _internal_mutable_interface();
  return _msg;
}
inline void BamlTyAssociatedTypeProjection::set_allocated_interface(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value) {
  ::google::protobuf::Arena* message_arena = GetArena();
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (message_arena == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.interface_);
  }

  if (value != nullptr) {
    ::google::protobuf::Arena* submessage_arena = value->GetArena();
    if (message_arena != submessage_arena) {
      value = ::google::protobuf::internal::GetOwnedMessage(message_arena, value, submessage_arena);
    }
    _impl_._has_bits_[0] |= 0x00000004u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000004u;
  }

  _impl_.interface_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(value);
}

inline void BamlTyAssociatedTypeProjection::clear_member() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.member_.ClearToEmpty();
  _impl_._has_bits_[0] &= ~0x00000001u;
}
inline const ::std::string& BamlTyAssociatedTypeProjection::member() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_member();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void BamlTyAssociatedTypeProjection::set_member(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  _impl_.member_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlTyAssociatedTypeProjection::mutable_member()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_member();
  return _s;
}
inline const ::std::string& BamlTyAssociatedTypeProjection::_internal_member() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.member_.Get();
}
inline void BamlTyAssociatedTypeProjection::_internal_set_member(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  _impl_.member_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlTyAssociatedTypeProjection::_internal_mutable_member() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  return _impl_.member_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE BamlTyAssociatedTypeProjection::release_member() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if ((_impl_._has_bits_[0] & 0x00000001u) == 0) {
    return nullptr;
  }
  _impl_._has_bits_[0] &= ~0x00000001u;
  auto* released = _impl_.member_.Release();
  if (::google::protobuf::internal::DebugHardenForceCopyDefaultString()) {
    _impl_.member_.Set("", GetArena());
  }
  return released;
}
inline void BamlTyAssociatedTypeProjection::set_allocated_member(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000001u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000001u;
  }
  _impl_.member_.SetAllocated(value, GetArena());
  if (::google::protobuf::internal::DebugHardenForceCopyDefaultString() && _impl_.member_.IsDefault()) {
    _impl_.member_.Set("", GetArena());
  }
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
struct is_proto_enum<::baml_bridge::cffi::v1::BamlTyPrimitiveKind> : std::true_type {};
template <>
struct is_proto_enum<::baml_bridge::cffi::v1::BamlTyMediaKind> : std::true_type {};
template <>
struct is_proto_enum<::baml_bridge::cffi::v1::BamlTyFunctionParamMode> : std::true_type {};

}
}

#include "google/protobuf/port_undef.inc"

#endif
